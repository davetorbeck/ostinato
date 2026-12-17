//! The command bus. Everything that changes a session is a [`Command`]: the UI's buttons, an
//! agent's MCP tool calls, and scripts all send the same values through [`crate::Studio::apply`].
//! Times are in seconds at this boundary; the model stores frames.

use serde::{Deserialize, Serialize};

use crate::model::Id;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    NewSession {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        sample_rate: Option<u32>,
    },
    Open { path: String },
    Save {
        #[serde(default)]
        path: Option<String>,
    },
    SetTempo { bpm: f64 },
    SetMasterGain { gain_db: f32 },
    AddTrack {
        name: String,
        #[serde(default)]
        gain_db: Option<f32>,
        #[serde(default)]
        pan: Option<f32>,
    },
    UpdateTrack {
        track: Id,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        gain_db: Option<f32>,
        #[serde(default)]
        pan: Option<f32>,
        #[serde(default)]
        mute: Option<bool>,
        #[serde(default)]
        solo: Option<bool>,
    },
    RemoveTrack { track: Id },
    /// Copy a track with its settings and regions, placed right below it.
    DuplicateTrack { track: Id },
    /// Move a track to a new position in the track list (0 is the top).
    MoveTrack { track: Id, index: usize },
    /// Decode an audio file and place it on a track (a new one named after the file when
    /// `track` is left out).
    ImportAudio {
        path: String,
        #[serde(default)]
        track: Option<Id>,
        #[serde(default)]
        at: Option<f64>,
        #[serde(default)]
        name: Option<String>,
    },
    UpdateRegion {
        region: Id,
        #[serde(default)]
        name: Option<String>,
        /// Move to this timeline position.
        #[serde(default)]
        start: Option<f64>,
        /// Slip the audio inside the region.
        #[serde(default)]
        offset: Option<f64>,
        #[serde(default)]
        length: Option<f64>,
        #[serde(default)]
        gain_db: Option<f32>,
        #[serde(default)]
        fade_in: Option<f64>,
        #[serde(default)]
        fade_out: Option<f64>,
        /// Move to another track.
        #[serde(default)]
        track: Option<Id>,
    },
    SplitRegion { region: Id, at: f64 },
    /// Place a region of an already loaded source (see the session's `sources`) on a track,
    /// as pasting does. `offset` and `length` pick the part of the source; default all of it.
    AddRegion {
        track: Id,
        source: Id,
        at: f64,
        #[serde(default)]
        offset: Option<f64>,
        #[serde(default)]
        length: Option<f64>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        gain_db: Option<f32>,
        #[serde(default)]
        fade_in: Option<f64>,
        #[serde(default)]
        fade_out: Option<f64>,
    },
    /// Copy a region onto the same track, starting where it ends (or at `at`).
    DuplicateRegion {
        region: Id,
        #[serde(default)]
        at: Option<f64>,
    },
    /// Set the region's gain so its loudest sample hits `peak_db` (default -1 dBFS).
    NormalizeRegion {
        region: Id,
        #[serde(default)]
        peak_db: Option<f32>,
    },
    RemoveRegion { region: Id },
    AddMarker { name: String, at: f64 },
    RemoveMarker { marker: Id },
    /// Turn looping on over `[start, end)`, or off when either is missing.
    SetLoop {
        #[serde(default)]
        start: Option<f64>,
        #[serde(default)]
        end: Option<f64>,
    },
    Undo,
    Redo,
    Play,
    Stop,
    TogglePlay,
    Seek { at: f64 },
}

impl Command {
    /// Every command's name, which is also its `op` tag and its MCP tool name.
    pub const NAMES: &'static [&'static str] = &[
        "new_session", "open", "save", "set_tempo", "set_master_gain", "add_track", "update_track",
        "remove_track", "duplicate_track", "move_track", "import_audio", "update_region",
        "split_region", "add_region", "duplicate_region", "normalize_region", "remove_region", "add_marker",
        "remove_marker", "set_loop", "undo", "redo", "play", "stop", "toggle_play", "seek",
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Self::NewSession { .. } => "new_session",
            Self::Open { .. } => "open",
            Self::Save { .. } => "save",
            Self::SetTempo { .. } => "set_tempo",
            Self::SetMasterGain { .. } => "set_master_gain",
            Self::AddTrack { .. } => "add_track",
            Self::UpdateTrack { .. } => "update_track",
            Self::RemoveTrack { .. } => "remove_track",
            Self::DuplicateTrack { .. } => "duplicate_track",
            Self::MoveTrack { .. } => "move_track",
            Self::ImportAudio { .. } => "import_audio",
            Self::UpdateRegion { .. } => "update_region",
            Self::SplitRegion { .. } => "split_region",
            Self::AddRegion { .. } => "add_region",
            Self::DuplicateRegion { .. } => "duplicate_region",
            Self::NormalizeRegion { .. } => "normalize_region",
            Self::RemoveRegion { .. } => "remove_region",
            Self::AddMarker { .. } => "add_marker",
            Self::RemoveMarker { .. } => "remove_marker",
            Self::SetLoop { .. } => "set_loop",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Play => "play",
            Self::Stop => "stop",
            Self::TogglePlay => "toggle_play",
            Self::Seek { .. } => "seek",
        }
    }

    /// Whether the command edits the session (and so lands on the undo stack).
    pub fn is_edit(&self) -> bool {
        !matches!(
            self,
            Self::NewSession { .. }
                | Self::Open { .. }
                | Self::Save { .. }
                | Self::Undo
                | Self::Redo
                | Self::Play
                | Self::Stop
                | Self::TogglePlay
                | Self::Seek { .. }
        )
    }
}

/// Who sent a command. Shown in the activity log so people can see what an agent did.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Ui,
    Agent { client: String },
    System,
}

impl Origin {
    pub fn label(&self) -> String {
        match self {
            Self::Ui => "you".into(),
            Self::Agent { client } => client.clone(),
            Self::System => "system".into(),
        }
    }
}
