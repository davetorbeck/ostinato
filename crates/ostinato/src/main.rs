//! Ostinato's desktop app. The UI owns no session data: it reads the studio's newest snapshot
//! and sends every change through the same command bus any other client would use.
//!
//! `ostinato [SESSION.ostinato | AUDIO FILES… | FOLDER]` opens a session, or imports audio
//! (a folder imports every audio file in it, one track each).

mod keys;
mod menus;
mod theme;
mod ui;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ostinato_core::mix::MixSnapshot;
use ostinato_core::model::Id;
use ostinato_core::{Command, LogEntry, Origin, Studio, ViewState};
use ostinato_engine::Engine;
use rune::{AppSpec, KeyEvent, Tx};

static STUDIO: OnceLock<Arc<Studio>> = OnceLock::new();
static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
/// The MCP server's address, or why it isn't running.
static MCP: OnceLock<Result<String, String>> = OnceLock::new();

use ostinato_core::source::AUDIO_EXTENSIONS;

pub struct State {
    pub studio: Arc<Studio>,
    pub snap: Arc<MixSnapshot>,
    pub rev: u64,
    pub log: Vec<LogEntry>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub playing: bool,
    /// Seconds.
    pub playhead: f64,
    /// Smoothed peak meters, linear gain, by track index.
    pub meters: Vec<f32>,
    pub master_meter: (f32, f32),
    /// Pixels per second.
    pub zoom: f32,
    /// Seconds at the timeline's left edge.
    pub scroll: f64,
    pub selected_region: Option<Id>,
    pub selected_track: Option<Id>,
    pub audio: String,
    /// A region drag's starting point: region, start seconds, track index.
    pub drag_origin: Option<(Id, f64, usize)>,
    pub status: Option<(String, bool)>,
    /// Where agents connect, or why they can't.
    pub mcp: Option<Result<String, String>>,
    /// The studio's view-request count last applied, and the view last reported to it.
    pub view_seen: u64,
    pub view_reported: ViewState,
    /// The region ⌘C or ⌘X took, for ⌘V.
    pub clipboard: Option<ostinato_core::model::Region>,
    /// Where Z zoomed from, so Z again goes back.
    pub zoom_back: Option<(f32, f64)>,
    pub show_mixer: bool,
    pub show_inspector: bool,
    /// The timeline's width in points, as last laid out.
    pub timeline_w: std::cell::Cell<f32>,
}

impl State {
    pub fn send(&mut self, cmd: Command) {
        match self.studio.apply(cmd, Origin::Ui) {
            Ok(_) => self.status = None,
            Err(e) => self.status = Some((e, true)),
        }
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.rev = self.studio.revision();
        self.snap = self.studio.snapshot();
        self.log = self.studio.log(60);
        (self.can_undo, self.can_redo) = self.studio.can_undo();
        let session = &self.snap.session;
        if self.selected_region.is_some_and(|r| session.region(r).is_none()) {
            self.selected_region = None;
        }
        if self.selected_track.is_some_and(|t| session.track(t).is_none()) {
            self.selected_track = None;
        }
        self.meters.resize(session.tracks.len(), 0.0);
        // A seek or stop changes the transport at once: show it now, not at the next tick.
        self.playing = self.studio.transport.playing();
        self.playhead = session.to_seconds(self.studio.transport.playhead());
    }

    /// Zoom so the whole song fits the timeline.
    pub fn fit(&mut self) {
        let len = self.snap.session.to_seconds(self.snap.session.length());
        if len > 0.5 {
            let width = self.timeline_w.get() - 40.0;
            self.zoom = (width / len as f32).clamp(2.0, 400.0);
            self.scroll = 0.0;
        }
    }

    pub fn import(&mut self, paths: &[PathBuf]) {
        for p in expand(paths) {
            if p.extension().is_some_and(|e| e == "ostinato") {
                self.send(Command::Open { path: p.to_string_lossy().into() });
            } else {
                self.send(Command::ImportAudio { path: p.to_string_lossy().into(), track: None, at: None, name: None });
            }
        }
        self.fit();
    }
}

/// Folders become the audio files inside them, sorted by name.
fn expand(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|f| is_audio(f))
                .collect();
            files.sort();
            out.extend(files);
        } else {
            out.push(p.clone());
        }
    }
    out
}

fn is_audio(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn init() -> State {
    let studio = STUDIO.get().expect("studio is set before the app starts").clone();
    let audio = match ENGINE.get() {
        Some(Ok(e)) => format!("{} · {} Hz", e.device_name, e.device_rate),
        Some(Err(e)) => format!("No audio: {e}"),
        None => "Audio off".into(),
    };
    State::new(studio, audio)
}

impl State {
    pub fn new(studio: Arc<Studio>, audio: String) -> Self {
        let snap = studio.snapshot();
        let mut s = State {
            studio,
            snap,
            rev: 0,
            log: Vec::new(),
            can_undo: false,
            can_redo: false,
            playing: false,
            playhead: 0.0,
            meters: Vec::new(),
            master_meter: (0.0, 0.0),
            zoom: 24.0,
            scroll: 0.0,
            selected_region: None,
            selected_track: None,
            audio,
            drag_origin: None,
            status: None,
            mcp: MCP.get().cloned(),
            view_seen: 0,
            view_reported: ViewState::default(),
            clipboard: None,
            zoom_back: None,
            show_mixer: true,
            show_inspector: true,
            timeline_w: std::cell::Cell::new(1360.0 - ui::HEADER_W - ui::SIDE_W),
        };
        s.refresh();
        s.fit();
        s
    }
}

impl State {
    /// What the window shows, as the studio shares it with agents.
    pub fn view_state(&self) -> ViewState {
        ViewState {
            selected_region: self.selected_region,
            selected_track: self.selected_track,
            zoom: Some(self.zoom),
            scroll: self.scroll,
            fit: false,
            show_mixer: self.show_mixer,
            show_inspector: self.show_inspector,
        }
    }

    /// Apply a view change an agent asked for, then report what the window shows, so both
    /// sides agree. True when anything changed.
    pub fn sync_view(&mut self) -> bool {
        let mut changed = false;
        let requests = self.studio.view_requests();
        if requests != self.view_seen {
            self.view_seen = requests;
            let v = self.studio.view();
            self.selected_region = v.selected_region.filter(|r| self.snap.session.region(*r).is_some());
            self.selected_track = v.selected_track.filter(|t| self.snap.session.track(*t).is_some());
            if let Some(z) = v.zoom {
                self.zoom = z.clamp(2.0, 2000.0);
            }
            self.scroll = v.scroll.max(0.0);
            self.show_mixer = v.show_mixer;
            self.show_inspector = v.show_inspector;
            if v.fit {
                self.fit();
            }
            changed = true;
        }
        let now = self.view_state();
        if now != self.view_reported {
            self.studio.report_view(now.clone());
            self.view_reported = now;
        }
        changed
    }
}

fn poll(s: &mut State, _t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if s.studio.revision() != s.rev {
        s.refresh();
        changed = true;
    }
    changed |= s.sync_view();
    let t = &s.studio.transport;
    let playing = t.playing();
    let head = s.snap.session.to_seconds(t.playhead());
    if playing != s.playing || (head - s.playhead).abs() > 1e-4 {
        s.playing = playing;
        s.playhead = head;
        changed = true;
    }
    // Peak meters: jump up, fall back at about 20 dB a second.
    let fall = 0.92;
    for (i, m) in s.meters.iter_mut().enumerate() {
        let v = t.track_peak(i).max(*m * fall);
        if (v - *m).abs() > 1e-4 {
            *m = if v < 1e-4 { 0.0 } else { v };
            changed = true;
        }
    }
    let (l, r) = t.master_peak();
    let next = (l.max(s.master_meter.0 * fall), r.max(s.master_meter.1 * fall));
    if (next.0 - s.master_meter.0).abs() > 1e-4 || (next.1 - s.master_meter.1).abs() > 1e-4 {
        s.master_meter = (if next.0 < 1e-4 { 0.0 } else { next.0 }, if next.1 < 1e-4 { 0.0 } else { next.1 });
        changed = true;
    }
    if changed {
        tx.instant();
    }
    changed
}

fn setup(s: &mut State, wake: rune::Waker) {
    // The studio changes from other threads (the audio engine moves the playhead), so tick
    // the UI: fast while playing, slowly otherwise.
    let studio = s.studio.clone();
    std::thread::spawn(move || loop {
        let fast = studio.transport.playing();
        std::thread::sleep(std::time::Duration::from_millis(if fast { 16 } else { 100 }));
        wake();
    });
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    keys::on_key(s, ev, tx)
}

#[cfg(test)]
mod tests;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = args.iter().any(|a| {
        matches!(a.as_str(), "--snap" | "--tree" | "--script" | "--video" | "--strip" | "--html" | "--list-scenes")
    });
    let studio = Studio::new(48_000);
    let inputs: Vec<PathBuf> = args
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir() || is_audio(p) || p.extension().is_some_and(|e| e == "ostinato"))
        .collect();
    for p in expand(&inputs) {
        let cmd = if p.extension().is_some_and(|e| e == "ostinato") {
            Command::Open { path: p.to_string_lossy().into() }
        } else {
            Command::ImportAudio { path: p.to_string_lossy().into(), track: None, at: None, name: None }
        };
        if let Err(e) = studio.apply(cmd, Origin::System) {
            eprintln!("ostinato: {e}");
        }
    }
    let _ = STUDIO.set(studio.clone());
    if !headless {
        let _ = ENGINE.set(Engine::start(studio.clone()));
        // Agents drive this window over MCP, through the same command bus as the UI.
        let mcp = ostinato_mcp::http::serve(studio, ostinato_mcp::http::port_from_env())
            .map(|addr| format!("http://{addr}/mcp"))
            .map_err(|e| e.to_string());
        match &mcp {
            Ok(url) => eprintln!("ostinato: MCP server at {url}"),
            Err(e) => eprintln!("ostinato: no MCP server: {e}"),
        }
        let _ = MCP.set(mcp);
    }

    let spec = AppSpec::<State> {
        min_size: Some((900.0, 560.0)),
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        scenes: &[
            ("selected", |s| {
                s.selected_region = s.snap.session.tracks.get(5).and_then(|t| t.regions.first()).map(|r| r.id);
                s.selected_track = s.snap.session.tracks.get(5).map(|t| t.id);
            }),
            ("playing", |s| {
                // No audio device headless, so fake what the engine would publish.
                use std::sync::atomic::Ordering::Relaxed;
                let t = &s.studio.transport;
                t.playing.store(true, Relaxed);
                t.playhead.store(s.snap.session.to_frames(41.5), Relaxed);
                for (i, a) in t.track_peaks.iter().take(s.meters.len()).enumerate() {
                    a.store((0.2 + 0.7 * ((i * 37 % 11) as f32 / 11.0)).to_bits(), Relaxed);
                }
                t.master_peaks[0].store(0.71f32.to_bits(), Relaxed);
                t.master_peaks[1].store(0.66f32.to_bits(), Relaxed);
                s.selected_track = s.snap.session.tracks.get(4).map(|t| t.id);
            }),
            ("zoomed", |s| {
                s.zoom = 90.0;
                s.scroll = 30.0;
                s.studio.transport.playhead.store(s.snap.session.to_frames(36.0), std::sync::atomic::Ordering::Relaxed);
            }),
        ],
        ..AppSpec::new("Ostinato", (1360.0, 860.0), init, ui::view)
    };
    // The top bar is the title bar: the window draws no title strip of its own, and the traffic
    // lights sit inside the bar, centred on its height.
    rune::App::new(spec)
        .titlebar(rune::Titlebar::new(ui::TOP_BAR_H))
        .chrome(rune::Chrome { full_size_content: true, traffic_lights: None, drag_regions: true })
        .run();
}
