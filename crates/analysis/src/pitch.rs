//! F0 estimation with the YIN algorithm (de Cheveigné & Kawahara):
//! a cumulative-mean-normalized difference function per frame, an
//! absolute threshold pick, and parabolic interpolation for
//! sub-sample period precision.

/// A pitch estimate for a clip of mono audio.
#[derive(Debug, Clone, Copy)]
pub struct Pitch {
    /// Estimated fundamental frequency in Hz.
    pub hz: f64,
    /// Fractional MIDI note number (69.0 = A4 = 440 Hz).
    pub midi: f64,
    /// Nearest MIDI note number, 0–127.
    pub note: u8,
    /// Detune from `note` in cents, −50..50.
    pub cents: f64,
    /// 0..1 — `1 −` the YIN d′ value at the picked frame dip.
    pub confidence: f64,
}

/// Search range for the fundamental, in Hz.
const F0_LO: f64 = 40.0;
const F0_HI: f64 = 2000.0;
/// YIN absolute threshold on the normalized difference d′.
const THRESHOLD: f64 = 0.15;
/// Frames below this RMS are unvoiced (−50 dBFS).
const GATE_DB: f64 = -50.0;
/// Fewer voiced frames than this is treated as noise, not pitch.
const MIN_VOICED: usize = 3;

/// Frame geometry: a ~43 ms window (2048 at 48 kHz, scaled by
/// `rate`, at least `tau_max + 16`), hopped by window/4 (~10.7 ms).
fn geom(rate: u32) -> (usize, usize, usize) {
    let tau_max = (f64::from(rate) / F0_LO) as usize;
    let win = (rate as usize * 2048 / 48000).max(tau_max + 16);
    (win, (win / 4).max(1), tau_max)
}

/// YIN difference → threshold pick on one windowed frame.
/// `frame` is `w + tau_max` samples. Returns `(tau, d′_min)` in
/// samples, `tau` parabolic-interpolated, or `None` when no dip
/// falls below [`THRESHOLD`].
fn yin_pick(frame: &[f32], tau_min: usize, tau_max: usize, w: usize) -> Option<(f64, f64)> {
    // d(tau) = sum_{j<w} (x[j] − x[j+tau])²
    let mut d = vec![0.0f64; tau_max + 2];
    for (tau, slot) in d.iter_mut().enumerate().take(tau_max + 1).skip(1) {
        let mut s = 0.0f64;
        for j in 0..w {
            let v = f64::from(frame[j]) - f64::from(frame[j + tau]);
            s += v * v;
        }
        *slot = s;
    }
    // Cumulative mean normalized difference d′(tau) = d(tau) /
    // ((1/tau) · Σ_{j≤tau} d(j)); d′(0) = 1 by convention.
    let mut dp = vec![1.0f64; tau_max + 2];
    let mut run = 0.0f64;
    for tau in 1..=tau_max {
        run += d[tau];
        if run > 0.0 {
            dp[tau] = d[tau] * tau as f64 / run;
        }
    }
    // Absolute threshold: first tau whose d′ dips below THRESHOLD,
    // then walk down to the local minimum of that dip.
    let mut tau = tau_min;
    while tau <= tau_max {
        if dp[tau] < THRESHOLD {
            while tau < tau_max && dp[tau + 1] < dp[tau] {
                tau += 1;
            }
            break;
        }
        tau += 1;
    }
    if tau > tau_max {
        return None;
    }
    // Parabolic interpolation of d′ around the dip for sub-sample
    // period precision.
    let mut tf = tau as f64;
    if tau > 1 && tau < tau_max {
        let (a, b, c) = (dp[tau - 1], dp[tau], dp[tau + 1]);
        let den = a - 2.0 * b + c;
        if den > 0.0 {
            tf += (0.5 * (a - c) / den).clamp(-1.0, 1.0);
        }
    }
    Some((tf, dp[tau]))
}

/// `(time_seconds, hz, confidence)` per voiced frame.
fn voiced_track(x: &[f32], rate: u32) -> Vec<(f64, f64, f64)> {
    if rate == 0 || x.is_empty() {
        return Vec::new();
    }
    let rate_f = f64::from(rate);
    let (win, hop, tau_max) = geom(rate);
    let tau_min = ((rate_f / F0_HI) as usize).max(2);
    let w = win - tau_max;
    if x.len() < win || tau_max <= tau_min {
        return Vec::new();
    }
    let gate = 10f64.powf(GATE_DB / 20.0);
    let mut frame = vec![0.0f32; win];
    let mut out = Vec::new();
    let mut s = 0usize;
    while s + win <= x.len() {
        let mut sum = 0.0f64;
        for (i, f) in frame.iter_mut().enumerate() {
            let v = x[s + i];
            *f = if v.is_finite() { v } else { 0.0 };
            let v = f64::from(*f);
            sum += v * v;
        }
        if (sum / win as f64).sqrt() > gate {
            if let Some((tf, dmin)) = yin_pick(&frame, tau_min, tau_max, w) {
                let hz = rate_f / tf;
                if hz.is_finite() && hz > 0.0 {
                    let t = (s + win / 2) as f64 / rate_f;
                    out.push((t, hz, (1.0 - dmin).clamp(0.0, 1.0)));
                }
            }
        }
        s += hop;
    }
    out
}

/// Voiced-frame pitch track of mono `x` at `rate` Hz:
/// `(time_seconds, hz)` for every frame where YIN found a period
/// below its threshold and the frame RMS is above −50 dBFS. Empty
/// for silence, noise, tiny or non-finite input, or `rate == 0`.
///
/// Example: `pitch_track(&x, 48000)` → `[(0.021, 439.98), …]`.
pub fn pitch_track(x: &[f32], rate: u32) -> Vec<(f64, f64)> {
    voiced_track(x, rate)
        .into_iter()
        .map(|(t, hz, _)| (t, hz))
        .collect()
}

/// Median-pitch estimate of mono `x` at `rate` Hz, or `None` when
/// fewer than ~3 voiced frames are found (silence, noise, tiny or
/// non-finite input). YIN runs per ~43 ms frame hopped by ~10.7 ms;
/// `hz` is the median f0 over voiced frames, `midi` the fractional
/// MIDI number (69.0 = 440 Hz), `note` the rounded MIDI number,
/// `cents` the signed detune from `note` (−50..50), `confidence`
/// `1 − d′` at the median frame. Good to ~±10 cents on a steady
/// tone.
///
/// Example: `pitch(&x, 48000)` on an A4 sine → `hz ≈ 440.0,
/// note = 69, cents ≈ 0`.
pub fn pitch(x: &[f32], rate: u32) -> Option<Pitch> {
    let mut tr = voiced_track(x, rate);
    if tr.len() < MIN_VOICED {
        return None;
    }
    tr.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (hz, conf) = {
        let mid = tr[tr.len() / 2];
        (mid.1, mid.2)
    };
    let midi = 69.0 + 12.0 * (hz / 440.0).log2();
    if !midi.is_finite() {
        return None;
    }
    let note = midi.round().clamp(0.0, 127.0) as u8;
    let cents = (100.0 * (midi - f64::from(note))).clamp(-50.0, 50.0);
    Some(Pitch {
        hz,
        midi,
        note,
        cents,
        confidence: conf,
    })
}
