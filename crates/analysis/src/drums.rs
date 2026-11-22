//! Beatbox hit labeling: [`label_hits`] finds the hits of a mono take
//! with [`crate::onsets`] and labels each one kick / snare / hat with
//! the pure-DSP spectral classifier [`classify_hit`]. The [`fixture`]
//! module synthesizes a deterministic mouth-beatbox take shared by the
//! rdaw-ml and rdaw-headless tests.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use std::f64::consts::PI;

use crate::onsets;

/// Which drum a beatboxed hit imitates — the same three pad families
/// as `rdaw_core::capture::BeatLabel`, duplicated here so rdaw-ml and
/// rdaw-headless can label hits without depending on rdaw-core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrumClass {
    /// Kick drum — the low "b/boom".
    Kick,
    /// Snare drum — the mid-band "pf/k".
    Snare,
    /// Hi-hat — the bright "ts" tick.
    Hat,
}

/// Class of last resort: returned for degenerate input — empty input,
/// `rate == 0`, a non-finite or out-of-buffer `onset_sec`, a window
/// shorter than ~1.5 ms, or a window with no measurable energy. Hat is
/// the most frequent class in a typical groove and the safest guess
/// for a quiet unreadable tick.
const FALLBACK: DrumClass = DrumClass::Hat;

/// Analysis window after the onset, in seconds.
const WIN_SEC: f64 = 0.075;

/// Spectral features over the ~75 ms window starting at the onset.
struct HitFeatures {
    /// Energy below 150 Hz over total (DC excluded) — a pitch-dropped
    /// "boom" scores ~0.8+, band noise ~0.1.
    low_ratio: f64,
    /// Energy above 5 kHz over total — a high-passed "ts" scores
    /// ~0.8+, a 1–5 kHz snare band ~0.1–0.2.
    high_ratio: f64,
    /// Power-weighted mean frequency in Hz.
    centroid: f64,
    /// Sign changes per sample (~0.004 for a kick sine, ~0.15 for a
    /// 1–5 kHz noise band, ~0.6 for >6 kHz noise).
    zcr: f64,
    /// RMS of the last 20 ms over RMS of the first 20 ms of the
    /// window — near 0 for a 50 ms hat, ~0.2–0.4 for longer bodies.
    decay: f64,
}

/// Labels the hit starting at `onset_sec` in mono `x` at `rate` Hz.
///
/// Features are measured over the ~75 ms window after the onset
/// (whatever remains of the buffer, ≥ ~1.5 ms): low-band energy ratio
/// below 150 Hz, high-band ratio above 5 kHz, spectral centroid,
/// zero-crossing rate and decay. Thresholds, in order:
///
/// - `high_ratio ≥ 0.45` → [`DrumClass::Hat`] (a "ts" is a short
///   high-passed burst; nearly all its energy is above 5 kHz)
/// - `low_ratio ≥ 0.35` → [`DrumClass::Kick`] (a "boom" is a
///   pitch-dropping sine under ~150 Hz; its click is too brief to
///   move the band energies)
/// - `centroid ≥ 5 kHz` or `zcr ≥ 0.30` → [`DrumClass::Hat`] (a
///   snare's 1–5 kHz band tops out near a ~3 kHz centroid / ~0.15 ZCR)
/// - `centroid ≤ 900 Hz` → [`DrumClass::Kick`]
/// - `decay ≤ 0.10 && high_ratio ≥ 0.20` → [`DrumClass::Hat`] (a
///   bright tick that fades fast)
/// - otherwise → [`DrumClass::Snare`], the mid-band default
///
/// Never panics: degenerate input returns [`DrumClass::Hat`] — the
/// most common class in a groove and the safest label for an
/// unreadable tick (see [`FALLBACK`]). Non-finite samples count as 0.
pub fn classify_hit(x: &[f32], rate: u32, onset_sec: f64) -> DrumClass {
    let Some(f) = features(x, rate, onset_sec) else {
        return FALLBACK;
    };
    if f.high_ratio >= 0.45 {
        return DrumClass::Hat;
    }
    if f.low_ratio >= 0.35 {
        return DrumClass::Kick;
    }
    if f.centroid >= 5_000.0 || f.zcr >= 0.30 {
        return DrumClass::Hat;
    }
    if f.centroid <= 900.0 {
        return DrumClass::Kick;
    }
    if f.decay <= 0.10 && f.high_ratio >= 0.20 {
        return DrumClass::Hat;
    }
    DrumClass::Snare
}

/// `x`'s [`HitFeatures`] over the window after `onset_sec`, or `None`
/// for degenerate input (see [`FALLBACK`]).
fn features(x: &[f32], rate: u32, onset_sec: f64) -> Option<HitFeatures> {
    if x.is_empty() || rate == 0 || !onset_sec.is_finite() {
        return None;
    }
    let rate64 = f64::from(rate);
    // The cast saturates, so an onset far past the buffer end just
    // yields an empty window below.
    let start = (onset_sec.max(0.0) * rate64) as usize;
    let n_win = ((rate64 * WIN_SEC) as usize).max(64);
    let n = n_win.min(x.len().saturating_sub(start));
    if n < 64 {
        return None;
    }
    let w = &x[start..start + n];

    let nfft = n.next_power_of_two();
    let fft = FftPlanner::new().plan_fft_forward(nfft);
    let mut buf = vec![Complex32::ZERO; nfft];
    for (b, (i, &s)) in buf.iter_mut().zip(w.iter().enumerate()).take(n) {
        // Hann window over the real samples; the rest is zero-padding.
        let hann = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos();
        *b = Complex32::new(if s.is_finite() { s } else { 0.0 } * hann as f32, 0.0);
    }
    fft.process(&mut buf);

    let bin_hz = rate64 / nfft as f64;
    let (mut total, mut low, mut high, mut moment) = (0.0f64, 0.0, 0.0, 0.0);
    for (k, c) in buf.iter().take(nfft / 2 + 1).enumerate().skip(1) {
        let p = f64::from(c.norm_sqr());
        let f = k as f64 * bin_hz;
        total += p;
        moment += f * p;
        if f < 150.0 {
            low += p;
        }
        if f > 5_000.0 {
            high += p;
        }
    }
    if total.partial_cmp(&1e-12) != Some(std::cmp::Ordering::Greater) {
        return None;
    }

    let mut zc = 0usize;
    for pair in w.windows(2) {
        if pair[0].is_finite() && pair[1].is_finite() && (pair[0] >= 0.0) != (pair[1] >= 0.0) {
            zc += 1;
        }
    }

    let seg = ((rate64 * 0.020) as usize).max(1).min(n);
    let rms = |s: &[f32]| -> f64 {
        let mut sum = 0.0f64;
        for &v in s {
            if v.is_finite() {
                let v = f64::from(v);
                sum += v * v;
            }
        }
        (sum / s.len() as f64).sqrt()
    };
    let head = rms(&w[..seg]);
    let tail = rms(&w[n - seg..]);

    Some(HitFeatures {
        low_ratio: low / total,
        high_ratio: high / total,
        centroid: moment / total,
        zcr: zc as f64 / (n - 1) as f64,
        decay: if head > 1e-9 { tail / head } else { 0.0 },
    })
}

/// Labels every detected hit of mono `x` at `rate` Hz: `(onset_sec,
/// class, velocity)` ascending by time. Onsets come from
/// [`crate::onsets`] at `sensitivity` (0..=1); each is classified by
/// [`classify_hit`]; velocity is the peak `|sample|` over the ~100 ms
/// after the onset, clamped to 0..=1 (a full-scale hit is velocity 1).
/// Empty input or `rate == 0` returns an empty vec.
pub fn label_hits(x: &[f32], rate: u32, sensitivity: f32) -> Vec<(f64, DrumClass, f32)> {
    onsets(x, rate, sensitivity)
        .into_iter()
        .map(|t| (t, classify_hit(x, rate, t), velocity(x, rate, t)))
        .collect()
}

/// Peak |sample| over the ~100 ms after `onset`, clamped to 0..=1 —
/// 0.0 for out-of-buffer or non-finite onsets.
fn velocity(x: &[f32], rate: u32, onset: f64) -> f32 {
    if rate == 0 || !onset.is_finite() {
        return 0.0;
    }
    let s0 = (onset.max(0.0) * f64::from(rate)) as usize;
    if s0 >= x.len() {
        return 0.0;
    }
    let n = ((f64::from(rate) * 0.1) as usize).min(x.len() - s0);
    x[s0..s0 + n]
        .iter()
        .fold(
            0.0f32,
            |p, &s| {
                if s.is_finite() {
                    p.max(s.abs())
                } else {
                    p
                }
            },
        )
        .clamp(0.0, 1.0)
}

/// Test fixture, shared by rdaw-ml/rdaw-headless tests: a
/// deterministic synthesized mouth-beatbox take — not real kit
/// samples, so labeling it exercises the classifier, not the kit.
pub mod fixture {
    use super::DrumClass;
    use std::f64::consts::TAU;

    /// Fixture sample rate.
    const SR: u32 = 44_100;

    /// A deterministic 4-bar beatbox take at 44.1 kHz, 120 BPM: 32
    /// eighth-note hits starting at 0.5 s in a varied groove — the
    /// per-bar class pattern changes (9 kicks, 9 snares, 14 hats;
    /// every class appears ≥ 8 times) and each hit is jittered ±4 dB
    /// in level, ±10 % in pitch and ±4 ms in time by a seeded
    /// xorshift64* (no `rand`), over a −50 dBFS uniform noise floor.
    ///
    /// Returns `(samples, rate, expected)` where `expected` is the
    /// `(onset_sec, DrumClass)` ground truth in hit order. Hit
    /// recipes: kick = "b/boom", a 120→50 Hz pitch-dropping sine plus
    /// a ~2 ms broadband click, ~150 ms; snare = "pf/k", noise shaped
    /// to ~1–5 kHz plus a ~180 Hz body, ~120 ms; hat = "ts", noise
    /// high-passed above ~6 kHz, ~50 ms.
    pub fn beatbox_take(seed: u64) -> (Vec<f32>, u32, Vec<(f64, DrumClass)>) {
        use DrumClass::{Hat, Kick, Snare};
        /// One bar of eighth-note classes per bar; the groove varies —
        /// extra kicks on the "and" of 3, a snare on the "and" of 2.
        const BARS: [[DrumClass; 8]; 4] = [
            [Kick, Hat, Snare, Hat, Kick, Hat, Snare, Hat],
            [Kick, Hat, Snare, Hat, Kick, Kick, Snare, Hat],
            [Kick, Hat, Snare, Hat, Hat, Kick, Snare, Hat],
            [Kick, Hat, Snare, Snare, Kick, Hat, Snare, Hat],
        ];
        /// Eighth-note step at 120 BPM, seconds.
        const STEP: f64 = 0.25;
        const START: f64 = 0.5;

        let mut rng = Rng::new(seed);
        let mut out = vec![0.0f32; ((START + 32.0 * STEP + 0.4) * f64::from(SR)) as usize];
        let mut expected = Vec::with_capacity(32);
        for (k, &cls) in BARS.iter().flatten().enumerate() {
            let t = START + k as f64 * STEP + rng.signed() * 0.004;
            let level = 10f64.powf(rng.signed() * 4.0 / 20.0);
            let pitch_j = 1.0 + 0.1 * rng.signed();
            let hit = synth_hit(cls, &mut rng, pitch_j);
            let s0 = (t.max(0.0) * f64::from(SR)) as usize;
            let gain = (0.7 * level) as f32;
            for (i, &s) in hit.iter().enumerate() {
                if let Some(d) = out.get_mut(s0 + i) {
                    *d += s * gain;
                }
            }
            expected.push((s0 as f64 / f64::from(SR), cls));
        }
        let floor = 10f64.powf(-50.0 / 20.0) as f32;
        for s in out.iter_mut() {
            *s += rng.signed() as f32 * floor;
        }
        (out, SR, expected)
    }

    fn synth_hit(cls: DrumClass, rng: &mut Rng, pitch_j: f64) -> Vec<f32> {
        let mut hit = match cls {
            DrumClass::Kick => kick(rng, pitch_j),
            DrumClass::Snare => snare(rng, pitch_j),
            DrumClass::Hat => hat(rng),
        };
        normalize(&mut hit);
        hit
    }

    /// "b/boom": a 120→50 Hz pitch-dropping sine (drop tau ~25 ms,
    /// jittered) with a ~2 ms broadband click; ~150 ms, 55 ms decay.
    fn kick(rng: &mut Rng, pitch_j: f64) -> Vec<f32> {
        let n = (0.150 * f64::from(SR)) as usize;
        let sr = f64::from(SR);
        let mut phase = 0.0f64;
        (0..n)
            .map(|i| {
                let t = i as f64;
                let f = pitch_j * (50.0 + 70.0 * (-t / (0.025 * sr)).exp());
                phase += TAU * f / sr;
                let env = (1.0 - (-t / 44.1).exp()) * (-t / (0.055 * sr)).exp();
                let click = if i < 88 {
                    rng.signed() * 0.45 * (-t / (0.001 * sr)).exp()
                } else {
                    0.0
                };
                (phase.sin() * env + click) as f32
            })
            .collect()
    }

    /// "pf/k": noise band-shaped to ~1–5 kHz plus a ~180 Hz body;
    /// ~120 ms, 40 ms decay.
    fn snare(rng: &mut Rng, pitch_j: f64) -> Vec<f32> {
        let n = (0.120 * f64::from(SR)) as usize;
        let sr = f64::from(SR);
        let mut noise: Vec<f32> = (0..n).map(|_| rng.signed() as f32).collect();
        hp(&mut noise, 1_000.0);
        hp(&mut noise, 1_000.0);
        lp(&mut noise, 5_000.0);
        lp(&mut noise, 5_000.0);
        let mut phase = 0.0f64;
        (0..n)
            .map(|i| {
                let t = i as f64;
                phase += TAU * 180.0 * pitch_j / sr;
                let env = (1.0 - (-t / 22.05).exp()) * (-t / (0.040 * sr)).exp();
                let body = phase.sin() * 0.5 * (-t / (0.035 * sr)).exp();
                ((f64::from(noise[i]) * 1.6 + body) * env) as f32
            })
            .collect()
    }

    /// "ts": noise high-passed above ~6 kHz; ~50 ms, 12 ms decay.
    fn hat(rng: &mut Rng) -> Vec<f32> {
        let n = (0.050 * f64::from(SR)) as usize;
        let sr = f64::from(SR);
        let mut out: Vec<f32> = (0..n).map(|_| rng.signed() as f32).collect();
        hp(&mut out, 6_000.0);
        hp(&mut out, 6_000.0);
        for (i, s) in out.iter_mut().enumerate() {
            let t = i as f64;
            *s *= ((1.0 - (-t / 13.2).exp()) * (-t / (0.012 * sr)).exp()) as f32;
        }
        out
    }

    /// In-place one-pole low-pass at `fc` (a = 1 − e^(−2πfc/sr)).
    fn lp(x: &mut [f32], fc: f64) {
        let a = 1.0 - (-TAU * fc / f64::from(SR)).exp();
        let mut y = 0.0f64;
        for s in x.iter_mut() {
            y += a * (f64::from(*s) - y);
            *s = y as f32;
        }
    }

    /// In-place one-pole high-pass at `fc`: the sample minus its
    /// one-pole low-pass.
    fn hp(x: &mut [f32], fc: f64) {
        let a = 1.0 - (-TAU * fc / f64::from(SR)).exp();
        let mut y = 0.0f64;
        for s in x.iter_mut() {
            y += a * (f64::from(*s) - y);
            *s = (f64::from(*s) - y) as f32;
        }
    }

    fn normalize(x: &mut [f32]) {
        let p = x.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        if p > 0.0 {
            for s in x.iter_mut() {
                *s /= p;
            }
        }
    }

    /// xorshift64* — tiny seeded PRNG for fixture jitter and noise.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self((seed ^ 0x9E37_79B9_7F4A_7C15) | 1)
        }
        fn next(&mut self) -> u64 {
            let mut s = self.0;
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            self.0 = s;
            s.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        /// Uniform in [-1, 1).
        fn signed(&mut self) -> f64 {
            self.next() as f64 / u64::MAX as f64 * 2.0 - 1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `s` to the process's real stdout, bypassing libtest's
    /// output capture so the orchestrator can grep the raw test log.
    fn emit_to_log(s: &str) {
        for line in s.lines() {
            let status = if cfg!(windows) {
                std::process::Command::new("cmd")
                    .args(["/C", "echo", line])
                    .status()
            } else {
                std::process::Command::new("echo").arg(line).status()
            };
            if !matches!(status, Ok(st) if st.success()) {
                println!("{line}");
            }
        }
    }

    /// The spectral classifier labels ≥ 85 % of the synthesized
    /// beatbox fixture correctly per seed, finds every hit within
    /// 30 ms and produces at most 3 extra detections.
    #[test]
    fn spectral_labels_beatbox_fixture() {
        for seed in [1u64, 2, 3] {
            let (x, rate, expected) = fixture::beatbox_take(seed);
            assert_eq!(expected.len(), 32);
            // Every class appears at least 8 times.
            for cls in [DrumClass::Kick, DrumClass::Snare, DrumClass::Hat] {
                let n = expected.iter().filter(|&&(_, c)| c == cls).count();
                assert!(n >= 8, "seed {seed}: only {n} {cls:?} hits");
            }

            let labeled = label_hits(&x, rate, 0.5);
            let mut used = vec![false; labeled.len()];
            let (mut matched, mut correct) = (0usize, 0usize);
            for &(t, want) in &expected {
                if let Some((i, &(_, got, _))) = labeled
                    .iter()
                    .enumerate()
                    .find(|(i, (dt, _, _))| !used[*i] && (*dt - t).abs() <= 0.030)
                {
                    used[i] = true;
                    matched += 1;
                    if got == want {
                        correct += 1;
                    }
                }
            }
            let extras = labeled.len() - matched;
            println!("spectral beatbox: seed {seed} matched {matched}/32 correct {correct}");
            emit_to_log(&format!(
                "spectral beatbox: seed {seed} matched {matched}/32 correct {correct}"
            ));
            assert!(
                correct * 100 >= 85 * 32,
                "seed {seed}: {correct}/32 correct, need >= 85%"
            );
            assert!(extras <= 3, "seed {seed}: {extras} extra detections");
        }
    }

    /// Degenerate inputs return the documented fallback, never panic.
    #[test]
    fn classify_hit_never_panics() {
        assert_eq!(classify_hit(&[], 44_100, 0.0), FALLBACK);
        assert_eq!(classify_hit(&[0.0; 8], 44_100, 0.0), FALLBACK);
        assert_eq!(classify_hit(&[0.0; 4_096], 0, 0.0), FALLBACK);
        assert_eq!(classify_hit(&[f32::NAN; 4_096], 44_100, 0.0), FALLBACK);
        assert_eq!(classify_hit(&[0.0; 4_096], 44_100, f64::NAN), FALLBACK);
        // An onset at — or past — the very end of the buffer.
        let (x, rate, _) = fixture::beatbox_take(7);
        let end = x.len() as f64 / f64::from(rate);
        assert_eq!(classify_hit(&x, rate, end), FALLBACK);
        assert_eq!(classify_hit(&x, rate, end + 60.0), FALLBACK);
        // And just before the end (< 64 samples left) too.
        assert_eq!(
            classify_hit(&x, rate, (x.len() - 8) as f64 / f64::from(rate)),
            FALLBACK
        );
        assert!(label_hits(&[], rate, 0.5).is_empty());
        assert!(label_hits(&x, 0, 0.5).is_empty());
    }

    /// Classifying at each ground-truth onset must be exact — the
    /// tolerance the 85 % test buys is for onset jitter, not features.
    #[test]
    fn classify_hit_on_truth_onsets_is_exact() {
        let (x, rate, expected) = fixture::beatbox_take(9);
        for &(t, want) in &expected {
            assert_eq!(
                classify_hit(&x, rate, t),
                want,
                "misclassified {want:?} at {t:.3} s"
            );
        }
    }
}
