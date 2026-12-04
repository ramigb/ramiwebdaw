//! Tempo estimation by autocorrelation of the spectral-flux onset
//! envelope.

use crate::onsets::{flux_peaks, onset_strength};

/// Estimated tempo of mono `x` at `rate` Hz, in **BPM**, or `None`
/// when there is nothing to measure: under ~4 s of audio, silence,
/// or no detectable onsets. The onset-strength envelope
/// ([`crate::onset_strength`]) is lightly smoothed, mean-removed and
/// autocorrelated over 60–200 BPM; the peak is picked with harmonic
/// reinforcement and a mild prior preferring 80–160 BPM, then
/// parabolic-interpolated for sub-frame precision — typically ±1 BPM
/// on a steady click track. Non-finite samples count as 0.
///
/// Example: `bpm(&x, 48000)` → `Some(120.2)`.
pub fn bpm(x: &[f32], rate: u32) -> Option<f32> {
    if rate == 0 || x.len() < 4 * rate as usize {
        return None;
    }
    let (env, hop_sec) = onset_strength(x, rate);
    if flux_peaks(&env, hop_sec, 0.5).is_empty() {
        return None;
    }

    // Blur ~±4 ms so one-frame click spikes interpolate smoothly.
    let e = gaussian_blur(&env, 1.5);
    let n = e.len();
    let lag_min = (0.3 / hop_sec).ceil() as usize; // 200 BPM
    let lag_max = (1.0 / hop_sec).floor() as usize; // 60 BPM
    if lag_max <= lag_min || lag_max >= n {
        return None;
    }
    let hi = (3 * lag_max + 1).min(n - 1);
    let mut ac = vec![0.0f64; hi + 1];
    for (lag, slot) in ac.iter_mut().enumerate().skip(1) {
        let mut sum = 0.0f64;
        for i in 0..n - lag {
            sum += f64::from(e[i]) * f64::from(e[i + lag]);
        }
        // Unbiased mean autocorrelation so lower BPMs (longer lags with
        // fewer overlapping frames) are not systematically penalized
        // relative to double-tempo lags on short clips.
        *slot = sum / (n - lag) as f64;
    }

    // Harmonic-reinforced score with a log-normal prior around
    // 125 BPM — keeps uniform click trains in the standard 65–190 BPM
    // range while letting half-tempo grooves win below via the
    // sub-harmonic check when alternating beats are stronger.
    let score = |lag: usize| {
        let mut s = ac[lag];
        if 2 * lag <= hi {
            s += 0.5 * ac[2 * lag];
        }
        if 3 * lag <= hi {
            s += 0.25 * ac[3 * lag];
        }
        let z = (60.0 / (lag as f64 * hop_sec) / 125.0).log2() / 0.9;
        s * (-0.5 * z * z).exp()
    };
    let mut best = lag_min;
    for lag in lag_min..=lag_max {
        if score(lag) > score(best) {
            best = lag;
        }
    }
    if score(best) <= 0.0 {
        return None;
    }

    // Octave disambiguation: if the winning lag's double (half-tempo,
    // still within 60–200 BPM) has a meaningfully stronger raw
    // autocorrelation peak, the faster lag was locking onto eighth-note
    // subdivisions (e.g. hi-hats on a 75 BPM groove reading as 150 BPM)
    // rather than the primary beat period.
    let dbl = 2 * best;
    if dbl <= lag_max && ac[best] > 0.0 {
        let lo = dbl.saturating_sub(1).max(lag_min);
        let hi_dbl = (dbl + 1).min(lag_max);
        let best_dbl = (lo..=hi_dbl)
            .max_by(|&a, &b| ac[a].total_cmp(&ac[b]))
            .unwrap_or(dbl);
        if ac[best_dbl] > ac[best] * 1.12 {
            best = best_dbl;
        }
    }

    // Parabolic interpolation on the raw autocorrelation around the
    // winning lag, for sub-frame period precision.
    let mut lag_f = best as f64;
    if best > lag_min && best < lag_max {
        let (ym, y0, yp) = (ac[best - 1], ac[best], ac[best + 1]);
        let d = ym - 2.0 * y0 + yp;
        if d < 0.0 {
            lag_f += (0.5 * (ym - yp) / d).clamp(-1.0, 1.0);
        }
    }
    let out = 60.0 / (lag_f * hop_sec);
    if out.is_finite() && out > 0.0 {
        Some(out as f32)
    } else {
        None
    }
}

/// Gaussian blur of `env` with the given `sigma` in frames.
fn gaussian_blur(env: &[f32], sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as usize;
    let k: Vec<f64> = (0..=r)
        .map(|i| (-0.5 * (i * i) as f64 / f64::from(sigma).powi(2)).exp())
        .collect();
    let norm = k[0] + 2.0 * k[1..].iter().sum::<f64>();
    let mean = env.iter().map(|&v| f64::from(v)).sum::<f64>() / env.len() as f64;
    (0..env.len())
        .map(|n| {
            let mut acc = k[0] * (f64::from(env[n]) - mean);
            for i in 1..=r {
                if n >= i {
                    acc += k[i] * (f64::from(env[n - i]) - mean);
                }
                if n + i < env.len() {
                    acc += k[i] * (f64::from(env[n + i]) - mean);
                }
            }
            (acc / norm) as f32
        })
        .collect()
}
