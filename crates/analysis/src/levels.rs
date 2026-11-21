//! Simple level measurements: peak, RMS, waveform peaks, duration.

use crate::DB_FLOOR;

/// Peak level of `x` in dBFS: `20·log10(max |x|)` over finite
/// samples. Returns [`DB_FLOOR`] for empty or all-zero input.
/// Non-finite samples count as 0. Example: a sine of amplitude 0.5
/// reads −6.02 dBFS.
pub fn peak_db(x: &[f32]) -> f32 {
    let mut peak = 0.0f32;
    for &s in x {
        if s.is_finite() {
            peak = peak.max(s.abs());
        }
    }
    if peak > 0.0 {
        20.0 * peak.log10()
    } else {
        DB_FLOOR
    }
}

/// RMS level of `x` in dBFS: `10·log10(mean x²)` — a full-scale sine
/// reads −3.01 dB. Returns [`DB_FLOOR`] for empty or silent input.
/// Non-finite samples count as 0.
pub fn rms_db(x: &[f32]) -> f32 {
    if x.is_empty() {
        return DB_FLOOR;
    }
    let mut sum = 0.0f64;
    for &s in x {
        if s.is_finite() {
            let s = f64::from(s);
            sum += s * s;
        }
    }
    let ms = sum / x.len() as f64;
    if ms > 0.0 {
        (10.0 * ms.log10()) as f32
    } else {
        DB_FLOOR
    }
}

/// Waveform peaks: `buckets` `(min, max)` pairs over equal slices of
/// `x`, the same shape the core `audio_peaks` query draws. Pairs are
/// seeded with 0 so the waveform touches the baseline; buckets past
/// the end of a short input — or buckets of an empty input — come out
/// `(0, 0)`. `buckets == 0` returns an empty vec. Non-finite samples
/// count as 0.
pub fn peaks(x: &[f32], buckets: usize) -> Vec<(f32, f32)> {
    if buckets == 0 {
        return Vec::new();
    }
    (0..buckets)
        .map(|i| {
            let lo = i * x.len() / buckets;
            let hi = (i + 1) * x.len() / buckets;
            let (mut mn, mut mx) = (0.0f32, 0.0f32);
            for &s in &x[lo..hi] {
                let s = if s.is_finite() { s } else { 0.0 };
                mn = mn.min(s);
                mx = mx.max(s);
            }
            (mn, mx)
        })
        .collect()
}

/// Duration of `len` samples at `rate` Hz, in seconds. `rate == 0`
/// returns 0.0.
pub fn duration(len: usize, rate: u32) -> f64 {
    if rate == 0 {
        0.0
    } else {
        len as f64 / f64::from(rate)
    }
}
