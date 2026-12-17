//! Ostinato's palette: a quiet dark studio with one accent per track.

use rune::{Color, TextStyle};

/// sRGB byte to linear light (Rune colours are linear), a close polynomial fit that works in
/// `const` (max error about 0.2 %).
const fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    c * (c * (c * 0.305_306_01 + 0.682_171_1) + 0.012_522_878)
}

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color { r: lin(r), g: lin(g), b: lin(b), a: 1.0 }
}

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color { r: lin(r), g: lin(g), b: lin(b), a }
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

pub const BG: Color = rgb(17, 18, 21);
pub const PANEL: Color = rgb(24, 25, 29);
pub const PANEL_RAISED: Color = rgb(32, 33, 38);
pub const LANE: Color = rgb(21, 22, 26);
pub const LANE_ALT: Color = rgb(19, 20, 24);
pub const LINE: Color = rgba(255, 255, 255, 0.07);
pub const LINE_STRONG: Color = rgba(255, 255, 255, 0.14);
pub const TEXT: Color = rgb(232, 233, 237);
pub const TEXT_DIM: Color = rgb(150, 153, 162);
pub const TEXT_FAINT: Color = rgb(98, 101, 110);
pub const HOVER: Color = rgba(255, 255, 255, 0.06);
pub const ACCENT: Color = rgb(255, 184, 77);
pub const PLAYHEAD: Color = rgb(255, 214, 120);
pub const PLAY: Color = rgb(94, 214, 140);
pub const MUTE: Color = rgb(238, 168, 64);
pub const SOLO: Color = rgb(96, 170, 255);
pub const DANGER: Color = rgb(255, 104, 96);
pub const METER_OK: Color = rgb(94, 214, 140);
pub const METER_HOT: Color = rgb(244, 200, 80);
pub const METER_CLIP: Color = rgb(255, 92, 86);

const TRACK_COLORS: [Color; 8] = [
    rgb(255, 138, 101),
    rgb(255, 196, 87),
    rgb(170, 220, 100),
    rgb(84, 210, 170),
    rgb(90, 190, 240),
    rgb(130, 150, 255),
    rgb(196, 130, 250),
    rgb(250, 120, 180),
];

pub fn track_color(i: u8) -> Color {
    TRACK_COLORS[i as usize % TRACK_COLORS.len()]
}

pub fn ui(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// Tabular figures, so changing numbers don't jitter.
pub fn num(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).features("'tnum' 1")
}
