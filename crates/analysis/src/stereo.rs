//! Stereo image, mono phase compatibility, and technical audio artifact
//! analysis (digital clipping, DC offset, and sample-level clicks/glitches).
//!
//! Every measurement is reported in physical units alongside human-calibrated
//! JND ratios (`audibility_ratio`, `d_prime`, `AudibilityTier`). All functions
//! are total and never panic on empty, tiny, or non-finite inputs.

use std::f64::consts::PI;

use crate::lufs::true_peak_db_stereo;
use crate::timing::{ratio_to_d_prime, AudibilityTier};

/// Excess mono-sum phase-cancellation JND (dB beyond uncorrelated baseline).
/// Applies only when L/R correlation is negative so normal panning and wide
/// uncorrelated stereo never trigger false phase-cancellation alerts.
pub const PHASE_CANCEL_JND_DB: f64 = 2.0;

/// Broadband L/R stereo balance tilt JND (dB).
pub const STEREO_BALANCE_JND_DB: f64 = 1.5;

/// Low-end (< 150 Hz) mono-sum loudness loss JND (dB).
pub const LOW_END_MONO_JND_DB: f64 = 2.0;

/// Cutoff frequency for the low-end mono-compatibility check (Hz).
pub const LOW_END_CUTOFF_HZ: f64 = 150.0;

/// Consecutive full-scale clipped samples JND (~63 µs flat-top at 48 kHz).
pub const CLIP_RUN_JND_SAMPLES: f64 = 3.0;

/// Inter-sample true-peak overshoot above 0.0 dBTP JND (dB).
pub const TRUE_PEAK_OVERSHOOT_JND_DB: f64 = 1.0;

/// Audible / headroom-stealing DC offset JND (linear full scale = −40 dBFS).
pub const DC_OFFSET_JND: f64 = 0.01;

/// Sample discontinuity / click JND amplitude (linear full scale ≈ −26 dBFS).
pub const CLICK_JND_AMP: f64 = 0.05;

/// Minimum discontinuity amplitude considered an audible click (≈ −32 dBFS).
const CLICK_AMP_FLOOR: f64 = 0.025;
/// Minimum crest ratio of 3rd-order difference peak over surrounding ±40 ms
/// 3rd-largest 1 ms block peaks (rejects sawtooths and drum/hat noise bursts).
const CLICK_CREST_FLOOR: f64 = 12.0;
/// Full-scale clip threshold (−0.009 dBFS).
const CLIP_SAMPLE_THRESH: f64 = 0.999;
/// Strict digital overshoot threshold (> 0 dBFS float).
const CLIP_OVER_THRESH: f64 = 1.0001;
/// Merge click detections within this window (seconds).
const CLICK_MERGE_SEC: f64 = 0.010;
/// Cap on reported individual click events.
const MAX_CLICK_EVENTS: usize = 20;

/// Low-end (< 150 Hz) stereo and mono-compatibility metrics.
#[derive(Debug, Clone, Copy)]
pub struct LowEndStereoReport {
    pub cutoff_hz: f64,
    /// True when low-end energy is non-trivial (within 24 dB of broadband power).
    pub active: bool,
    pub correlation: f64,
    pub width: f64,
    pub mono_loss_db: f64,
    pub jnd_db: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// Broadband + low-end stereo image and phase compatibility report.
#[derive(Debug, Clone, Copy)]
pub struct StereoReport {
    /// Pearson stereo correlation in `[-1.0, +1.0]` (`+1` mono, `0` uncorrelated, `-1` anti-phase).
    pub correlation: f64,
    /// Stereo width `rms(Side) / (rms(Mid) + rms(Side))` in `[0.0, 1.0]`.
    pub width: f64,
    /// L/R balance in dB (`+` right-heavy, `-` left-heavy, `0` centered).
    pub lr_balance_db: f64,
    /// Total power drop when summed to mono (`10*log10(0.5*(P_L+P_R)/P_M)`), dB.
    pub mono_loss_db: f64,
    /// Excess mono-sum loss caused specifically by negative L/R phase correlation, dB.
    pub phase_cancel_db: f64,
    pub phase_jnd_db: f64,
    pub phase_audibility_ratio: f64,
    pub phase_d_prime: f64,
    pub phase_tier: AudibilityTier,
    pub balance_jnd_db: f64,
    pub balance_audibility_ratio: f64,
    pub balance_d_prime: f64,
    pub balance_tier: AudibilityTier,
    pub low_end: LowEndStereoReport,
}

/// Digital clipping & inter-sample true-peak overshoot report.
#[derive(Debug, Clone, Copy)]
pub struct ClippingReport {
    /// Total clipped sample count across both channels.
    pub clipped_samples: usize,
    /// Number of distinct clipping runs (≥ 2 samples at `|x| >= 0.999` or ≥ 1 sample `> 1.0001`).
    pub clip_events: usize,
    /// Longest consecutive clipped sample run.
    pub max_clip_run: usize,
    /// Inter-sample true peak above `0.0 dBTP` (`0.0` if ≤ 0 dBTP).
    pub true_peak_overshoot_db: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// Hann-windowed DC offset report.
#[derive(Debug, Clone, Copy)]
pub struct DcOffsetReport {
    /// Max absolute DC offset across L and R channels (linear full scale).
    pub linear: f64,
    /// DC offset in dBFS, or `None` when below −120 dBFS.
    pub db: Option<f64>,
    pub jnd_linear: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// One detected sample-level click or splice discontinuity.
#[derive(Debug, Clone, Copy)]
pub struct ClickEvent {
    /// Timestamp from render start, seconds.
    pub time_sec: f64,
    /// Estimated discontinuity amplitude (linear full scale).
    pub amp: f64,
    /// Crest ratio of 3rd-order difference over surrounding ±40 ms background.
    pub crest: f64,
    /// Channel label (`"L"`, `"R"`, or `"L+R"`).
    pub channel: &'static str,
}

/// Click / discontinuity detection report.
#[derive(Debug, Clone)]
pub struct ClicksReport {
    pub count: usize,
    pub max_amp: f64,
    pub jnd_amp: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
    pub events: Vec<ClickEvent>,
}

/// Combined technical artifacts report for a stereo buffer.
#[derive(Debug, Clone)]
pub struct ArtifactReport {
    pub clipping: ClippingReport,
    pub dc_offset: DcOffsetReport,
    pub clicks: ClicksReport,
}

/// Analyze stereo image, L/R balance, broadband phase cancellation, and
/// low-end (< 150 Hz) mono compatibility on interleaved stereo `lr`.
pub fn analyze_stereo(lr: &[f32], rate: u32) -> StereoReport {
    let n_frames = lr.len() / 2;
    if rate == 0 || n_frames == 0 {
        return neutral_stereo_report();
    }

    let mut sum_ll = 0.0_f64;
    let mut sum_rr = 0.0_f64;
    let mut sum_lr = 0.0_f64;
    let mut sum_mm = 0.0_f64;
    let mut sum_ss = 0.0_f64;

    let mut lp_l = Lowpass2::butterworth(LOW_END_CUTOFF_HZ, f64::from(rate));
    let mut lp_r = Lowpass2::butterworth(LOW_END_CUTOFF_HZ, f64::from(rate));
    let mut lo_ll = 0.0_f64;
    let mut lo_rr = 0.0_f64;
    let mut lo_lr = 0.0_f64;
    let mut lo_mm = 0.0_f64;
    let mut lo_ss = 0.0_f64;

    for ch in lr.chunks_exact(2) {
        let l = clean(ch[0]);
        let r = clean(ch[1]);
        sum_ll += l * l;
        sum_rr += r * r;
        sum_lr += l * r;
        let m = 0.5 * (l + r);
        let s = 0.5 * (l - r);
        sum_mm += m * m;
        sum_ss += s * s;

        let ll = lp_l.process(l);
        let rr = lp_r.process(r);
        lo_ll += ll * ll;
        lo_rr += rr * rr;
        lo_lr += ll * rr;
        let lm = 0.5 * (ll + rr);
        let ls = 0.5 * (ll - rr);
        lo_mm += lm * lm;
        lo_ss += ls * ls;
    }

    let avg_power = 0.5 * (sum_ll + sum_rr) / n_frames as f64;
    if avg_power < 1e-10 {
        return neutral_stereo_report();
    }

    let denom = (sum_ll * sum_rr).sqrt();
    let correlation = if denom > 1e-15 {
        (sum_lr / denom).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let rms_m = (sum_mm / n_frames as f64).sqrt();
    let rms_s = (sum_ss / n_frames as f64).sqrt();
    let width = if rms_m + rms_s > 1e-15 {
        (rms_s / (rms_m + rms_s)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let lr_balance_db = (10.0 * ((sum_rr + 1e-15) / (sum_ll + 1e-15)).log10()).clamp(-40.0, 40.0);

    let avg_energy = 0.5 * (sum_ll + sum_rr);
    let mono_loss_db = (10.0 * (avg_energy / sum_mm.max(1e-15)).log10()).clamp(0.0, 40.0);

    // Only negative L/R correlation represents true phase cancellation beyond
    // normal panning or uncorrelated stereo width.
    let phase_cancel_db = if sum_lr < 0.0 {
        let uncorr_mid = 0.25 * (sum_ll + sum_rr);
        (10.0 * (uncorr_mid / sum_mm.max(1e-15)).log10()).clamp(0.0, 40.0)
    } else {
        0.0
    };
    let phase_audibility_ratio = phase_cancel_db / PHASE_CANCEL_JND_DB;
    let phase_d_prime = ratio_to_d_prime(phase_audibility_ratio);
    let phase_tier = AudibilityTier::from_ratio(phase_audibility_ratio);

    let balance_audibility_ratio = lr_balance_db.abs() / STEREO_BALANCE_JND_DB;
    let balance_d_prime = ratio_to_d_prime(balance_audibility_ratio);
    let balance_tier = AudibilityTier::from_ratio(balance_audibility_ratio);

    let lo_avg_energy = 0.5 * (lo_ll + lo_rr);
    let lo_avg_power = lo_avg_energy / n_frames as f64;
    let low_end_active = lo_avg_power >= 1e-8 && lo_avg_energy >= avg_energy * 0.004; // within ~24 dB

    let low_end = if low_end_active {
        let lo_denom = (lo_ll * lo_rr).sqrt();
        let lo_corr = if lo_denom > 1e-15 {
            (lo_lr / lo_denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let lo_rms_m = (lo_mm / n_frames as f64).sqrt();
        let lo_rms_s = (lo_ss / n_frames as f64).sqrt();
        let lo_width = if lo_rms_m + lo_rms_s > 1e-15 {
            (lo_rms_s / (lo_rms_m + lo_rms_s)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let lo_mono_loss = (10.0 * (lo_avg_energy / lo_mm.max(1e-15)).log10()).clamp(0.0, 40.0);
        let lo_ratio = lo_mono_loss / LOW_END_MONO_JND_DB;
        LowEndStereoReport {
            cutoff_hz: LOW_END_CUTOFF_HZ,
            active: true,
            correlation: lo_corr,
            width: lo_width,
            mono_loss_db: lo_mono_loss,
            jnd_db: LOW_END_MONO_JND_DB,
            audibility_ratio: lo_ratio,
            d_prime: ratio_to_d_prime(lo_ratio),
            tier: AudibilityTier::from_ratio(lo_ratio),
        }
    } else {
        LowEndStereoReport {
            cutoff_hz: LOW_END_CUTOFF_HZ,
            active: false,
            correlation: 1.0,
            width: 0.0,
            mono_loss_db: 0.0,
            jnd_db: LOW_END_MONO_JND_DB,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
        }
    };

    StereoReport {
        correlation,
        width,
        lr_balance_db,
        mono_loss_db,
        phase_cancel_db,
        phase_jnd_db: PHASE_CANCEL_JND_DB,
        phase_audibility_ratio,
        phase_d_prime,
        phase_tier,
        balance_jnd_db: STEREO_BALANCE_JND_DB,
        balance_audibility_ratio,
        balance_d_prime,
        balance_tier,
        low_end,
    }
}

/// Analyze clipping, DC offset, and sample-level clicks/discontinuities on
/// interleaved stereo `lr`.
pub fn analyze_artifacts(lr: &[f32], rate: u32) -> ArtifactReport {
    analyze_artifacts_except(lr, rate, &[])
}

/// A drum hit's own attack: a click that starts within this window of a
/// known hit onset is the sample's designed transient, not an artifact.
const ATTACK_BEFORE_SEC: f64 = 0.001;
const ATTACK_AFTER_SEC: f64 = 0.003;

/// [`analyze_artifacts`], but clicks at `attacks_sec` (drum-hit onsets,
/// seconds into `lr`, any order) are not counted: a kick that starts at
/// full level is a hit, not a glitch.
pub fn analyze_artifacts_except(lr: &[f32], rate: u32, attacks_sec: &[f64]) -> ArtifactReport {
    let n_frames = lr.len() / 2;
    if rate == 0 || n_frames == 0 {
        return empty_artifact_report();
    }

    let mut left = Vec::with_capacity(n_frames);
    let mut right = Vec::with_capacity(n_frames);
    for ch in lr.chunks_exact(2) {
        left.push(clean(ch[0]));
        right.push(clean(ch[1]));
    }

    let clipping = analyze_clipping(&left, &right, lr);
    let dc_offset = analyze_dc_offset(&left, &right);
    let clicks = analyze_clicks(&left, &right, rate, attacks_sec);

    ArtifactReport {
        clipping,
        dc_offset,
        clicks,
    }
}

fn analyze_clipping(left: &[f64], right: &[f64], raw_lr: &[f32]) -> ClippingReport {
    let (s_l, e_l, m_l) = scan_channel_clipping(left);
    let (s_r, e_r, m_r) = scan_channel_clipping(right);
    let clipped_samples = s_l + s_r;
    let clip_events = e_l + e_r;
    let max_clip_run = m_l.max(m_r);

    let tp = true_peak_db_stereo(raw_lr);
    let true_peak_overshoot_db = if tp.is_finite() && tp > 0.0 {
        f64::from(tp)
    } else {
        0.0
    };

    let audibility_ratio = if clip_events == 0 && true_peak_overshoot_db <= 0.0 {
        0.0
    } else {
        let run_ratio = max_clip_run as f64 / CLIP_RUN_JND_SAMPLES;
        let count_ratio = (clip_events as f64 / 4.0).min(4.0);
        let tp_ratio = true_peak_overshoot_db / TRUE_PEAK_OVERSHOOT_JND_DB;
        run_ratio.max(count_ratio).max(tp_ratio)
    };

    ClippingReport {
        clipped_samples,
        clip_events,
        max_clip_run,
        true_peak_overshoot_db,
        audibility_ratio,
        d_prime: ratio_to_d_prime(audibility_ratio),
        tier: AudibilityTier::from_ratio(audibility_ratio),
    }
}

fn scan_channel_clipping(ch: &[f64]) -> (usize, usize, usize) {
    let mut clipped_samples = 0usize;
    let mut clip_events = 0usize;
    let mut max_run = 0usize;

    let mut run = 0usize;
    let mut run_has_over = false;

    let flush = |run: usize,
                 run_has_over: bool,
                 clipped_samples: &mut usize,
                 clip_events: &mut usize,
                 max_run: &mut usize| {
        if run >= 2 || (run == 1 && run_has_over) {
            *clipped_samples += run;
            *clip_events += 1;
            if run > *max_run {
                *max_run = run;
            }
        }
    };

    for &x in ch {
        let ax = x.abs();
        if ax >= CLIP_SAMPLE_THRESH {
            run += 1;
            if ax > CLIP_OVER_THRESH {
                run_has_over = true;
            }
        } else if run > 0 {
            flush(
                run,
                run_has_over,
                &mut clipped_samples,
                &mut clip_events,
                &mut max_run,
            );
            run = 0;
            run_has_over = false;
        }
    }
    if run > 0 {
        flush(
            run,
            run_has_over,
            &mut clipped_samples,
            &mut clip_events,
            &mut max_run,
        );
    }

    (clipped_samples, clip_events, max_run)
}

/// Hann-windowed DC offset estimator: exact unity gain at 0 Hz with O(1/N³)
/// sidelobe leakage so partial low-frequency cycles never cause false DC.
fn analyze_dc_offset(left: &[f64], right: &[f64]) -> DcOffsetReport {
    let n = left.len();
    if n < 8 {
        return DcOffsetReport {
            linear: 0.0,
            db: None,
            jnd_linear: DC_OFFSET_JND,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
        };
    }
    let denom = (n - 1) as f64;
    let mut w_sum = 0.0_f64;
    let mut sum_l = 0.0_f64;
    let mut sum_r = 0.0_f64;
    for i in 0..n {
        let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos());
        w_sum += w;
        sum_l += w * left[i];
        sum_r += w * right[i];
    }
    let dc_l = if w_sum > 0.0 {
        (sum_l / w_sum).abs()
    } else {
        0.0
    };
    let dc_r = if w_sum > 0.0 {
        (sum_r / w_sum).abs()
    } else {
        0.0
    };
    let linear = dc_l.max(dc_r);
    let db = if linear > 1e-6 {
        Some(20.0 * linear.log10())
    } else {
        None
    };
    let audibility_ratio = linear / DC_OFFSET_JND;
    DcOffsetReport {
        linear,
        db,
        jnd_linear: DC_OFFSET_JND,
        audibility_ratio,
        d_prime: ratio_to_d_prime(audibility_ratio),
        tier: AudibilityTier::from_ratio(audibility_ratio),
    }
}

/// 3rd-order finite-difference impulsive click detector with ±40 ms
/// 3rd-largest 1 ms block-peak background rejection (immune to periodic
/// sawtooths and sustained drum/hi-hat transients).
fn analyze_clicks(left: &[f64], right: &[f64], rate: u32, attacks_sec: &[f64]) -> ClicksReport {
    let mut raw = detect_channel_clicks(left, rate, "L");
    raw.extend(detect_channel_clicks(right, rate, "R"));
    raw.retain(|ev| {
        !attacks_sec
            .iter()
            .any(|&a| (a - ATTACK_BEFORE_SEC..=a + ATTACK_AFTER_SEC).contains(&ev.time_sec))
    });
    if raw.is_empty() {
        return ClicksReport {
            count: 0,
            max_amp: 0.0,
            jnd_amp: CLICK_JND_AMP,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
            events: Vec::new(),
        };
    }

    raw.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    let mut merged: Vec<ClickEvent> = Vec::with_capacity(raw.len());
    for ev in raw {
        if let Some(last) = merged.last_mut() {
            if ev.time_sec - last.time_sec <= CLICK_MERGE_SEC {
                if ev.channel != last.channel {
                    last.channel = "L+R";
                }
                if ev.amp > last.amp {
                    last.amp = ev.amp;
                    last.crest = ev.crest;
                    last.time_sec = ev.time_sec;
                }
                continue;
            }
        }
        merged.push(ev);
    }

    let count = merged.len();
    let max_amp = merged.iter().map(|e| e.amp).fold(0.0_f64, f64::max);
    let audibility_ratio = max_amp / CLICK_JND_AMP;
    merged.sort_by(|a, b| {
        b.amp
            .total_cmp(&a.amp)
            .then_with(|| a.time_sec.total_cmp(&b.time_sec))
    });
    merged.truncate(MAX_CLICK_EVENTS);

    ClicksReport {
        count,
        max_amp,
        jnd_amp: CLICK_JND_AMP,
        audibility_ratio,
        d_prime: ratio_to_d_prime(audibility_ratio),
        tier: AudibilityTier::from_ratio(audibility_ratio),
        events: merged,
    }
}

fn detect_channel_clicks(ch: &[f64], rate: u32, label: &'static str) -> Vec<ClickEvent> {
    let n = ch.len();
    let block_len = ((rate as usize) / 1000).max(8); // ~1 ms blocks
    if n < block_len * 8 || n < 16 {
        return Vec::new();
    }

    let n_blocks = n / block_len;
    let mut block_max = vec![0.0_f64; n_blocks];
    let mut block_idx = vec![0usize; n_blocks];

    // Skip the first/last 3 samples so render-window truncation is never flagged.
    let end = n.saturating_sub(3);
    for i in 3..end {
        let d3 = (ch[i] - 3.0 * ch[i - 1] + 3.0 * ch[i - 2] - ch[i - 3]).abs();
        let b = i / block_len;
        if b < n_blocks && d3 > block_max[b] {
            block_max[b] = d3;
            block_idx[b] = i;
        }
    }

    let min_d3 = 3.0 * CLICK_AMP_FLOOR;
    let rate_f = f64::from(rate);
    let mut out = Vec::new();
    let mut scratch: Vec<f64> = Vec::with_capacity(40);

    for b in 0..n_blocks {
        let pk = block_max[b];
        if pk < min_d3 {
            continue;
        }
        // Require block to be a local maximum vs. immediate neighbor blocks.
        if b > 0 && block_max[b - 1] > pk {
            continue;
        }
        if b + 1 < n_blocks && block_max[b + 1] >= pk {
            continue;
        }

        // Left background: blocks [b-40 .. b-2) (~40 ms), taking 3rd-largest.
        scratch.clear();
        if b >= 3 {
            let l_lo = b.saturating_sub(40);
            let l_hi = b - 2;
            scratch.extend_from_slice(&block_max[l_lo..l_hi]);
        }
        let bg_left = kth_largest(&mut scratch, 3);

        // Right background: blocks [b+3 .. b+41) (~40 ms), taking 3rd-largest.
        scratch.clear();
        if b + 3 < n_blocks {
            let r_lo = b + 3;
            let r_hi = (b + 41).min(n_blocks);
            scratch.extend_from_slice(&block_max[r_lo..r_hi]);
        }
        let bg_right = kth_largest(&mut scratch, 3);

        let bg = bg_left.max(bg_right).max(1e-5);
        let crest = pk / bg;
        if crest >= CLICK_CREST_FLOOR {
            let amp = pk / 3.0;
            out.push(ClickEvent {
                time_sec: block_idx[b] as f64 / rate_f,
                amp,
                crest,
                channel: label,
            });
        }
    }

    out
}

/// Return the k-th largest element (1-indexed; falls back to smallest if
/// `vals.len() < k`, or `0.0` if empty).
fn kth_largest(vals: &mut [f64], k: usize) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| b.total_cmp(a));
    vals[(k.saturating_sub(1)).min(vals.len() - 1)]
}

fn clean(v: f32) -> f64 {
    if v.is_finite() {
        f64::from(v)
    } else {
        0.0
    }
}

/// 2nd-order Butterworth lowpass biquad (Direct Form II transposed).
struct Lowpass2 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Lowpass2 {
    fn butterworth(fc: f64, sr: f64) -> Self {
        let fc = fc.clamp(10.0, 0.45 * sr);
        let w0 = 2.0 * PI * fc / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / std::f64::consts::SQRT_2;
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w0) * 0.5) / a0,
            b1: (1.0 - cos_w0) / a0,
            b2: ((1.0 - cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

fn neutral_stereo_report() -> StereoReport {
    StereoReport {
        correlation: 1.0,
        width: 0.0,
        lr_balance_db: 0.0,
        mono_loss_db: 0.0,
        phase_cancel_db: 0.0,
        phase_jnd_db: PHASE_CANCEL_JND_DB,
        phase_audibility_ratio: 0.0,
        phase_d_prime: 0.0,
        phase_tier: AudibilityTier::Imperceptible,
        balance_jnd_db: STEREO_BALANCE_JND_DB,
        balance_audibility_ratio: 0.0,
        balance_d_prime: 0.0,
        balance_tier: AudibilityTier::Imperceptible,
        low_end: LowEndStereoReport {
            cutoff_hz: LOW_END_CUTOFF_HZ,
            active: false,
            correlation: 1.0,
            width: 0.0,
            mono_loss_db: 0.0,
            jnd_db: LOW_END_MONO_JND_DB,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
        },
    }
}

fn empty_artifact_report() -> ArtifactReport {
    ArtifactReport {
        clipping: ClippingReport {
            clipped_samples: 0,
            clip_events: 0,
            max_clip_run: 0,
            true_peak_overshoot_db: 0.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
        },
        dc_offset: DcOffsetReport {
            linear: 0.0,
            db: None,
            jnd_linear: DC_OFFSET_JND,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
        },
        clicks: ClicksReport {
            count: 0,
            max_amp: 0.0,
            jnd_amp: CLICK_JND_AMP,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: AudibilityTier::Imperceptible,
            events: Vec::new(),
        },
    }
}
