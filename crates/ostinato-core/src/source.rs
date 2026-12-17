//! Decoded audio: stereo, planar `f32` at the session's sample rate, with waveform peaks.

/// File extensions the decoder reads.
pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "wave", "aif", "aiff", "aifc", "flac", "mp3", "ogg", "oga", "opus", "m4a", "mp4", "aac"];

pub fn is_audio(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

use std::path::Path;

/// One waveform peak bucket covers this many frames.
pub const PEAK_BUCKET: usize = 256;

#[derive(Debug)]
pub struct AudioData {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// Min and max of the mono mix per [`PEAK_BUCKET`] frames, for drawing waveforms.
    pub peaks: Vec<(f32, f32)>,
    pub file_channels: u16,
    pub file_sample_rate: u32,
}

impl AudioData {
    pub fn frames(&self) -> usize {
        self.left.len()
    }

    /// Decode any format Rune's decoder reads (WAV, AIFF, FLAC, MP3, Ogg Vorbis/Opus, M4A/AAC)
    /// and convert it to stereo at `sample_rate`.
    pub fn load(path: &Path, sample_rate: u32) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let decoded = rune_audio::decode(&bytes)
            .map_err(|e| format!("cannot decode {}: {e:?}", path.display()))?;
        let channels = decoded.info.channels.max(1) as usize;
        Ok(Self::from_interleaved(&decoded.samples, channels, decoded.info.sample_rate, sample_rate))
    }

    pub fn from_interleaved(samples: &[f32], channels: usize, file_rate: u32, rate: u32) -> Self {
        let frames = samples.len() / channels;
        let mut left = Vec::with_capacity(frames);
        let mut right = Vec::with_capacity(frames);
        for f in samples.chunks_exact(channels) {
            left.push(f[0]);
            right.push(if channels > 1 { f[1] } else { f[0] });
        }
        if file_rate != rate && file_rate > 0 {
            left = resample(&left, file_rate, rate);
            right = resample(&right, file_rate, rate);
        }
        let peaks = compute_peaks(&left, &right);
        Self { left, right, peaks, file_channels: channels as u16, file_sample_rate: file_rate }
    }
}

/// Linear-interpolation sample-rate conversion. Good enough for previews; a windowed-sinc
/// converter is on the roadmap.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    let ratio = from as f64 / to as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let j = pos.floor() as usize;
            let frac = (pos - j as f64) as f32;
            let a = input[j.min(input.len() - 1)];
            let b = input[(j + 1).min(input.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

fn compute_peaks(left: &[f32], right: &[f32]) -> Vec<(f32, f32)> {
    left.chunks(PEAK_BUCKET)
        .zip(right.chunks(PEAK_BUCKET))
        .map(|(l, r)| {
            l.iter().zip(r).fold((0f32, 0f32), |(lo, hi), (a, b)| {
                let m = (a + b) * 0.5;
                (lo.min(m), hi.max(m))
            })
        })
        .collect()
}
