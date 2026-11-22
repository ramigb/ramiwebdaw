//! Onset detection by half-wave-rectified log-magnitude spectral
//! flux, plus the flux envelope [`crate::bpm`] uses as a tempo curve.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use std::f32::consts::PI;

/// STFT geometry shared by [`onset_strength`] and [`onsets`]: a Hann
/// window of ~21 ms (1024 samples at 48 kHz, scaled by `rate` and
/// rounded up to a power of two) hopped by window/8 (~2.7 ms).
fn frame_geom(rate: u32) -> (usize, usize) {
    let win = (rate as usize * 1024 / 48000).max(64).next_power_of_two();
    (win, (win / 8).max(1))
}

/// Onset-strength envelope of mono `x` at `rate` Hz: half-wave
/// rectified spectral flux over `ln(1 + 1000·|X|)` magnitudes — one
/// value per STFT frame. Returns `(envelope, hop_seconds)` where
/// `envelope[i]` is the flux arriving in frame `i` (~2.7 ms per frame
/// at 48 kHz) and `envelope[0]` is 0 by definition. The envelope is
/// empty for empty input or `rate == 0`. Non-finite samples count as
/// 0.
///
/// Example: `let (env, hop) = onset_strength(&x, 48000)` — the flux
/// near 1 s sits at `env[(1.0 / hop) as usize]`.
pub fn onset_strength(x: &[f32], rate: u32) -> (Vec<f32>, f64) {
    if x.is_empty() || rate == 0 {
        return (Vec::new(), 0.0);
    }
    let (win, hop) = frame_geom(rate);
    let hop_sec = hop as f64 / f64::from(rate);
    let fft = FftPlanner::new().plan_fft_forward(win);
    let hann: Vec<f32> = (0..win)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (win - 1) as f32).cos())
        .collect();
    let half = win / 2 + 1;
    let n_frames = x.len().saturating_sub(win) / hop + 1;
    let mut buf = vec![Complex32::ZERO; win];
    let mut prev = vec![0.0f32; half];
    let mut env = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let s = f * hop;
        for (i, b) in buf.iter_mut().enumerate() {
            let v = x.get(s + i).copied().unwrap_or(0.0);
            *b = Complex32::new(if v.is_finite() { v } else { 0.0 } * hann[i], 0.0);
        }
        fft.process(&mut buf);
        let mut cur = vec![0.0f32; half];
        for (c, b) in cur.iter_mut().zip(buf.iter().take(half)) {
            *c = (1.0 + 1000.0 * b.norm()).ln();
        }
        let mut flux = 0.0f32;
        if f > 0 {
            for (c, &p) in cur.iter().zip(prev.iter()) {
                let d = c - p;
                if d > 0.0 {
                    flux += d;
                }
            }
        }
        env.push(flux);
        prev = cur;
    }
    (env, hop_sec)
}

/// Every frame of `env` that qualifies as an onset *candidate* at
/// `sensitivity`: local maxima over a moving-median + scaled-mean
/// threshold, with no minimum-gap rule — dedup is left to callers
/// ([`flux_peaks`] keeps the first of a cluster, [`onsets`] merges
/// clusters by energy).
fn flux_candidates(env: &[f32], hop_sec: f64, sensitivity: f32) -> Vec<usize> {
    if env.len() < 3 || hop_sec <= 0.0 {
        return Vec::new();
    }
    let s = f64::from(sensitivity).clamp(0.0, 1.0);
    let w = (0.1 / hop_sec) as usize; // ±100 ms adaptive window
    let med = moving_median(env, w);
    // The noise/steady-state flux is tightly bounded near its median
    // while real onsets sit orders of magnitude above it, so the
    // threshold is the local median plus a margin scaled by the
    // global median — at sensitivity 0.5, ~2× the typical flux level.
    let g_med = {
        let mut srt = env.to_vec();
        srt.sort_by(f32::total_cmp);
        f64::from(srt[srt.len() / 2])
    };
    let delta = (4.0 * (1.0 - s) * g_med) as f32 + f32::EPSILON;
    let mut cands = Vec::new();
    for n in 1..env.len() - 1 {
        if env[n] > med[n] + delta && env[n] >= env[n - 1] && env[n] > env[n + 1] {
            cands.push(n);
        }
    }
    cands
}

/// Frames of `env` that qualify as onsets at `sensitivity`: candidate
/// peaks (see [`flux_candidates`]) at least ~30 ms apart — the first
/// peak of a cluster wins. `hop_sec` comes from [`onset_strength`].
pub(crate) fn flux_peaks(env: &[f32], hop_sec: f64, sensitivity: f32) -> Vec<usize> {
    let min_gap = (0.03 / hop_sec).ceil() as usize; // ~30 ms
    let mut peaks = Vec::new();
    let mut last = 0usize;
    for n in flux_candidates(env, hop_sec, sensitivity) {
        if peaks.is_empty() || n - last >= min_gap {
            peaks.push(n);
            last = n;
        }
    }
    peaks
}

/// Onset times of mono `x` at `rate` Hz, in **seconds**, ascending.
/// Spectral-flux peaks are backtracked to the sample-resolution
/// energy rise, so each reported time is the transient start — good
/// to ~±5 ms on percussive material. Peaks closer than ~30 ms merge
/// into one onset: the earliest stands, unless a later peak's local
/// energy is ≥ ~12 dB above it, so faint stem pre-echo or bleed just
/// ahead of a real hit yields while a hit's own body never displaces
/// its attack. `sensitivity` in `0..=1` scales the adaptive
/// threshold: `1.0` accepts faint onsets, `0.0` keeps only the
/// strongest (clamped). Empty input or `rate == 0` returns an empty
/// vec. Non-finite samples count as 0.
///
/// Example: `onsets(&x, 48000, 0.5)` → `[0.4993, 1.1127, …]`.
pub fn onsets(x: &[f32], rate: u32, sensitivity: f32) -> Vec<f64> {
    let (env, hop_sec) = onset_strength(x, rate);
    if env.is_empty() || rate == 0 {
        return Vec::new();
    }
    let (win, hop) = frame_geom(rate);
    let peaks = merge_onset_peaks(x, rate, &env, hop_sec, sensitivity, hop);
    refine(x, rate, &peaks, win, hop)
}

/// Flux-peak frames for [`onsets`]: like [`flux_peaks`] but the ~30 ms
/// merge is decided by **energy**, not arrival order. Candidates
/// closer than the gap form a cluster; the earliest kept candidate is
/// replaced by a later one only when the later one's energy is ≥
/// `GAP_REPL` louder (4× RMS ≈ +12 dB).
///
/// Each candidate's energy is the block-RMS peak over the span it
/// would *represent* if kept: from its own frame until the next
/// candidate's frame (never past it), capped at one min-gap. A faint
/// pre-echo candidate's span ends where the real hit's flux starts,
/// so it cannot borrow the hit's energy; and when a hit's own flux is
/// masked by the pre-echo (no candidate on the attack), the last
/// pre-echo candidate's span legitimately reaches the hit's energy
/// and wins the cluster, so [`refine`] anchors on the real hit.
fn merge_onset_peaks(
    x: &[f32],
    rate: u32,
    env: &[f32],
    hop_sec: f64,
    sensitivity: f32,
    hop: usize,
) -> Vec<usize> {
    let cands = flux_candidates(env, hop_sec, sensitivity);
    if cands.len() < 2 {
        return cands;
    }
    let min_gap = (0.03 / hop_sec).ceil() as usize; // ~30 ms
    let bs = (rate as usize / 1500).max(1);
    let rms = block_rms(x, bs);
    let ahead = min_gap * hop;
    let energy = |i: usize| -> f64 {
        let s0 = cands[i] * hop;
        let mut s1 = (s0 + ahead).min(x.len());
        if let Some(&nf) = cands.get(i + 1) {
            s1 = s1.min(nf * hop);
        }
        let b0 = s0 / bs;
        let b1 = (s1.max(s0 + 1) - 1) / bs;
        rms.get(b0..=b1)
            .map(|w| w.iter().fold(0.0f64, |a, &v| a.max(v)))
            .unwrap_or(0.0)
    };
    /// RMS ratio (≈ +12 dB) at which an in-gap candidate replaces the
    /// kept one: a −20 dB pre-echo yields, a hit's own body does not.
    const GAP_REPL: f64 = 4.0;
    let mut kept: Vec<(usize, f64)> = Vec::with_capacity(cands.len());
    for (i, &n) in cands.iter().enumerate() {
        let e = energy(i);
        match kept.last_mut() {
            Some((lf, le)) if n - *lf < min_gap => {
                if e >= GAP_REPL * *le {
                    *lf = n;
                    *le = e;
                }
            }
            _ => kept.push((n, e)),
        }
    }
    kept.into_iter().map(|(f, _)| f).collect()
}

/// Backtrack each flux-peak frame to the energy rise at sample
/// resolution: a ~0.7 ms block-RMS in the frame's own window plus a
/// hop of slack, peak → 5%-of-rise crossing scanned left.
fn refine(x: &[f32], rate: u32, peaks: &[usize], win: usize, hop: usize) -> Vec<f64> {
    let bs = (rate as usize / 1500).max(1);
    let rms = block_rms(x, bs);
    let rate = f64::from(rate);
    peaks
        .iter()
        .map(|&f| {
            let s = f * hop;
            let b0 = s.saturating_sub(hop) / bs;
            let b1 = ((s + win + hop) / bs).min(rms.len().saturating_sub(1));
            if b0 >= b1 || rms.is_empty() {
                return s as f64 / rate;
            }
            let mut p = b0;
            for b in b0..=b1 {
                if rms[b] > rms[p] {
                    p = b;
                }
            }
            let base = rms[b0..=p].iter().fold(f64::INFINITY, |a, &v| a.min(v));
            let thr = base + 0.05 * (rms[p] - base);
            let mut q = p;
            let q_lo = p.saturating_sub(win / bs + 1);
            while q > q_lo && rms[q] > thr {
                q -= 1;
            }
            (q * bs) as f64 / rate
        })
        .collect()
}

/// RMS of `x` in non-overlapping blocks of `bs` samples.
fn block_rms(x: &[f32], bs: usize) -> Vec<f64> {
    x.chunks(bs)
        .map(|c| {
            let mut sum = 0.0f64;
            for &v in c {
                if v.is_finite() {
                    let v = f64::from(v);
                    sum += v * v;
                }
            }
            (sum / c.len() as f64).sqrt()
        })
        .collect()
}

/// Median of `env` over a ±`w`-frame window at every frame.
fn moving_median(env: &[f32], w: usize) -> Vec<f32> {
    let mut buf = Vec::with_capacity(2 * w + 1);
    (0..env.len())
        .map(|n| {
            buf.clear();
            buf.extend_from_slice(&env[n.saturating_sub(w)..(n + w + 1).min(env.len())]);
            buf.sort_by(f32::total_cmp);
            buf[buf.len() / 2]
        })
        .collect()
}
