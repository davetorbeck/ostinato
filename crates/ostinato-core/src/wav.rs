//! A small WAV writer for exports: 16- or 24-bit PCM, or 32-bit float.

use std::io::{self, Write};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitDepth {
    Pcm16,
    Pcm24,
    Float32,
}

impl BitDepth {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "16" | "pcm16" => Some(Self::Pcm16),
            "24" | "pcm24" => Some(Self::Pcm24),
            "32f" | "32" | "float" | "float32" => Some(Self::Float32),
            _ => None,
        }
    }
}

pub fn write_stereo(path: &Path, left: &[f32], right: &[f32], rate: u32, depth: BitDepth) -> io::Result<()> {
    let frames = left.len().min(right.len());
    let (bytes, format): (u16, u16) = match depth {
        BitDepth::Pcm16 => (2, 1),
        BitDepth::Pcm24 => (3, 1),
        BitDepth::Float32 => (4, 3),
    };
    let block_align = 2 * bytes;
    let data_len = frames as u32 * block_align as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block_align as u32).to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&(bytes * 8).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        for s in [left[i], right[i]] {
            match depth {
                BitDepth::Pcm16 => {
                    out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
                }
                BitDepth::Pcm24 => {
                    let v = (s.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
                    out.extend_from_slice(&v.to_le_bytes()[..3]);
                }
                BitDepth::Float32 => out.extend_from_slice(&s.to_le_bytes()),
            }
        }
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::File::create(path)?.write_all(&out)
}
