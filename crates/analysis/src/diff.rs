//! Perceptual before/after audio diff (`analyze_audio_diff`).
//!
//! Compares a baseline (`before`) and edited (`after`) stereo render using:
//! 1. **Raw loudness delta** (ITU-R BS.1770-4 integrated LUFS, Jesteadt et al. 1977
//!    level JND = 1.0 dB in musical mixes).
//! 2. **Loudness-matched PEAQ-inspired ERB excitation diff** (Moore, Glasberg &
//!    Baer 1997 / ISO 532-2): scales `after` to match `before`'s integrated LUFS
//!    (neutralizing the "louder wins" bias), then measures per-ERB and 5-region
//!    spectral deltas (`sub`, `low_mid`, `mid`, `presence`, `air`) against
//!    Toole & Olive (1988) / Bücklein (1981) spectral JNDs.
//! 3. **Time-localized specific-loudness change** (`|N'_after_matched(z,t) - N'_before(z,t)|`
//!    mean and 95th-percentile percentage of baseline loudness): catches localized
//!    transient/timing/arrangement edits without false positives on inaudible
//!    global polarity flips or sub-JND phase drift.
//!
//! Pure deterministic Rust, total (never panics on empty/silent/non-finite input).

use crate::auditory::{AuditoryModel, N_ERB};
use crate::lufs::lufs_integrated_stereo;
use crate::masking::{FreqRegion, N_REGIONS, TONAL_EXCESS_JND_DB};
use crate::timing::{ratio_to_d_prime, AudibilityTier};
use crate::DB_FLOOR;

/// Musical-mix integrated level JND in dB (Jesteadt, Wier & Green 1977;
/// 0.5–1 dB pure-tone floor, 1.0 dB in music).
pub const LEVEL_DIFF_JND_DB: f64 = 1.0;

/// Loudness-matched broadband ERB RMS spectral difference JND in dB
/// (Toole & Olive 1988; Bücklein 1981).
pub const SPECTRAL_DIFF_JND_DB: f64 = 1.5;

/// Mean specific-loudness difference JND as a percentage of baseline loudness
/// (loudness-matched, Moore–Glasberg / ISO 532-2).
pub const DIFF_MEAN_LOUDNESS_JND_PCT: f64 = 5.0;

/// Localized (95th-percentile frame) specific-loudness difference JND as a
/// percentage of baseline loudness — catches transient/timing/single-hit edits.
pub const DIFF_P95_LOUDNESS_JND_PCT: f64 = 12.0;

/// Perceptual before/after comparison of two stereo renders.
#[derive(Debug, Clone)]
pub struct AudioDiffReport {
    /// Baseline integrated LUFS (`None` if silent).
    pub before_lufs: Option<f64>,
    /// Edited integrated LUFS (`None` if silent).
    pub after_lufs: Option<f64>,
    /// Raw integrated loudness change (`after - before`) in dB.
    pub level_delta_db: f64,
    /// `|level_delta_db| / LEVEL_DIFF_JND_DB` (or high when silence <-> audio).
    pub level_audibility_ratio: f64,
    pub level_d_prime: f64,
    pub level_tier: AudibilityTier,

    /// Gain applied to `after` (in dB) to loudness-match it to `before`.
    pub loudness_match_gain_db: f64,
    /// RMS ERB excitation difference (dB) over active frames/bands after loudness matching.
    pub erb_rms_diff_db: f64,
    /// Largest signed regional spectral delta (dB) after loudness matching.
    pub max_region_delta_db: f64,
    /// Frequency region with the largest loudness-matched spectral change, if any.
    pub top_changed_region: Option<FreqRegion>,
    /// Loudness-matched signed spectral delta (dB) per region (`after_matched - before`).
    pub region_deltas_db: [f64; N_REGIONS],
    /// Spectral change audibility ratio (broadband RMS & regional max).
    pub spectral_audibility_ratio: f64,
    pub spectral_d_prime: f64,
    pub spectral_tier: AudibilityTier,

    /// Mean specific-loudness difference (`Σ_z |N'_after_matched - N'_before|`) in sones.
    pub diff_mean_sones: f64,
    /// Mean specific-loudness difference as % of baseline active loudness.
    pub diff_mean_pct: f64,
    /// 95th-percentile frame specific-loudness difference as % of baseline active loudness.
    pub diff_p95_pct: f64,
    /// Specific-loudness change audibility ratio.
    pub diff_audibility_ratio: f64,
    pub diff_d_prime: f64,
    pub diff_tier: AudibilityTier,

    /// Overall audibility ratio = max(level, spectral, diff).
    pub overall_audibility_ratio: f64,
    pub overall_d_prime: f64,
    pub overall_tier: AudibilityTier,
    /// `true` when `overall_audibility_ratio >= 1.0` (`clear` or `obvious`).
    pub audible: bool,
}

impl AudioDiffReport {
    fn silent_identical() -> Self {
        Self {
            before_lufs: None,
            after_lufs: None,
            level_delta_db: 0.0,
            level_audibility_ratio: 0.0,
            level_d_prime: 0.0,
            level_tier: AudibilityTier::Imperceptible,
            loudness_match_gain_db: 0.0,
            erb_rms_diff_db: 0.0,
            max_region_delta_db: 0.0,
            top_changed_region: None,
            region_deltas_db: [0.0; N_REGIONS],
            spectral_audibility_ratio: 0.0,
            spectral_d_prime: 0.0,
            spectral_tier: AudibilityTier::Imperceptible,
            diff_mean_sones: 0.0,
            diff_mean_pct: 0.0,
            diff_p95_pct: 0.0,
            diff_audibility_ratio: 0.0,
            diff_d_prime: 0.0,
            diff_tier: AudibilityTier::Imperceptible,
            overall_audibility_ratio: 0.0,
            overall_d_prime: 0.0,
            overall_tier: AudibilityTier::Imperceptible,
            audible: false,
        }
    }
}

fn opt_lufs(v: f32) -> Option<f64> {
    if v.is_finite() && v > DB_FLOOR + 0.5 {
        Some(f64::from(v))
    } else {
        None
    }
}

/// Compare two interleaved stereo renders (`before_lr` vs. `after_lr`) at `rate` Hz.
pub fn analyze_audio_diff(
    model: &AuditoryModel,
    before_lr: &[f32],
    after_lr: &[f32],
    rate: u32,
) -> AudioDiffReport {
    let n_frames = (before_lr.len() / 2).min(after_lr.len() / 2);
    if n_frames == 0 || rate == 0 {
        return AudioDiffReport::silent_identical();
    }
    let n_samps = n_frames * 2;
    let before = &before_lr[..n_samps];
    let after = &after_lr[..n_samps];

    let before_lufs = opt_lufs(lufs_integrated_stereo(before, rate));
    let after_lufs = opt_lufs(lufs_integrated_stereo(after, rate));

    let (level_delta_db, level_ratio, match_gain_db, match_gain_lin) =
        match (before_lufs, after_lufs) {
            (Some(b), Some(a)) => {
                let delta = a - b;
                let g_db = (b - a).clamp(-40.0, 40.0);
                let g_lin = 10f64.powf(g_db / 20.0);
                (delta, delta.abs() / LEVEL_DIFF_JND_DB, g_db, g_lin)
            }
            (None, None) => return AudioDiffReport::silent_identical(),
            (None, Some(a)) => {
                // Silence -> audible audio.
                let delta = (a - f64::from(DB_FLOOR)).max(0.0);
                (delta, 10.0, 0.0, 1.0)
            }
            (Some(b), None) => {
                // Audible audio -> silence.
                let delta = (f64::from(DB_FLOOR) - b).min(0.0);
                (delta, 10.0, 0.0, 1.0)
            }
        };

    let level_d_prime = ratio_to_d_prime(level_ratio);
    let level_tier = AudibilityTier::from_ratio(level_ratio);

    // Loudness-match `after` to `before` so spectral/timbral comparison is free
    // of the "louder wins" bias.
    let after_matched: Vec<f32> = if (match_gain_lin - 1.0).abs() < 1e-6 {
        after
            .iter()
            .map(|&s| if s.is_finite() { s } else { 0.0 })
            .collect()
    } else {
        let g = match_gain_lin as f32;
        after
            .iter()
            .map(|&s| if s.is_finite() { s * g } else { 0.0 })
            .collect()
    };

    let before_rep = model.analyze_stereo(before);
    let after_rep = model.analyze_stereo(&after_matched);

    let frames = before_rep.excitation.len().min(after_rep.excitation.len());
    if frames == 0 {
        let overall_d_prime = level_d_prime;
        return AudioDiffReport {
            before_lufs,
            after_lufs,
            level_delta_db,
            level_audibility_ratio: level_ratio,
            level_d_prime,
            level_tier,
            loudness_match_gain_db: match_gain_db,
            overall_audibility_ratio: level_ratio,
            overall_d_prime,
            overall_tier: level_tier,
            audible: level_ratio >= 1.0,
            ..AudioDiffReport::silent_identical()
        };
    }

    let center_hz = model.center_hz();
    let e_thrq = model.quiet_thresholds();
    let max_st = before_rep
        .max_short_term_sones
        .max(after_rep.max_short_term_sones);
    let active_gate = (0.05 * max_st).max(0.05);
    let base_sones = before_rep
        .mean_active_sones
        .max(after_rep.mean_active_sones)
        .max(0.05);

    // Per-ERB time-averaged excitation power and specific loudness (for
    // loudness-weighted steady spectral tilt/EQ delta) plus frame-by-frame
    // specific-loudness difference (for localized/transient edits).
    let mut sum_e_before = [0.0f64; N_ERB];
    let mut sum_e_after = [0.0f64; N_ERB];
    let mut sum_n_before = [0.0f64; N_ERB];
    let mut sum_n_after = [0.0f64; N_ERB];
    let mut active_frames = 0usize;
    let mut frame_diff_sones: Vec<f64> = Vec::with_capacity(frames);
    let mut sum_diff_sones = 0.0f64;

    for t in 0..frames {
        let st_b = before_rep.short_term_sones[t];
        let st_a = after_rep.short_term_sones[t];
        if st_b < active_gate && st_a < active_gate {
            continue;
        }
        active_frames += 1;

        let eb = &before_rep.excitation[t];
        let ea = &after_rep.excitation[t];
        let nb = &before_rep.specific_loudness[t];
        let na = &after_rep.specific_loudness[t];

        let mut f_diff = 0.0f64;
        for z in 0..N_ERB {
            sum_e_before[z] += eb[z];
            sum_e_after[z] += ea[z];
            sum_n_before[z] += nb[z];
            sum_n_after[z] += na[z];
            f_diff += (na[z] - nb[z]).abs();
        }
        sum_diff_sones += f_diff;
        frame_diff_sones.push(f_diff);
    }

    if active_frames == 0 {
        let overall_d_prime = level_d_prime;
        return AudioDiffReport {
            before_lufs,
            after_lufs,
            level_delta_db,
            level_audibility_ratio: level_ratio,
            level_d_prime,
            level_tier,
            loudness_match_gain_db: match_gain_db,
            overall_audibility_ratio: level_ratio,
            overall_d_prime,
            overall_tier: level_tier,
            audible: level_ratio >= 1.0,
            ..AudioDiffReport::silent_identical()
        };
    }

    let inv_frames = 1.0 / active_frames as f64;

    // 1. Steady-state loudness-matched ERB spectral delta, weighted by each
    //    ERB channel's perceptual specific loudness so near-silent skirt/sidelobe
    //    bands never drown out audible spectral changes.
    let mut w_sq_sum = 0.0f64;
    let mut w_total = 0.0f64;
    let mut reg_w_sum = [0.0f64; N_REGIONS];
    let mut reg_w_tot = [0.0f64; N_REGIONS];

    for z in 0..N_ERB {
        let mean_b = sum_e_before[z] * inv_frames;
        let mean_a = sum_e_after[z] * inv_frames;
        let floor_z = 10.0 * e_thrq[z];
        if mean_b.max(mean_a) <= floor_z {
            continue;
        }
        let w = (sum_n_before[z] * inv_frames).max(sum_n_after[z] * inv_frames);
        if w <= 1e-4 {
            continue;
        }
        let delta_db = (10.0 * ((mean_a + floor_z * 0.1) / (mean_b + floor_z * 0.1)).log10())
            .clamp(-24.0, 24.0);
        w_sq_sum += w * delta_db * delta_db;
        w_total += w;

        let r_idx = region_index(FreqRegion::from_hz(center_hz[z]));
        reg_w_sum[r_idx] += w * delta_db;
        reg_w_tot[r_idx] += w;
    }

    let erb_rms_diff_db = if w_total > 1e-9 {
        (w_sq_sum / w_total).sqrt()
    } else {
        0.0
    };

    // Require a region to carry at least 3% of total active loudness to headline
    // `top_changed_region` (avoids flagging sub-audible skirt bands).
    let min_region_weight = (0.03 * w_total).max(1e-4);
    let mut region_deltas_db = [0.0f64; N_REGIONS];
    let mut max_region_delta_db = 0.0f64;
    let mut top_changed_region = None;
    for (i, &reg) in FreqRegion::ALL.iter().enumerate() {
        if reg_w_tot[i] > 1e-9 {
            let d = reg_w_sum[i] / reg_w_tot[i];
            region_deltas_db[i] = d;
            if reg_w_tot[i] >= min_region_weight && d.abs() > max_region_delta_db.abs() {
                max_region_delta_db = d;
                top_changed_region = Some(reg);
            }
        }
    }
    if max_region_delta_db.abs() < 0.05 {
        top_changed_region = None;
    }

    let spectral_ratio = (erb_rms_diff_db / SPECTRAL_DIFF_JND_DB)
        .max(max_region_delta_db.abs() / TONAL_EXCESS_JND_DB);
    let spectral_d_prime = ratio_to_d_prime(spectral_ratio);
    let spectral_tier = AudibilityTier::from_ratio(spectral_ratio);

    // 2. Time-localized specific-loudness change (mean and 95th-percentile frame).
    let diff_mean_sones = sum_diff_sones * inv_frames;
    let diff_mean_pct = (100.0 * diff_mean_sones / base_sones).clamp(0.0, 200.0);

    frame_diff_sones.sort_by(f64::total_cmp);
    let p95_idx = ((frame_diff_sones.len() as f64 * 0.95).floor() as usize)
        .min(frame_diff_sones.len().saturating_sub(1));
    let diff_p95_sones = frame_diff_sones[p95_idx];
    let diff_p95_pct = (100.0 * diff_p95_sones / base_sones).clamp(0.0, 200.0);

    let diff_ratio =
        (diff_mean_pct / DIFF_MEAN_LOUDNESS_JND_PCT).max(diff_p95_pct / DIFF_P95_LOUDNESS_JND_PCT);
    let diff_d_prime = ratio_to_d_prime(diff_ratio);
    let diff_tier = AudibilityTier::from_ratio(diff_ratio);

    let overall_ratio = level_ratio.max(spectral_ratio).max(diff_ratio);
    let overall_d_prime = ratio_to_d_prime(overall_ratio);
    let overall_tier = AudibilityTier::from_ratio(overall_ratio);

    AudioDiffReport {
        before_lufs,
        after_lufs,
        level_delta_db,
        level_audibility_ratio: level_ratio,
        level_d_prime,
        level_tier,
        loudness_match_gain_db: match_gain_db,
        erb_rms_diff_db,
        max_region_delta_db,
        top_changed_region,
        region_deltas_db,
        spectral_audibility_ratio: spectral_ratio,
        spectral_d_prime,
        spectral_tier,
        diff_mean_sones,
        diff_mean_pct,
        diff_p95_pct,
        diff_audibility_ratio: diff_ratio,
        diff_d_prime,
        diff_tier,
        overall_audibility_ratio: overall_ratio,
        overall_d_prime,
        overall_tier,
        audible: overall_ratio >= 1.0,
    }
}

#[inline]
fn region_index(r: FreqRegion) -> usize {
    match r {
        FreqRegion::Sub => 0,
        FreqRegion::LowMid => 1,
        FreqRegion::Mid => 2,
        FreqRegion::Presence => 3,
        FreqRegion::Air => 4,
    }
}
