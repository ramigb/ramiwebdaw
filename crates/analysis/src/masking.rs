//! Ground-truth partial-loudness masking, tonal balance (mud / harshness),
//! and master-limiter pumping analysis built on [`crate::auditory`].
//!
//! References:
//! - Moore, Glasberg & Baer (1997), JAES 45(4):224–240 (partial loudness)
//! - Glasberg & Moore (2002, 2005), JAES (time-varying & partial loudness)
//! - Zwicker & Fastl (2007), *Psychoacoustics* 3rd ed. (forward masking)
//! - Toole & Olive (1988), Bucklein (1981), JAES (broadband EQ JND)
//! - Viemeister (1979), JASA 66(5):1364–1380 (TMTF / pumping modulation JND)

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use std::f64::consts::PI;

use crate::auditory::{
    erb_hz, outer_middle_ear_db, AuditoryModel, AuditoryRepresentation, AUDITORY_HOP_SEC, N_ERB,
};
use crate::timing::{ratio_to_d_prime, AudibilityTier};

/// Effective loudness-attenuation JND for masking burial in a mix (dB).
/// ~2.0 dB attenuation corresponds to ~13% partial-loudness loss.
pub const MASKING_JND_DB: f64 = 2.0;
/// Static burial reference: the mix halves the track's loudness (−10 dB
/// equivalent, one step of the sone scale). Every part of a mix is partly
/// masked, so the change JND above would call every track "obvious".
pub const BURIED_DB: f64 = 10.0;

/// Broadband spectral-tilt excess JND for mud (150–500 Hz) and harshness
/// (2–6 kHz) relative to a neutral pink-noise reference (Toole & Olive 1988).
pub const TONAL_EXCESS_JND_DB: f64 = 2.0;

/// Periodic gain-reduction pumping JND in the 1.5–12 Hz Viemeister band (dB
/// peak-to-valley modulation depth).
pub const PUMPING_JND_DB: f64 = 1.5;

/// Simultaneous signal-to-masker excitation ratio at masked threshold inside
/// one ERB (~−4 dB, Zwicker & Fastl 2007 / Moore 1997).
const MASK_THRESHOLD_K: f64 = 0.39810717; // 10^(-4/10)

/// Forward temporal masking decay time constant (seconds).
const FORWARD_MASK_TAU_SEC: f64 = 0.045;

/// Number of named perceptual frequency regions.
pub const N_REGIONS: usize = 5;

/// Named frequency regions matching mixing vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreqRegion {
    Sub,
    LowMid,
    Mid,
    Presence,
    Air,
}

impl FreqRegion {
    pub const ALL: [Self; N_REGIONS] = [
        Self::Sub,
        Self::LowMid,
        Self::Mid,
        Self::Presence,
        Self::Air,
    ];

    pub fn from_hz(f: f64) -> Self {
        if f < 120.0 {
            Self::Sub
        } else if f < 500.0 {
            Self::LowMid
        } else if f < 2000.0 {
            Self::Mid
        } else if f < 6000.0 {
            Self::Presence
        } else {
            Self::Air
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sub => "sub",
            Self::LowMid => "low_mid",
            Self::Mid => "mid",
            Self::Presence => "presence",
            Self::Air => "air",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sub => "sub (40-120 Hz)",
            Self::LowMid => "low_mid (120-500 Hz)",
            Self::Mid => "mid (500-2000 Hz)",
            Self::Presence => "presence (2-6 kHz)",
            Self::Air => "air (6-15 kHz)",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Sub => 0,
            Self::LowMid => 1,
            Self::Mid => 2,
            Self::Presence => 3,
            Self::Air => 4,
        }
    }
}

/// One analyzed stem (track or wet return bus) entering the masking model.
pub struct StemAuditory<'a> {
    pub id: String,
    pub label: String,
    pub is_return: bool,
    pub rep: &'a AuditoryRepresentation,
}

/// One culprit track or return bus responsible for masking or spectral buildup.
#[derive(Debug, Clone)]
pub struct MaskingCulprit {
    pub id: String,
    pub label: String,
    pub share_pct: f64,
}

/// Partial-loudness masking report for a single target track against the rest
/// of the mix (all other tracks + all wet return buses).
#[derive(Debug, Clone)]
pub struct TrackMasking {
    pub id: String,
    pub label: String,
    /// Unmasked active mean loudness of this track alone (sones).
    pub unmasked_sones: f64,
    /// Effective surviving partial loudness inside the mix (sones).
    pub partial_sones: f64,
    /// Surviving fraction `partial / unmasked` in `0..=1`.
    pub survival: f64,
    /// Percentage of perceptual loudness lost to masking (`0..=100`).
    pub masked_pct: f64,
    /// Equivalent level attenuation in dB (loudness halves per −10 dB).
    pub effective_attenuation_db: f64,
    /// Fraction of this track's masking loss occurring in each region (`0..=1`).
    pub region_loss_share: [f64; N_REGIONS],
    /// Most-masked region (if any masking occurred).
    pub top_masked_region: Option<FreqRegion>,
    /// Top masker sources (tracks and wet returns) sorted by share descending.
    pub culprits: Vec<MaskingCulprit>,
    pub jnd_db: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// Tonal balance, mud (150–500 Hz), and harshness (2–6 kHz) assessment of the
/// mix against a neutral pink-noise ERB reference.
#[derive(Debug, Clone)]
pub struct TonalBalanceReport {
    /// Regional ERB level offset (dB) relative to neutral pink-noise reference
    /// (mean-centered across 100 Hz–8 kHz so pink noise reads `0.0 dB`).
    pub region_offset_db: [f64; N_REGIONS],
    /// Low-mid (150–500 Hz) excess over neutral reference, dB.
    pub mud_excess_db: f64,
    /// Number of stems sitting within 10 dB of the loudest stem in 150–500 Hz.
    pub low_mid_crowding: usize,
    pub mud_audibility_ratio: f64,
    pub mud_d_prime: f64,
    pub mud_tier: AudibilityTier,
    pub mud_culprits: Vec<MaskingCulprit>,
    /// Presence (2–6 kHz) excess over neutral reference, dB.
    pub harshness_excess_db: f64,
    pub harshness_audibility_ratio: f64,
    pub harshness_d_prime: f64,
    pub harshness_tier: AudibilityTier,
    pub harshness_culprits: Vec<MaskingCulprit>,
    pub jnd_db: f64,
}

/// Master-limiter / bus-dynamics pumping report.
#[derive(Debug, Clone)]
pub struct PumpingReport {
    /// Peak master gain reduction (`pre_master - post_master`), dB.
    pub max_gain_reduction_db: f64,
    /// Mean gain reduction over active frames, dB.
    pub mean_gain_reduction_db: f64,
    /// Periodic peak-to-valley modulation depth in the 1.5–12 Hz pumping band, dB.
    pub pumping_depth_db: f64,
    /// Dominant pumping modulation frequency (Hz) in 1.5–12 Hz, if any.
    pub dominant_rate_hz: Option<f64>,
    pub jnd_db: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// Compute exact ground-truth partial-loudness masking for every non-return
/// track against the sum of all other tracks and return buses.
pub fn analyze_masking(model: &AuditoryModel, stems: &[StemAuditory<'_>]) -> Vec<TrackMasking> {
    if stems.is_empty() {
        return Vec::new();
    }
    let n_frames = stems
        .iter()
        .map(|s| s.rep.excitation.len())
        .min()
        .unwrap_or(0);
    if n_frames == 0 {
        return Vec::new();
    }
    let center_hz = model.center_hz();
    let e_thrq = model.quiet_thresholds();
    let hop_sec = stems[0].rep.hop_sec.max(1e-4);
    let decay = (-hop_sec / FORWARD_MASK_TAU_SEC).exp();

    let mut out = Vec::new();

    for (target_idx, target) in stems.iter().enumerate() {
        if target.is_return {
            continue;
        }
        let max_st = target.rep.max_short_term_sones;
        if max_st < 0.05 {
            continue;
        }
        let active_gate = (0.05 * max_st).max(0.05);

        let mut total_unmasked = 0.0f64;
        let mut total_partial = 0.0f64;
        let mut active_frames = 0usize;
        let mut region_loss = [0.0f64; N_REGIONS];
        let mut culprit_weight = vec![0.0f64; stems.len()];
        let mut forward_mask = [0.0f64; N_ERB];

        for t in 0..n_frames {
            // Compute instantaneous masker excitation across all stems != target.
            let mut e_m_inst = [0.0f64; N_ERB];
            for (j, other) in stems.iter().enumerate() {
                if j == target_idx {
                    continue;
                }
                let ej = &other.rep.excitation[t];
                for z in 0..N_ERB {
                    e_m_inst[z] += ej[z];
                }
            }
            // Apply forward temporal masking floor.
            let mut e_m_eff = [0.0f64; N_ERB];
            for z in 0..N_ERB {
                forward_mask[z] = e_m_inst[z].max(decay * forward_mask[z]);
                e_m_eff[z] = forward_mask[z];
            }

            // Only score partial loudness when the target track is active.
            if target.rep.short_term_sones[t] < active_gate {
                continue;
            }
            active_frames += 1;

            let e_s = &target.rep.excitation[t];
            let n_s = &target.rep.specific_loudness[t];

            for z in 0..N_ERB {
                let ns = n_s[z];
                if ns <= 1e-9 {
                    continue;
                }
                let es = e_s[z];
                let em = e_m_eff[z];
                let e_thrm = MASK_THRESHOLD_K * em + e_thrq[z];

                let n_partial = if em <= 1e-12 {
                    ns
                } else if es <= e_thrm {
                    0.0
                } else {
                    // Moore, Glasberg & Baer 1997 (E_SIG >= E_THRN): loudness of
                    // signal+masker minus the masker's loudness at threshold,
                    // scaled by (E_THRN/E_SIG)^0.3. A plain N(s+m) - N(m) keeps
                    // only ~15% of a sound against an equal-level masker
                    // (compressive N), where the model gives ~34%.
                    let n_tot = model.channel_specific_loudness(z, es + em);
                    let n_thr = model
                        .channel_specific_loudness(z, em * (1.0 + MASK_THRESHOLD_K) + e_thrq[z])
                        - model.channel_specific_loudness(z, e_thrq[z]);
                    let n = n_tot - n_thr * (e_thrm / es).powf(0.3);
                    n.clamp(0.0, ns)
                };

                total_unmasked += ns;
                total_partial += n_partial;

                let lost = (ns - n_partial).max(0.0);
                if lost > 0.0 {
                    let reg = FreqRegion::from_hz(center_hz[z]).index();
                    region_loss[reg] += lost;
                    let denom = e_m_inst[z];
                    if denom > 1e-12 {
                        for (j, other) in stems.iter().enumerate() {
                            if j == target_idx {
                                continue;
                            }
                            let share = other.rep.excitation[t][z] / denom;
                            culprit_weight[j] += lost * share;
                        }
                    }
                }
            }
        }

        if active_frames == 0 || total_unmasked <= 1e-9 {
            continue;
        }

        let survival = (total_partial / total_unmasked).clamp(0.0, 1.0);
        let masked_pct = 100.0 * (1.0 - survival);
        let effective_attenuation_db = -33.21928095 * survival.max(0.01).log10();
        let audibility_ratio = effective_attenuation_db / BURIED_DB;
        let d_prime = ratio_to_d_prime(audibility_ratio);
        let tier = AudibilityTier::from_ratio(audibility_ratio);

        let total_loss: f64 = region_loss.iter().sum();
        let mut region_loss_share = [0.0f64; N_REGIONS];
        let mut top_masked_region = None;
        if total_loss > 1e-9 {
            let mut best_i = 0usize;
            for i in 0..N_REGIONS {
                region_loss_share[i] = region_loss[i] / total_loss;
                if region_loss[i] > region_loss[best_i] {
                    best_i = i;
                }
            }
            top_masked_region = Some(FreqRegion::ALL[best_i]);
        }

        let total_culprit: f64 = culprit_weight.iter().sum();
        let mut culprits = Vec::new();
        if total_culprit > 1e-9 {
            for (j, &w) in culprit_weight.iter().enumerate() {
                let pct = 100.0 * w / total_culprit;
                if pct >= 5.0 {
                    culprits.push(MaskingCulprit {
                        id: stems[j].id.clone(),
                        label: stems[j].label.clone(),
                        share_pct: pct,
                    });
                }
            }
            culprits.sort_by(|a, b| b.share_pct.total_cmp(&a.share_pct));
            culprits.truncate(3);
        }

        out.push(TrackMasking {
            id: target.id.clone(),
            label: target.label.clone(),
            unmasked_sones: total_unmasked / active_frames as f64,
            partial_sones: total_partial / active_frames as f64,
            survival,
            masked_pct,
            effective_attenuation_db,
            region_loss_share,
            top_masked_region,
            culprits,
            jnd_db: BURIED_DB,
            audibility_ratio,
            d_prime,
            tier,
        });
    }

    out.sort_by(|a, b| b.audibility_ratio.total_cmp(&a.audibility_ratio));
    out
}

/// Analyze tonal balance, low-mid mud (150–500 Hz), and presence harshness
/// (2–6 kHz) of `mix_rep` relative to a neutral pink-noise ERB reference, plus
/// per-stem culprit attribution and low-mid crowding count.
pub fn analyze_tonal_balance(
    model: &AuditoryModel,
    mix_rep: &AuditoryRepresentation,
    stems: &[StemAuditory<'_>],
) -> TonalBalanceReport {
    let center_hz = model.center_hz();
    let pink_ref_db = pink_reference_erb_db(model);

    // Mean mix ERB excitation over active mix frames.
    let gate = (0.05 * mix_rep.max_short_term_sones).max(0.05);
    let mut mean_exc = [0.0f64; N_ERB];
    let mut act = 0usize;
    for (t, exc) in mix_rep.excitation.iter().enumerate() {
        if mix_rep.short_term_sones.get(t).copied().unwrap_or(0.0) >= gate {
            act += 1;
            for z in 0..N_ERB {
                mean_exc[z] += exc[z];
            }
        }
    }
    if act == 0 {
        return empty_tonal_report();
    }
    for v in &mut mean_exc {
        *v /= act as f64;
    }

    // Compare each ERB channel against pink reference in dB, normalized to 0 dB
    // mean over the core musical range (100 Hz – 8 kHz) so overall volume cancels.
    let mut delta_db = [0.0f64; N_ERB];
    let mut core_sum = 0.0f64;
    let mut core_cnt = 0usize;
    for z in 0..N_ERB {
        let mix_db = if mean_exc[z] > 1e-12 {
            10.0 * mean_exc[z].log10()
        } else {
            -120.0
        };
        delta_db[z] = mix_db - pink_ref_db[z];
        if center_hz[z] >= 100.0 && center_hz[z] <= 8000.0 && mean_exc[z] > 1e-12 {
            core_sum += delta_db[z];
            core_cnt += 1;
        }
    }
    let core_mean = if core_cnt > 0 {
        core_sum / core_cnt as f64
    } else {
        0.0
    };
    for d in &mut delta_db {
        *d -= core_mean;
    }

    // Aggregate regional offsets (mean dB offset per region).
    let mut reg_sum = [0.0f64; N_REGIONS];
    let mut reg_cnt = [0usize; N_REGIONS];
    for z in 0..N_ERB {
        if mean_exc[z] <= 1e-12 {
            continue;
        }
        let r = FreqRegion::from_hz(center_hz[z]).index();
        reg_sum[r] += delta_db[z];
        reg_cnt[r] += 1;
    }
    let mut region_offset_db = [0.0f64; N_REGIONS];
    for r in 0..N_REGIONS {
        if reg_cnt[r] > 0 {
            region_offset_db[r] = reg_sum[r] / reg_cnt[r] as f64;
        }
    }

    // Mud specifically evaluates 150–500 Hz; harshness evaluates 2–6 kHz.
    let mud_excess_db = band_mean_delta(&delta_db, &mean_exc, center_hz, 150.0, 500.0);
    let harshness_excess_db = band_mean_delta(&delta_db, &mean_exc, center_hz, 2000.0, 6000.0);

    // Stem culprit attribution + crowding count in 150–500 Hz and 2–6 kHz.
    let (mud_culprits, low_mid_crowding) =
        band_culprits_and_crowding(stems, center_hz, 150.0, 500.0);
    let (harshness_culprits, _) = band_culprits_and_crowding(stems, center_hz, 2000.0, 6000.0);

    // Only positive excess counts as mud / harshness (cuts aren't muddy/harsh).
    let mud_ratio = mud_excess_db.max(0.0) / TONAL_EXCESS_JND_DB;
    let harsh_ratio = harshness_excess_db.max(0.0) / TONAL_EXCESS_JND_DB;

    TonalBalanceReport {
        region_offset_db,
        mud_excess_db,
        low_mid_crowding,
        mud_audibility_ratio: mud_ratio,
        mud_d_prime: ratio_to_d_prime(mud_ratio),
        mud_tier: AudibilityTier::from_ratio(mud_ratio),
        mud_culprits,
        harshness_excess_db,
        harshness_audibility_ratio: harsh_ratio,
        harshness_d_prime: ratio_to_d_prime(harsh_ratio),
        harshness_tier: AudibilityTier::from_ratio(harsh_ratio),
        harshness_culprits,
        jnd_db: TONAL_EXCESS_JND_DB,
    }
}

/// Detect master-limiter / bus-compressor pumping by comparing `pre_master_fx`
/// and `master` stereo envelopes at 10 ms resolution and measuring periodic
/// modulation depth in the 1.5–12 Hz Viemeister (1979) TMTF band.
pub fn analyze_pumping(pre_master_lr: &[f32], post_master_lr: &[f32], rate: u32) -> PumpingReport {
    let frames = (pre_master_lr.len() / 2).min(post_master_lr.len() / 2);
    let hop = ((AUDITORY_HOP_SEC * f64::from(rate.max(1))).round() as usize).max(1);
    let n_blocks = frames / hop;
    if rate == 0 || n_blocks < 8 {
        return empty_pumping_report();
    }

    let mut gr_db = Vec::with_capacity(n_blocks);
    let mut max_gr = 0.0f64;
    let mut sum_gr = 0.0f64;
    let mut act = 0usize;

    for b in 0..n_blocks {
        let s0 = b * hop * 2;
        let s1 = s0 + hop * 2;
        let pre_ms = mean_square_slice(&pre_master_lr[s0..s1]);
        let post_ms = mean_square_slice(&post_master_lr[s0..s1]);
        if pre_ms > 1e-8 && post_ms > 1e-10 {
            let gr = (10.0 * (pre_ms / post_ms).log10()).max(0.0);
            max_gr = max_gr.max(gr);
            sum_gr += gr;
            act += 1;
            gr_db.push(gr);
        } else {
            gr_db.push(0.0);
        }
    }
    if act == 0 || max_gr < 0.05 {
        return empty_pumping_report();
    }
    let mean_gr = sum_gr / act as f64;

    // FFT of mean-removed gain-reduction curve to extract 1.5–12 Hz modulation.
    let nfft = gr_db.len().next_power_of_two().max(64);
    let mean_all = gr_db.iter().sum::<f64>() / gr_db.len() as f64;
    let mut buf = vec![Complex::new(0.0, 0.0); nfft];
    let n_len = gr_db.len();
    let mut win_sq = 0.0f64;
    for i in 0..n_len {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n_len - 1).max(1) as f64).cos();
        win_sq += w * w;
        buf[i] = Complex::new((gr_db[i] - mean_all) * w, 0.0);
    }
    let fft = FftPlanner::<f64>::new().plan_fft_forward(nfft);
    fft.process(&mut buf);

    let env_rate = f64::from(rate) / hop as f64; // ~100 Hz
    let mut band_power = 0.0f64;
    let mut best_bin = None;
    let mut best_pow = 0.0f64;
    let norm = 2.0 / (nfft as f64 * win_sq.max(1e-12));

    for (k, c) in buf.iter().enumerate().take(nfft / 2).skip(1) {
        let f = k as f64 * env_rate / nfft as f64;
        if (1.5..=12.0).contains(&f) {
            let p = (c.re * c.re + c.im * c.im) * norm;
            band_power += p;
            if p > best_pow {
                best_pow = p;
                best_bin = Some(f);
            }
        }
    }
    // Equivalent peak-to-valley modulation depth in dB = 2 * sqrt(2) * RMS_band,
    // capped at max_gr so sharp transient limiting cannot exceed true GR range.
    let pumping_depth_db = (2.0 * 2.0f64.sqrt() * band_power.sqrt()).min(max_gr);
    let audibility_ratio = pumping_depth_db / PUMPING_JND_DB;

    PumpingReport {
        max_gain_reduction_db: max_gr,
        mean_gain_reduction_db: mean_gr,
        pumping_depth_db,
        dominant_rate_hz: if pumping_depth_db >= 0.5 {
            best_bin
        } else {
            None
        },
        jnd_db: PUMPING_JND_DB,
        audibility_ratio,
        d_prime: ratio_to_d_prime(audibility_ratio),
        tier: AudibilityTier::from_ratio(audibility_ratio),
    }
}

fn pink_reference_erb_db(model: &AuditoryModel) -> [f64; N_ERB] {
    let mut sub_pow = [0.0f64; N_ERB * 2];
    for (m, dst) in sub_pow.iter_mut().enumerate() {
        let cam = 1.8 - 0.25 + 0.5 * m as f64;
        let fc = (10f64.powf(cam / 21.4) - 1.0) / 4.37e-3;
        // Pink noise power density ~ 1/f; bandwidth of a 0.5-Cam bin ~ 0.5 * ERB(f).
        let om_lin = 10f64.powf(outer_middle_ear_db(fc) / 10.0);
        *dst = (0.5 * erb_hz(fc) / fc.max(20.0)) * om_lin * 1e7;
    }
    let exc = model.sub_power_to_excitation(&sub_pow);
    let mut out = [0.0f64; N_ERB];
    for z in 0..N_ERB {
        out[z] = if exc[z] > 1e-12 {
            10.0 * exc[z].log10()
        } else {
            -120.0
        };
    }
    out
}

fn band_mean_delta(
    delta_db: &[f64; N_ERB],
    mean_exc: &[f64; N_ERB],
    center_hz: &[f64; N_ERB],
    f_lo: f64,
    f_hi: f64,
) -> f64 {
    let mut sum = 0.0;
    let mut cnt = 0usize;
    for z in 0..N_ERB {
        if center_hz[z] >= f_lo && center_hz[z] <= f_hi && mean_exc[z] > 1e-12 {
            sum += delta_db[z];
            cnt += 1;
        }
    }
    if cnt > 0 {
        sum / cnt as f64
    } else {
        0.0
    }
}

fn band_culprits_and_crowding(
    stems: &[StemAuditory<'_>],
    center_hz: &[f64; N_ERB],
    f_lo: f64,
    f_hi: f64,
) -> (Vec<MaskingCulprit>, usize) {
    let mut energies: Vec<(usize, f64)> = Vec::with_capacity(stems.len());
    for (idx, s) in stems.iter().enumerate() {
        let mut sum = 0.0f64;
        for frame in &s.rep.excitation {
            for z in 0..N_ERB {
                if center_hz[z] >= f_lo && center_hz[z] <= f_hi {
                    sum += frame[z];
                }
            }
        }
        let mean = sum / s.rep.excitation.len().max(1) as f64;
        if mean > 1e-6 {
            energies.push((idx, mean));
        }
    }
    let total: f64 = energies.iter().map(|(_, e)| *e).sum();
    let max_e = energies.iter().map(|(_, e)| *e).fold(0.0f64, f64::max);
    // Crowding: stems within 10 dB (factor 0.1 in power) of the loudest stem in band.
    let crowding = if max_e > 1e-6 {
        energies.iter().filter(|(_, e)| *e >= 0.1 * max_e).count()
    } else {
        0
    };

    let mut culprits = Vec::new();
    if total > 1e-9 {
        for (idx, e) in energies {
            let pct = 100.0 * e / total;
            if pct >= 8.0 {
                culprits.push(MaskingCulprit {
                    id: stems[idx].id.clone(),
                    label: stems[idx].label.clone(),
                    share_pct: pct,
                });
            }
        }
        culprits.sort_by(|a, b| b.share_pct.total_cmp(&a.share_pct));
        culprits.truncate(3);
    }
    (culprits, crowding)
}

fn mean_square_slice(xs: &[f32]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let sum: f64 = xs
        .iter()
        .map(|&v| {
            if v.is_finite() {
                f64::from(v) * f64::from(v)
            } else {
                0.0
            }
        })
        .sum();
    sum / xs.len() as f64
}

fn empty_tonal_report() -> TonalBalanceReport {
    TonalBalanceReport {
        region_offset_db: [0.0; N_REGIONS],
        mud_excess_db: 0.0,
        low_mid_crowding: 0,
        mud_audibility_ratio: 0.0,
        mud_d_prime: 0.0,
        mud_tier: AudibilityTier::Imperceptible,
        mud_culprits: Vec::new(),
        harshness_excess_db: 0.0,
        harshness_audibility_ratio: 0.0,
        harshness_d_prime: 0.0,
        harshness_tier: AudibilityTier::Imperceptible,
        harshness_culprits: Vec::new(),
        jnd_db: TONAL_EXCESS_JND_DB,
    }
}

fn empty_pumping_report() -> PumpingReport {
    PumpingReport {
        max_gain_reduction_db: 0.0,
        mean_gain_reduction_db: 0.0,
        pumping_depth_db: 0.0,
        dominant_rate_hz: None,
        jnd_db: PUMPING_JND_DB,
        audibility_ratio: 0.0,
        d_prime: 0.0,
        tier: AudibilityTier::Imperceptible,
    }
}
