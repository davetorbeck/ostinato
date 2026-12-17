//! The UI driven headlessly: real layout, real hit testing, real handlers, no window.

use std::path::PathBuf;
use std::sync::Arc;

use ostinato_core::wav::{BitDepth, write_stereo};
use ostinato_core::{Command, Origin, Studio};
use rune::{Env, Key, KeyEvent, Runtime};

use crate::{State, poll, ui};

static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn tone(name: &str, secs: f32) -> PathBuf {
    // A fresh folder per call: tests run in parallel.
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ostinato-ui-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let n = (secs * 48_000.0) as usize;
    let s: Vec<f32> = (0..n).map(|i| 0.4 * (i as f32 * 0.05).sin()).collect();
    write_stereo(&path, &s, &s, 48_000, BitDepth::Float32).unwrap();
    path
}

fn runtime(tracks: usize) -> Runtime<State> {
    let studio = Studio::new(48_000);
    for i in 0..tracks {
        let p = tone(&format!("t{i}.wav"), 8.0);
        studio
            .apply(Command::ImportAudio { path: p.to_string_lossy().into(), track: None, at: Some(i as f64), name: None }, Origin::System)
            .unwrap();
    }
    let state = State::new(Arc::clone(&studio), "test".into());
    let mut rt = Runtime::new(state, ui::view, (1360.0, 860.0), Env { system_dark: true, scale: 1.0 });
    rt.poll = Some(poll);
    rt.on_key = Some(crate::keys::on_key);
    rt.frame(0.0);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn drag(rt: &mut Runtime<State>, key: &str, dx: f32, dy: f32) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.pointer_down(x, y);
    for i in 1..=8 {
        let k = i as f32 / 8.0;
        rt.pointer_move(x + dx * k, y + dy * k);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x + dx, y + dy);
    settle(rt);
}

#[test]
fn mute_and_solo_buttons_go_through_the_command_bus_and_undo() {
    let mut rt = runtime(2);
    let id = rt.state.snap.session.tracks[0].id;
    click(&mut rt, &format!("mute-{id}"));
    assert!(rt.state.studio.session().tracks[0].mute);
    assert_eq!(rt.state.studio.log(1)[0].origin, Origin::Ui);
    click(&mut rt, &format!("strip-solo-{id}"));
    assert!(rt.state.studio.session().tracks[0].solo);
    crate::keys::on_key(&mut rt.state, &KeyEvent { key: Key::Command('z'), mods: rune::Mods { cmd: true, ..Default::default() } }, &mut rune::Tx::default());
    assert!(!rt.state.studio.session().tracks[0].solo, "⌘Z undoes the solo");
    assert!(rt.state.studio.session().tracks[0].mute);
}

#[test]
fn dragging_a_fader_down_lowers_the_gain_in_one_undo_step() {
    let mut rt = runtime(1);
    let id = rt.state.snap.session.tracks[0].id;
    let undo_before = rt.state.studio.log(100).len();
    drag(&mut rt, &format!("fader-{id}"), 0.0, 40.0);
    let gain = rt.state.studio.session().tracks[0].gain_db;
    assert!(gain < -10.0 && gain > -30.0, "gain {gain}");
    // One log line for the whole gesture, and one undo restores unity.
    assert_eq!(rt.state.studio.log(100).len(), undo_before + 1);
    rt.state.send(Command::Undo);
    assert_eq!(rt.state.studio.session().tracks[0].gain_db, 0.0);
}

#[test]
fn dragging_a_region_moves_it_on_the_timeline_and_between_tracks() {
    let mut rt = runtime(2);
    let s = rt.state.studio.session();
    let region = s.tracks[0].regions[0].id;
    let zoom = rt.state.zoom;
    drag(&mut rt, &format!("region-{region}"), zoom * 2.0, ui::LANE_H);
    let s = rt.state.studio.session();
    let (t, r) = s.find_region(region).unwrap();
    assert_eq!(t, 1, "moved down one lane");
    let start = s.to_seconds(s.tracks[t].regions[r].start);
    assert!((start - 2.0).abs() < 0.05, "moved about two seconds right, got {start}");
    assert_eq!(rt.state.selected_region, Some(region));
}

#[test]
fn space_plays_and_the_ruler_seeks() {
    let mut rt = runtime(1);
    crate::keys::on_key(&mut rt.state, &KeyEvent { key: Key::Text(" ".into()), mods: Default::default() }, &mut rune::Tx::default());
    settle(&mut rt);
    assert!(rt.state.studio.transport.playing());
    assert!(rt.state.playing, "the poll picked it up");
    let (x, y) = rt.find("ruler").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.playhead > 0.5, "clicked mid-ruler, playhead at {}", rt.state.playhead);
}

#[test]
fn command_t_splits_and_backspace_deletes() {
    let mut rt = runtime(1);
    let region = rt.state.snap.session.tracks[0].regions[0].id;
    rt.state.selected_region = Some(region);
    rt.state.send(Command::Seek { at: 3.0 });
    settle(&mut rt);
    let tx = &mut rune::Tx::default();
    crate::keys::on_key(&mut rt.state, &KeyEvent { key: Key::Command('t'), mods: rune::Mods { cmd: true, ..Default::default() } }, tx);
    assert_eq!(rt.state.studio.session().tracks[0].regions.len(), 2);
    crate::keys::on_key(&mut rt.state, &KeyEvent { key: Key::Backspace, mods: Default::default() }, tx);
    assert_eq!(rt.state.studio.session().tracks[0].regions.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// Right-click menus, through real secondary clicks and the runtime's pop-up queue.

/// Every item in a menu, submenus flattened: (id, title, enabled).
fn items(menu: &rune::PopupMenu) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for e in menu.entries() {
        match e {
            rune::PopupEntry::Item(i) => out.push((i.id().to_string(), i.title().to_string(), i.is_enabled())),
            rune::PopupEntry::Submenu { menu, .. } => out.extend(items(menu)),
            _ => {}
        }
    }
    out
}

fn right_click_at(rt: &mut Runtime<State>, x: f32, y: f32) -> Vec<(String, String, bool)> {
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
    items(rt.popup_menu().expect("a menu opened"))
}

fn right_click(rt: &mut Runtime<State>, key: &str) -> Vec<(String, String, bool)> {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    right_click_at(rt, x, y)
}

fn pick(rt: &mut Runtime<State>, id: &str) {
    rt.resolve_popup(Some(id)).unwrap();
    settle(rt);
}

fn enabled(menu: &[(String, String, bool)], id: &str) -> bool {
    menu.iter().find(|m| m.0 == id).unwrap_or_else(|| panic!("no item {id} in {menu:?}")).2
}

#[test]
fn region_menu_duplicates_normalizes_and_moves() {
    let mut rt = runtime(2);
    let region = rt.state.snap.session.tracks[0].regions[0].id;
    let key = format!("region-{region}");

    let menu = right_click(&mut rt, &key);
    assert_eq!(rt.state.selected_region, Some(region), "right-click selects");
    assert!(!enabled(&menu, "split"), "playhead at 0 is not inside a region starting at 0");
    assert!(enabled(&menu, &format!("move:{}", rt.state.snap.session.tracks[1].id)));
    assert!(!enabled(&menu, &format!("move:{}", rt.state.snap.session.tracks[0].id)), "can't move to its own track");
    pick(&mut rt, "duplicate");
    assert_eq!(rt.state.studio.session().tracks[0].regions.len(), 2);

    right_click(&mut rt, &key);
    pick(&mut rt, "normalize");
    let g = rt.state.studio.session().region(region).unwrap().gain_db;
    assert!((g - 7.0).abs() < 0.1, "0.4 peak to -1 dBFS is about +7 dB, got {g}");

    right_click(&mut rt, &key);
    pick(&mut rt, "fade-in:2");
    right_click(&mut rt, &key);
    pick(&mut rt, "gain:reset");
    let s = rt.state.studio.session();
    let r = s.region(region).unwrap();
    assert_eq!(r.gain_db, 0.0);
    assert!((s.to_seconds(r.fade_in) - 2.0).abs() < 1e-3);

    let other = rt.state.snap.session.tracks[1].id;
    right_click(&mut rt, &key);
    pick(&mut rt, &format!("move:{other}"));
    let s = rt.state.studio.session();
    assert_eq!(s.find_region(region).unwrap().0, 1);

    right_click(&mut rt, &key);
    pick(&mut rt, "delete");
    assert!(rt.state.studio.session().region(region).is_none());
}

#[test]
fn track_menu_solos_only_one_reorders_and_removes() {
    let mut rt = runtime(3);
    let ids: Vec<_> = rt.state.snap.session.tracks.iter().map(|t| t.id).collect();
    rt.state.send(Command::UpdateTrack { track: ids[0], name: None, gain_db: None, pan: None, mute: None, solo: Some(true) });
    settle(&mut rt);

    let menu = right_click(&mut rt, &format!("header-{}", ids[2]));
    assert!(!enabled(&menu, "down"), "already last");
    pick(&mut rt, "solo-only");
    let s = rt.state.studio.session();
    assert_eq!(s.tracks.iter().filter(|t| t.solo).map(|t| t.id).collect::<Vec<_>>(), vec![ids[2]]);

    // The same menu from the mixer strip.
    right_click(&mut rt, &format!("strip-{}", ids[2]));
    pick(&mut rt, "up");
    assert_eq!(rt.state.studio.session().tracks[1].id, ids[2]);

    right_click(&mut rt, &format!("header-{}", ids[0]));
    pick(&mut rt, "duplicate");
    assert_eq!(rt.state.studio.session().tracks.len(), 4);

    right_click(&mut rt, &format!("header-{}", ids[0]));
    pick(&mut rt, "remove");
    assert!(rt.state.studio.session().track(ids[0]).is_none());
}

#[test]
fn ruler_and_empty_lane_menus_place_markers_and_loops() {
    let mut rt = runtime(2);
    let (rx, ry) = rt.find("ruler").unwrap();
    let ruler_w = (1360.0 - ui::HEADER_W - ui::SIDE_W) as f32;
    let left = rx - ruler_w / 2.0;
    let x_at = |rt: &Runtime<State>, secs: f32| left + secs * rt.state.zoom;

    let x = x_at(&rt, 2.0);
    right_click_at(&mut rt, x, ry);
    pick(&mut rt, "marker");
    let s = rt.state.studio.session();
    assert_eq!(s.markers.len(), 1);
    assert!((s.to_seconds(s.markers[0].frame) - 2.0).abs() < 0.05, "{}", s.to_seconds(s.markers[0].frame));

    let x = x_at(&rt, 1.0);
    right_click_at(&mut rt, x, ry);
    pick(&mut rt, "loop-start");
    let x = x_at(&rt, 3.0);
    right_click_at(&mut rt, x, ry);
    pick(&mut rt, "loop-end");
    let s = rt.state.studio.session();
    let (a, b) = s.loop_range.unwrap();
    assert!((s.to_seconds(a) - 1.0).abs() < 0.05 && (s.to_seconds(b) - 3.0).abs() < 0.05);

    // Right on the marker: the menu offers to remove it.
    let x = x_at(&rt, 2.0);
    let menu = right_click_at(&mut rt, x, ry);
    assert!(menu.iter().any(|m| m.0 == "marker-remove"));
    pick(&mut rt, "marker-remove");
    assert!(rt.state.studio.session().markers.is_empty());

    // Empty lane space: the second track's region starts at 1 s.
    let (_, ly) = rt.find(&format!("header-{}", rt.state.snap.session.tracks[1].id)).unwrap();
    let x = x_at(&rt, 0.5);
    let menu = right_click_at(&mut rt, x, ly);
    assert!(menu.iter().any(|m| m.0 == "import"), "{menu:?}");
    assert_eq!(rt.state.selected_region, None, "it missed the region");
    pick(&mut rt, "seek");
    assert!((rt.state.playhead - 0.5).abs() < 0.05, "{}", rt.state.playhead);
}


// ---------------------------------------------------------------------------------------------
// Agents over MCP, seen by the window.

#[test]
fn an_agent_edits_and_selects_in_the_open_window() {
    let mut rt = runtime(2);
    let mut conn = ostinato_mcp::Connection::new(rt.state.studio.clone());
    conn.client = "claude".into();
    let track = rt.state.snap.session.tracks[1].id;
    let region = rt.state.snap.session.tracks[1].regions[0].id;

    conn.run_tool("update_track", serde_json::json!({ "track": track, "mute": true }).as_object().unwrap().clone()).unwrap();
    conn.run_tool("set_view", serde_json::json!({ "select_region": region, "zoom": 150.0 }).as_object().unwrap().clone()).unwrap();
    settle(&mut rt);
    assert!(rt.state.snap.session.tracks[1].mute, "the window shows the agent's edit");
    assert_eq!(rt.state.selected_region, Some(region));
    assert_eq!(rt.state.zoom, 150.0);
    conn.run_tool("set_view", serde_json::json!({ "show_mixer": false }).as_object().unwrap().clone()).unwrap();
    settle(&mut rt);
    assert!(rt.find("mixer").is_none(), "the agent hid the mixer");
    assert!(rt.state.log.iter().any(|e| e.origin.label().contains("claude")));

    // The person clicks the other track; the agent sees it.
    let other = rt.state.snap.session.tracks[0].id;
    click(&mut rt, &format!("header-{other}"));
    settle(&mut rt);
    let v = conn.run_tool("get_view", Default::default()).unwrap();
    assert_eq!(v["selected_track"], other);
    assert_eq!(v["selected_region"], serde_json::Value::Null);

    // The person's undo takes back the agent's mute: one history for both.
    rt.state.send(Command::Undo);
    assert!(!rt.state.studio.session().tracks[1].mute);
}

// ---------------------------------------------------------------------------------------------
// Keyboard: Logic Pro's defaults.

/// A key press as the shortcut string in the keymap would make it.
fn press(spec: &str) -> KeyEvent {
    let mut mods = rune::Mods::default();
    let mut key = None;
    for part in spec.split('+') {
        match part {
            "mod" => mods.cmd = true,
            "shift" => mods.shift = true,
            "alt" => mods.alt = true,
            "ctrl" => mods.ctrl = true,
            k => key = Some(k),
        }
    }
    let named = |k: &str| -> Option<char> {
        Some(match k {
            "comma" => ',',
            "period" => '.',
            "quote" => '\'',
            "space" => ' ',
            k if k.chars().count() == 1 => k.chars().next().unwrap(),
            _ => return None,
        })
    };
    let k = key.unwrap();
    let key = match k {
        "enter" => Key::Enter,
        "end" => Key::End,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        _ if mods.cmd && k != "space" => Key::Command(named(k).unwrap()),
        _ => Key::Text(named(k).unwrap().to_string()),
    };
    KeyEvent { key, mods }
}

#[test]
fn every_shortcut_in_the_table_does_what_it_says() {
    let mut seen = std::collections::HashSet::new();
    for (spec, shown, what, action) in crate::keys::KEYMAP {
        assert!(seen.insert(*spec), "{spec} is bound twice");
        assert_eq!(crate::keys::action_for(&press(spec), None), Some(*action), "{shown} should {what}");
        assert!(crate::keys::shortcut(*action).is_some(), "{spec} doesn't parse as a menu shortcut");
    }
}

fn key(rt: &mut Runtime<State>, spec: &str) {
    rt.key(press(spec));
    settle(rt);
}

#[test]
fn logic_keys_edit_select_and_navigate() {
    let mut rt = runtime(2);
    let s = |rt: &Runtime<State>| rt.state.studio.session();
    let t0 = rt.state.snap.session.tracks[0].id;
    let t1 = rt.state.snap.session.tracks[1].id;

    // Arrows select: down to the second track, then its region at or after the playhead.
    key(&mut rt, "down");
    key(&mut rt, "down");
    assert_eq!(rt.state.selected_track, Some(t1));
    key(&mut rt, "right");
    let region = rt.state.selected_region.expect("a region selected");
    assert_eq!(s(&rt).find_region(region).unwrap().0, 1);

    // ⌘R repeats it right after itself; → walks to the copy.
    key(&mut rt, "mod+r");
    assert_eq!(s(&rt).tracks[1].regions.len(), 2);
    key(&mut rt, "right");
    assert_ne!(rt.state.selected_region, Some(region));
    key(&mut rt, "left");
    assert_eq!(rt.state.selected_region, Some(region));

    // ⌥→ nudges a beat (120 BPM: 0.5 s), ⇧⌥→ a bar.
    let start = |rt: &Runtime<State>| s(rt).to_seconds(s(rt).region(region).unwrap().start);
    let before = start(&rt);
    key(&mut rt, "alt+right");
    assert!((start(&rt) - before - 0.5).abs() < 1e-3, "{}", start(&rt));
    key(&mut rt, "shift+alt+right");
    assert!((start(&rt) - before - 2.5).abs() < 1e-3);
    key(&mut rt, "mod+z");
    key(&mut rt, "mod+z");

    // ⌘C, move, ⌘V pastes a copy at the playhead on the focused track.
    key(&mut rt, "mod+c");
    rt.state.send(Command::Seek { at: 20.0 });
    key(&mut rt, "mod+v");
    let pasted = s(&rt).tracks[1].regions.iter().any(|r| (s(&rt).to_seconds(r.start) - 20.0).abs() < 1e-3);
    assert!(pasted, "pasted at 20 s");

    // M and S work on the focused track.
    key(&mut rt, "m");
    key(&mut rt, "s");
    assert!(s(&rt).tracks[1].mute && s(&rt).tracks[1].solo);
    assert!(!s(&rt).tracks[0].mute);

    // Markers: ⌥' creates, ⌥, / ⌥. jump.
    rt.state.send(Command::Seek { at: 4.0 });
    key(&mut rt, "alt+quote");
    rt.state.send(Command::Seek { at: 10.0 });
    key(&mut rt, "alt+quote");
    key(&mut rt, "alt+comma");
    assert!((rt.state.playhead - 4.0).abs() < 1e-3, "{}", rt.state.playhead);
    key(&mut rt, "alt+period");
    assert!((rt.state.playhead - 10.0).abs() < 1e-3);

    // , and . move by bars (2 s at 120 BPM), snapping to bar lines first.
    rt.state.send(Command::Seek { at: 3.0 });
    key(&mut rt, "period");
    assert!((rt.state.playhead - 4.0).abs() < 1e-3);
    key(&mut rt, "comma");
    key(&mut rt, "comma");
    assert!((rt.state.playhead - 0.0).abs() < 1e-3);

    // C cycles; Return goes to the beginning; End to the end.
    key(&mut rt, "c");
    assert!(s(&rt).loop_range.is_some());
    key(&mut rt, "end");
    assert!(rt.state.playhead > 8.0);
    key(&mut rt, "enter");
    assert_eq!(rt.state.playhead, 0.0);

    // X and I hide the mixer and inspector; agents see it.
    key(&mut rt, "x");
    key(&mut rt, "i");
    assert!(rt.find("mixer").is_none() && rt.find("side").is_none());
    assert!(!rt.state.studio.view().show_mixer);
    key(&mut rt, "x");
    assert!(rt.find("mixer").is_some());

    // Z zooms to the selected region and back.
    rt.state.selected_region = Some(region);
    let z = rt.state.zoom;
    key(&mut rt, "z");
    let r = s(&rt).region(region).unwrap().clone();
    let want = rt.state.timeline_w.get() * 0.9 / s(&rt).to_seconds(r.length) as f32;
    assert!((rt.state.zoom - want).abs() < 0.5, "{} vs {want}", rt.state.zoom);
    key(&mut rt, "z");
    assert_eq!(rt.state.zoom, z);

    // ⌥⌘N adds a track; ⌘D duplicates the focused one; ⌘⌫ deletes it.
    key(&mut rt, "mod+alt+n");
    assert_eq!(s(&rt).tracks.len(), 3);
    rt.state.selected_region = None;
    rt.state.selected_track = Some(t0);
    key(&mut rt, "mod+d");
    assert_eq!(s(&rt).tracks.len(), 4);
    key(&mut rt, "mod+backspace");
    assert!(s(&rt).track(t0).is_none());
}
