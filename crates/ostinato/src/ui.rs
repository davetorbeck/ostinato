//! The window: transport bar, timeline, inspector, activity log and mixer.

use ostinato_core::command::Origin;
use ostinato_core::model::{Id, Region, Session, Track, db_to_gain, gain_to_db};
use ostinato_core::source::{AudioData, PEAK_BUCKET};
use ostinato_core::wav::BitDepth;
use ostinato_core::{Command, Target};
use rune::{
    Color, Cx, Drag, El, FileDialogOptions, LineCap, Phase, Shape, Tx, WheelEvent, canvas, col, el,
    row, text,
};

use crate::State;
use crate::menus;
use crate::theme::*;

pub const TOP_BAR_H: f32 = 60.0;
pub const HEADER_W: f32 = 228.0;
pub const SIDE_W: f32 = 300.0;
pub const LANE_H: f32 = 78.0;
pub const RULER_H: f32 = 30.0;
pub const MIXER_H: f32 = 262.0;
pub const FADER_H: f32 = 128.0;
pub const MIN_ZOOM: f32 = 2.0;
pub const MAX_ZOOM: f32 = 2000.0;

// ---------------------------------------------------------------------------------------------
// Small pieces

fn label(s: impl Into<String>, size: f32, color: Color) -> El {
    text(s.into()).font(ui(size, 450.0)).color(color)
}

fn strong(s: impl Into<String>, size: f32, color: Color) -> El {
    text(s.into()).font(ui(size, 600.0)).color(color)
}

fn button(key: impl Into<String>, content: El) -> El {
    row()
        .key(key.into())
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .justify_center()
        .radius(7.0)
        .fill(PANEL_RAISED)
        .hover_fill(rgb(42, 44, 50))
        .press_fill(rgb(52, 54, 61))
        .focusable(true)
        .child(content)
}

fn text_button(key: &str, s: &str) -> El {
    button(key, label(s, 12.5, TEXT)).role("button").label(s)
}

fn toggle(key: impl Into<String>, s: &str, on: bool, color: Color) -> El {
    let key = key.into();
    el().key(key)
        .size(24.0, 22.0)
        .radius(5.0)
        .center()
        .fill(if on { color } else { rgba(255, 255, 255, 0.06) })
        .hover_fill(if on { color } else { rgba(255, 255, 255, 0.12) })
        .role("switch")
        .checked(on)
        .label(s)
        .focusable(true)
        .child(text(s).font(ui(11.0, 700.0)).color(if on { rgb(20, 20, 24) } else { TEXT_DIM }))
}

fn stepper(key: &str, value: String, minus: impl Fn(&mut State) + 'static, plus: impl Fn(&mut State) + 'static) -> El {
    let small = |k: String, s: &str| {
        el().key(k).size(24.0, 24.0).radius(6.0).center().fill(PANEL_RAISED).hover_fill(rgb(44, 46, 52))
            .press_fill(rgb(54, 56, 63)).role("button").label(s).focusable(true)
            .child(text(s).font(ui(14.0, 600.0)).color(TEXT))
    };
    row()
        .gap(6.0)
        .items_center()
        .child(small(format!("{key}-minus"), "−").on_press(minus))
        .child(row().w(72.0).justify_center().child(text(value).font(num(12.5, 500.0)).color(TEXT)))
        .child(small(format!("{key}-plus"), "+").on_press(plus))
}

fn field_row(name: &str, value: El) -> El {
    row().h(30.0).items_center().child(label(name, 12.0, TEXT_DIM).w(84.0)).child(value)
}

pub fn clock(secs: f64) -> String {
    let secs = secs.max(0.0);
    let m = (secs / 60.0).floor() as u64;
    let s = secs - m as f64 * 60.0;
    format!("{m}:{s:06.3}")
}

fn bars_beats(secs: f64, bpm: f64) -> String {
    let beats = secs * bpm / 60.0;
    let bar = (beats / 4.0).floor() as u64 + 1;
    let beat = (beats % 4.0).floor() as u64 + 1;
    let tick = ((beats.fract()) * 100.0).floor() as u64;
    format!("{bar:>3}.{beat}.{tick:02}")
}

fn db_text(db: f32) -> String {
    if db <= -119.0 { "−∞ dB".into() } else { format!("{db:+.1} dB").replace('-', "−") }
}

fn pan_text(p: f32) -> String {
    if p.abs() < 0.005 { "C".into() } else if p < 0.0 { format!("L{:.0}", -p * 100.0) } else { format!("R{:.0}", p * 100.0) }
}

/// Fader travel: -60 dB at the bottom (silence below), +6 dB at the top, linear in dB.
fn db_to_pos(db: f32) -> f32 {
    ((db + 60.0) / 66.0).clamp(0.0, 1.0)
}

fn pos_to_db(p: f32) -> f32 {
    if p <= 0.002 { -120.0 } else { (p * 66.0 - 60.0).min(6.0) }
}

fn meter_pos(gain: f32) -> f32 {
    db_to_pos(gain_to_db(gain))
}

fn meter_color(gain: f32) -> Color {
    let db = gain_to_db(gain);
    if db >= -0.1 { METER_CLIP } else if db > -6.0 { METER_HOT } else { METER_OK }
}

// Icons drawn as shapes, so they don't depend on a font having the glyph.
fn icon_play(c: Color) -> Shape {
    Shape::new().fill(vec![[3.0, 2.0], [13.0, 8.0], [3.0, 14.0]], c).view_box(16.0, 16.0)
}
fn icon_pause(c: Color) -> Shape {
    Shape::new()
        .fill(vec![[3.0, 2.0], [6.5, 2.0], [6.5, 14.0], [3.0, 14.0]], c)
        .fill(vec![[9.5, 2.0], [13.0, 2.0], [13.0, 14.0], [9.5, 14.0]], c)
        .view_box(16.0, 16.0)
}
fn icon_stop(c: Color) -> Shape {
    Shape::new().fill(vec![[3.0, 3.0], [13.0, 3.0], [13.0, 13.0], [3.0, 13.0]], c).view_box(16.0, 16.0)
}
fn icon_start(c: Color) -> Shape {
    Shape::new()
        .fill(vec![[2.5, 2.5], [5.0, 2.5], [5.0, 13.5], [2.5, 13.5]], c)
        .fill(vec![[14.0, 2.5], [5.5, 8.0], [14.0, 13.5]], c)
        .view_box(16.0, 16.0)
}
fn icon_loop(c: Color) -> Shape {
    Shape::new()
        .stroke(vec![[3.0, 9.0], [3.0, 5.0], [12.0, 5.0]], 1.6, c)
        .fill(vec![[11.0, 2.5], [14.5, 5.0], [11.0, 7.5]], c)
        .stroke(vec![[13.0, 7.0], [13.0, 11.0], [4.0, 11.0]], 1.6, c)
        .fill(vec![[5.0, 8.5], [1.5, 11.0], [5.0, 13.5]], c)
        .view_box(16.0, 16.0)
}

// ---------------------------------------------------------------------------------------------
// Top bar

fn top_bar(s: &State, insets: rune::ChromeInsets) -> El {
    let session = &s.snap.session;
    let title = col()
        .gap(1.0)
        .w(140.0)
        .child(strong("Ostinato", 14.0, TEXT))
        .child(label(
            s.studio.path().map_or(session.name.clone(), |p| p.file_name().map_or(session.name.clone(), |f| f.to_string_lossy().into())),
            11.5,
            TEXT_DIM,
        ).truncate());

    let play = button(
        "play",
        canvas(if s.playing { icon_pause(TEXT) } else { icon_play(PLAY) }).size(16.0, 16.0),
    )
    .w(44.0)
    .role("button")
    .label(if s.playing { "Pause" } else { "Play" })
    .on_press(|s: &mut State| s.send(Command::TogglePlay));
    let stop = button("stop", canvas(icon_stop(TEXT)).size(16.0, 16.0)).w(38.0).role("button").label("Stop")
        .on_press(|s: &mut State| {
            s.send(Command::Stop);
            s.send(Command::Seek { at: 0.0 });
        });
    let start = button("to-start", canvas(icon_start(TEXT)).size(16.0, 16.0)).w(38.0).role("button").label("Go to start")
        .on_press(|s: &mut State| s.send(Command::Seek { at: 0.0 }));
    let looping = session.loop_range.is_some();
    let loop_btn = button("loop", canvas(icon_loop(if looping { ACCENT } else { TEXT_DIM })).size(16.0, 16.0))
        .w(38.0)
        .role("switch")
        .checked(looping)
        .label("Loop")
        .on_press(toggle_loop);

    let lcd = row()
        .h(38.0)
        .px(14.0)
        .gap(16.0)
        .items_center()
        .radius(8.0)
        .fill(rgb(11, 12, 14))
        .border(1.0, LINE)
        .child(text(clock(s.playhead)).key("clock").font(num(19.0, 500.0)).color(if s.playing { PLAYHEAD } else { TEXT }).w(104.0))
        .child(col().gap(0.0)
            .child(label("BAR", 9.0, TEXT_FAINT))
            .child(text(bars_beats(s.playhead, session.tempo_bpm)).font(num(13.0, 500.0)).color(TEXT_DIM)))
        .child(col().gap(0.0)
            .child(label("BPM", 9.0, TEXT_FAINT))
            .child(text(format!("{:.1}", session.tempo_bpm)).font(num(13.0, 500.0)).color(TEXT_DIM)));

    let transport = row().gap(6.0).items_center().child(start).child(play).child(stop).child(loop_btn).child(el().w(8.0)).child(lcd);

    let undo = text_button("undo", "Undo").opacity(if s.can_undo { 1.0 } else { 0.4 })
        .on_press(|s: &mut State| s.send(Command::Undo));
    let redo = text_button("redo", "Redo").opacity(if s.can_redo { 1.0 } else { 0.4 })
        .on_press(|s: &mut State| s.send(Command::Redo));
    let zoom_out = text_button("zoom-out", "−").w(30.0).on_press(|s: &mut State| zoom_by(s, 1.0 / 1.5));
    let zoom_in = text_button("zoom-in", "+").w(30.0).on_press(|s: &mut State| zoom_by(s, 1.5));
    let import = text_button("import", "Import…").on_press(|_: &mut State, tx: &mut Tx| import_dialog(tx));
    let open = text_button("open", "Open…").on_press(|_: &mut State, tx: &mut Tx| open_dialog(tx));
    let save = text_button("save", "Save").on_press(save_session);
    let export = button("export", strong("Export", 12.5, rgb(20, 20, 24)))
        .fill(ACCENT)
        .hover_fill(rgb(255, 198, 110))
        .press_fill(rgb(240, 170, 60))
        .role("button")
        .label("Export mix")
        .on_press(export_mix);

    row()
        .key("top-bar")
        .h(TOP_BAR_H)
        .w_full()
        // The bar is the window's title bar: it moves the window, and leaves room for the
        // window buttons (the macOS traffic lights sit at the leading edge).
        .window_drag()
        .pl(16.0 + insets.leading)
        .pr(16.0 + insets.trailing)
        .gap(12.0)
        .items_center()
        .fill(PANEL)
        .child(title)
        .child(transport)
        .child(el().grow(1.0))
        .child(row().gap(4.0).child(zoom_out).child(zoom_in))
        .child(row().gap(4.0).child(undo).child(redo))
        .child(row().gap(4.0).child(import).child(open).child(save))
        .child(export)
}

pub fn toggle_loop(s: &mut State) {
    let session = &s.snap.session;
    let cmd = if session.loop_range.is_some() {
        Command::SetLoop { start: None, end: None }
    } else if let Some(r) = s.selected_region.and_then(|id| session.region(id)) {
        Command::SetLoop { start: Some(session.to_seconds(r.start)), end: Some(session.to_seconds(r.end())) }
    } else {
        let end = session.to_seconds(session.length());
        Command::SetLoop { start: Some(0.0), end: Some(end.max(1.0)) }
    };
    s.send(cmd);
}

pub fn zoom_by(s: &mut State, k: f32) {
    // Keep the playhead where it is on screen.
    let anchor = s.playhead;
    let x = (anchor - s.scroll) as f32 * s.zoom;
    s.zoom = (s.zoom * k).clamp(MIN_ZOOM, MAX_ZOOM);
    s.scroll = (anchor - (x / s.zoom) as f64).max(0.0);
}

pub fn import_dialog(tx: &mut Tx) {
    let opts = FileDialogOptions::new().filter("Audio", crate::AUDIO_EXTENSIONS);
    tx.open_files(opts, |s: &mut State, picked, _| {
        if let Ok(Some(paths)) = picked {
            s.import(&paths);
        }
    });
}

pub fn open_dialog(tx: &mut Tx) {
    let opts = FileDialogOptions::new().filter("Ostinato session", &["ostinato"]);
    tx.open_files(opts, |s: &mut State, picked, _| {
        if let Ok(Some(paths)) = picked {
            s.import(&paths);
        }
    });
}

pub fn save_session(s: &mut State, tx: &mut Tx) {
    if s.studio.path().is_some() {
        s.send(Command::Save { path: None });
        return;
    }
    save_session_as(s, tx);
}

pub fn save_session_as(s: &mut State, tx: &mut Tx) {
    let mut opts = FileDialogOptions::new().filter("Ostinato session", &["ostinato"]);
    opts.file_name = Some(format!("{}.ostinato", s.snap.session.name));
    tx.save_file(opts, |s: &mut State, picked, _| {
        if let Ok(Some(path)) = picked {
            s.send(Command::Save { path: Some(path.to_string_lossy().into()) });
        }
    });
}

pub fn export_mix(s: &mut State, tx: &mut Tx) {
    let mut opts = FileDialogOptions::new().filter("WAV audio", &["wav"]);
    opts.file_name = Some(format!("{}.wav", s.snap.session.name));
    tx.save_file(opts, |s: &mut State, picked, _| {
        if let Ok(Some(path)) = picked {
            match s.studio.render_to_file(Target::Master, &path, None, None, BitDepth::Pcm24, Origin::Ui) {
                Ok(v) => {
                    let a = &v["analysis"];
                    let lufs = a["integrated_lufs"].as_f64().map_or("—".into(), |l| format!("{l:.1} LUFS"));
                    s.status = Some((
                        format!("Exported {} · peak {:.1} dBFS · {lufs}", path.display(), a["peak_dbfs"].as_f64().unwrap_or(0.0)),
                        false,
                    ));
                }
                Err(e) => s.status = Some((e, true)),
            }
            s.refresh();
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Timeline

fn x_of(s: &State, secs: f64) -> f32 {
    ((secs - s.scroll) * s.zoom as f64) as f32
}

/// Ruler ticks: one per bar, or per beat when zoomed in far enough.
fn ruler(s: &State, width: f32) -> El {
    let session = &s.snap.session;
    let beat = 60.0 / session.tempo_bpm;
    let bar = beat * 4.0;
    let bar_px = bar as f32 * s.zoom;
    // Label every Nth bar so labels never collide.
    let every = [1, 2, 4, 8, 16, 32, 64, 128].into_iter().find(|n| *n as f32 * bar_px >= 56.0).unwrap_or(256);
    let mut shape = Shape::new();
    let mut labels = Vec::new();
    let first_bar = (s.scroll / bar).floor() as i64;
    let mut b = first_bar;
    loop {
        let t = b as f64 * bar;
        let x = x_of(s, t);
        if x > width {
            break;
        }
        if b >= 0 {
            let major = b % every as i64 == 0;
            shape = shape.line([x, if major { 8.0 } else { 18.0 }], [x, RULER_H], 1.0, LineCap::Butt, if major { LINE_STRONG } else { LINE });
            if major {
                labels.push(text(format!("{}", b + 1)).font(num(10.5, 500.0)).color(TEXT_DIM).absolute(x + 4.0, 4.0));
            }
            if bar_px / 4.0 >= 14.0 {
                for k in 1..4 {
                    let bx = x_of(s, t + k as f64 * beat);
                    shape = shape.line([bx, 22.0], [bx, RULER_H], 1.0, LineCap::Butt, LINE);
                }
            }
        }
        b += 1;
    }
    for m in &session.markers {
        let x = x_of(s, session.to_seconds(m.frame));
        if (0.0..=width).contains(&x) {
            shape = shape.fill(vec![[x - 5.0, 0.0], [x + 5.0, 0.0], [x, 7.0]], ACCENT);
            labels.push(text(m.name.clone()).font(ui(10.0, 600.0)).color(ACCENT).absolute(x + 6.0, 16.0));
        }
    }
    if let Some((a, b)) = session.loop_range {
        let (xa, xb) = (x_of(s, session.to_seconds(a)), x_of(s, session.to_seconds(b)));
        shape = shape.fill(vec![[xa, 0.0], [xb, 0.0], [xb, 4.0], [xa, 4.0]], with_alpha(ACCENT, 0.7));
    }
    let px = x_of(s, s.playhead);
    shape = shape.fill(vec![[px - 6.0, RULER_H - 9.0], [px + 6.0, RULER_H - 9.0], [px, RULER_H]], PLAYHEAD);

    let zoom = s.zoom;
    let scroll = s.scroll;
    let mut r = el()
        .key("ruler")
        .h(RULER_H)
        .grow(1.0)
        .clip_rounded(0.0)
        .fill(PANEL)
        .role("slider")
        .label("Playhead")
        .child(canvas(shape.view_box(width, RULER_H)).size(width, RULER_H).absolute(0.0, 0.0))
        .on_secondary_press_local(move |s: &mut State, p, tx: &mut Tx| {
            let at = (scroll + (p.x / zoom) as f64).max(0.0);
            menus::open_ruler_menu(s, at, p.window(), tx);
        })
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| {
            match d.phase {
                Phase::Down => s.studio.begin_gesture(),
                Phase::Up => s.studio.end_gesture(),
                Phase::Move => {}
            }
            let at = (scroll + (d.x / zoom) as f64).max(0.0);
            s.send(Command::Seek { at });
        });
    for l in labels {
        r = r.child(l);
    }
    r
}

/// The min/max envelope of the region's audio as vertical columns, `w × h` points. Columns
/// (not one big polygon) keep it crisp and cheap to draw at any zoom.
fn waveform(audio: &AudioData, r: &Region, w: f32, h: f32, gain: f32, color: Color) -> Shape {
    let step = 2.0;
    let points = ((w / step) as usize).clamp(1, 4000);
    let col_w = w / points as f32;
    let mid = h / 2.0;
    let scale = mid * 0.92 * gain.min(4.0);
    let frames_per_point = r.length as f64 / points as f64;
    let mut shape = Shape::new().line([0.0, mid], [w, mid], 0.5, LineCap::Butt, with_alpha(color, 0.35));
    for i in 0..points {
        let a = r.offset as f64 + i as f64 * frames_per_point;
        let b = a + frames_per_point;
        let ba = a as usize / PEAK_BUCKET;
        let bb = (b as usize / PEAK_BUCKET).max(ba + 1).min(audio.peaks.len());
        let (mut lo, mut hi) = (0f32, 0f32);
        for &(l, h) in audio.peaks.get(ba..bb).unwrap_or(&[]) {
            lo = lo.min(l);
            hi = hi.max(h);
        }
        if hi - lo < 1e-4 {
            continue;
        }
        let x = (i as f32 + 0.5) * col_w;
        let top = (mid - hi * scale).max(0.0);
        let bottom = (mid - lo * scale).min(h).max(top + 1.0);
        shape = shape.line([x, top], [x, bottom], (col_w - 0.4).max(0.8), LineCap::Butt, color);
    }
    shape.view_box(w, h)
}

fn region_el(s: &State, track_index: usize, track: &Track, r: &Region, width: f32) -> Option<El> {
    let session = &s.snap.session;
    let x = x_of(s, session.to_seconds(r.start));
    let w = r.length as f32 / session.sample_rate as f32 * s.zoom;
    if x > width || x + w < 0.0 {
        return None;
    }
    let color = track_color(track.color);
    let selected = s.selected_region == Some(r.id);
    let h = LANE_H - 10.0;
    let wave_h = h - 22.0;
    let gain = db_to_gain(r.gain_db);
    let mut body = col()
        .key(format!("region-{}", r.id))
        .absolute(x, track_index as f32 * LANE_H + 5.0)
        .size(w.max(2.0), h)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(with_alpha(color, if selected { 0.30 } else { 0.17 }))
        .border(if selected { 1.5 } else { 1.0 }, if selected { PLAYHEAD } else { with_alpha(color, 0.55) })
        .role("button")
        .label(format!("Region {}", r.name))
        .child(
            // Keep the name in view when the region starts off the left edge.
            row().h(20.0).pr(7.0).pl(7.0 + (-x).max(0.0)).gap(6.0).items_center().fill(with_alpha(color, 0.22))
                .child(text(r.name.clone()).font(ui(11.0, 600.0)).color(TEXT).truncate())
                .child(el().grow(1.0))
                .child(if r.gain_db.abs() > 0.05 {
                    text(db_text(r.gain_db)).font(num(10.0, 500.0)).color(TEXT_DIM)
                } else {
                    el()
                }),
        );
    if let Some(audio) = s.snap.sources.get(&r.source) {
        if w > 4.0 {
            body = body.child(canvas(waveform(audio, r, w, wave_h, gain, with_alpha(color, 0.9))).size(w, wave_h));
        }
    }
    // Fade handles as triangles over the waveform.
    let fade = |frames: u64| frames as f32 / session.sample_rate as f32 * s.zoom;
    let (fi, fo) = (fade(r.fade_in), fade(r.fade_out));
    if fi > 1.0 || fo > 1.0 {
        let mut shade = Shape::new();
        if fi > 1.0 {
            shade = shade.fill(vec![[0.0, 0.0], [fi, 0.0], [0.0, h]], rgba(0, 0, 0, 0.35)).line([0.0, h], [fi, 0.0], 1.0, LineCap::Round, TEXT_DIM);
        }
        if fo > 1.0 {
            shade = shade.fill(vec![[w - fo, 0.0], [w, 0.0], [w, h]], rgba(0, 0, 0, 0.35)).line([w - fo, 0.0], [w, h], 1.0, LineCap::Round, TEXT_DIM);
        }
        body = body.child(canvas(shade.view_box(w, h)).size(w, h).absolute(0.0, 0.0));
    }

    let id = r.id;
    let zoom = s.zoom;
    let start_secs = session.to_seconds(r.start);
    let track_ids: Vec<Id> = session.tracks.iter().map(|t| t.id).collect();
    let bpm = session.tempo_bpm;
    Some(
        body.on_press(move |s: &mut State| {
            s.selected_region = Some(id);
            s.selected_track = None;
        })
        .on_secondary_press(move |s: &mut State, p: rune::PointerPress, tx: &mut Tx| menus::open_region_menu(s, id, p, tx))
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| match d.phase {
            Phase::Down => {
                s.selected_region = Some(id);
                s.selected_track = None;
                s.drag_origin = Some((id, start_secs, track_index));
                s.studio.begin_gesture();
            }
            Phase::Move => {
                // The view (and this closure) rebuilds as the region moves: measure from where
                // the drag began, not from the region's current place.
                let Some((_, origin, origin_track)) = s.drag_origin.filter(|o| o.0 == id) else { return };
                let mut at = (origin + (d.dx / zoom) as f64).max(0.0);
                // Snap to beats unless the drag is tiny on screen.
                let beat = 60.0 / bpm;
                let snapped = (at / beat).round() * beat;
                if ((snapped - at) * zoom as f64).abs() < 8.0 {
                    at = snapped;
                }
                let lanes = (d.dy / LANE_H).round() as i64;
                let to = (origin_track as i64 + lanes).clamp(0, track_ids.len() as i64 - 1) as usize;
                s.send(Command::UpdateRegion {
                    region: id,
                    name: None,
                    start: Some(at),
                    offset: None,
                    length: None,
                    gain_db: None,
                    fade_in: None,
                    fade_out: None,
                    track: if to != track_index { Some(track_ids[to]) } else { None },
                });
            }
            Phase::Up => {
                s.drag_origin = None;
                s.studio.end_gesture();
            }
        }),
    )
}

fn track_header(s: &State, i: usize, t: &Track) -> El {
    let selected = s.selected_track == Some(t.id);
    let color = track_color(t.color);
    let id = t.id;
    let (mute, solo) = (t.mute, t.solo);
    let meter = s.meters.get(i).copied().unwrap_or(0.0);
    row()
        .key(format!("header-{id}"))
        .w(HEADER_W)
        .h(LANE_H)
        .fill(if selected { PANEL_RAISED } else { PANEL })
        .hover_fill(rgb(30, 31, 36))
        .border_sides([0.0, 0.0, 1.0, 0.0], LINE)
        .on_press(move |s: &mut State| {
            s.selected_track = Some(id);
            s.selected_region = None;
        })
        .on_secondary_press(move |s: &mut State, p: rune::PointerPress, tx: &mut Tx| menus::open_track_menu(s, id, p, tx))
        .child(el().w(4.0).h_full().fill(color))
        .child(
            col().grow(1.0).shrink().px(12.0).py(10.0).gap(8.0)
                .child(row().gap(6.0).items_center()
                    .child(text(format!("{}", i + 1)).font(num(10.5, 600.0)).color(TEXT_FAINT).w(16.0))
                    .child(text(t.name.clone()).font(ui(12.5, 600.0)).color(TEXT).truncate()))
                .child(row().gap(5.0).items_center()
                    .child(toggle(format!("mute-{id}"), "M", mute, MUTE)
                        .on_press(move |s: &mut State| s.send(Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: Some(!mute), solo: None })))
                    .child(toggle(format!("solo-{id}"), "S", solo, SOLO)
                        .on_press(move |s: &mut State| s.send(Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: None, solo: Some(!solo) })))
                    .child(el().grow(1.0))
                    .child(text(db_text(t.gain_db)).font(num(10.5, 500.0)).color(TEXT_DIM))),
        )
        .child(
            // A thin live meter at the header's edge.
            el().w(4.0).h(LANE_H - 16.0).mr(8.0).self_center().radius(2.0).fill(rgba(255, 255, 255, 0.05))
                .child(el().w_full().h((LANE_H - 16.0) * meter_pos(meter)).radius(2.0).fill(meter_color(meter)).pin(None, None, Some(0.0), Some(0.0)).absolute(0.0, (LANE_H - 16.0) * (1.0 - meter_pos(meter)))),
        )
}

fn timeline(s: &State, width: f32) -> El {
    let session = &s.snap.session;
    let mut lanes = col().key("lanes").w_full();
    // Regions live in one layer over the lanes rather than inside them, so dragging a region to
    // another track never re-parents it (which would end the drag).
    let mut layer = el()
        .key("regions")
        // Transparent, but filled so it takes clicks that miss every region.
        .fill(rgba(0, 0, 0, 0.0))
        .w(width)
        .h(session.tracks.len() as f32 * LANE_H)
        .clip_rounded(0.0)
        .pin(Some(HEADER_W), Some(0.0), None, None)
        // Right-clicks that miss every region land here: empty space on a lane.
        .on_secondary_press_local(move |s: &mut State, p, tx: &mut Tx| {
            let i = (p.y / LANE_H).floor().max(0.0) as usize;
            let track = s.snap.session.tracks.get(i).map(|t| t.id);
            let at = (s.scroll + (p.x / s.zoom) as f64).max(0.0);
            menus::open_lane_menu(s, track, at, p.window(), tx);
        });
    for (i, t) in session.tracks.iter().enumerate() {
        let lane = el()
            .key(format!("lane-{}", t.id))
            .h(LANE_H)
            .grow(1.0)
            .clip_rounded(0.0)
            .fill(if i % 2 == 0 { LANE } else { LANE_ALT })
            .border_sides([0.0, 0.0, 1.0, 0.0], LINE)
            .child(memo_grid(s, width));
        lanes = lanes.child(row().w_full().child(track_header(s, i, t)).child(lane));
        for r in &t.regions {
            if let Some(e) = region_el(s, i, t, r, width) {
                layer = layer.child(e);
            }
        }
    }
    lanes = lanes.child(layer);
    if session.tracks.is_empty() {
        lanes = lanes.child(
            col().key("empty").h(260.0).w_full().center().gap(8.0)
                .child(strong("Drop audio files here", 15.0, TEXT))
                .child(label("WAV, AIFF, FLAC, MP3, Ogg, Opus and M4A. Or use Import…", 12.0, TEXT_DIM)),
        );
    }
    let px = x_of(s, s.playhead);
    let mut area = el()
        .key("timeline")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(lanes.h_full().scroll(rune::ScrollSpec::default()))
        .on_drop_files(|s: &mut State, paths: &[std::path::PathBuf], _: &mut Tx| s.import(paths))
        .on_wheel(|s: &mut State, ev: WheelEvent, _: &mut Tx| {
            if ev.mods.cmd || ev.mods.ctrl {
                zoom_by(s, (1.0 + ev.dy * 0.01).clamp(0.5, 2.0));
                return true;
            }
            let dx = if ev.mods.shift { ev.dy } else { ev.dx };
            if dx.abs() < 0.01 {
                return false;
            }
            s.scroll = (s.scroll - (dx / s.zoom) as f64).max(0.0);
            true
        });
    if (0.0..=width).contains(&px) {
        area = area.child(el().key("playhead").w(1.5).fill(PLAYHEAD).pin(Some(HEADER_W + px), Some(0.0), None, Some(0.0)));
    }
    if let Some((a, b)) = session.loop_range {
        let (xa, xb) = (x_of(s, session.to_seconds(a)).max(0.0), x_of(s, session.to_seconds(b)).min(width));
        if xb > xa {
            area = area.child(el().key("loop-shade").w(xb - xa).fill(with_alpha(ACCENT, 0.05)).pin(Some(HEADER_W + xa), Some(0.0), None, Some(0.0)));
        }
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(row().w_full().child(
            row().w(HEADER_W).h(RULER_H).px(12.0).items_center().fill(PANEL).border_sides([0.0, 0.0, 1.0, 0.0], LINE)
                .child(label(format!("{} tracks", session.tracks.len()), 11.0, TEXT_FAINT)),
        ).child(ruler(s, width)))
        .child(area)
}

fn memo_grid(s: &State, width: f32) -> El {
    let beat = 60.0 / s.snap.session.tempo_bpm;
    let bar = beat * 4.0;
    let mut shape = Shape::new();
    let mut b = (s.scroll / bar).floor();
    loop {
        let x = x_of(s, b * bar);
        if x > width {
            break;
        }
        if x >= 0.0 {
            shape = shape.line([x, 0.0], [x, LANE_H], 1.0, LineCap::Butt, rgba(255, 255, 255, 0.035));
        }
        b += 1.0;
    }
    canvas(shape.view_box(width, LANE_H)).size(width, LANE_H).absolute(0.0, 0.0)
}

// ---------------------------------------------------------------------------------------------
// Side panel: inspector and activity

fn section(title: &str) -> El {
    text(title.to_uppercase()).font(ui(10.0, 700.0)).color(TEXT_FAINT)
}

fn region_cmd(id: Id) -> Command {
    Command::UpdateRegion { region: id, name: None, start: None, offset: None, length: None, gain_db: None, fade_in: None, fade_out: None, track: None }
}

fn track_cmd(id: Id) -> Command {
    Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: None, solo: None }
}

fn inspector(s: &State) -> El {
    let session = &s.snap.session;
    let mut c = col().gap(6.0).px(16.0).py(14.0);
    if let Some(r) = s.selected_region.and_then(|id| session.region(id)) {
        let id = r.id;
        let (gain, fi, fo) = (r.gain_db, session.to_seconds(r.fade_in), session.to_seconds(r.fade_out));
        let set = move |f: fn(&mut Command, f64), v: f64| {
            move |s: &mut State| {
                let mut c = region_cmd(id);
                f(&mut c, v);
                s.send(c);
            }
        };
        fn fin(c: &mut Command, v: f64) { if let Command::UpdateRegion { fade_in, .. } = c { *fade_in = Some(v.max(0.0)) } }
        fn fout(c: &mut Command, v: f64) { if let Command::UpdateRegion { fade_out, .. } = c { *fade_out = Some(v.max(0.0)) } }
        c = c
            .child(section("Region"))
            .child(strong(r.name.clone(), 15.0, TEXT).truncate().mb(6.0))
            .child(field_row("Start", text(clock(session.to_seconds(r.start))).font(num(12.5, 500.0)).color(TEXT)))
            .child(field_row("Length", text(clock(session.to_seconds(r.length))).font(num(12.5, 500.0)).color(TEXT)))
            .child(field_row("Gain", stepper("region-gain", db_text(gain), set(gain_fn(), (gain - 1.0) as f64), set(gain_fn(), (gain + 1.0) as f64))))
            .child(field_row("Fade in", stepper("fade-in", format!("{fi:.2} s"), set(fin, fi - 0.25), set(fin, fi + 0.25))))
            .child(field_row("Fade out", stepper("fade-out", format!("{fo:.2} s"), set(fout, fo - 0.25), set(fout, fo + 0.25))))
            .child(row().gap(6.0).mt(8.0)
                .child(text_button("split", "Split at playhead").on_press(move |s: &mut State| {
                    let at = s.playhead;
                    s.send(Command::SplitRegion { region: id, at });
                }))
                .child(button("delete-region", label("Delete", 12.5, DANGER)).on_press(move |s: &mut State| s.send(Command::RemoveRegion { region: id }))));
    } else if let Some(t) = s.selected_track.and_then(|id| session.track(id)) {
        let id = t.id;
        let (g, p) = (t.gain_db, t.pan);
        c = c
            .child(section("Track"))
            .child(strong(t.name.clone(), 15.0, TEXT).truncate().mb(6.0))
            .child(field_row("Gain", stepper("track-gain", db_text(g),
                move |s: &mut State| { let mut c = track_cmd(id); if let Command::UpdateTrack { gain_db, .. } = &mut c { *gain_db = Some((g - 1.0).max(-120.0)) } s.send(c) },
                move |s: &mut State| { let mut c = track_cmd(id); if let Command::UpdateTrack { gain_db, .. } = &mut c { *gain_db = Some((g + 1.0).min(24.0)) } s.send(c) })))
            .child(field_row("Pan", stepper("track-pan", pan_text(p),
                move |s: &mut State| { let mut c = track_cmd(id); if let Command::UpdateTrack { pan, .. } = &mut c { *pan = Some((p - 0.1).max(-1.0)) } s.send(c) },
                move |s: &mut State| { let mut c = track_cmd(id); if let Command::UpdateTrack { pan, .. } = &mut c { *pan = Some((p + 0.1).min(1.0)) } s.send(c) })))
            .child(field_row("Regions", text(format!("{}", t.regions.len())).font(num(12.5, 500.0)).color(TEXT)))
            .child(row().gap(6.0).mt(8.0)
                .child(button("delete-track", label("Remove track", 12.5, DANGER)).on_press(move |s: &mut State| s.send(Command::RemoveTrack { track: id }))));
    } else {
        let bpm = session.tempo_bpm;
        c = c
            .child(section("Session"))
            .child(strong(session.name.clone(), 15.0, TEXT).truncate().mb(6.0))
            .child(field_row("Tempo", stepper("tempo", format!("{bpm:.1}"),
                move |s: &mut State| s.send(Command::SetTempo { bpm: (bpm - 1.0).max(20.0) }),
                move |s: &mut State| s.send(Command::SetTempo { bpm: (bpm + 1.0).min(999.0) }))))
            .child(field_row("Rate", text(format!("{} Hz", session.sample_rate)).font(num(12.5, 500.0)).color(TEXT)))
            .child(field_row("Length", text(clock(session.to_seconds(session.length()))).font(num(12.5, 500.0)).color(TEXT)))
            .child(field_row("Tracks", text(format!("{}", session.tracks.len())).font(num(12.5, 500.0)).color(TEXT)))
            .child(label("Select a region or track to edit it.", 11.5, TEXT_FAINT).mt(6.0));
    }
    c
}

fn gain_fn() -> fn(&mut Command, f64) {
    |c, v| {
        if let Command::UpdateRegion { gain_db, .. } = c {
            *gain_db = Some((v as f32).clamp(-120.0, 24.0))
        }
    }
}

fn activity(s: &State) -> El {
    let mut list = col().key("activity-list").gap(2.0).px(10.0).pb(12.0);
    for e in s.log.iter().rev().take(40) {
        let who = e.origin.label();
        let chip_color = match e.origin {
            Origin::Ui => rgba(255, 255, 255, 0.08),
            Origin::Agent { .. } => with_alpha(SOLO, 0.25),
            Origin::System => rgba(255, 255, 255, 0.04),
        };
        list = list.child(
            col().key(format!("log-{}", e.seq)).px(6.0).py(6.0).gap(3.0).radius(6.0).hover_fill(HOVER)
                .child(row().gap(6.0).items_center()
                    .child(el().px(6.0).h(16.0).radius(4.0).center().fill(chip_color)
                        .child(text(who).font(ui(9.5, 700.0)).color(TEXT_DIM)))
                    .child(text(e.op.replace('_', " ")).font(ui(11.5, 600.0)).color(if e.ok { TEXT } else { DANGER })))
                .child(text(e.detail.clone()).font(ui(11.0, 450.0)).color(TEXT_DIM).max_lines(2).wrap()),
        );
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(col().px(16.0).pt(12.0).pb(8.0).gap(3.0)
            .child(section("Activity"))
            .child(label("Every change goes through one command bus.", 11.0, TEXT_FAINT)))
        .child(list.grow(1.0).min_h(0.0).scroll(rune::ScrollSpec::default()))
}

fn side_panel(s: &State) -> El {
    col()
        .key("side")
        .w(SIDE_W)
        .h_full()
        .min_h(0.0)
        .fill(PANEL)
        .border_sides([0.0, 0.0, 0.0, 1.0], LINE)
        .child(inspector(s))
        .child(el().h(1.0).w_full().fill(LINE))
        .child(activity(s))
}

// ---------------------------------------------------------------------------------------------
// Mixer

fn fader(key: String, db: f32, on_move: impl Fn(&mut State, f32) + 'static) -> El {
    let pos = db_to_pos(db);
    let knob_y = (1.0 - pos) * (FADER_H - 14.0);
    el().key(key)
        .w(26.0)
        .h(FADER_H)
        .role("slider")
        .label("Gain")
        .child(el().w(4.0).h_full().radius(2.0).fill(rgba(255, 255, 255, 0.07)).absolute(11.0, 0.0))
        .child(el().w(4.0).h(FADER_H - knob_y - 7.0).radius(2.0).fill(with_alpha(ACCENT, 0.5)).absolute(11.0, knob_y + 7.0))
        // Unity mark.
        .child(el().w(10.0).h(1.0).fill(TEXT_FAINT).absolute(0.0, (1.0 - db_to_pos(0.0)) * (FADER_H - 14.0) + 7.0))
        .child(el().w(26.0).h(14.0).radius(4.0).fill(rgb(210, 212, 218)).border(1.0, rgba(0, 0, 0, 0.4)).absolute(0.0, knob_y)
            .child(el().w(16.0).h(1.5).fill(rgb(60, 62, 70)).absolute(5.0, 6.25)))
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| match d.phase {
            Phase::Down => {
                s.studio.begin_gesture();
                d.data = pos;
            }
            Phase::Move => {
                let p = (d.data - d.dy / (FADER_H - 14.0)).clamp(0.0, 1.0);
                let db = (pos_to_db(p) * 10.0).round() / 10.0;
                on_move(s, db);
            }
            Phase::Up => s.studio.end_gesture(),
        })
}

fn meter_bar(key: String, gain: f32) -> El {
    let h = FADER_H;
    let p = meter_pos(gain);
    el().key(key)
        .w(6.0)
        .h(h)
        .radius(3.0)
        .fill(rgba(255, 255, 255, 0.05))
        .child(el().w(6.0).h(h * p).radius(3.0).fill(meter_color(gain)).absolute(0.0, h * (1.0 - p)))
}

fn pan_bar(id: Id, pan: f32) -> El {
    let w = 64.0;
    let x = (pan + 1.0) * 0.5 * w;
    el().key(format!("pan-{id}"))
        .w(w)
        .h(14.0)
        .role("slider")
        .label("Pan")
        .child(el().w(w).h(4.0).radius(2.0).fill(rgba(255, 255, 255, 0.07)).absolute(0.0, 5.0))
        .child(el().w((x - w / 2.0).abs()).h(4.0).fill(with_alpha(ACCENT, 0.6)).absolute(x.min(w / 2.0), 5.0))
        .child(el().size(10.0, 10.0).radius(5.0).fill(rgb(210, 212, 218)).absolute(x - 5.0, 2.0))
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| match d.phase {
            Phase::Down => {
                s.studio.begin_gesture();
                d.data = pan;
            }
            Phase::Move => {
                let mut p = (d.data + d.dx / (w / 2.0)).clamp(-1.0, 1.0);
                if p.abs() < 0.04 {
                    p = 0.0;
                }
                let mut c = track_cmd(id);
                if let Command::UpdateTrack { pan, .. } = &mut c {
                    *pan = Some((p * 100.0).round() / 100.0);
                }
                s.send(c);
            }
            Phase::Up => s.studio.end_gesture(),
        })
}

fn strip(s: &State, i: usize, t: &Track) -> El {
    let id = t.id;
    let color = track_color(t.color);
    let selected = s.selected_track == Some(id);
    let (mute, solo) = (t.mute, t.solo);
    col()
        .key(format!("strip-{id}"))
        .w(92.0)
        .h_full()
        .py(10.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(if selected { PANEL_RAISED } else { rgba(0, 0, 0, 0.0) })
        .on_press(move |s: &mut State| {
            s.selected_track = Some(id);
            s.selected_region = None;
        })
        .on_secondary_press(move |s: &mut State, p: rune::PointerPress, tx: &mut Tx| menus::open_track_menu(s, id, p, tx))
        .child(el().w(64.0).h(3.0).radius(1.5).fill(color))
        .child(text(t.name.clone()).font(ui(11.0, 600.0)).color(TEXT).truncate().max_w(80.0))
        .child(pan_bar(id, t.pan))
        .child(row().gap(6.0)
            .child(fader(format!("fader-{id}"), t.gain_db, move |s, db| {
                let mut c = track_cmd(id);
                if let Command::UpdateTrack { gain_db, .. } = &mut c {
                    *gain_db = Some(db);
                }
                s.send(c);
            }))
            .child(meter_bar(format!("meter-{id}"), s.meters.get(i).copied().unwrap_or(0.0))))
        .child(text(db_text(t.gain_db)).font(num(10.5, 500.0)).color(TEXT_DIM))
        .child(row().gap(4.0)
            .child(toggle(format!("strip-mute-{id}"), "M", mute, MUTE)
                .on_press(move |s: &mut State| s.send(Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: Some(!mute), solo: None })))
            .child(toggle(format!("strip-solo-{id}"), "S", solo, SOLO)
                .on_press(move |s: &mut State| s.send(Command::UpdateTrack { track: id, name: None, gain_db: None, pan: None, mute: None, solo: Some(!solo) }))))
}

fn master_strip(s: &State) -> El {
    let db = s.snap.session.master_gain_db;
    col()
        .key("strip-master")
        .on_secondary_press(|s: &mut State, p: rune::PointerPress, tx: &mut Tx| menus::open_master_menu(s, p, tx))
        .w(110.0)
        .h_full()
        .py(10.0)
        .gap(8.0)
        .items_center()
        .fill(PANEL_RAISED)
        .border_sides([0.0, 0.0, 0.0, 1.0], LINE)
        .child(el().w(64.0).h(3.0).radius(1.5).fill(TEXT))
        .child(strong("Master", 11.0, TEXT))
        .child(el().h(14.0))
        .child(row().gap(5.0)
            .child(fader("fader-master".into(), db, |s, db| s.send(Command::SetMasterGain { gain_db: db })))
            .child(meter_bar("meter-master-l".into(), s.master_meter.0))
            .child(meter_bar("meter-master-r".into(), s.master_meter.1)))
        .child(text(db_text(db)).font(num(10.5, 500.0)).color(TEXT_DIM))
        .child(text(db_text(gain_to_db(s.master_meter.0.max(s.master_meter.1)))).font(num(10.5, 600.0))
            .color(meter_color(s.master_meter.0.max(s.master_meter.1))))
}

fn mixer(s: &State) -> El {
    let mut strips = row().gap(4.0).px(10.0).h_full();
    for (i, t) in s.snap.session.tracks.iter().enumerate() {
        strips = strips.child(strip(s, i, t));
    }
    row()
        .key("mixer")
        .h(MIXER_H)
        .w_full()
        .fill(PANEL)
        .border_sides([1.0, 0.0, 0.0, 0.0], LINE)
        .child(col().w(28.0).h_full().center().child(
            text("MIXER").font(ui(9.5, 700.0)).color(TEXT_FAINT).rotate(-std::f32::consts::FRAC_PI_2),
        ))
        .child(strips.grow(1.0).shrink().clip_rounded(0.0))
        .child(master_strip(s))
}

fn status_bar(s: &State) -> El {
    let session = &s.snap.session;
    let (msg, err) = s.status.clone().unwrap_or_else(|| {
        ("Space play · C cycle · ⌘T split · ⌘R repeat · ⌘Z undo · Z zoom to fit · X mixer · I inspector · drop files to import".into(), false)
    });
    row()
        .key("status")
        .h(26.0)
        .w_full()
        .px(14.0)
        .gap(16.0)
        .items_center()
        .fill(rgb(14, 15, 17))
        .border_sides([1.0, 0.0, 0.0, 0.0], LINE)
        .child(row().gap(6.0).items_center()
            .child(el().size(7.0, 7.0).radius(3.5).fill(if s.studio.transport.device_running.load(std::sync::atomic::Ordering::Relaxed) { PLAY } else { TEXT_FAINT }))
            .child(label(s.audio.clone(), 11.0, TEXT_DIM)))
        .child(label(format!("Session {} Hz", session.sample_rate), 11.0, TEXT_FAINT))
        .child(match &s.mcp {
            Some(Ok(url)) => row().key("mcp").gap(6.0).items_center()
                .child(el().size(7.0, 7.0).radius(3.5).fill(ACCENT))
                .child(label(format!("MCP {url}"), 11.0, TEXT_DIM)),
            Some(Err(e)) => label(format!("MCP off: {e}"), 11.0, DANGER),
            None => el(),
        })
        .child(el().grow(1.0))
        .child(label(msg, 11.0, if err { DANGER } else { TEXT_FAINT }).truncate())
}

// ---------------------------------------------------------------------------------------------

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.titlebar_height(TOP_BAR_H);
    let insets = cx.chrome_insets();
    let (win_w, _) = cx.window_size();
    let side = if s.show_inspector { SIDE_W } else { 0.0 };
    let width = (win_w - HEADER_W - side).max(100.0);
    s.timeline_w.set(width);
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(BG)
        .child(top_bar(s, insets))
        .child(row().grow(1.0).min_h(0.0).w_full().child(timeline(s, width)).child(if s.show_inspector { side_panel(s) } else { el() }))
        .child(if s.show_mixer { mixer(s) } else { el() })
        .child(status_bar(s))
}

#[allow(dead_code)]
fn session_len(s: &Session) -> f64 {
    s.to_seconds(s.length())
}
