//! Measurements an agent can act on: sample peak, RMS, integrated loudness (ITU-R BS.1770-4
//! with gating), and clipping.

use serde::Serialize;

use crate::model::gain_to_db;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Analysis {
    pub seconds: f64,
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    /// Integrated loudness in LUFS; `None` when everything is below the absolute gate.
    pub integrated_lufs: Option<f64>,
    /// Samples at or above full scale.
    pub clipped_samples: usize,
}

pub fn analyze(left: &[f32], right: &[f32], rate: u32) -> Analysis {
    let n = left.len().min(right.len());
    let mut peak = 0f32;
    let mut sum = 0f64;
    let mut clipped = 0;
    for i in 0..n {
        for s in [left[i], right[i]] {
            let a = s.abs();
            peak = peak.max(a);
            sum += (s as f64) * (s as f64);
            if a >= 1.0 {
                clipped += 1;
            }
        }
    }
    let rms = if n == 0 { 0.0 } else { (sum / (2 * n) as f64).sqrt() as f32 };
    Analysis {
        seconds: n as f64 / rate as f64,
        peak_dbfs: gain_to_db(peak),
        rms_dbfs: gain_to_db(rms),
        integrated_lufs: integrated_loudness(&left[..n], &right[..n], rate),
        clipped_samples: clipped,
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0], z: [0.0; 2] }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The BS.1770 K-weighting pre-filter (high shelf + high pass), designed for any sample rate.
fn k_weighting(rate: u32) -> [Biquad; 2] {
    let fs = rate as f64;
    let shelf = {
        let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
        let a = 10f64.powf(g / 40.0);
        let w0 = std::f64::consts::TAU * f0 / fs;
        let (c, alpha) = (w0.cos(), w0.sin() / (2.0 * q));
        let sa = 2.0 * a.sqrt() * alpha;
        Biquad::new(
            a * ((a + 1.0) + (a - 1.0) * c + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - sa),
            (a + 1.0) - (a - 1.0) * c + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - sa,
        )
    };
    let high_pass = {
        let (f0, q) = (38.13547087602444, 0.5003270373238773);
        let w0 = std::f64::consts::TAU * f0 / fs;
        let (c, alpha) = (w0.cos(), w0.sin() / (2.0 * q));
        Biquad::new((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    };
    [shelf, high_pass]
}

pub fn integrated_loudness(left: &[f32], right: &[f32], rate: u32) -> Option<f64> {
    let mut fl = k_weighting(rate);
    let mut fr = k_weighting(rate);
    let sq: Vec<f64> = left
        .iter()
        .zip(right)
        .map(|(&l, &r)| {
            let l = fl[0].run(l as f64);
            let l = fl[1].run(l);
            let r = fr[0].run(r as f64);
            let r = fr[1].run(r);
            l * l + r * r
        })
        .collect();
    // 400 ms blocks with 75 % overlap.
    let block = (0.4 * rate as f64) as usize;
    let hop = block / 4;
    if block == 0 || sq.len() < block {
        return None;
    }
    let mut blocks = Vec::new();
    let mut i = 0;
    while i + block <= sq.len() {
        blocks.push(sq[i..i + block].iter().sum::<f64>() / block as f64);
        i += hop;
    }
    let lufs = |z: f64| -0.691 + 10.0 * z.log10();
    let above: Vec<f64> = blocks.into_iter().filter(|&z| z > 0.0 && lufs(z) > -70.0).collect();
    if above.is_empty() {
        return None;
    }
    let relative = lufs(above.iter().sum::<f64>() / above.len() as f64) - 10.0;
    let gated: Vec<f64> = above.into_iter().filter(|&z| lufs(z) > relative).collect();
    if gated.is_empty() {
        return None;
    }
    Some(lufs(gated.iter().sum::<f64>() / gated.len() as f64))
}
