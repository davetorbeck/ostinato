//! The mixer. One pure function renders any block of the timeline; the realtime engine and the
//! offline renderer both call it, so what you hear is exactly what gets exported.

use std::collections::HashMap;
use std::sync::Arc;

use crate::model::{Frames, Id, Session, Track, db_to_gain};
use crate::source::AudioData;

/// Everything the mixer needs, frozen. Published by the studio on every change.
#[derive(Clone)]
pub struct MixSnapshot {
    pub session: Session,
    pub sources: HashMap<Id, Arc<AudioData>>,
}

impl MixSnapshot {
    pub fn empty(sample_rate: u32) -> Self {
        Self { session: Session::new("Untitled", sample_rate), sources: HashMap::new() }
    }
}

/// Stereo balance gains: unity at centre, the far side fades out as you pan.
pub fn balance(pan: f32) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    ((1.0 - p).min(1.0), (1.0 + p).min(1.0))
}

fn audible(track: &Track, any_solo: bool) -> bool {
    !track.mute && (!any_solo || track.solo)
}

/// Render `left.len()` frames starting at timeline frame `start`, overwriting `left` and
/// `right`. Writes each track's post-fader peak into `track_peaks` (by track index, when it
/// has room) and returns nothing else: no allocation, safe on the audio thread.
pub fn render_block(
    snap: &MixSnapshot,
    start: Frames,
    left: &mut [f32],
    right: &mut [f32],
    track_peaks: &mut [f32],
) {
    let n = left.len().min(right.len());
    left[..n].fill(0.0);
    right[..n].fill(0.0);
    track_peaks.fill(0.0);
    let session = &snap.session;
    let any_solo = session.any_solo();
    let end = start + n as Frames;

    for (ti, track) in session.tracks.iter().enumerate() {
        if !audible(track, any_solo) {
            continue;
        }
        let (bl, br) = balance(track.pan);
        let tg = db_to_gain(track.gain_db);
        let mut peak = 0f32;
        for region in &track.regions {
            if region.end() <= start || region.start >= end {
                continue;
            }
            let Some(audio) = snap.sources.get(&region.source) else { continue };
            let rg = db_to_gain(region.gain_db) * tg;
            let from = region.start.max(start);
            let to = region.end().min(end);
            for t in from..to {
                let in_region = t - region.start;
                let src = (region.offset + in_region) as usize;
                if src >= audio.frames() {
                    break;
                }
                let mut g = rg;
                if region.fade_in > 0 && in_region < region.fade_in {
                    g *= in_region as f32 / region.fade_in as f32;
                }
                let left_to_end = region.length - in_region;
                if region.fade_out > 0 && left_to_end <= region.fade_out {
                    g *= left_to_end as f32 / region.fade_out as f32;
                }
                let i = (t - start) as usize;
                let l = audio.left[src] * g * bl;
                let r = audio.right[src] * g * br;
                left[i] += l;
                right[i] += r;
                peak = peak.max(l.abs()).max(r.abs());
            }
        }
        if let Some(slot) = track_peaks.get_mut(ti) {
            *slot = peak;
        }
    }

    let mg = db_to_gain(session.master_gain_db);
    if mg != 1.0 {
        for s in left[..n].iter_mut().chain(right[..n].iter_mut()) {
            *s *= mg;
        }
    }
}

/// Which part of the mix to render offline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Master,
    /// One track alone, through its fader and pan but not the master fader.
    Track(Id),
}

/// Render `[start, end)` to two planar buffers.
pub fn render_range(snap: &MixSnapshot, target: Target, start: Frames, end: Frames) -> (Vec<f32>, Vec<f32>) {
    let solo_view;
    let snap = match target {
        Target::Master => snap,
        Target::Track(id) => {
            let mut s = snap.clone();
            s.session.tracks.retain(|t| t.id == id);
            for t in &mut s.session.tracks {
                t.mute = false;
                t.solo = false;
            }
            s.session.master_gain_db = 0.0;
            solo_view = s;
            &solo_view
        }
    };
    let total = end.saturating_sub(start) as usize;
    let mut left = vec![0.0; total];
    let mut right = vec![0.0; total];
    let mut peaks = vec![0.0; snap.session.tracks.len()];
    const BLOCK: usize = 4096;
    let mut at = 0;
    while at < total {
        let n = BLOCK.min(total - at);
        render_block(snap, start + at as Frames, &mut left[at..at + n], &mut right[at..at + n], &mut peaks);
        at += n;
    }
    (left, right)
}
