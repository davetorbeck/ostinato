//! Right-click menus. Each menu is built by a plain function and its picks are handled by
//! another, so they are testable without a native pop-up. Every action is a command on the bus.

use ostinato_core::Command;
use ostinato_core::model::Id;
use rune::{FileDialogOptions, PointerPress, PopupItem, PopupMenu, Tx};

use crate::State;
use crate::keys::{Action, shortcut};

fn item(id: &str, title: &str) -> PopupItem {
    PopupItem::new(id, title)
}

/// An item that shows its keyboard shortcut.
fn keyed(id: &str, title: &str, action: Action) -> PopupItem {
    let i = PopupItem::new(id, title);
    match shortcut(action) {
        Some(k) => i.key_equivalent(k),
        None => i,
    }
}

fn update_region(id: Id) -> Command {
    Command::UpdateRegion { region: id, name: None, start: None, offset: None, length: None, gain_db: None, fade_in: None, fade_out: None, track: None }
}

fn update_track(id: Id) -> Command {
    Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: None, solo: None }
}

// ---------------------------------------------------------------------------------------------
// Regions

pub fn region_menu(s: &State, id: Id) -> PopupMenu {
    let session = &s.snap.session;
    let Some(r) = session.region(id) else { return PopupMenu::new() };
    let head = session.to_frames(s.playhead);
    let current_track = session.find_region(id).map(|(t, _)| session.tracks[t].id);
    let mut move_to = PopupMenu::new();
    for t in &session.tracks {
        move_to = move_to.item(item(&format!("move:{}", t.id), &t.name).enabled(Some(t.id) != current_track));
    }
    PopupMenu::new()
        .item(keyed("split", "Split at Playhead", Action::Split).enabled(head > r.start && head < r.end()))
        .item(keyed("duplicate", "Repeat", Action::Repeat))
        .item(keyed("normalize", "Normalize to −1 dBFS", Action::Normalize))
        .separator()
        .submenu(
            "Gain",
            PopupMenu::new()
                .item(item("gain:3", "+3 dB"))
                .item(item("gain:1", "+1 dB"))
                .item(item("gain:reset", "Reset to 0 dB").enabled(r.gain_db != 0.0))
                .item(item("gain:-1", "−1 dB"))
                .item(item("gain:-3", "−3 dB")),
        )
        .submenu(
            "Fades",
            PopupMenu::new()
                .item(item("fade-in:0.5", "Fade In 0.5 s"))
                .item(item("fade-in:2", "Fade In 2 s"))
                .item(item("fade-out:0.5", "Fade Out 0.5 s"))
                .item(item("fade-out:2", "Fade Out 2 s"))
                .separator()
                .item(item("fades:none", "Remove Fades").enabled(r.fade_in > 0 || r.fade_out > 0)),
        )
        .submenu_enabled("Move to Track", move_to, session.tracks.len() > 1)
        .separator()
        .item(item("play-from", "Play from Here"))
        .item(keyed("loop", "Cycle Region", Action::CycleToSelection))
        .separator()
        .item(keyed("delete", "Delete", Action::Delete).destructive(true))
}

pub fn region_action(s: &mut State, id: Id, picked: &str) {
    let session = &s.snap.session;
    let Some(r) = session.region(id).cloned() else { return };
    let start = session.to_seconds(r.start);
    let end = session.to_seconds(r.end());
    let (fi, fo) = (session.to_seconds(r.fade_in), session.to_seconds(r.fade_out));
    let len = end - start;
    match picked {
        "split" => {
            let at = s.playhead;
            s.send(Command::SplitRegion { region: id, at });
        }
        "duplicate" => s.send(Command::DuplicateRegion { region: id, at: None }),
        "normalize" => s.send(Command::NormalizeRegion { region: id, peak_db: None }),
        "play-from" => {
            s.send(Command::Seek { at: start });
            s.send(Command::Play);
        }
        "loop" => s.send(Command::SetLoop { start: Some(start), end: Some(end) }),
        "delete" => s.send(Command::RemoveRegion { region: id }),
        "fades:none" => {
            let mut c = update_region(id);
            if let Command::UpdateRegion { fade_in, fade_out, .. } = &mut c {
                *fade_in = Some(0.0);
                *fade_out = Some(0.0);
            }
            s.send(c);
        }
        other => {
            let Some((kind, value)) = other.split_once(':') else { return };
            let mut c = update_region(id);
            match (kind, &mut c) {
                ("gain", Command::UpdateRegion { gain_db, .. }) => {
                    *gain_db = Some(if value == "reset" { 0.0 } else { (r.gain_db + value.parse::<f32>().unwrap_or(0.0)).clamp(-120.0, 24.0) });
                }
                // Fades shrink to fit: the two together can't be longer than the region.
                ("fade-in", Command::UpdateRegion { fade_in, .. }) => {
                    *fade_in = Some(value.parse::<f64>().unwrap_or(0.0).min(len - fo));
                }
                ("fade-out", Command::UpdateRegion { fade_out, .. }) => {
                    *fade_out = Some(value.parse::<f64>().unwrap_or(0.0).min(len - fi));
                }
                ("move", Command::UpdateRegion { track, .. }) => *track = value.parse().ok(),
                _ => return,
            }
            s.send(c);
        }
    }
}

pub fn open_region_menu(s: &mut State, id: Id, press: PointerPress, tx: &mut Tx) {
    s.selected_region = Some(id);
    s.selected_track = None;
    tx.popup_menu(region_menu(s, id), press, move |s: &mut State, picked, _| {
        if let Some(p) = picked {
            region_action(s, id, p);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Tracks (header and mixer strip)

pub fn track_menu(s: &State, id: Id) -> PopupMenu {
    let session = &s.snap.session;
    let Some(i) = session.tracks.iter().position(|t| t.id == id) else { return PopupMenu::new() };
    let t = &session.tracks[i];
    let only_solo = t.solo && session.tracks.iter().filter(|x| x.solo).count() == 1;
    PopupMenu::new()
        .item(keyed("mute", "Mute", Action::MuteTrack).checked(t.mute))
        .item(keyed("solo", "Solo", Action::SoloTrack).checked(t.solo))
        .item(item("solo-only", "Solo Only This Track").enabled(!only_solo))
        .separator()
        .item(item("gain-reset", "Reset Gain").enabled(t.gain_db != 0.0))
        .item(item("pan-center", "Center Pan").enabled(t.pan != 0.0))
        .separator()
        .item(item("import", "Import Audio onto Track…"))
        .item(keyed("duplicate", "Duplicate Track", Action::DuplicateTrack))
        .item(item("up", "Move Up").enabled(i > 0))
        .item(item("down", "Move Down").enabled(i + 1 < session.tracks.len()))
        .separator()
        .item(keyed("remove", "Delete Track", Action::DeleteTrack).destructive(true))
}

pub fn track_action(s: &mut State, id: Id, picked: &str, tx: &mut Tx) {
    let session = &s.snap.session;
    let Some(i) = session.tracks.iter().position(|t| t.id == id) else { return };
    let t = session.tracks[i].clone();
    let others: Vec<Id> = session.tracks.iter().filter(|x| x.id != id && x.solo).map(|x| x.id).collect();
    let mut c = update_track(id);
    match (picked, &mut c) {
        ("mute", Command::UpdateTrack { mute, .. }) => *mute = Some(!t.mute),
        ("solo", Command::UpdateTrack { solo, .. }) => *solo = Some(!t.solo),
        ("solo-only", _) => {
            for other in others {
                let mut off = update_track(other);
                if let Command::UpdateTrack { solo, .. } = &mut off {
                    *solo = Some(false);
                }
                s.send(off);
            }
            if let Command::UpdateTrack { solo, .. } = &mut c {
                *solo = Some(true);
            }
        }
        ("gain-reset", Command::UpdateTrack { gain_db, .. }) => *gain_db = Some(0.0),
        ("pan-center", Command::UpdateTrack { pan, .. }) => *pan = Some(0.0),
        ("import", _) => {
            let at = s.playhead;
            import_dialog(tx, Some(id), at);
            return;
        }
        ("duplicate", _) => return s.send(Command::DuplicateTrack { track: id }),
        ("up", _) => return s.send(Command::MoveTrack { track: id, index: i.saturating_sub(1) }),
        ("down", _) => return s.send(Command::MoveTrack { track: id, index: i + 1 }),
        ("remove", _) => return s.send(Command::RemoveTrack { track: id }),
        _ => return,
    }
    s.send(c);
}

pub fn open_track_menu(s: &mut State, id: Id, press: PointerPress, tx: &mut Tx) {
    s.selected_track = Some(id);
    s.selected_region = None;
    tx.popup_menu(track_menu(s, id), press, move |s: &mut State, picked, tx| {
        if let Some(p) = picked {
            track_action(s, id, p, tx);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Empty timeline space

pub fn lane_menu(s: &State, track: Option<Id>) -> PopupMenu {
    PopupMenu::new()
        .item(item("import", if track.is_some() { "Import Audio Here…" } else { "Import Audio…" }))
        .item(keyed("marker", "Create Marker Here", Action::AddMarker))
        .item(item("seek", "Move Playhead Here"))
        .separator()
        .item(item("loop-clear", "Clear Cycle").enabled(s.snap.session.loop_range.is_some()))
}

pub fn lane_action(s: &mut State, track: Option<Id>, at: f64, picked: &str, tx: &mut Tx) {
    match picked {
        "import" => import_dialog(tx, track, at),
        "marker" => add_marker(s, at),
        "seek" => s.send(Command::Seek { at }),
        "loop-clear" => s.send(Command::SetLoop { start: None, end: None }),
        _ => {}
    }
}

pub fn open_lane_menu(s: &mut State, track: Option<Id>, at: f64, press: PointerPress, tx: &mut Tx) {
    s.selected_region = None;
    tx.popup_menu(lane_menu(s, track), press, move |s: &mut State, picked, tx| {
        if let Some(p) = picked {
            lane_action(s, track, at, p, tx);
        }
    });
}

fn add_marker(s: &mut State, at: f64) {
    let n = s.snap.session.markers.len() + 1;
    s.send(Command::AddMarker { name: format!("Marker {n}"), at });
}

fn import_dialog(tx: &mut Tx, track: Option<Id>, at: f64) {
    let opts = FileDialogOptions::new().filter("Audio", crate::AUDIO_EXTENSIONS);
    tx.open_files(opts, move |s: &mut State, picked, _| {
        let Ok(Some(paths)) = picked else { return };
        // The first file goes on the clicked track; any others get new tracks at the same time.
        for (i, p) in paths.iter().enumerate() {
            s.send(Command::ImportAudio {
                path: p.to_string_lossy().into(),
                track: if i == 0 { track } else { None },
                at: Some(at),
                name: None,
            });
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Ruler

/// The marker drawn within a few points of `x` on the ruler, if any.
pub fn marker_near(s: &State, at: f64) -> Option<Id> {
    let session = &s.snap.session;
    let slop = 6.0 / s.zoom as f64;
    session
        .markers
        .iter()
        .filter(|m| (session.to_seconds(m.frame) - at).abs() <= slop)
        .min_by(|a, b| {
            let da = (session.to_seconds(a.frame) - at).abs();
            let db = (session.to_seconds(b.frame) - at).abs();
            da.total_cmp(&db)
        })
        .map(|m| m.id)
}

pub fn ruler_menu(s: &State, at: f64) -> PopupMenu {
    let session = &s.snap.session;
    let near = marker_near(s, at).and_then(|id| session.markers.iter().find(|m| m.id == id));
    let mut m = PopupMenu::new()
        .item(item("seek", "Move Playhead Here"))
        .item(keyed("marker", "Create Marker Here", Action::AddMarker));
    if let Some(marker) = near {
        m = m.item(item("marker-remove", &format!("Remove “{}”", marker.name)));
    }
    let (start_ok, end_ok) = match session.loop_range {
        Some((a, b)) => (session.to_frames(at) < b, session.to_frames(at) > a),
        None => (true, true),
    };
    m.separator()
        .item(item("loop-start", "Set Cycle Start Here").enabled(start_ok))
        .item(item("loop-end", "Set Cycle End Here").enabled(end_ok && at > 0.0))
        .item(item("loop-clear", "Clear Cycle").enabled(session.loop_range.is_some()))
}

pub fn ruler_action(s: &mut State, at: f64, picked: &str) {
    let session = &s.snap.session;
    let len = session.to_seconds(session.length()).max(at + 1.0);
    let current = session.loop_range.map(|(a, b)| (session.to_seconds(a), session.to_seconds(b)));
    match picked {
        "seek" => s.send(Command::Seek { at }),
        "marker" => add_marker(s, at),
        "marker-remove" => {
            if let Some(id) = marker_near(s, at) {
                s.send(Command::RemoveMarker { marker: id });
            }
        }
        "loop-start" => {
            let end = current.map_or(len, |(_, b)| b);
            s.send(Command::SetLoop { start: Some(at), end: Some(end) });
        }
        "loop-end" => {
            let start = current.map_or(0.0, |(a, _)| a);
            s.send(Command::SetLoop { start: Some(start), end: Some(at) });
        }
        "loop-clear" => s.send(Command::SetLoop { start: None, end: None }),
        _ => {}
    }
}

pub fn open_ruler_menu(s: &mut State, at: f64, press: PointerPress, tx: &mut Tx) {
    tx.popup_menu(ruler_menu(s, at), press, move |s: &mut State, picked, _| {
        if let Some(p) = picked {
            ruler_action(s, at, p);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Master strip

pub fn open_master_menu(s: &mut State, press: PointerPress, tx: &mut Tx) {
    let db = s.snap.session.master_gain_db;
    let menu = PopupMenu::new().item(item("reset", "Reset Master Gain").enabled(db != 0.0));
    tx.popup_menu(menu, press, |s: &mut State, picked, _| {
        if picked == Some("reset") {
            s.send(Command::SetMasterGain { gain_db: 0.0 });
        }
    });
}
