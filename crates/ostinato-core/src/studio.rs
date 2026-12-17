//! The studio: the one place a session lives. Thread-safe and shared (`Arc<Studio>`) between
//! the UI, the MCP server and the audio engine.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::analysis::{Analysis, analyze};
use crate::command::{Command, Origin};
use crate::mix::{MixSnapshot, Target, render_range};
use crate::model::{Frames, Id, Marker, Region, Session, SourceInfo, Track};
use crate::source::AudioData;
use crate::wav::{BitDepth, write_stereo};

pub const MAX_METERED_TRACKS: usize = 128;
const LOG_LEN: usize = 200;
const UNDO_LEN: usize = 200;

/// Transport state shared with the audio thread through atomics.
pub struct Transport {
    pub playing: AtomicBool,
    pub playhead: AtomicU64,
    /// Post-fader peaks as `f32` bits, by track index.
    pub track_peaks: Vec<AtomicU32>,
    pub master_peaks: [AtomicU32; 2],
    /// Whether an audio device is running (false in headless servers).
    pub device_running: AtomicBool,
}

impl Transport {
    fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            playhead: AtomicU64::new(0),
            track_peaks: (0..MAX_METERED_TRACKS).map(|_| AtomicU32::new(0)).collect(),
            master_peaks: [AtomicU32::new(0), AtomicU32::new(0)],
            device_running: AtomicBool::new(false),
        }
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    pub fn playhead(&self) -> Frames {
        self.playhead.load(Ordering::Relaxed)
    }

    pub fn track_peak(&self, index: usize) -> f32 {
        self.track_peaks.get(index).map_or(0.0, |a| f32::from_bits(a.load(Ordering::Relaxed)))
    }

    pub fn master_peak(&self) -> (f32, f32) {
        (
            f32::from_bits(self.master_peaks[0].load(Ordering::Relaxed)),
            f32::from_bits(self.master_peaks[1].load(Ordering::Relaxed)),
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    pub seq: u64,
    pub origin: Origin,
    pub op: String,
    pub detail: String,
    pub ok: bool,
    pub unix_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    format: String,
    version: u32,
    session: Session,
}

struct Inner {
    session: Session,
    sources: HashMap<Id, Arc<AudioData>>,
    undo: VecDeque<Session>,
    redo: Vec<Session>,
    log: VecDeque<LogEntry>,
    seq: u64,
    path: Option<PathBuf>,
    /// While a drag is in progress its edits share one undo step and one log line.
    gesture: Option<bool>,
}

/// What the window shows: selection, zoom and scroll. Lives here so every client can read and
/// set it; the app applies changes others make, and reports its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    pub selected_region: Option<Id>,
    pub selected_track: Option<Id>,
    /// Pixels per second; `None` until a window reports one.
    pub zoom: Option<f32>,
    /// Seconds at the timeline's left edge.
    pub scroll: f64,
    /// Ask the window to fit the whole song.
    #[serde(default)]
    pub fit: bool,
    pub show_mixer: bool,
    pub show_inspector: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self { selected_region: None, selected_track: None, zoom: None, scroll: 0.0, fit: false, show_mixer: true, show_inspector: true }
    }
}

pub struct Studio {
    inner: Mutex<Inner>,
    view: Mutex<ViewState>,
    /// Bumped when a client other than the window changes the view.
    view_requests: AtomicU64,
    published: Mutex<Arc<MixSnapshot>>,
    revision: AtomicU64,
    pub transport: Transport,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Studio {
    pub fn new(sample_rate: u32) -> Arc<Self> {
        let session = Session::new("Untitled", sample_rate);
        Arc::new(Self {
            published: Mutex::new(Arc::new(MixSnapshot { session: session.clone(), sources: HashMap::new() })),
            inner: Mutex::new(Inner {
                session,
                sources: HashMap::new(),
                undo: VecDeque::new(),
                redo: Vec::new(),
                log: VecDeque::new(),
                seq: 0,
                path: None,
                gesture: None,
            }),
            revision: AtomicU64::new(1),
            view: Mutex::new(ViewState::default()),
            view_requests: AtomicU64::new(0),
            transport: Transport::new(),
        })
    }

    /// Bumped on every change, including transport moves. Cheap to poll.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> Arc<MixSnapshot> {
        lock(&self.published).clone()
    }

    /// The newest snapshot without waiting, for the audio thread: `None` while a publish is in
    /// flight, in which case keep the one you have.
    pub fn try_snapshot(&self) -> Option<Arc<MixSnapshot>> {
        self.published.try_lock().ok().map(|g| g.clone())
    }

    pub fn session(&self) -> Session {
        lock(&self.inner).session.clone()
    }

    pub fn playhead_seconds(&self) -> f64 {
        self.transport.playhead() as f64 / self.sample_rate() as f64
    }

    pub fn sample_rate(&self) -> u32 {
        lock(&self.inner).session.sample_rate
    }

    pub fn path(&self) -> Option<PathBuf> {
        lock(&self.inner).path.clone()
    }

    pub fn can_undo(&self) -> (bool, bool) {
        let g = lock(&self.inner);
        (!g.undo.is_empty(), !g.redo.is_empty())
    }

    /// The newest `n` log entries, oldest first.
    pub fn log(&self, n: usize) -> Vec<LogEntry> {
        let g = lock(&self.inner);
        let skip = g.log.len().saturating_sub(n);
        g.log.iter().skip(skip).cloned().collect()
    }

    pub fn audio(&self, source: Id) -> Option<Arc<AudioData>> {
        lock(&self.inner).sources.get(&source).cloned()
    }

    fn publish(&self, g: &Inner) {
        *lock(&self.published) =
            Arc::new(MixSnapshot { session: g.session.clone(), sources: g.sources.clone() });
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    fn record(&self, g: &mut Inner, origin: Origin, op: &str, detail: String, ok: bool) {
        g.seq += 1;
        let entry = LogEntry { seq: g.seq, origin, op: op.into(), detail, ok, unix_ms: now_ms() };
        g.log.push_back(entry);
        while g.log.len() > LOG_LEN {
            g.log.pop_front();
        }
    }

    pub fn view(&self) -> ViewState {
        lock(&self.view).clone()
    }

    /// The window reports what it shows (no request is raised).
    pub fn report_view(&self, view: ViewState) {
        *lock(&self.view) = view;
    }

    /// Another client changes the view; the window picks it up on its next frame.
    pub fn request_view(&self, change: impl FnOnce(&mut ViewState), origin: Origin) -> ViewState {
        let mut v = lock(&self.view);
        change(&mut v);
        let out = v.clone();
        drop(v);
        self.view_requests.fetch_add(1, Ordering::AcqRel);
        let mut g = lock(&self.inner);
        self.record(&mut g, origin, "set_view", serde_json::to_string(&out).unwrap_or_default(), true);
        drop(g);
        self.revision.fetch_add(1, Ordering::AcqRel);
        out
    }

    pub fn view_requests(&self) -> u64 {
        self.view_requests.load(Ordering::Acquire)
    }

    /// Start a gesture (a fader or region drag): until [`Studio::end_gesture`], edits share one
    /// undo step and replace each other's log line.
    pub fn begin_gesture(&self) {
        lock(&self.inner).gesture = Some(false);
    }

    pub fn end_gesture(&self) {
        lock(&self.inner).gesture = None;
    }

    /// Apply one command and return its result as JSON. Errors leave the session unchanged.
    pub fn apply(&self, cmd: Command, origin: Origin) -> Result<Value, String> {
        let op = cmd.name();
        // Slow file work happens before taking the lock, so the UI and audio never wait on it.
        let prepared = match &cmd {
            Command::ImportAudio { path, .. } => Some(Prepared::Import(self.load_source(path)?)),
            Command::Open { path } => Some(Prepared::Open(Self::load_session(Path::new(path))?)),
            _ => None,
        };
        let mut g = lock(&self.inner);
        let before = g.session.clone();
        let result = self.run(&mut g, cmd.clone(), prepared);
        match &result {
            Ok(_) => {
                let skip = g.gesture == Some(true);
                if g.gesture == Some(false) && cmd.is_edit() {
                    g.gesture = Some(true);
                }
                if cmd.is_edit() && !skip {
                    g.undo.push_back(before);
                    while g.undo.len() > UNDO_LEN {
                        g.undo.pop_front();
                    }
                    g.redo.clear();
                }
            }
            Err(_) => g.session = before,
        }
        let detail = match &result {
            Ok(v) => summarize(&cmd, v),
            Err(e) => e.clone(),
        };
        let replace = g.gesture.is_some() && g.log.back().is_some_and(|e| e.op == op && e.origin == origin);
        if replace {
            g.log.pop_back();
        }
        self.record(&mut g, origin, op, detail, result.is_ok());
        self.publish(&g);
        result
    }

    fn load_source(&self, path: &str) -> Result<(PathBuf, Option<Arc<AudioData>>), String> {
        let path = std::fs::canonicalize(path).map_err(|e| format!("cannot open {path}: {e}"))?;
        let (rate, existing) = {
            let g = lock(&self.inner);
            let p = path.to_string_lossy();
            (g.session.sample_rate, g.session.sources.iter().any(|s| s.path == p))
        };
        if existing {
            return Ok((path, None));
        }
        Ok((path.clone(), Some(Arc::new(AudioData::load(&path, rate)?))))
    }

    fn load_session(path: &Path) -> Result<(Session, HashMap<Id, Arc<AudioData>>, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let file: SessionFile = serde_json::from_str(&text).map_err(|e| format!("not an Ostinato session: {e}"))?;
        let mut sources = HashMap::new();
        for s in &file.session.sources {
            let audio = AudioData::load(Path::new(&s.path), file.session.sample_rate)?;
            sources.insert(s.id, Arc::new(audio));
        }
        Ok((file.session, sources, path.to_path_buf()))
    }

    fn run(&self, g: &mut Inner, cmd: Command, prepared: Option<Prepared>) -> Result<Value, String> {
        let t = &self.transport;
        match cmd {
            Command::NewSession { name, sample_rate } => {
                let rate = sample_rate.unwrap_or(g.session.sample_rate);
                if !(8_000..=384_000).contains(&rate) {
                    return Err(format!("sample rate {rate} is out of range"));
                }
                g.session = Session::new(name.unwrap_or_else(|| "Untitled".into()), rate);
                g.sources.clear();
                g.undo.clear();
                g.redo.clear();
                g.path = None;
                t.playing.store(false, Ordering::Relaxed);
                t.playhead.store(0, Ordering::Relaxed);
                Ok(json!({ "name": g.session.name, "sample_rate": rate }))
            }
            Command::Open { .. } => {
                let Some(Prepared::Open((session, sources, path))) = prepared else { unreachable!() };
                g.session = session;
                g.sources = sources;
                g.undo.clear();
                g.redo.clear();
                g.path = Some(path.clone());
                t.playing.store(false, Ordering::Relaxed);
                t.playhead.store(0, Ordering::Relaxed);
                Ok(json!({ "path": path, "tracks": g.session.tracks.len() }))
            }
            Command::Save { path } => {
                let path = match path.map(PathBuf::from).or_else(|| g.path.clone()) {
                    Some(p) => p,
                    None => return Err("no path: this session has not been saved yet".into()),
                };
                let file = SessionFile { format: "ostinato-session".into(), version: 1, session: g.session.clone() };
                let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
                if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                g.path = Some(path.clone());
                Ok(json!({ "path": path }))
            }
            Command::SetTempo { bpm } => {
                if !(20.0..=999.0).contains(&bpm) {
                    return Err("tempo must be between 20 and 999 BPM".into());
                }
                g.session.tempo_bpm = bpm;
                Ok(json!({ "tempo_bpm": bpm }))
            }
            Command::SetMasterGain { gain_db } => {
                g.session.master_gain_db = check_gain(gain_db)?;
                Ok(json!({ "master_gain_db": gain_db }))
            }
            Command::AddTrack { name, gain_db, pan } => {
                let id = g.session.alloc_id();
                let color = (g.session.tracks.len() % 8) as u8;
                g.session.tracks.push(Track {
                    id,
                    name,
                    gain_db: check_gain(gain_db.unwrap_or(0.0))?,
                    pan: check_pan(pan.unwrap_or(0.0))?,
                    mute: false,
                    solo: false,
                    color,
                    regions: Vec::new(),
                });
                Ok(json!({ "track": id }))
            }
            Command::UpdateTrack { track, name, gain_db, pan, mute, solo } => {
                let gain_db = gain_db.map(check_gain).transpose()?;
                let pan = pan.map(check_pan).transpose()?;
                let tr = g.session.track_mut(track).ok_or_else(|| no_track(track))?;
                if let Some(v) = name { tr.name = v; }
                if let Some(v) = gain_db { tr.gain_db = v; }
                if let Some(v) = pan { tr.pan = v; }
                if let Some(v) = mute { tr.mute = v; }
                if let Some(v) = solo { tr.solo = v; }
                Ok(serde_json::to_value(track_summary(tr)).unwrap())
            }
            Command::RemoveTrack { track } => {
                let i = g.session.tracks.iter().position(|t| t.id == track).ok_or_else(|| no_track(track))?;
                g.session.tracks.remove(i);
                Ok(json!({ "removed": track }))
            }
            Command::ImportAudio { track, at, name, .. } => {
                let Some(Prepared::Import((path, audio))) = prepared else { unreachable!() };
                let path_str = path.to_string_lossy().to_string();
                let file_name = path.file_stem().map_or("audio".into(), |s| s.to_string_lossy().to_string());
                let source_id = match audio {
                    Some(audio) => {
                        let id = g.session.alloc_id();
                        g.session.sources.push(SourceInfo {
                            id,
                            path: path_str,
                            name: file_name.clone(),
                            channels: audio.file_channels,
                            file_sample_rate: audio.file_sample_rate,
                            frames: audio.frames() as Frames,
                        });
                        g.sources.insert(id, audio);
                        id
                    }
                    None => g.session.sources.iter().find(|s| s.path == path_str).unwrap().id,
                };
                let frames = g.session.source(source_id).unwrap().frames;
                let track_id = match track {
                    Some(id) => {
                        g.session.track(id).ok_or_else(|| no_track(id))?;
                        id
                    }
                    None => {
                        let id = g.session.alloc_id();
                        let color = (g.session.tracks.len() % 8) as u8;
                        g.session.tracks.push(Track {
                            id,
                            name: name.clone().unwrap_or_else(|| file_name.clone()),
                            gain_db: 0.0,
                            pan: 0.0,
                            mute: false,
                            solo: false,
                            color,
                            regions: Vec::new(),
                        });
                        id
                    }
                };
                let start = g.session.to_frames(at.unwrap_or(0.0));
                let region_id = g.session.alloc_id();
                g.session.track_mut(track_id).unwrap().regions.push(Region {
                    id: region_id,
                    name: name.unwrap_or(file_name),
                    source: source_id,
                    start,
                    offset: 0,
                    length: frames,
                    gain_db: 0.0,
                    fade_in: 0,
                    fade_out: 0,
                });
                let secs = g.session.to_seconds(frames);
                Ok(json!({ "track": track_id, "region": region_id, "source": source_id, "seconds": secs }))
            }
            Command::UpdateRegion { region, name, start, offset, length, gain_db, fade_in, fade_out, track } => {
                let (ti, ri) = g.session.find_region(region).ok_or_else(|| no_region(region))?;
                let s = &g.session;
                let (start, offset, length) = (
                    start.map(|v| s.to_frames(v)),
                    offset.map(|v| s.to_frames(v)),
                    length.map(|v| s.to_frames(v)),
                );
                let (fade_in, fade_out) = (fade_in.map(|v| s.to_frames(v)), fade_out.map(|v| s.to_frames(v)));
                let gain_db = gain_db.map(check_gain).transpose()?;
                if let Some(to) = track {
                    s.track(to).ok_or_else(|| no_track(to))?;
                }
                let source_frames = s.source(s.tracks[ti].regions[ri].source).map_or(0, |x| x.frames);
                let mut r = g.session.tracks[ti].regions[ri].clone();
                if let Some(v) = name { r.name = v; }
                if let Some(v) = start { r.start = v; }
                if let Some(v) = offset { r.offset = v; }
                if let Some(v) = length { r.length = v; }
                if let Some(v) = gain_db { r.gain_db = v; }
                if let Some(v) = fade_in { r.fade_in = v; }
                if let Some(v) = fade_out { r.fade_out = v; }
                if r.offset >= source_frames {
                    return Err("offset is past the end of the audio".into());
                }
                r.length = r.length.min(source_frames - r.offset);
                if r.length == 0 {
                    return Err("region would be empty".into());
                }
                if r.fade_in + r.fade_out > r.length {
                    return Err("fades are longer than the region".into());
                }
                g.session.tracks[ti].regions.remove(ri);
                let dest = track.unwrap_or(g.session.tracks[ti].id);
                g.session.track_mut(dest).unwrap().regions.push(r.clone());
                Ok(region_json(&g.session, &r, dest))
            }
            Command::SplitRegion { region, at } => {
                let (ti, ri) = g.session.find_region(region).ok_or_else(|| no_region(region))?;
                let at = g.session.to_frames(at);
                let r = g.session.tracks[ti].regions[ri].clone();
                if at <= r.start || at >= r.end() {
                    return Err("split point must be inside the region".into());
                }
                let cut = at - r.start;
                let right_id = g.session.alloc_id();
                let left = Region { length: cut, fade_out: 0, fade_in: r.fade_in.min(cut), ..r.clone() };
                let right = Region {
                    id: right_id,
                    start: at,
                    offset: r.offset + cut,
                    length: r.length - cut,
                    fade_in: 0,
                    fade_out: r.fade_out.min(r.length - cut),
                    ..r
                };
                let regions = &mut g.session.tracks[ti].regions;
                regions[ri] = left;
                regions.push(right);
                Ok(json!({ "left": region, "right": right_id }))
            }
            Command::AddRegion { track, source, at, offset, length, name, gain_db, fade_in, fade_out } => {
                let ti = g.session.tracks.iter().position(|t| t.id == track).ok_or_else(|| no_track(track))?;
                let src = g.session.source(source).cloned().ok_or_else(|| format!("no source {source}"))?;
                let f = |v: f64| g.session.to_frames(v.max(0.0));
                let offset = offset.map_or(0, f);
                if offset >= src.frames {
                    return Err(format!("offset is past the end of {} ({:.3} s)", src.name, g.session.to_seconds(src.frames)));
                }
                let length = length.map_or(src.frames - offset, f).min(src.frames - offset);
                if length == 0 {
                    return Err("length must be more than 0".into());
                }
                let fade_in = fade_in.map_or(0, f).min(length);
                let fade_out = fade_out.map_or(0, f).min(length - fade_in);
                let gain_db = check_gain(gain_db.unwrap_or(0.0))?;
                let start = f(at);
                let id = g.session.alloc_id();
                let name = name.unwrap_or_else(|| src.name.clone());
                g.session.tracks[ti].regions.push(Region { id, name, source, start, offset, length, gain_db, fade_in, fade_out });
                Ok(json!({ "region": id, "track": track }))
            }
            Command::DuplicateRegion { region, at } => {
                let (ti, ri) = g.session.find_region(region).ok_or_else(|| no_region(region))?;
                let r = g.session.tracks[ti].regions[ri].clone();
                let id = g.session.alloc_id();
                let start = at.map_or(r.end(), |v| g.session.to_frames(v));
                g.session.tracks[ti].regions.push(Region { id, start, ..r });
                Ok(json!({ "region": id, "start": g.session.to_seconds(start) }))
            }
            Command::NormalizeRegion { region, peak_db } => {
                let target = check_gain(peak_db.unwrap_or(-1.0))?;
                let (ti, ri) = g.session.find_region(region).ok_or_else(|| no_region(region))?;
                let r = &g.session.tracks[ti].regions[ri];
                let audio = g.sources.get(&r.source).ok_or("the region's audio is missing")?;
                let (a, b) = (r.offset as usize, (r.offset + r.length) as usize);
                let peak = audio.left.get(a..b.min(audio.frames())).unwrap_or(&[]).iter()
                    .chain(audio.right.get(a..b.min(audio.frames())).unwrap_or(&[]))
                    .fold(0f32, |m, s| m.max(s.abs()));
                if peak <= 1e-6 {
                    return Err("the region is silent".into());
                }
                let gain = (target - crate::model::gain_to_db(peak)).clamp(-120.0, 24.0);
                let gain = (gain * 100.0).round() / 100.0;
                g.session.tracks[ti].regions[ri].gain_db = gain;
                Ok(json!({ "region": region, "gain_db": gain }))
            }
            Command::DuplicateTrack { track } => {
                let i = g.session.tracks.iter().position(|t| t.id == track).ok_or_else(|| no_track(track))?;
                let mut copy = g.session.tracks[i].clone();
                copy.id = g.session.alloc_id();
                copy.name = format!("{} copy", copy.name);
                copy.solo = false;
                for r in &mut copy.regions {
                    r.id = g.session.alloc_id();
                }
                let id = copy.id;
                g.session.tracks.insert(i + 1, copy);
                Ok(json!({ "track": id }))
            }
            Command::MoveTrack { track, index } => {
                let i = g.session.tracks.iter().position(|t| t.id == track).ok_or_else(|| no_track(track))?;
                let t = g.session.tracks.remove(i);
                let index = index.min(g.session.tracks.len());
                g.session.tracks.insert(index, t);
                Ok(json!({ "track": track, "index": index }))
            }
            Command::RemoveRegion { region } => {
                let (ti, ri) = g.session.find_region(region).ok_or_else(|| no_region(region))?;
                g.session.tracks[ti].regions.remove(ri);
                Ok(json!({ "removed": region }))
            }
            Command::AddMarker { name, at } => {
                let id = g.session.alloc_id();
                let frame = g.session.to_frames(at);
                g.session.markers.push(Marker { id, name, frame });
                g.session.markers.sort_by_key(|m| m.frame);
                Ok(json!({ "marker": id }))
            }
            Command::RemoveMarker { marker } => {
                let i = g.session.markers.iter().position(|m| m.id == marker)
                    .ok_or_else(|| format!("no marker {marker}"))?;
                g.session.markers.remove(i);
                Ok(json!({ "removed": marker }))
            }
            Command::SetLoop { start, end } => {
                g.session.loop_range = match (start, end) {
                    (Some(a), Some(b)) if b > a => Some((g.session.to_frames(a), g.session.to_frames(b))),
                    (Some(_), Some(_)) => return Err("loop end must be after its start".into()),
                    _ => None,
                };
                Ok(json!({ "loop": g.session.loop_range.map(|(a, b)| [g.session.to_seconds(a), g.session.to_seconds(b)]) }))
            }
            Command::Undo => {
                let prev = g.undo.pop_back().ok_or("nothing to undo")?;
                let cur = std::mem::replace(&mut g.session, prev);
                g.redo.push(cur);
                Ok(json!({ "undone": true }))
            }
            Command::Redo => {
                let next = g.redo.pop().ok_or("nothing to redo")?;
                let cur = std::mem::replace(&mut g.session, next);
                g.undo.push_back(cur);
                Ok(json!({ "redone": true }))
            }
            Command::Play => {
                t.playing.store(true, Ordering::Relaxed);
                Ok(self.transport_json(&g.session))
            }
            Command::Stop => {
                t.playing.store(false, Ordering::Relaxed);
                Ok(self.transport_json(&g.session))
            }
            Command::TogglePlay => {
                t.playing.fetch_xor(true, Ordering::Relaxed);
                Ok(self.transport_json(&g.session))
            }
            Command::Seek { at } => {
                t.playhead.store(g.session.to_frames(at), Ordering::Relaxed);
                Ok(self.transport_json(&g.session))
            }
        }
    }

    fn transport_json(&self, s: &Session) -> Value {
        json!({
            "playing": self.transport.playing(),
            "position": s.to_seconds(self.transport.playhead()),
            "audio_device": self.transport.device_running.load(Ordering::Relaxed),
        })
    }

    /// Transport position, playing state and live meters (dBFS).
    pub fn transport_state(&self) -> Value {
        let s = self.snapshot();
        let db = |g: f32| (crate::model::gain_to_db(g) * 10.0).round() / 10.0;
        let (ml, mr) = self.transport.master_peak();
        let mut v = self.transport_json(&s.session);
        v["meters"] = json!({
            "master_dbfs": [db(ml), db(mr)],
            "tracks": s.session.tracks.iter().enumerate()
                .map(|(i, t)| json!({ "track": t.id, "name": t.name, "peak_dbfs": db(self.transport.track_peak(i)) }))
                .collect::<Vec<_>>(),
        });
        v
    }

    fn range(&self, snap: &MixSnapshot, start: Option<f64>, end: Option<f64>) -> Result<(Frames, Frames), String> {
        let s = &snap.session;
        let a = start.map_or(0, |v| s.to_frames(v));
        let b = end.map_or(s.length(), |v| s.to_frames(v));
        if b <= a {
            return Err("the range is empty: add audio or pass a later end".into());
        }
        Ok((a, b))
    }

    /// Render the mix (or one track) to a WAV file.
    pub fn render_to_file(
        &self,
        target: Target,
        path: &Path,
        start: Option<f64>,
        end: Option<f64>,
        depth: BitDepth,
        origin: Origin,
    ) -> Result<Value, String> {
        let snap = self.snapshot();
        let result = (|| -> Result<Value, String> {
            check_target(&snap, target)?;
            let (a, b) = self.range(&snap, start, end)?;
            let (l, r) = render_range(&snap, target, a, b);
            write_stereo(path, &l, &r, snap.session.sample_rate, depth)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            let report = analyze(&l, &r, snap.session.sample_rate);
            Ok(json!({ "path": path, "analysis": report }))
        })();
        let detail = match &result {
            Ok(_) => format!("rendered {}", path.display()),
            Err(e) => e.clone(),
        };
        let mut g = lock(&self.inner);
        self.record(&mut g, origin, "render", detail, result.is_ok());
        drop(g);
        self.revision.fetch_add(1, Ordering::AcqRel);
        result
    }

    pub fn analyze(&self, target: Target, start: Option<f64>, end: Option<f64>) -> Result<Analysis, String> {
        let snap = self.snapshot();
        check_target(&snap, target)?;
        let (a, b) = self.range(&snap, start, end)?;
        let (l, r) = render_range(&snap, target, a, b);
        Ok(analyze(&l, &r, snap.session.sample_rate))
    }

    /// A compact description of the whole session, in seconds, for agents.
    pub fn describe(&self) -> Value {
        let snap = self.snapshot();
        let s = &snap.session;
        let (undo, redo) = self.can_undo();
        json!({
            "name": s.name,
            "path": self.path(),
            "sample_rate": s.sample_rate,
            "tempo_bpm": s.tempo_bpm,
            "master_gain_db": s.master_gain_db,
            "length_seconds": s.to_seconds(s.length()),
            "loop": s.loop_range.map(|(a, b)| [s.to_seconds(a), s.to_seconds(b)]),
            "can_undo": undo,
            "can_redo": redo,
            "tracks": s.tracks.iter().map(|t| {
                let mut v = serde_json::to_value(track_summary(t)).unwrap();
                v["regions"] = t.regions.iter().map(|r| region_json(s, r, t.id)).collect();
                v
            }).collect::<Vec<_>>(),
            "markers": s.markers.iter().map(|m| json!({ "id": m.id, "name": m.name, "at": s.to_seconds(m.frame) })).collect::<Vec<_>>(),
            "sources": s.sources.iter().map(|x| json!({
                "id": x.id, "name": x.name, "path": x.path, "channels": x.channels,
                "file_sample_rate": x.file_sample_rate, "seconds": s.to_seconds(x.frames),
            })).collect::<Vec<_>>(),
            "transport": self.transport_json(s),
        })
    }
}

enum Prepared {
    Import((PathBuf, Option<Arc<AudioData>>)),
    Open((Session, HashMap<Id, Arc<AudioData>>, PathBuf)),
}

#[derive(Serialize)]
struct TrackSummary<'a> {
    id: Id,
    name: &'a str,
    gain_db: f32,
    pan: f32,
    mute: bool,
    solo: bool,
}

fn track_summary(t: &Track) -> TrackSummary<'_> {
    TrackSummary { id: t.id, name: &t.name, gain_db: t.gain_db, pan: t.pan, mute: t.mute, solo: t.solo }
}

fn region_json(s: &Session, r: &Region, track: Id) -> Value {
    json!({
        "id": r.id, "track": track, "name": r.name, "source": r.source,
        "start": s.to_seconds(r.start), "end": s.to_seconds(r.end()),
        "offset": s.to_seconds(r.offset), "length": s.to_seconds(r.length),
        "gain_db": r.gain_db, "fade_in": s.to_seconds(r.fade_in), "fade_out": s.to_seconds(r.fade_out),
    })
}

fn summarize(cmd: &Command, result: &Value) -> String {
    match cmd {
        Command::ImportAudio { path, .. } => {
            let file = Path::new(path).file_name().map_or(path.clone(), |f| f.to_string_lossy().to_string());
            format!("imported {file} → track {}", result["track"])
        }
        Command::AddTrack { name, .. } => format!("added track “{name}”"),
        Command::UpdateTrack { track, gain_db, pan, mute, solo, name } => {
            let mut parts = vec![format!("track {track}")];
            if let Some(v) = name { parts.push(format!("name “{v}”")); }
            if let Some(v) = gain_db { parts.push(format!("gain {v:+.1} dB")); }
            if let Some(v) = pan { parts.push(format!("pan {v:+.2}")); }
            if let Some(v) = mute { parts.push(if *v { "muted".into() } else { "unmuted".into() }); }
            if let Some(v) = solo { parts.push(if *v { "soloed".into() } else { "unsoloed".into() }); }
            parts.join(", ")
        }
        Command::SetMasterGain { gain_db } => format!("master {gain_db:+.1} dB"),
        Command::Seek { at } => format!("seek to {at:.2} s"),
        Command::Save { .. } => format!("saved {}", result["path"].as_str().unwrap_or("")),
        _ => {
            let v = serde_json::to_value(cmd).unwrap_or(Value::Null);
            let mut parts = Vec::new();
            if let Value::Object(map) = v {
                for (k, v) in map {
                    if k != "op" && !v.is_null() {
                        parts.push(format!("{k} {v}"));
                    }
                }
            }
            parts.join(", ")
        }
    }
}

fn check_gain(db: f32) -> Result<f32, String> {
    if db.is_finite() && (-120.0..=24.0).contains(&db) { Ok(db) } else { Err("gain must be between -120 and +24 dB".into()) }
}

fn check_pan(p: f32) -> Result<f32, String> {
    if p.is_finite() && (-1.0..=1.0).contains(&p) { Ok(p) } else { Err("pan must be between -1 and 1".into()) }
}

fn check_target(snap: &MixSnapshot, target: Target) -> Result<(), String> {
    match target {
        Target::Track(id) if snap.session.track(id).is_none() => Err(no_track(id)),
        _ => Ok(()),
    }
}

fn no_track(id: Id) -> String {
    format!("no track {id}")
}

fn no_region(id: Id) -> String {
    format!("no region {id}")
}
