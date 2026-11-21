//! Musical key estimation: a 12-bin chroma histogram from FFT
//! magnitude spectra, correlated against the 24 rotated
//! Krumhansl–Kessler probe profiles.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use std::f32::consts::PI;

/// A key estimate for a clip of mono audio.
#[derive(Debug, Clone, Copy)]
pub struct Key {
    /// Pitch class of the tonic, 0–11 (0 = C, 9 = A).
    pub root: u8,
    /// `"major"` or `"minor"`.
    pub scale: &'static str,
    /// Pearson r of the winning profile against the chroma, −1..1.
    pub confidence: f64,
}

/// Krumhansl–Kessler major/minor probe tone profiles, indexed by
/// scale degree in semitones above the tonic.
const MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

/// Chroma only counts spectral content in this range, in Hz.
const F_LO: f64 = 50.0;
const F_HI: f64 = 5000.0;
/// Frames below this RMS are skipped (−60 dBFS).
const GATE_DB: f64 = -60.0;

/// Pearson r between two 12-bin vectors (0 on a degenerate input).
fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        let (x, y) = (a[i] - ma, b[i] - mb);
        num += x * y;
        da += x * x;
        db += y * y;
    }
    if da <= 0.0 || db <= 0.0 {
        return 0.0;
    }
    num / (da * db).sqrt()
}

/// Key estimate of mono `x` at `rate` Hz, or `None` on silence,
/// tiny or non-finite input, or `rate == 0`. A Hann-windowed ~85 ms
/// STFT (4096 at 48 kHz, hopped by window/4) accumulates a 12-bin
/// chroma histogram — each 50–5000 Hz bin adds its magnitude to the
/// pitch class of its center frequency (bins near a note boundary
/// land wherever they round). Only frames above −60 dBFS count.
/// The chroma is Pearson-correlated with all 24 rotations of the
/// Krumhansl–Kessler major and minor profiles; the winner's `root`
/// (0 = C … 9 = A), `scale` and correlation `confidence` are
/// returned.
///
/// Example: `key(&x, 48000)` on a C major chord → `root = 0,
/// scale = "major"`.
pub fn key(x: &[f32], rate: u32) -> Option<Key> {
    if rate == 0 || x.is_empty() {
        return None;
    }
    let win = (rate as usize * 4096 / 48000).max(256).next_power_of_two();
    let hop = (win / 4).max(1);
    if x.len() < win {
        return None;
    }
    let rate_f = f64::from(rate);
    let fft = FftPlanner::new().plan_fft_forward(win);
    let hann: Vec<f32> = (0..win)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (win - 1) as f32).cos())
        .collect();
    let gate = {
        let g = 10f64.powf(GATE_DB / 20.0);
        g * g
    };
    let half = win / 2 + 1;
    let mut chroma = [0.0f64; 12];
    let mut buf = vec![Complex32::ZERO; win];
    let mut mags = vec![0.0f32; half];
    let mut s = 0usize;
    while s + win <= x.len() {
        let mut sum = 0.0f64;
        for (i, b) in buf.iter_mut().enumerate() {
            let v = x[s + i];
            let v = if v.is_finite() { v } else { 0.0 };
            sum += f64::from(v) * f64::from(v);
            *b = Complex32::new(v * hann[i], 0.0);
        }
        if sum / win as f64 > gate {
            fft.process(&mut buf);
            for (m, c) in mags.iter_mut().zip(buf.iter().take(half)) {
                *m = c.norm();
            }
            let mmax = mags.iter().fold(0.0f32, |a, &v| a.max(v));
            // Chroma from spectral peaks only: at 48 kHz a 4096 bin
            // is ~12 Hz wide — more than a semitone below ~140 Hz —
            // so raw bin centers land on the wrong pitch class.
            // Each local maximum's frequency is parabolic-
            // interpolated instead, which nails a partial's true
            // pitch class; peaks under −26 dB of the frame maximum
            // are dropped as sidelobe/noise bumps.
            for i in 1..half - 1 {
                if mags[i] > mags[i - 1] && mags[i] >= mags[i + 1] && mags[i] > 0.05 * mmax {
                    let (a, b, c) = (
                        f64::from(mags[i - 1]),
                        f64::from(mags[i]),
                        f64::from(mags[i + 1]),
                    );
                    let den = a - 2.0 * b + c;
                    let mut bi = i as f64;
                    if den < 0.0 {
                        bi += (0.5 * (a - c) / den).clamp(-1.0, 1.0);
                    }
                    let f = bi * rate_f / win as f64;
                    if (F_LO..=F_HI).contains(&f) {
                        let midi = 69.0 + 12.0 * (f / 440.0).log2();
                        let pc = ((midi.round() as i32) % 12 + 12) % 12;
                        chroma[pc as usize] += f64::from(mags[i]);
                    }
                }
            }
        }
        s += hop;
    }
    if chroma.iter().sum::<f64>() <= 0.0 {
        return None;
    }

    // Best Pearson r over every (root, profile) rotation. Chroma
    // pitch class c is scale degree (c − root) mod 12.
    let mut best: Option<Key> = None;
    for root in 0..12usize {
        for (profile, name) in [(MAJOR, "major"), (MINOR, "minor")] {
            let mut rot = [0.0f64; 12];
            for (c, slot) in rot.iter_mut().enumerate() {
                *slot = profile[(c + 12 - root) % 12];
            }
            let r = pearson(&chroma, &rot);
            if best.is_none_or(|k| r > k.confidence) {
                best = Some(Key {
                    root: root as u8,
                    scale: name,
                    confidence: r,
                });
            }
        }
    }
    best
}
