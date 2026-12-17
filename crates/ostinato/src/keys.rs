//! Keyboard shortcuts. Logic Pro's defaults where Logic has one (this is a Mac app first),
//! otherwise the binding most DAWs share. One table drives the key handler, the context
//! menus' shortcut hints and the README.

use ostinato_core::Command;
use ostinato_core::model::{Id, Region};
use rune::{Key, KeyEvent, Shortcut, Tx};

use crate::{State, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PlayStop,
    GoToStart,
    GoToEnd,
    BarBack,
    BarForward,
    ToggleCycle,
    CycleToSelection,
    PrevMarker,
    NextMarker,
    AddMarker,
    PrevRegion,
    NextRegion,
    PrevTrack,
    NextTrack,
    NudgeLeft,
    NudgeRight,
    Split,
    Repeat,
    Normalize,
    Delete,
    Cut,
    Copy,
    Paste,
    Deselect,
    MuteTrack,
    SoloTrack,
    NewTrack,
    DuplicateTrack,
    DeleteTrack,
    Import,
    ZoomIn,
    ZoomOut,
    ZoomToFit,
    ToggleMixer,
    ToggleInspector,
    Undo,
    Redo,
    NewSession,
    Open,
    Save,
    SaveAs,
    Bounce,
}

/// (shortcut as Rune parses it, as people read it, what it does, action). `mod` is ⌘.
pub const KEYMAP: &[(&str, &str, &str, Action)] = &[
    ("space", "Space", "Play / stop", Action::PlayStop),
    ("enter", "Return", "Go to beginning", Action::GoToStart),
    ("end", "End", "Go to end", Action::GoToEnd),
    ("comma", ",", "Back one bar", Action::BarBack),
    ("period", ".", "Forward one bar", Action::BarForward),
    ("c", "C", "Cycle (loop) on / off", Action::ToggleCycle),
    ("mod+u", "⌘U", "Cycle the selected region", Action::CycleToSelection),
    ("alt+comma", "⌥,", "Previous marker", Action::PrevMarker),
    ("alt+period", "⌥.", "Next marker", Action::NextMarker),
    ("alt+quote", "⌥'", "Create marker at playhead", Action::AddMarker),
    ("left", "←", "Select previous region", Action::PrevRegion),
    ("right", "→", "Select next region", Action::NextRegion),
    ("up", "↑", "Select previous track", Action::PrevTrack),
    ("down", "↓", "Select next track", Action::NextTrack),
    ("alt+left", "⌥←", "Nudge region left a beat (⇧ a bar)", Action::NudgeLeft),
    ("alt+right", "⌥→", "Nudge region right a beat (⇧ a bar)", Action::NudgeRight),
    ("mod+t", "⌘T", "Split region at playhead", Action::Split),
    ("mod+r", "⌘R", "Repeat region", Action::Repeat),
    ("ctrl+n", "⌃N", "Normalize region", Action::Normalize),
    ("backspace", "⌫", "Delete region", Action::Delete),
    ("mod+x", "⌘X", "Cut region", Action::Cut),
    ("mod+c", "⌘C", "Copy region", Action::Copy),
    ("mod+v", "⌘V", "Paste at playhead", Action::Paste),
    ("escape", "Esc", "Deselect", Action::Deselect),
    ("m", "M", "Mute track", Action::MuteTrack),
    ("s", "S", "Solo track", Action::SoloTrack),
    ("mod+alt+n", "⌥⌘N", "New track", Action::NewTrack),
    ("mod+d", "⌘D", "Duplicate track", Action::DuplicateTrack),
    ("mod+backspace", "⌘⌫", "Delete track", Action::DeleteTrack),
    ("mod+shift+i", "⇧⌘I", "Import audio file", Action::Import),
    ("mod+right", "⌘→", "Zoom in", Action::ZoomIn),
    ("mod+left", "⌘←", "Zoom out", Action::ZoomOut),
    ("z", "Z", "Zoom to fit selection or all", Action::ZoomToFit),
    ("x", "X", "Show / hide mixer", Action::ToggleMixer),
    ("i", "I", "Show / hide inspector", Action::ToggleInspector),
    ("mod+z", "⌘Z", "Undo", Action::Undo),
    ("mod+shift+z", "⇧⌘Z", "Redo", Action::Redo),
    ("mod+n", "⌘N", "New session", Action::NewSession),
    ("mod+o", "⌘O", "Open session", Action::Open),
    ("mod+s", "⌘S", "Save", Action::Save),
    ("mod+shift+s", "⇧⌘S", "Save as", Action::SaveAs),
    ("mod+b", "⌘B", "Bounce (export mix)", Action::Bounce),
];

/// The shortcut for an action, for a menu item's hint.
pub fn shortcut(action: Action) -> Option<Shortcut> {
    KEYMAP.iter().find(|k| k.3 == action).and_then(|k| k.0.parse().ok())
}

/// Which action a key press is. `base` is the key with no modifiers (⌥' types "æ").
pub fn action_for(ev: &KeyEvent, base: Option<char>) -> Option<Action> {
    use Action::*;
    let m = ev.mods;
    let ch = match &ev.key {
        Key::Command(c) => Some(*c),
        Key::Text(t) => base.or_else(|| t.chars().next()).map(|c| c.to_ascii_lowercase()),
        _ => None,
    };
    let plain = !m.cmd && !m.alt && !m.ctrl;
    Some(match (&ev.key, ch) {
        (Key::Text(t), _) if t == " " && !m.cmd => PlayStop,
        (Key::Enter | Key::Home, _) if plain => GoToStart,
        (Key::End, _) if plain => GoToEnd,
        (Key::Left, _) if m.cmd => ZoomOut,
        (Key::Right, _) if m.cmd => ZoomIn,
        (Key::Left, _) if m.alt => NudgeLeft,
        (Key::Right, _) if m.alt => NudgeRight,
        (Key::Left, _) if plain => PrevRegion,
        (Key::Right, _) if plain => NextRegion,
        (Key::Up, _) if plain => PrevTrack,
        (Key::Down, _) if plain => NextTrack,
        (Key::Backspace | Key::Delete, _) if m.cmd => DeleteTrack,
        (Key::Backspace | Key::Delete, _) if plain => Delete,
        (Key::Escape, _) => Deselect,
        (Key::Command(_), Some(c)) => match (c, m.shift, m.alt) {
            ('z', false, _) => Undo,
            ('z', true, _) => Redo,
            ('u', false, false) => CycleToSelection,
            ('t', false, false) => Split,
            ('r', false, false) => Repeat,
            ('x', false, false) => Cut,
            ('c', false, false) => Copy,
            ('v', false, false) => Paste,
            ('d', false, false) => DuplicateTrack,
            ('n', false, true) => NewTrack,
            ('n', false, false) => NewSession,
            ('i', true, false) => Import,
            ('o', false, false) => Open,
            ('s', false, false) => Save,
            ('s', true, false) => SaveAs,
            ('b', false, false) => Bounce,
            // Not Logic's, but every Mac app's.
            ('=' | '+', _, false) => ZoomIn,
            ('-', _, false) => ZoomOut,
            _ => return None,
        },
        (Key::Text(_), Some(c)) if m.alt && !m.cmd && !m.ctrl => match c {
            ',' => PrevMarker,
            '.' => NextMarker,
            '\'' => AddMarker,
            _ => return None,
        },
        (Key::Text(_), Some('n')) if m.ctrl && !m.cmd && !m.alt => Normalize,
        (Key::Text(_), Some(c)) if plain => match c {
            ',' => BarBack,
            '.' => BarForward,
            'c' => ToggleCycle,
            'm' => MuteTrack,
            's' => SoloTrack,
            'z' => ZoomToFit,
            'x' => ToggleMixer,
            'i' => ToggleInspector,
            _ => return None,
        },
        _ => return None,
    })
}

pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match action_for(ev, tx.key_base()) {
        Some(a) => {
            run(s, a, ev.mods.shift, tx);
            true
        }
        None => false,
    }
}

/// The selected track, or the selected region's track.
fn focus_track(s: &State) -> Option<Id> {
    let session = &s.snap.session;
    s.selected_track
        .or_else(|| s.selected_region.and_then(|r| session.find_region(r)).map(|(t, _)| session.tracks[t].id))
}

fn update_track(id: Id, f: impl FnOnce(&mut Command)) -> Command {
    let mut c = Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: None, solo: None };
    f(&mut c);
    c
}

pub fn run(s: &mut State, action: Action, shift: bool, tx: &mut Tx) {
    use Action::*;
    let session = s.snap.session.clone();
    let beat = 60.0 / session.tempo_bpm;
    let bar = beat * 4.0;
    let selected = s.selected_region.and_then(|id| session.region(id)).cloned();
    match action {
        PlayStop => s.send(Command::TogglePlay),
        GoToStart => s.send(Command::Seek { at: 0.0 }),
        GoToEnd => s.send(Command::Seek { at: session.to_seconds(session.length()) }),
        BarBack | BarForward => {
            // To the bar line, then a bar at a time.
            let k = s.playhead / bar;
            let to = if action == BarBack { (k - 1e-6).ceil() - 1.0 } else { (k + 1e-6).floor() + 1.0 };
            s.send(Command::Seek { at: (to * bar).max(0.0) });
        }
        ToggleCycle => ui::toggle_loop(s),
        CycleToSelection => {
            if let Some(r) = selected {
                s.send(Command::SetLoop { start: Some(session.to_seconds(r.start)), end: Some(session.to_seconds(r.end())) });
            }
        }
        PrevMarker | NextMarker => {
            let mut times: Vec<f64> = session.markers.iter().map(|m| session.to_seconds(m.frame)).collect();
            times.sort_by(f64::total_cmp);
            let at = if action == PrevMarker {
                times.iter().rev().find(|t| **t < s.playhead - 1e-3).copied().or(Some(0.0))
            } else {
                times.iter().find(|t| **t > s.playhead + 1e-3).copied()
            };
            if let Some(at) = at {
                s.send(Command::Seek { at });
            }
        }
        AddMarker => {
            let at = s.playhead;
            s.send(Command::AddMarker { name: format!("Marker {}", session.markers.len() + 1), at });
        }
        PrevRegion | NextRegion => {
            let Some(ti) = focus_track(s).and_then(|t| session.tracks.iter().position(|x| x.id == t)).or(if session.tracks.is_empty() { None } else { Some(0) }) else {
                return;
            };
            let mut regions: Vec<&Region> = session.tracks[ti].regions.iter().collect();
            regions.sort_by_key(|r| r.start);
            let pick = match &selected {
                Some(cur) => {
                    let i = regions.iter().position(|r| r.id == cur.id);
                    match (action, i) {
                        (PrevRegion, Some(i)) if i > 0 => regions.get(i - 1),
                        (NextRegion, Some(i)) => regions.get(i + 1),
                        _ => None,
                    }
                }
                // Nothing selected: the region at or after the playhead.
                None => {
                    let head = session.to_frames(s.playhead);
                    regions.iter().find(|r| r.end() > head).or(regions.last())
                }
            };
            if let Some(r) = pick {
                s.selected_region = Some(r.id);
                s.selected_track = None;
            }
        }
        PrevTrack | NextTrack => {
            let i = focus_track(s).and_then(|t| session.tracks.iter().position(|x| x.id == t));
            let next = match (action, i) {
                (_, None) => 0,
                (PrevTrack, Some(i)) => i.saturating_sub(1),
                (_, Some(i)) => (i + 1).min(session.tracks.len().saturating_sub(1)),
            };
            if let Some(t) = session.tracks.get(next) {
                s.selected_track = Some(t.id);
                s.selected_region = None;
            }
        }
        NudgeLeft | NudgeRight => {
            if let Some(r) = selected {
                let step = if shift { bar } else { beat };
                let start = session.to_seconds(r.start) + if action == NudgeLeft { -step } else { step };
                s.send(region_update(r.id, |start_field| *start_field = Some(start.max(0.0))));
            }
        }
        Split => {
            if let Some(r) = selected {
                let at = s.playhead;
                s.send(Command::SplitRegion { region: r.id, at });
            }
        }
        Repeat => {
            if let Some(r) = selected {
                s.send(Command::DuplicateRegion { region: r.id, at: None });
            }
        }
        Normalize => {
            if let Some(r) = selected {
                s.send(Command::NormalizeRegion { region: r.id, peak_db: None });
            }
        }
        Delete => {
            if let Some(r) = selected {
                s.send(Command::RemoveRegion { region: r.id });
            }
        }
        Cut | Copy => {
            if let Some(r) = selected {
                s.clipboard = Some(r.clone());
                if action == Cut {
                    s.send(Command::RemoveRegion { region: r.id });
                }
            }
        }
        Paste => {
            let Some(r) = s.clipboard.clone() else { return };
            let Some(track) = focus_track(s).or(session.tracks.first().map(|t| t.id)) else { return };
            let to_s = |f| session.to_seconds(f);
            s.send(Command::AddRegion {
                track,
                source: r.source,
                at: s.playhead,
                offset: Some(to_s(r.offset)),
                length: Some(to_s(r.length)),
                name: Some(r.name.clone()),
                gain_db: Some(r.gain_db),
                fade_in: Some(to_s(r.fade_in)),
                fade_out: Some(to_s(r.fade_out)),
            });
        }
        Deselect => {
            s.selected_region = None;
            s.selected_track = None;
        }
        MuteTrack | SoloTrack => {
            if let Some(t) = focus_track(s).and_then(|id| session.track(id)) {
                let (mute, solo) = (t.mute, t.solo);
                s.send(update_track(t.id, |c| {
                    if let Command::UpdateTrack { mute: m, solo: so, .. } = c {
                        if action == MuteTrack { *m = Some(!mute) } else { *so = Some(!solo) }
                    }
                }));
            }
        }
        NewTrack => s.send(Command::AddTrack { name: format!("Track {}", session.tracks.len() + 1), gain_db: None, pan: None }),
        DuplicateTrack => {
            if let Some(t) = focus_track(s) {
                s.send(Command::DuplicateTrack { track: t });
            }
        }
        DeleteTrack => {
            if let Some(t) = focus_track(s) {
                s.send(Command::RemoveTrack { track: t });
                s.selected_track = None;
            }
        }
        Import => ui::import_dialog(tx),
        ZoomIn => ui::zoom_by(s, 1.5),
        ZoomOut => ui::zoom_by(s, 1.0 / 1.5),
        ZoomToFit => match s.zoom_back.take() {
            // Toggle: back to where it was.
            Some((zoom, scroll)) => {
                s.zoom = zoom;
                s.scroll = scroll;
            }
            None => {
                s.zoom_back = Some((s.zoom, s.scroll));
                match selected {
                    Some(r) => {
                        let (a, b) = (session.to_seconds(r.start), session.to_seconds(r.end()));
                        s.zoom = ((s.timeline_w.get() * 0.9) / (b - a).max(0.05) as f32).clamp(ui::MIN_ZOOM, ui::MAX_ZOOM);
                        s.scroll = (a - (b - a) * 0.05).max(0.0);
                    }
                    None => s.fit(),
                }
            }
        },
        ToggleMixer => s.show_mixer = !s.show_mixer,
        ToggleInspector => s.show_inspector = !s.show_inspector,
        Undo => s.send(Command::Undo),
        Redo => s.send(Command::Redo),
        NewSession => s.send(Command::NewSession { name: None, sample_rate: None }),
        Open => ui::open_dialog(tx),
        Save => ui::save_session(s, tx),
        SaveAs => ui::save_session_as(s, tx),
        Bounce => ui::export_mix(s, tx),
    }
}

fn region_update(id: Id, f: impl FnOnce(&mut Option<f64>)) -> Command {
    let mut start = None;
    f(&mut start);
    Command::UpdateRegion { region: id, name: None, start, offset: None, length: None, gain_db: None, fade_in: None, fade_out: None, track: None }
}
