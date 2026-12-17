//! The session: plain data, serialisable, cheap to clone (audio lives in the source pool).
//! Every position and length is in frames at the session's sample rate.

use serde::{Deserialize, Serialize};

pub type Id = u32;
pub type Frames = u64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub name: String,
    pub sample_rate: u32,
    pub tempo_bpm: f64,
    pub master_gain_db: f32,
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
    pub sources: Vec<SourceInfo>,
    /// Loop range `[start, end)` in frames, when looping is on.
    pub loop_range: Option<(Frames, Frames)>,
    pub next_id: Id,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: Id,
    pub name: String,
    pub gain_db: f32,
    /// Stereo balance, -1 (left) to 1 (right).
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub color: u8,
    pub regions: Vec<Region>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Region {
    pub id: Id,
    pub name: String,
    pub source: Id,
    /// Where the region starts on the timeline.
    pub start: Frames,
    /// Where in the source the region starts playing.
    pub offset: Frames,
    pub length: Frames,
    pub gain_db: f32,
    pub fade_in: Frames,
    pub fade_out: Frames,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Marker {
    pub id: Id,
    pub name: String,
    pub frame: Frames,
}

/// A decoded audio file. The audio itself lives in the studio's source pool.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SourceInfo {
    pub id: Id,
    pub path: String,
    pub name: String,
    pub channels: u16,
    pub file_sample_rate: u32,
    /// Length at the session's sample rate.
    pub frames: Frames,
}

impl Region {
    pub fn end(&self) -> Frames {
        self.start + self.length
    }
}

impl Session {
    pub fn new(name: impl Into<String>, sample_rate: u32) -> Self {
        Self {
            name: name.into(),
            sample_rate,
            tempo_bpm: 120.0,
            master_gain_db: 0.0,
            tracks: Vec::new(),
            markers: Vec::new(),
            sources: Vec::new(),
            loop_range: None,
            next_id: 1,
        }
    }

    pub fn alloc_id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn track(&self, id: Id) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: Id) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    /// The track holding a region, and the region's index in it.
    pub fn find_region(&self, id: Id) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| {
            t.regions.iter().position(|r| r.id == id).map(|ri| (ti, ri))
        })
    }

    pub fn region(&self, id: Id) -> Option<&Region> {
        self.find_region(id).map(|(t, r)| &self.tracks[t].regions[r])
    }

    pub fn source(&self, id: Id) -> Option<&SourceInfo> {
        self.sources.iter().find(|s| s.id == id)
    }

    /// The end of the last region, in frames.
    pub fn length(&self) -> Frames {
        self.tracks
            .iter()
            .flat_map(|t| t.regions.iter().map(Region::end))
            .max()
            .unwrap_or(0)
    }

    pub fn any_solo(&self) -> bool {
        self.tracks.iter().any(|t| t.solo)
    }

    pub fn to_frames(&self, seconds: f64) -> Frames {
        (seconds.max(0.0) * self.sample_rate as f64).round() as Frames
    }

    pub fn to_seconds(&self, frames: Frames) -> f64 {
        frames as f64 / self.sample_rate as f64
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -120.0 { 0.0 } else { 10f32.powf(db / 20.0) }
}

pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-6 { -120.0 } else { 20.0 * gain.log10() }
}
