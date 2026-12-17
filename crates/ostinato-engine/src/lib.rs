//! Realtime playback: plays the studio's newest mix snapshot on the default output device,
//! advances the shared playhead, and publishes meters. The audio callback never blocks or
//! allocates in steady state: it takes the snapshot with `try_lock` and mixes into buffers
//! sized up front.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ostinato_core::mix::{MixSnapshot, render_block};
use ostinato_core::model::Frames;
use ostinato_core::studio::MAX_METERED_TRACKS;
use ostinato_core::Studio;

const SCRATCH: usize = 8192;

pub struct Engine {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub device_name: String,
    pub device_rate: u32,
}

impl Engine {
    /// Open the default output device and start playing whatever the studio says.
    pub fn start(studio: Arc<Studio>) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let flag = stop.clone();
        // The stream lives on its own thread: cpal streams are not `Send` on every backend.
        let thread = std::thread::Builder::new()
            .name("ostinato-audio".into())
            .spawn(move || {
                let stream = match open(studio.clone()) {
                    Ok((stream, name, rate)) => {
                        let _ = ready_tx.send(Ok((name, rate)));
                        stream
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                studio.transport.device_running.store(true, Ordering::Relaxed);
                while !flag.load(Ordering::Relaxed) {
                    std::thread::park_timeout(std::time::Duration::from_millis(100));
                }
                drop(stream);
                studio.transport.device_running.store(false, Ordering::Relaxed);
            })
            .map_err(|e| e.to_string())?;
        let (device_name, device_rate) = ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self { stop, thread: Some(thread), device_name, device_rate })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

fn open(studio: Arc<Studio>) -> Result<(cpal::Stream, String, u32), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no audio output device")?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "Output".into());
    let want = studio.sample_rate();
    // Prefer f32 stereo at the session's rate; otherwise take the device default and convert.
    let config = device
        .supported_output_configs()
        .map_err(|e| e.to_string())?
        .filter(|c| c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2)
        .find_map(|c| c.try_with_sample_rate(want))
        .map(|c| c.config())
        .or_else(|| device.default_output_config().ok().map(|c| c.config()))
        .ok_or("the output device has no usable configuration")?;
    let rate = config.sample_rate;
    let channels = config.channels as usize;

    let mut player = Player::new(studio, rate);
    let stream = device
        .build_output_stream(
            config,
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| player.fill(out, channels),
            |e| eprintln!("ostinato: audio stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, name, rate))
}

/// The audio-thread side.
struct Player {
    studio: Arc<Studio>,
    snap: Arc<MixSnapshot>,
    device_rate: u32,
    left: Vec<f32>,
    right: Vec<f32>,
    peaks: Vec<f32>,
    /// Fractional playhead for rate conversion, and the value last written, to notice seeks.
    pos: f64,
    written: Frames,
}

impl Player {
    fn new(studio: Arc<Studio>, device_rate: u32) -> Self {
        let snap = studio.snapshot();
        Self {
            studio,
            snap,
            device_rate,
            left: vec![0.0; SCRATCH + 2],
            right: vec![0.0; SCRATCH + 2],
            peaks: vec![0.0; MAX_METERED_TRACKS],
            pos: 0.0,
            written: 0,
        }
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) {
        if let Some(s) = self.studio.try_snapshot() {
            self.snap = s;
        }
        let t = &self.studio.transport;
        let frames = out.len() / channels;
        if !t.playing() {
            out.fill(0.0);
            self.decay_meters();
            return;
        }
        let head = t.playhead();
        if head != self.written {
            self.pos = head as f64; // someone seeked
        }
        let session_rate = self.snap.session.sample_rate;
        let step = session_rate as f64 / self.device_rate as f64;
        let mut block_peaks = [0f32; 2];
        let mut track_max = [0f32; MAX_METERED_TRACKS];
        let mut done = 0;
        while done < frames {
            let mut n = (frames - done).min(((SCRATCH as f64 / step) as usize).max(1));
            let start = self.pos.floor() as Frames;
            // Stop exactly at the loop end so the wrap is sample-accurate.
            if let Some((a, b)) = self.snap.session.loop_range {
                if start >= b {
                    self.pos = a as f64;
                    continue;
                }
                let room = ((b as f64 - self.pos) / step).ceil().max(1.0) as usize;
                n = n.min(room);
            }
            let need = ((n as f64) * step).ceil() as usize + 2;
            render_block(&self.snap, start, &mut self.left[..need], &mut self.right[..need], &mut self.peaks);
            for (m, p) in track_max.iter_mut().zip(&self.peaks) {
                *m = m.max(*p);
            }
            for i in 0..n {
                let x = self.pos + i as f64 * step - start as f64;
                let j = x.floor() as usize;
                let f = (x - j as f64) as f32;
                let l = self.left[j] + (self.left[j + 1] - self.left[j]) * f;
                let r = self.right[j] + (self.right[j + 1] - self.right[j]) * f;
                block_peaks[0] = block_peaks[0].max(l.abs());
                block_peaks[1] = block_peaks[1].max(r.abs());
                let frame = &mut out[(done + i) * channels..(done + i + 1) * channels];
                frame[0] = l;
                frame[1] = r;
                for extra in frame.iter_mut().skip(2) {
                    *extra = 0.0;
                }
            }
            self.pos += n as f64 * step;
            done += n;
        }
        // Stop at the end of the session when not looping.
        let end = self.snap.session.length();
        if self.snap.session.loop_range.is_none() && self.pos as Frames >= end {
            t.playing.store(false, Ordering::Relaxed);
        }
        self.written = self.pos as Frames;
        t.playhead.store(self.written, Ordering::Relaxed);
        for (a, p) in t.master_peaks.iter().zip(block_peaks) {
            a.store(p.to_bits(), Ordering::Relaxed);
        }
        for (a, p) in t.track_peaks.iter().zip(track_max) {
            a.store(p.to_bits(), Ordering::Relaxed);
        }
    }

    fn decay_meters(&self) {
        let t = &self.studio.transport;
        for a in t.master_peaks.iter().chain(t.track_peaks.iter()) {
            a.store(0f32.to_bits(), Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ostinato_core::{Command, Origin};

    /// Needs an audio device; passes trivially on machines without one.
    #[test]
    fn the_playhead_advances_in_real_time() {
        let studio = Studio::new(48_000);
        let Ok(engine) = Engine::start(studio.clone()) else { return };
        assert!(studio.transport.device_running.load(Ordering::Relaxed));
        studio.apply(Command::Play, Origin::System).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        // An empty session stops at its end (0), so the playhead stays put; loop to keep going.
        studio.apply(Command::SetLoop { start: Some(0.0), end: Some(10.0) }, Origin::System).unwrap();
        studio.apply(Command::Play, Origin::System).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let secs = studio.playhead_seconds();
        assert!((0.3..0.8).contains(&secs), "about half a second played, got {secs} ({} Hz)", engine.device_rate);
        drop(engine);
        assert!(!studio.transport.device_running.load(Ordering::Relaxed));
    }
}
