//! Perceptual microtiming and Perceptual Attack Time (P-center) analysis.
//!
//! Uses a 16-channel ERB-spaced 4th-order Gammatone filterbank (Slaney 1993 /
//! Glasberg & Moore 1990) with compressive loudness envelopes and exact
//! impulse-response zero calibration to measure both physical onset (5% rise)
//! and Perceptual Attack Time / P-center (50% loudness rise, Vos & Rasch 1981;
//! Gordon 1987; Danielsen et al. 2019).
//!
//! Deviations are reported both in physical milliseconds and normalized to the
//! human timing JND (Friberg & Sundberg 1995: `max(6 ms, 2.5% of IOI)`).

use std::f64::consts::PI;

/// Provisional strict human timing JND floor in ms (Friberg & Sundberg 1995,
/// JASA 98(5):2524–2531: ~6 ms for IOI < 240 ms, ~2.5% of IOI above).
pub const PROVISIONAL_TIMING_JND_FLOOR_MS: f64 = 6.0;

/// Musical onset-asynchrony (flam) JND in ms (Hirsh 1959; Rasch 1979).
/// Asynchronies under `FLAM_FUSION_MS` fuse perceptually and are suppressed.
pub const FLAM_JND_MS: f64 = 15.0;
pub const FLAM_FUSION_MS: f64 = 5.0;
/// Beyond this two hits are separate events, not a flam (Rasch 1979: 30–50 ms
/// ensemble spread is normal); the timing report covers them instead.
pub const FLAM_MAX_MS: f64 = 50.0;

/// Number of ERB-spaced Gammatone channels.
const N_BANDS: usize = 16;
/// Lower and upper frequency bounds for the Gammatone bank, Hz.
const F_LO_HZ: f64 = 80.0;
const F_HI_HZ: f64 = 12_000.0;
/// Compression exponent on rectified band amplitude (Stevens/Zwicker-like).
const LOUDNESS_EXP: f64 = 0.6;
/// Relative rise thresholds for physical onset and perceptual attack time.
const PHYS_FRAC: f64 = 0.05;
const PAT_FRAC: f64 = 0.50;
/// Envelope floor below which a window is treated as silent (no hit heard).
const SILENCE_ENV_FLOOR: f64 = 1e-4;
/// Minimum search radius around an expected hit, seconds.
const MIN_SEARCH_SEC: f64 = 0.025;
/// Maximum search radius around an expected hit, seconds.
const MAX_SEARCH_SEC: f64 = 0.085;
/// Pre-roll before the search window so Gammatone filters settle cleanly.
const PRE_ROLL_SEC: f64 = 0.030;
/// A hit counts only when the baseline is at most this fraction of its peak.
const ONSET_MIN_JUMP: f64 = 0.5;
/// Physical onset to P-center longer than this = slow swell, not timed.
const MAX_ATTACK_SEC: f64 = 0.020;

/// Four-tier perceptual audibility classification calibrated to human JND.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudibilityTier {
    /// `ratio < 0.5` ($d' < 0.48$): below human notice.
    Imperceptible,
    /// `0.5 <= ratio < 1.0`: subtle; careful listeners may notice on A/B.
    Borderline,
    /// `1.0 <= ratio < 2.5`: clearly audible (≥ 75% 2AFC).
    Clear,
    /// `ratio >= 2.5`: unmistakable to any listener.
    Obvious,
}

impl AudibilityTier {
    pub fn from_ratio(ratio: f64) -> Self {
        if !ratio.is_finite() || ratio < 0.5 {
            Self::Imperceptible
        } else if ratio < 1.0 {
            Self::Borderline
        } else if ratio < 2.5 {
            Self::Clear
        } else {
            Self::Obvious
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imperceptible => "imperceptible",
            Self::Borderline => "borderline",
            Self::Clear => "clear",
            Self::Obvious => "obvious",
        }
    }
}

/// Friberg & Sundberg (1995) human timing JND in milliseconds for a given
/// reference inter-onset interval `ioi_ms`.
pub fn timing_jnd_ms(ioi_ms: f64) -> f64 {
    if !ioi_ms.is_finite() || ioi_ms <= 0.0 {
        return PROVISIONAL_TIMING_JND_FLOOR_MS;
    }
    (0.025 * ioi_ms).max(PROVISIONAL_TIMING_JND_FLOOR_MS)
}

/// Convert an `audibility_ratio = |delta| / jnd` into an estimated 2AFC $d'$
/// (anchored at $d' = 0.954$ for 75% correct at 1.0 JND).
pub fn ratio_to_d_prime(ratio: f64) -> f64 {
    if !ratio.is_finite() || ratio <= 0.0 {
        0.0
    } else {
        0.95387255 * ratio
    }
}

/// Expected hit specification supplied from the DAW's ground-truth schedule.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedHit {
    /// Compiled event start time in seconds from the render start (includes MIDI
    /// placement and swing warp).
    pub event_sec: f64,
    /// Reference musical grid time in seconds from the render start (nearest
    /// step grid with the pattern's intentional swing applied).
    pub grid_sec: f64,
    /// Contribution of intentional pattern swing (`swung_grid - unswung_grid`),
    /// in milliseconds. Reported separately from error.
    pub swing_ms: f64,
    /// Optional musical tick of the compiled event (for human-readable labels).
    pub tick: u64,
}

/// Measured timing of a single hit against its ground-truth intent.
#[derive(Debug, Clone, Copy)]
pub struct HitTiming {
    pub tick: u64,
    pub grid_sec: f64,
    pub event_sec: f64,
    /// Measured physical onset (5% rise, impulse-calibrated), seconds.
    pub physical_sec: f64,
    /// Measured Perceptual Attack Time / P-center (50% rise, impulse-calibrated), seconds.
    pub pat_sec: f64,
    /// `event_sec - grid_sec` in ms (MIDI placement off the swung grid).
    pub midi_offset_ms: f64,
    /// Intentional swing offset in ms.
    pub swing_ms: f64,
    /// `physical_sec - event_sec` in ms (sample leading silence or FX latency).
    pub physical_lag_ms: f64,
    /// `pat_sec - event_sec` in ms (sample silence + attack ramp + FX latency).
    pub acoustic_attack_ms: f64,
    /// `pat_sec - grid_sec` in ms (total perceptual timing deviation vs. reference).
    pub total_offset_ms: f64,
}

/// Qualitative consistency pattern of a sequence of hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingPattern {
    Tight,
    ConsistentOffset,
    Jittery,
}

impl TimingPattern {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tight => "tight",
            Self::ConsistentOffset => "consistent_offset",
            Self::Jittery => "jittery",
        }
    }
}

/// Summary timing report for a single isolated stem or drum pad.
#[derive(Debug, Clone)]
pub struct TimingReport {
    pub hits: Vec<HitTiming>,
    pub missed_hits: usize,
    pub mean_offset_ms: f64,
    pub std_ms: f64,
    pub mean_midi_ms: f64,
    pub mean_swing_ms: f64,
    pub mean_physical_lag_ms: f64,
    pub mean_acoustic_ms: f64,
    pub max_abs_offset_ms: f64,
    pub jnd_ms: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
    pub pattern: TimingPattern,
    /// False when under half the expected hits had a clear onset (slow
    /// attacks, legato, silence): the voice's timing is then not judged.
    pub judged: bool,
}

/// One detected simultaneous onset asynchrony (flam) across two stems/pads.
#[derive(Debug, Clone)]
pub struct FlamEvent {
    pub grid_sec: f64,
    pub tick: u64,
    pub label_a: String,
    pub label_b: String,
    /// `pat_b - pat_a` in ms (positive means B arrives after A).
    pub delta_ms: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// 4th-order Gammatone channel implemented as four cascaded 2nd-order IIR
/// sections (Slaney 1993), normalized to exact 0 dB gain at its center frequency.
#[derive(Debug, Clone)]
struct GammatoneChannel {
    /// Envelope group delay of this channel in samples (4th-order peak at
    /// t = 3/b): low channels ring later, so each is read this far ahead.
    delay: usize,
    /// Envelope averaging window in samples (one period of fc, at least a
    /// hop): a shorter window leaves carrier ripple that reads as onsets.
    win: usize,
    a1: f64,
    a2: f64,
    b0: [f64; 4],
    b1: [f64; 4],
}

impl GammatoneChannel {
    fn new(fc: f64, rate: f64) -> Self {
        let t = 1.0 / rate;
        let erb = 24.7 * (4.37e-3 * fc + 1.0);
        let b = 1.019 * 2.0 * PI * erb;
        let r = (-b * t).exp();
        let w = 2.0 * PI * fc * t;
        let c = w.cos();
        let s = w.sin();

        let a1 = -2.0 * r * c;
        let a2 = r * r;

        let k1 = (3.0 + 2.0 * 2.0f64.sqrt()).sqrt();
        let k2 = (3.0 - 2.0 * 2.0f64.sqrt()).sqrt();

        let mut b0 = [t; 4];
        let mut b1 = [
            -t * r * (c + k1 * s),
            -t * r * (c - k1 * s),
            -t * r * (c + k2 * s),
            -t * r * (c - k2 * s),
        ];

        // Exact complex gain |H(e^{j w})| at center frequency w.
        // e^{-j w} = c - j s, e^{-2 j w} = cos(2w) - j sin(2w).
        let c2 = (2.0 * w).cos();
        let s2 = (2.0 * w).sin();
        let den_re = 1.0 + a1 * c + a2 * c2;
        let den_im = -(a1 * s + a2 * s2);
        let den_mag = den_re.hypot(den_im).max(1e-30);

        let mut total_gain = 1.0;
        for i in 0..4 {
            let num_re = b0[i] + b1[i] * c;
            let num_im = -b1[i] * s;
            total_gain *= num_re.hypot(num_im) / den_mag;
        }
        let inv = if total_gain > 1e-30 {
            1.0 / total_gain
        } else {
            1.0
        };
        b0[0] *= inv;
        b1[0] *= inv;

        let delay = (3.0 / b * rate).round() as usize;
        let win = (rate / fc).round().max(1.0) as usize;
        Self {
            delay,
            win,
            a1,
            a2,
            b0,
            b1,
        }
    }

    /// Filter `x` into `out` (same length), starting from zero state.
    fn filter(&self, x: &[f32], out: &mut [f64]) {
        // Direct Form II Transposed for each 2nd-order stage (b2 = 0).
        let mut z1 = [0.0f64; 4];
        let mut z2 = [0.0f64; 4];
        for (dst, &s) in out.iter_mut().zip(x.iter()) {
            let mut v = if s.is_finite() { f64::from(s) } else { 0.0 };
            for st in 0..4 {
                let y = self.b0[st] * v + z1[st];
                z1[st] = self.b1[st] * v - self.a1 * y + z2[st];
                z2[st] = -self.a2 * y;
                v = y;
            }
            *dst = v;
        }
    }
}

/// Precomputed ERB-spaced Gammatone filterbank with self-calibrated impulse
/// zero offsets for physical onset and Perceptual Attack Time.
pub struct GammatoneBank {
    rate: u32,
    hop: usize,
    channels: Vec<GammatoneChannel>,
    impulse_phys_sec: f64,
    impulse_pat_sec: f64,
}

impl GammatoneBank {
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(1);
        let rate_f = f64::from(rate);
        // ~0.5 ms hop (24 samples @ 48 kHz) for sub-millisecond timing resolution.
        let hop = (rate as usize / 2000).max(1);

        let f_hi = F_HI_HZ.min(0.45 * rate_f).max(F_LO_HZ + 10.0);
        let erb_lo = hz_to_erb_rate(F_LO_HZ);
        let erb_hi = hz_to_erb_rate(f_hi);
        let mut channels = Vec::with_capacity(N_BANDS);
        for i in 0..N_BANDS {
            let frac = i as f64 / (N_BANDS - 1).max(1) as f64;
            let fc = erb_rate_to_hz(erb_lo + frac * (erb_hi - erb_lo));
            channels.push(GammatoneChannel::new(fc, rate_f));
        }

        let mut bank = Self {
            rate,
            hop,
            channels,
            impulse_phys_sec: 0.0,
            impulse_pat_sec: 0.0,
        };
        bank.calibrate_impulse();
        bank
    }

    fn calibrate_impulse(&mut self) {
        // 100 ms lead-in, searched from 50 ms before the impulse like a real
        // hit window, so the baseline sees the same pre-smear as measure_hit.
        let pre = (self.rate as usize / 10).max(256);
        let total = pre + (self.rate as usize / 20).max(512); // +50 ms
        let mut imp = vec![0.0f32; total];
        imp[pre] = 1.0;
        let env = self.loudness_envelope(&imp);
        let expected_sec = pre as f64 / f64::from(self.rate);
        let lo_hop = (pre.saturating_sub(self.rate as usize / 20)) / self.hop;
        let hi_hop = ((pre + self.rate as usize / 25) / self.hop).min(env.len().saturating_sub(1));
        if let Some((phys, pat)) = pick_rise_times(&env, lo_hop, hi_hop, self.hop, self.rate) {
            self.impulse_phys_sec = phys - expected_sec;
            self.impulse_pat_sec = pat - expected_sec;
        }
    }

    /// Compute the Gammatone loudness envelope at `self.hop` spacing.
    pub fn loudness_envelope(&self, mono: &[f32]) -> Vec<f64> {
        if mono.is_empty() || self.channels.is_empty() {
            return Vec::new();
        }
        let n_hops = mono.len() / self.hop;
        if n_hops == 0 {
            return Vec::new();
        }
        let mut env = vec![0.0f64; n_hops];
        let mut band_buf = vec![0.0f64; mono.len()];
        // Prefix sums of the half-wave-rectified band output.
        let mut prefix = vec![0.0f64; mono.len() + 1];
        for ch in &self.channels {
            ch.filter(mono, &mut band_buf);
            for (i, &v) in band_buf.iter().enumerate() {
                prefix[i + 1] = prefix[i] + v.max(0.0);
            }
            let win = ch.win.max(self.hop);
            let inv_win = 1.0 / win as f64;
            for (h, dst) in env.iter_mut().enumerate() {
                // Centered on this hop, shifted by the channel's group delay
                // so every channel's attack lines up in time.
                let center = h * self.hop + self.hop / 2 + ch.delay;
                let a = center.saturating_sub(win / 2).min(mono.len());
                let b = (center + win - win / 2).min(mono.len());
                let mean_rect = (prefix[b] - prefix[a]) * inv_win;
                if mean_rect > 0.0 {
                    *dst += mean_rect.powf(LOUDNESS_EXP);
                }
            }
        }
        // Light 3-hop (~1.5 ms) causal smoothing to remove carrier ripple
        // without smearing drum attacks.
        let mut smoothed = vec![0.0f64; n_hops];
        for h in 0..n_hops {
            let a = env[h];
            let b = if h >= 1 { env[h - 1] } else { 0.0 };
            let c = if h >= 2 { env[h - 2] } else { 0.0 };
            smoothed[h] = (0.5 * a + 0.3 * b + 0.2 * c) / self.channels.len() as f64;
        }
        smoothed
    }

    /// Measure physical onset and Perceptual Attack Time (P-center) for one
    /// expected hit inside a bounded window of `mono`. Returns `None` if the
    /// window is silent (no audible hit).
    pub fn measure_hit(
        &self,
        mono: &[f32],
        expected_sec: f64,
        search_before_sec: f64,
        search_after_sec: f64,
    ) -> Option<(f64, f64)> {
        if mono.is_empty() || !expected_sec.is_finite() {
            return None;
        }
        let rate_f = f64::from(self.rate);
        let win_start_sec = (expected_sec - search_before_sec).max(0.0);
        let win_end_sec = (expected_sec + search_after_sec).min(mono.len() as f64 / rate_f);
        if win_end_sec <= win_start_sec {
            return None;
        }
        // Always include a full PRE_ROLL_SEC of leading samples — zero-padded
        // when the hit sits near t = 0 — so hits at tick 0 see the exact same
        // zero baseline and filter state as mid-track hits.
        let desired_start_sec = win_start_sec - PRE_ROLL_SEC;
        let pad_samples = if desired_start_sec < 0.0 {
            ((-desired_start_sec) * rate_f).round() as usize
        } else {
            0
        };
        let s0 = if desired_start_sec > 0.0 {
            (desired_start_sec * rate_f).floor() as usize
        } else {
            0
        };
        let s1 = (((win_end_sec + 0.015) * rate_f).ceil() as usize).min(mono.len());
        if pad_samples + s1.saturating_sub(s0) <= self.hop * 4 {
            return None;
        }

        let env = if pad_samples > 0 {
            let mut padded = vec![0.0f32; pad_samples + (s1 - s0)];
            padded[pad_samples..].copy_from_slice(&mono[s0..s1]);
            self.loudness_envelope(&padded)
        } else {
            self.loudness_envelope(&mono[s0..s1])
        };
        if env.len() < 4 {
            return None;
        }
        let slice_origin_sec = s0 as f64 / rate_f - pad_samples as f64 / rate_f;
        let lo_hop = (((win_start_sec - slice_origin_sec) * rate_f) / self.hop as f64)
            .floor()
            .max(0.0) as usize;
        let hi_hop = ((((win_end_sec - slice_origin_sec) * rate_f) / self.hop as f64).ceil()
            as usize)
            .min(env.len().saturating_sub(1));
        if hi_hop <= lo_hop {
            return None;
        }

        let (raw_phys, raw_pat) = pick_rise_times(&env, lo_hop, hi_hop, self.hop, self.rate)?;
        let phys = (slice_origin_sec + raw_phys - self.impulse_phys_sec).max(0.0);
        let pat = (slice_origin_sec + raw_pat - self.impulse_pat_sec).max(0.0);
        Some((phys, pat))
    }
}

/// Analyze microtiming of an isolated mono stem against compiled ground-truth
/// expected hits. `ref_ioi_ms` is the reference pulse interval (e.g. step or
/// beat IOI in ms) used to compute the Friberg–Sundberg JND.
pub fn analyze_stem_timing(
    mono: &[f32],
    rate: u32,
    expected: &[ExpectedHit],
    ref_ioi_ms: f64,
) -> TimingReport {
    let jnd_ms = timing_jnd_ms(ref_ioi_ms);
    if mono.is_empty() || rate == 0 || expected.is_empty() {
        return empty_report(jnd_ms, expected.len());
    }
    let bank = GammatoneBank::new(rate);
    let mut hits = Vec::with_capacity(expected.len());
    let mut missed = 0usize;

    for (idx, ev) in expected.iter().enumerate() {
        let prev_gap = if idx > 0 {
            (ev.event_sec - expected[idx - 1].event_sec).max(0.0)
        } else {
            f64::INFINITY
        };
        let next_gap = if idx + 1 < expected.len() {
            (expected[idx + 1].event_sec - ev.event_sec).max(0.0)
        } else {
            f64::INFINITY
        };
        let before = (0.45 * prev_gap).clamp(MIN_SEARCH_SEC, MAX_SEARCH_SEC);
        let after = (0.45 * next_gap).clamp(MIN_SEARCH_SEC, MAX_SEARCH_SEC);

        // Search around the midpoint of grid and compiled event so both
        // MIDI shifts and acoustic lags up to ±MAX_SEARCH_SEC are captured.
        let center_sec = 0.5 * (ev.grid_sec + ev.event_sec);
        let extra = 0.5 * (ev.event_sec - ev.grid_sec).abs();
        let sb = (before + extra).min(0.48 * prev_gap.min(0.25));
        let sa = (after + extra).min(0.48 * next_gap.min(0.25));

        match bank.measure_hit(mono, center_sec, sb.max(0.015), sa.max(0.015)) {
            Some((phys, pat)) => {
                let midi_offset_ms = (ev.event_sec - ev.grid_sec) * 1000.0;
                let physical_lag_ms = (phys - ev.event_sec) * 1000.0;
                let acoustic_attack_ms = (pat - ev.event_sec) * 1000.0;
                let total_offset_ms = (pat - ev.grid_sec) * 1000.0;
                hits.push(HitTiming {
                    tick: ev.tick,
                    grid_sec: ev.grid_sec,
                    event_sec: ev.event_sec,
                    physical_sec: phys,
                    pat_sec: pat,
                    midi_offset_ms,
                    swing_ms: ev.swing_ms,
                    physical_lag_ms,
                    acoustic_attack_ms,
                    total_offset_ms,
                });
            }
            None => missed += 1,
        }
    }

    summarize_hits(hits, missed, jnd_ms)
}

/// Detect cross-stem flams (onset asynchronies ≥ `FLAM_FUSION_MS`) between
/// hits intended to land on the same musical grid position (within 2 ms).
pub fn detect_flams(stems: &[(&str, &[HitTiming])]) -> Vec<FlamEvent> {
    let mut flams = Vec::new();
    for i in 0..stems.len() {
        let (label_a, hits_a) = stems[i];
        for &(label_b, hits_b) in stems.iter().skip(i + 1) {
            for ha in hits_a {
                // Find the closest hit on B whose intended grid matches A within 2 ms.
                let matched = hits_b
                    .iter()
                    .filter(|hb| (hb.grid_sec - ha.grid_sec).abs() <= 0.002)
                    .min_by(|x, y| {
                        (x.grid_sec - ha.grid_sec)
                            .abs()
                            .total_cmp(&(y.grid_sec - ha.grid_sec).abs())
                    });
                if let Some(hb) = matched {
                    let delta_ms = (hb.pat_sec - ha.pat_sec) * 1000.0;
                    if (FLAM_FUSION_MS..=FLAM_MAX_MS).contains(&delta_ms.abs()) {
                        let ratio = delta_ms.abs() / FLAM_JND_MS;
                        flams.push(FlamEvent {
                            grid_sec: ha.grid_sec,
                            tick: ha.tick,
                            label_a: label_a.to_string(),
                            label_b: label_b.to_string(),
                            delta_ms,
                            audibility_ratio: ratio,
                            d_prime: ratio_to_d_prime(ratio),
                            tier: AudibilityTier::from_ratio(ratio),
                        });
                    }
                }
            }
        }
    }
    flams.sort_by(|a, b| b.delta_ms.abs().total_cmp(&a.delta_ms.abs()));
    flams
}

fn summarize_hits(hits: Vec<HitTiming>, missed_hits: usize, jnd_ms: f64) -> TimingReport {
    if hits.is_empty() || hits.len() < missed_hits {
        let mut r = empty_report(jnd_ms, missed_hits);
        r.hits = hits;
        return r;
    }
    let n = hits.len() as f64;
    let mean_offset_ms = hits.iter().map(|h| h.total_offset_ms).sum::<f64>() / n;
    let mean_midi_ms = hits.iter().map(|h| h.midi_offset_ms).sum::<f64>() / n;
    let mean_swing_ms = hits.iter().map(|h| h.swing_ms).sum::<f64>() / n;
    let mean_physical_lag_ms = hits.iter().map(|h| h.physical_lag_ms).sum::<f64>() / n;
    let mean_acoustic_ms = hits.iter().map(|h| h.acoustic_attack_ms).sum::<f64>() / n;
    let var = hits
        .iter()
        .map(|h| (h.total_offset_ms - mean_offset_ms).powi(2))
        .sum::<f64>()
        / n;
    let std_ms = var.sqrt();
    let max_abs_offset_ms = hits
        .iter()
        .map(|h| h.total_offset_ms.abs())
        .fold(0.0f64, f64::max);

    // Overall effective perceptual deviation combines systematic shift and
    // erratic jitter (RMS offset from reference grid).
    let rms_offset_ms = (mean_offset_ms * mean_offset_ms + var).sqrt();
    let audibility_ratio = rms_offset_ms / jnd_ms.max(1e-6);
    let d_prime = ratio_to_d_prime(audibility_ratio);
    let tier = AudibilityTier::from_ratio(audibility_ratio);

    let pattern = if mean_offset_ms.abs() < 0.5 * jnd_ms && std_ms < 0.5 * jnd_ms {
        TimingPattern::Tight
    } else if mean_offset_ms.abs() >= 0.5 * jnd_ms && std_ms <= 0.5 * mean_offset_ms.abs() {
        TimingPattern::ConsistentOffset
    } else {
        TimingPattern::Jittery
    };

    TimingReport {
        hits,
        missed_hits,
        mean_offset_ms,
        std_ms,
        mean_midi_ms,
        mean_swing_ms,
        mean_physical_lag_ms,
        mean_acoustic_ms,
        max_abs_offset_ms,
        jnd_ms,
        audibility_ratio,
        d_prime,
        tier,
        pattern,
        judged: true,
    }
}

fn empty_report(jnd_ms: f64, missed_hits: usize) -> TimingReport {
    TimingReport {
        hits: Vec::new(),
        missed_hits,
        mean_offset_ms: 0.0,
        std_ms: 0.0,
        mean_midi_ms: 0.0,
        mean_swing_ms: 0.0,
        mean_physical_lag_ms: 0.0,
        mean_acoustic_ms: 0.0,
        max_abs_offset_ms: 0.0,
        jnd_ms,
        audibility_ratio: 0.0,
        d_prime: 0.0,
        tier: AudibilityTier::Imperceptible,
        pattern: TimingPattern::Tight,
        judged: false,
    }
}

/// Find the dominant transient's 5%-rise (physical onset) and 50%-rise (PAT)
/// times in seconds relative to `env[0]`, with linear sub-hop interpolation.
fn pick_rise_times(
    env: &[f64],
    lo_hop: usize,
    hi_hop: usize,
    hop: usize,
    rate: u32,
) -> Option<(f64, f64)> {
    let hi_hop = hi_hop.min(env.len().saturating_sub(1));
    if lo_hop >= hi_hop {
        return None;
    }

    // Locate the peak loudness inside [lo_hop..=hi_hop].
    let mut peak_idx = lo_hop;
    let mut peak_val = env[lo_hop];
    for (idx, &v) in env.iter().enumerate().take(hi_hop + 1).skip(lo_hop + 1) {
        if v > peak_val {
            peak_val = v;
            peak_idx = idx;
        }
    }
    if peak_val < SILENCE_ENV_FLOOR {
        return None;
    }

    // Baseline = minimum envelope anywhere in the window before the peak. A
    // short lookback lands in a dip after the real attack when a sustained
    // note swells later (synth leads, 808s) and reads the note as late.
    let base_lo = lo_hop;
    let mut base_idx = base_lo;
    let mut base_val = env[base_lo];
    for (idx, &v) in env.iter().enumerate().take(peak_idx + 1).skip(base_lo) {
        if v <= base_val {
            base_val = v;
            base_idx = idx;
        }
    }
    let rise = peak_val - base_val;
    if rise < SILENCE_ENV_FLOOR {
        return None;
    }
    // No clear new attack (legato pad over its own sustain): less than a
    // doubling of loudness is a wobble, not an onset anyone could time.
    if base_val > ONSET_MIN_JUMP * peak_val {
        return None;
    }

    // Walk backward from peak to the last point below the 5% threshold to anchor
    // the start of this hit's attack (ignoring faint pre-echo earlier in the window).
    let phys_thr = base_val + PHYS_FRAC * rise;
    let pat_thr = base_val + PAT_FRAC * rise;

    // PAT = first crossing of the 50% threshold after the baseline (the
    // attack), not the one just before a later, louder swell.
    let mut q_pat = base_idx;
    while q_pat < peak_idx && env[q_pat] < pat_thr {
        q_pat += 1;
    }
    let mut q_phys = q_pat;
    while q_phys > base_idx && env[q_phys] > phys_thr {
        q_phys -= 1;
    }

    let hop_sec = hop as f64 / f64::from(rate);
    let phys_sec = interp_crossing(env, q_phys, phys_thr) * hop_sec;
    let pat_sec = interp_crossing_back(env, q_pat, pat_thr) * hop_sec;
    // A slow swell has no sharp beat point (Danielsen et al. 2019): don't time it.
    if pat_sec - phys_sec > MAX_ATTACK_SEC {
        return None;
    }
    Some((phys_sec, pat_sec))
}

/// Linear interpolation for an upward crossing between `idx` (`env[idx] <= thr`)
/// and `idx + 1` (`env[idx + 1] > thr`).
fn interp_crossing(env: &[f64], idx: usize, thr: f64) -> f64 {
    if idx + 1 >= env.len() {
        return idx as f64;
    }
    let y0 = env[idx];
    let y1 = env[idx + 1];
    let dy = y1 - y0;
    if dy <= 1e-18 {
        return idx as f64;
    }
    idx as f64 + ((thr - y0) / dy).clamp(0.0, 1.0)
}

/// Linear interpolation for an upward crossing landing at `idx` (`env[idx] >= thr`,
/// `env[idx - 1] < thr`).
fn interp_crossing_back(env: &[f64], idx: usize, thr: f64) -> f64 {
    if idx == 0 {
        return 0.0;
    }
    interp_crossing(env, idx - 1, thr)
}

fn hz_to_erb_rate(f: f64) -> f64 {
    21.4 * (4.37e-3 * f + 1.0).log10()
}

fn erb_rate_to_hz(erb: f64) -> f64 {
    (10f64.powf(erb / 21.4) - 1.0) / 4.37e-3
}
