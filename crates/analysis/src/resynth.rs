//! Sinusoidal + band-noise note resynthesis and multi-resolution STFT ruler.
//!
//! Pure deterministic DSP (no ML):
//! - [`analyze_note`] measures f0 via [`crate::pitch`], tracks up to
//!   [`MAX_PARTIALS`] partials near their own last frequency (capturing
//!   inharmonic / stretched piano partials), subtracts them spectrally, and
//!   keeps only a per-band noise energy envelope over [`BAND_CENTERS`].
//! - [`render_note`] rebuilds the note from additive sines + seeded band-pass
//!   noise, bit-for-bit deterministically.
//! - [`ruler`] scores a candidate against a target using loudness-matched
//!   multi-resolution log-magnitude STFT distance plus safety guards.

use std::f64::consts::{PI, SQRT_2};

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::biquad::Biquad;
use crate::{pitch, BAND_CENTERS};

/// Maximum number of sinusoidal partials tracked per note.
pub const MAX_PARTIALS: usize = 64;

/// Number of octave noise bands (matches [`BAND_CENTERS`]).
pub const NOISE_BANDS: usize = 10;

/// Multi-resolution STFT window sizes used by [`ruler`].
const RULER_FFT_SIZES: [usize; 3] = [512, 1024, 2048];

/// One tracked sinusoidal partial over analysis frames.
#[derive(Debug, Clone, PartialEq)]
pub struct PartialTrack {
    /// Amplitude-weighted mean frequency of this partial in Hz.
    pub mean_freq_hz: f32,
    /// Per-frame frequency in Hz (length == `NoteModel::num_frames`).
    pub freq_hz: Vec<f32>,
    /// Per-frame linear peak amplitude (length == `NoteModel::num_frames`).
    pub amp: Vec<f32>,
}

/// Parametric sinusoidal + band-noise model of a single pitched note.
///
/// Never stores raw residual audio samples: noise is represented strictly as
/// per-frame RMS energy envelopes across the 10 [`BAND_CENTERS`] octave bands.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteModel {
    /// Detected fundamental frequency in Hz.
    pub f0_hz: f32,
    /// Source duration in seconds.
    pub duration_sec: f32,
    /// Hop duration between frames in seconds (~5 ms).
    pub hop_sec: f32,
    /// Number of analysis frames.
    pub num_frames: usize,
    /// Tracked sinusoidal partials (at most [`MAX_PARTIALS`]).
    pub partials: Vec<PartialTrack>,
    /// Per-frame residual RMS amplitude in each of the 10 [`BAND_CENTERS`] bands.
    pub noise_bands: Vec<[f32; NOISE_BANDS]>,
}

/// Perceptual spectral distance + safety guards between a target and candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ruler {
    /// Mean multi-resolution (512/1024/2048) log-magnitude STFT distance at
    /// matched RMS loudness. Lower is closer; 0.0 is identical.
    pub distance: f32,
    /// `true` only when no guard tripped and distance is finite.
    pub passed: bool,
    /// Candidate exceeded `±1.001` full scale.
    pub clipping: bool,
    /// Candidate contained NaN or ±∞.
    pub non_finite: bool,
    /// Candidate had `|mean| > 0.02` DC offset.
    pub dc_offset: bool,
    /// Peak absolute amplitude of the raw candidate.
    pub peak: f32,
    /// Mean (DC) value of the raw candidate.
    pub dc: f32,
}

/// Continuous Hann window spectrum evaluated at normalized bin offset `u_w = u * (win / fft_len)`.
/// Normalized so `hann_kernel(0.0) == 1.0`.
#[inline]
fn hann_kernel(u_w: f64) -> f64 {
    let a = u_w.abs();
    if a < 1e-9 {
        return 1.0;
    }
    if (a - 1.0).abs() < 1e-7 {
        return 0.5;
    }
    let sinc = (PI * u_w).sin() / (PI * u_w);
    sinc / (1.0 - u_w * u_w)
}

/// Parabolic peak interpolation on log-magnitude spectrum around local maximum `bin`.
/// Returns `(fractional_bin, peak_linear_mag)`.
fn parabolic_peak(mag: &[f64], bin: usize) -> (f64, f64) {
    let eps = 1e-12;
    let m0 = mag[bin].max(eps);
    if bin == 0 || bin + 1 >= mag.len() {
        return (bin as f64, m0);
    }
    let lm1 = mag[bin - 1].max(eps).ln();
    let l0 = m0.ln();
    let lp1 = mag[bin + 1].max(eps).ln();
    let denom = lm1 - 2.0 * l0 + lp1;
    if denom >= -1e-12 {
        return (bin as f64, m0);
    }
    let delta = (0.5 * (lm1 - lp1) / denom).clamp(-0.5, 0.5);
    let peak_log = l0 - 0.25 * (lm1 - lp1) * delta;
    (bin as f64 + delta, peak_log.exp())
}

/// Find the strongest local maximum in `mag[lo..=hi]`, returning its bin index.
fn find_local_peak(mag: &[f64], lo: usize, hi: usize) -> Option<usize> {
    let lo = lo.max(1);
    let hi = hi.min(mag.len().saturating_sub(2));
    if lo > hi {
        return None;
    }
    let mut best_bin = None;
    let mut best_val = 0.0f64;
    for b in lo..=hi {
        let v = mag[b];
        if v >= mag[b - 1] && v >= mag[b + 1] && v > best_val {
            best_val = v;
            best_bin = Some(b);
        }
    }
    best_bin
}

/// Analyze a mono single-note buffer `x` at `rate` Hz into a [`NoteModel`].
///
/// Uses [`crate::pitch`] for `f0`, chooses an analysis window of at least ~4.5
/// periods (so low notes like C2 resolve individual partials), hops by ~5 ms,
/// tracks up to [`MAX_PARTIALS`] partials near each partial's own last
/// frequency, subtracts them spectrally, and measures per-band residual noise
/// RMS across [`BAND_CENTERS`].
pub fn analyze_note(x: &[f32], rate: u32) -> Result<NoteModel, String> {
    if rate == 0 {
        return Err("sample rate must be greater than 0".to_string());
    }
    if x.len() < 256 {
        return Err(format!(
            "audio is too short to analyze ({} samples; need at least 256 samples)",
            x.len()
        ));
    }

    let clean: Vec<f32> = x
        .iter()
        .map(|&s| if s.is_finite() { s } else { 0.0 })
        .collect();

    let p = pitch(&clean, rate).ok_or_else(|| {
        "could not detect a clear pitch in the audio; pass a single pitched note above -50 dBFS"
            .to_string()
    })?;
    let f0 = p.hz;
    if !f0.is_finite() || f0 < 20.0 {
        return Err(format!("detected pitch {f0:.2} Hz is out of range"));
    }

    let rate_f = f64::from(rate);
    // Window >= ~4.5 periods so C2 (65.4 Hz) partials resolve cleanly.
    let min_periods_win = (4.5 * rate_f / f0).ceil() as usize;
    let mut win = min_periods_win.clamp(1024, 16384);
    if win > clean.len() {
        win = clean.len().max(256);
    }
    // Keep win even for symmetric centering.
    if win % 2 == 1 {
        win = win.saturating_sub(1).max(256);
    }
    let half_win = win / 2;
    let fft_len = (win * 2).next_power_of_two().max(2048);
    let hop = ((rate_f * 0.005).round() as usize).max(1);
    let num_frames = clean.len().div_ceil(hop);
    let df = rate_f / fft_len as f64;
    let half_bins = fft_len / 2;

    // Symmetric Hann window centered at index 0 via circular shift (zero-phase FFT).
    let mut hann = vec![0.0f64; win];
    for (i, w) in hann.iter_mut().enumerate() {
        let phase = 2.0 * PI * i as f64 / win as f64;
        *w = 0.5 * (1.0 - phase.cos());
    }

    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(fft_len);

    // Precompute zero-phase STFT frames, magnitude spectra, and effective window sums.
    let mut spectra: Vec<Vec<Complex<f64>>> = Vec::with_capacity(num_frames);
    let mut mags: Vec<Vec<f64>> = Vec::with_capacity(num_frames);
    let mut win_sums: Vec<f64> = Vec::with_capacity(num_frames);
    let mut win_sq_sums: Vec<f64> = Vec::with_capacity(num_frames);

    let mut buf = vec![Complex::new(0.0, 0.0); fft_len];
    for m in 0..num_frames {
        let center = (m * hop) as isize;
        for slot in &mut buf {
            *slot = Complex::new(0.0, 0.0);
        }
        let mut sum_w = 0.0f64;
        let mut sum_w2 = 0.0f64;
        for (i, &w) in hann.iter().enumerate() {
            let offset = i as isize - half_win as isize;
            let idx = center + offset;
            if idx >= 0 && (idx as usize) < clean.len() {
                let s = f64::from(clean[idx as usize]) * w;
                // Zero-phase placement: negative offsets wrap to the end of `buf`.
                let fft_idx = if offset >= 0 {
                    offset as usize
                } else {
                    (fft_len as isize + offset) as usize
                };
                buf[fft_idx] = Complex::new(s, 0.0);
                sum_w += w;
                sum_w2 += w * w;
            }
        }
        fft.process(&mut buf);
        let spec = buf[..=half_bins].to_vec();
        let mag: Vec<f64> = spec.iter().map(|c| c.norm()).collect();
        spectra.push(spec);
        mags.push(mag);
        win_sums.push(sum_w.max(1e-9));
        win_sq_sums.push(sum_w2.max(1e-9));
    }

    // Pick reference frame where the fundamental peak near f0 is strongest.
    let f0_lo = ((0.85 * f0) / df).floor().max(1.0) as usize;
    let f0_hi = ((1.15 * f0) / df).ceil().min((half_bins - 1) as f64) as usize;
    let mut ref_frame = 0usize;
    let mut best_f0_amp = -1.0f64;
    for m in 0..num_frames {
        if let Some(b) = find_local_peak(&mags[m], f0_lo, f0_hi) {
            let amp = 2.0 * mags[m][b] / win_sums[m];
            if amp > best_f0_amp {
                best_f0_amp = amp;
                ref_frame = m;
            }
        }
    }

    // Discover initial partial frequencies at `ref_frame`, extrapolating local
    // spacing so stretched (inharmonic) piano partials are tracked accurately.
    let f_max = 16_000.0f64.min(rate_f * 0.48);
    let mut init_freqs: Vec<f64> = Vec::with_capacity(MAX_PARTIALS);
    for k in 1..=MAX_PARTIALS {
        let pred = if k == 1 {
            f0
        } else if k == 2 {
            2.0 * init_freqs[0]
        } else {
            let step = (init_freqs[k - 2] - init_freqs[k - 3]).clamp(0.85 * f0, 1.5 * f0);
            init_freqs[k - 2] + step
        };
        if pred > f_max {
            break;
        }
        let search_lo_hz = if let Some(&prev) = init_freqs.last() {
            (pred - 0.4 * f0).max(prev + 0.45 * f0)
        } else {
            (pred - 0.25 * f0).max(20.0)
        };
        let search_hi_hz = (pred + 0.4 * f0).min(f_max);
        let lo = (search_lo_hz / df).floor().max(1.0) as usize;
        let hi = (search_hi_hz / df).ceil().min((half_bins - 1) as f64) as usize;
        let freq = if let Some(b) = find_local_peak(&mags[ref_frame], lo, hi) {
            let (fb, _) = parabolic_peak(&mags[ref_frame], b);
            fb * df
        } else {
            pred
        };
        init_freqs.push(freq);
    }

    let n_cand = init_freqs.len();
    let mut tracked_freq = vec![vec![0.0f32; num_frames]; n_cand];
    let mut tracked_amp = vec![vec![0.0f32; num_frames]; n_cand];
    let mut tracked_bin = vec![vec![0.0f64; num_frames]; n_cand];

    // Helper closure to track one partial at one frame near `last_freq`.
    let track_one = |m: usize, last_freq: f64| -> (f64, f64, f64) {
        let radius = (0.25 * f0).min(0.04 * last_freq).max(2.5 * df);
        let lo = ((last_freq - radius) / df).floor().max(1.0) as usize;
        let hi = ((last_freq + radius) / df)
            .ceil()
            .min((half_bins - 1) as f64) as usize;
        if let Some(b) = find_local_peak(&mags[m], lo, hi) {
            let (fb, pk_mag) = parabolic_peak(&mags[m], b);
            let freq = fb * df;
            let amp = 2.0 * pk_mag / win_sums[m];
            (freq, amp, fb)
        } else {
            let fb = (last_freq / df).clamp(1.0, (half_bins - 1) as f64);
            (last_freq, 0.0, fb)
        }
    };

    for p_idx in 0..n_cand {
        // At ref_frame
        let (f_ref, a_ref, fb_ref) = track_one(ref_frame, init_freqs[p_idx]);
        tracked_freq[p_idx][ref_frame] = f_ref as f32;
        tracked_amp[p_idx][ref_frame] = a_ref as f32;
        tracked_bin[p_idx][ref_frame] = fb_ref;

        // Forward from ref_frame + 1
        let mut last = f_ref;
        for m in (ref_frame + 1)..num_frames {
            let (f, a, fb) = track_one(m, last);
            tracked_freq[p_idx][m] = f as f32;
            tracked_amp[p_idx][m] = a as f32;
            tracked_bin[p_idx][m] = fb;
            if a > 1e-6 {
                last = f;
            }
        }
        // Backward from ref_frame - 1
        let mut last = f_ref;
        for m in (0..ref_frame).rev() {
            let (f, a, fb) = track_one(m, last);
            tracked_freq[p_idx][m] = f as f32;
            tracked_amp[p_idx][m] = a as f32;
            tracked_bin[p_idx][m] = fb;
            if a > 1e-6 {
                last = f;
            }
        }
    }

    // Prune partials whose peak amplitude is negligible (< -66 dB vs global peak).
    let global_peak = tracked_amp
        .iter()
        .flat_map(|v| v.iter().copied())
        .fold(0.0f32, f32::max);
    let amp_thresh = global_peak * 5e-4; // ~ -66 dB

    let mut kept_indices = Vec::new();
    let mut partials = Vec::new();
    for p_idx in 0..n_cand {
        let pk = tracked_amp[p_idx].iter().copied().fold(0.0f32, f32::max);
        if pk <= amp_thresh {
            continue;
        }
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for m in 0..num_frames {
            let a = f64::from(tracked_amp[p_idx][m]);
            num += a * f64::from(tracked_freq[p_idx][m]);
            den += a;
        }
        let mean_freq_hz = if den > 0.0 {
            (num / den) as f32
        } else {
            init_freqs[p_idx] as f32
        };
        kept_indices.push(p_idx);
        partials.push(PartialTrack {
            mean_freq_hz,
            freq_hz: tracked_freq[p_idx].clone(),
            amp: tracked_amp[p_idx].clone(),
        });
    }

    // Spectral subtraction of kept partials -> per-band residual noise RMS envelope.
    let win_ratio = win as f64 / fft_len as f64;
    let sub_radius = ((3.5 / win_ratio).ceil() as usize).max(4);
    let band_edges: [(usize, usize); NOISE_BANDS] = std::array::from_fn(|b| {
        let fc = f64::from(BAND_CENTERS[b]);
        let f_lo = fc / SQRT_2;
        let f_hi = fc * SQRT_2;
        if fc * 2.0 >= rate_f {
            (1, 0)
        } else {
            let lo = (f_lo / df).floor().max(1.0) as usize;
            let hi = (f_hi / df).ceil().min((half_bins - 1) as f64) as usize;
            (lo, hi)
        }
    });

    let mut noise_bands = vec![[0.0f32; NOISE_BANDS]; num_frames];
    for m in 0..num_frames {
        let mut res = spectra[m].clone();
        for &p_idx in &kept_indices {
            if tracked_amp[p_idx][m] <= 1e-6 {
                continue;
            }
            let fb = tracked_bin[p_idx][m];
            let b0 = fb.round().clamp(1.0, (half_bins - 1) as f64) as usize;
            let u0 = (b0 as f64 - fb) * win_ratio;
            let k0 = hann_kernel(u0);
            if k0.abs() < 1e-6 {
                continue;
            }
            let c_p = res[b0] / k0;
            let lo = b0.saturating_sub(sub_radius).max(1);
            let hi = (b0 + sub_radius).min(half_bins - 1);
            for (k, bin_val) in res.iter_mut().enumerate().take(hi + 1).skip(lo) {
                let u = (k as f64 - fb) * win_ratio;
                let w_val = hann_kernel(u);
                *bin_val -= c_p * w_val;
            }
        }
        // Parseval's theorem: one-sided bin power -> time-domain RMS in each octave band.
        let scale = 2.0 / (fft_len as f64 * win_sq_sums[m]);
        for (b, &(lo, hi)) in band_edges.iter().enumerate() {
            if lo > hi {
                continue;
            }
            let mut pow = 0.0f64;
            for bin_val in res.iter().take(hi + 1).skip(lo) {
                pow += bin_val.norm_sqr();
            }
            let rms = (pow * scale).sqrt();
            noise_bands[m][b] = rms as f32;
        }
    }

    Ok(NoteModel {
        f0_hz: partials.first().map_or(f0 as f32, |pt| pt.mean_freq_hz),
        duration_sec: clean.len() as f32 / rate as f32,
        hop_sec: hop as f32 / rate as f32,
        num_frames,
        partials,
        noise_bands,
    })
}

/// Deterministic splitmix64 PRNG -> uniform `[-1, 1]` with unit-RMS scaling (`sqrt(3)`).
struct SeededNoise {
    state: u64,
}

impl SeededNoise {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    fn next_unit_rms(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        // Map top 53 bits to [-1, 1], then scale by sqrt(3) for unit RMS.
        let u = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        (2.0 * u - 1.0) * 1.732_050_807_568_877_2
    }
}

/// Render a [`NoteModel`] back to mono audio at `rate` Hz using additive
/// sinusoids + deterministic seeded band-pass noise. Bit-for-bit deterministic.
pub fn render_note(model: &NoteModel, rate: u32) -> Vec<f32> {
    if rate == 0 || model.num_frames == 0 || model.duration_sec <= 0.0 {
        return Vec::new();
    }
    let rate_f = f64::from(rate);
    let total_samples = (f64::from(model.duration_sec) * rate_f).round().max(1.0) as usize;
    let hop_samples = (f64::from(model.hop_sec) * rate_f).max(1.0);
    let inv_hop = 1.0 / hop_samples;
    let last_frame = model.num_frames - 1;
    let nyquist = rate_f * 0.49;

    let mut out = vec![0.0f64; total_samples];

    // 1. Additive sinusoidal partials.
    for partial in &model.partials {
        if partial.freq_hz.len() < model.num_frames || partial.amp.len() < model.num_frames {
            continue;
        }
        let mut phase = 0.0f64;
        for (n, sample) in out.iter_mut().enumerate() {
            let pos = n as f64 * inv_hop;
            let f0_idx = (pos.floor() as usize).min(last_frame);
            let f1_idx = (f0_idx + 1).min(last_frame);
            let frac = (pos - f0_idx as f64).clamp(0.0, 1.0);

            let freq = f64::from(partial.freq_hz[f0_idx]) * (1.0 - frac)
                + f64::from(partial.freq_hz[f1_idx]) * frac;
            let amp = f64::from(partial.amp[f0_idx]) * (1.0 - frac)
                + f64::from(partial.amp[f1_idx]) * frac;

            if freq > 0.0 && freq < nyquist && amp > 0.0 {
                *sample += amp * phase.sin();
                phase += 2.0 * PI * freq / rate_f;
                if phase > 2.0 * PI {
                    phase -= 2.0 * PI;
                }
            }
        }
    }

    // 2. Seeded band-pass noise shaped by per-band RMS envelopes.
    if model.noise_bands.len() >= model.num_frames {
        let mut filters: [Option<(Biquad, f64)>; NOISE_BANDS] = std::array::from_fn(|b| {
            let fc = f64::from(BAND_CENTERS[b]);
            if fc * 2.0 >= rate_f {
                None
            } else {
                // Equivalent noise bandwidth of 2nd-order RBJ bandpass with Q = sqrt(2):
                // ENBW = (pi/2) * (fc/Q); white noise PSD = 2/rate -> RMS gain = sqrt(pi*fc/(Q*rate)).
                let rms_gain = (PI * fc / (SQRT_2 * rate_f)).sqrt().max(1e-6);
                Some((Biquad::bandpass(fc, SQRT_2, rate_f), 1.0 / rms_gain))
            }
        });
        let mut rng = SeededNoise::new(0x5EED_CAFE_1234_5678);
        for (n, sample) in out.iter_mut().enumerate() {
            let pos = n as f64 * inv_hop;
            let f0_idx = (pos.floor() as usize).min(last_frame);
            let f1_idx = (f0_idx + 1).min(last_frame);
            let frac = (pos - f0_idx as f64).clamp(0.0, 1.0);
            let w = rng.next_unit_rms();
            let mut noise_sum = 0.0f64;
            for (b, slot) in filters.iter_mut().enumerate() {
                if let Some((bp, inv_gain)) = slot {
                    let env = f64::from(model.noise_bands[f0_idx][b]) * (1.0 - frac)
                        + f64::from(model.noise_bands[f1_idx][b]) * frac;
                    let y = bp.process(w);
                    if env > 1e-6 {
                        noise_sum += y * (*inv_gain) * env;
                    }
                }
            }
            *sample += noise_sum;
        }
    }

    // Soft-normalize only if rendering slightly exceeds 0.999 peak so we never clip.
    let peak = out.iter().fold(0.0f64, |m, &s| m.max(s.abs()));
    let scale = if peak > 0.999 { 0.999 / peak } else { 1.0 };
    out.into_iter().map(|s| (s * scale) as f32).collect()
}

/// Score `candidate` against `target` at `rate` Hz.
///
/// Loudness-matches `candidate` to `target` by RMS, then computes the mean
/// log-magnitude STFT distance across FFT sizes 512, 1024 and 2048. Also checks
/// clipping (`peak > 1.001`), NaN/±∞, and DC offset (`|mean| > 0.02`); any
/// tripped guard marks `passed = false`.
pub fn ruler(target: &[f32], candidate: &[f32], rate: u32) -> Ruler {
    if target.is_empty() || candidate.is_empty() || rate == 0 {
        return Ruler {
            distance: f32::INFINITY,
            passed: false,
            clipping: false,
            non_finite: true,
            dc_offset: false,
            peak: 0.0,
            dc: 0.0,
        };
    }

    let mut non_finite = false;
    let mut peak = 0.0f64;
    let mut sum = 0.0f64;
    let mut cand_sq = 0.0f64;
    for &s in candidate {
        if !s.is_finite() {
            non_finite = true;
            continue;
        }
        let v = f64::from(s);
        peak = peak.max(v.abs());
        sum += v;
        cand_sq += v * v;
    }
    let dc = sum / candidate.len() as f64;
    let clipping = peak > 1.001;
    let dc_offset = dc.abs() > 0.02;

    let mut targ_sq = 0.0f64;
    for &s in target {
        if s.is_finite() {
            let v = f64::from(s);
            targ_sq += v * v;
        }
    }
    let targ_rms = (targ_sq / target.len() as f64).sqrt();
    let cand_rms = (cand_sq / candidate.len() as f64).sqrt();
    let gain = if cand_rms > 1e-12 && targ_rms > 1e-12 {
        targ_rms / cand_rms
    } else {
        1.0
    };

    let len = target.len().max(candidate.len());
    let mut planner = FftPlanner::<f64>::new();
    let mut total_dist = 0.0f64;
    let eps = 1e-5f64;

    for &fft_len in &RULER_FFT_SIZES {
        let fft = planner.plan_fft_forward(fft_len);
        let hop = fft_len / 4;
        let hann: Vec<f64> = (0..fft_len)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / fft_len as f64).cos()))
            .collect();
        let inv_w = 1.0 / hann.iter().sum::<f64>();
        let bins = fft_len / 2 + 1;

        let mut buf_t = vec![Complex::new(0.0, 0.0); fft_len];
        let mut buf_c = vec![Complex::new(0.0, 0.0); fft_len];

        let mut frame_sum = 0.0f64;
        let mut frame_count = 0usize;
        let mut start = 0usize;
        loop {
            for i in 0..fft_len {
                let idx = start + i;
                let w = hann[i];
                let vt = target
                    .get(idx)
                    .copied()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                let vc = candidate
                    .get(idx)
                    .copied()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                buf_t[i] = Complex::new(f64::from(vt) * w, 0.0);
                buf_c[i] = Complex::new(f64::from(vc) * gain * w, 0.0);
            }
            fft.process(&mut buf_t);
            fft.process(&mut buf_c);

            let mut bin_err = 0.0f64;
            for k in 0..bins {
                let mt = (buf_t[k].norm() * inv_w + eps).ln();
                let mc = (buf_c[k].norm() * inv_w + eps).ln();
                bin_err += (mt - mc).abs();
            }
            frame_sum += bin_err / bins as f64;
            frame_count += 1;

            start += hop;
            if start + fft_len > len && frame_count > 0 {
                break;
            }
        }
        total_dist += frame_sum / frame_count.max(1) as f64;
    }

    let distance = (total_dist / RULER_FFT_SIZES.len() as f64) as f32;
    let passed = !non_finite && !clipping && !dc_offset && distance.is_finite();

    Ruler {
        distance,
        passed,
        clipping,
        non_finite,
        dc_offset,
        peak: peak as f32,
        dc: dc as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    /// Generate a synthetic note with given `(freq_hz, initial_amp, tau_sec)` partials
    /// plus an optional short noise burst at the attack.
    fn synth_note(
        partials: &[(f64, f64, f64)],
        dur_sec: f64,
        noise_burst_sec: f64,
        noise_amp: f64,
    ) -> Vec<f32> {
        let n = (dur_sec * f64::from(SR)).round() as usize;
        let mut out = vec![0.0f64; n];
        for &(f, a, tau) in partials {
            for (i, slot) in out.iter_mut().enumerate() {
                let t = i as f64 / f64::from(SR);
                *slot += a * (-t / tau).exp() * (2.0 * PI * f * t).sin();
            }
        }
        if noise_amp > 0.0 && noise_burst_sec > 0.0 {
            let mut rng = SeededNoise::new(0x1234_5678_9ABC_DEF0);
            let burst_n = (noise_burst_sec * f64::from(SR)).round() as usize;
            for (i, slot) in out.iter_mut().enumerate().take(burst_n.min(n)) {
                let env = 1.0 - (i as f64 / burst_n as f64);
                *slot += noise_amp * env * rng.next_unit_rms() * 0.3;
            }
        }
        let peak = out.iter().fold(0.0f64, |m, &s| m.max(s.abs()));
        let scale = if peak > 0.85 { 0.85 / peak } else { 1.0 };
        out.into_iter().map(|s| (s * scale) as f32).collect()
    }

    fn saw_note(f0: f64, dur_sec: f64) -> Vec<f32> {
        let n = (dur_sec * f64::from(SR)).round() as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / f64::from(SR);
                let frac = (f0 * t) % 1.0;
                (0.5 * (2.0 * frac - 1.0)) as f32
            })
            .collect()
    }

    /// Estimate exponential decay time constant `tau` (seconds) from a partial's
    /// amplitude envelope by linear regression of `ln(amp)` over `[t_lo, t_hi]`.
    fn measure_tau(track: &PartialTrack, hop_sec: f32, t_lo: f32, t_hi: f32) -> f64 {
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        let mut sxx = 0.0f64;
        let mut sxy = 0.0f64;
        let mut cnt = 0.0f64;
        for (m, &a) in track.amp.iter().enumerate() {
            let t = m as f32 * hop_sec;
            if t >= t_lo && t <= t_hi && a > 1e-4 {
                let x = f64::from(t);
                let y = f64::from(a).ln();
                sx += x;
                sy += y;
                sxx += x * x;
                sxy += x * y;
                cnt += 1.0;
            }
        }
        let slope = (cnt * sxy - sx * sy) / (cnt * sxx - sx * sx);
        -1.0 / slope
    }

    #[test]
    fn harmonic_partials_with_different_decays_and_noise_burst() {
        let f0 = 261.6256; // C4
        let truth: Vec<(f64, f64, f64)> = (1..=8)
            .map(|k| {
                let freq = k as f64 * f0;
                let amp = 0.6 / (k as f64).powf(0.8);
                let tau = 0.6 / (1.0 + 0.35 * (k - 1) as f64); // 0.6s down to ~0.17s
                (freq, amp, tau)
            })
            .collect();
        let target = synth_note(&truth, 0.8, 0.03, 0.25);

        let model = analyze_note(&target, SR).expect("analyze_note");
        assert!(
            model.partials.len() >= 8,
            "expected >= 8 partials, got {}",
            model.partials.len()
        );

        // Partial freqs within 0.5%, decay times within 10%.
        for &(true_f, _, true_tau) in &truth {
            let best = model
                .partials
                .iter()
                .min_by(|a, b| {
                    (f64::from(a.mean_freq_hz) - true_f)
                        .abs()
                        .total_cmp(&(f64::from(b.mean_freq_hz) - true_f).abs())
                })
                .unwrap();
            let freq_err = (f64::from(best.mean_freq_hz) - true_f).abs() / true_f;
            assert!(
                freq_err < 0.005,
                "partial near {true_f:.1} Hz measured at {:.2} Hz (err {:.3}%)",
                best.mean_freq_hz,
                freq_err * 100.0
            );
            let measured_tau =
                measure_tau(best, model.hop_sec, 0.08, (true_tau * 2.0).min(0.65) as f32);
            let tau_err = (measured_tau - true_tau).abs() / true_tau;
            assert!(
                tau_err < 0.10,
                "partial {true_f:.1} Hz: true tau={true_tau:.3}s, measured={measured_tau:.3}s (err {:.1}%)",
                tau_err * 100.0
            );
        }

        // Render is bit-for-bit deterministic.
        let r1 = render_note(&model, SR);
        let r2 = render_note(&model, SR);
        assert_eq!(r1, r2, "render_note must be bit-for-bit deterministic");

        // Ruler distance >= 3x lower than a loudness-matched same-pitch saw.
        let score_resynth = ruler(&target, &r1, SR);
        let saw = saw_note(f0, 0.8);
        let score_saw = ruler(&target, &saw, SR);
        assert!(
            score_resynth.passed,
            "resynth failed ruler guards: {score_resynth:?}"
        );
        assert!(
            score_saw.distance >= 3.0 * score_resynth.distance,
            "expected saw distance ({:.3}) >= 3x resynth distance ({:.3})",
            score_saw.distance,
            score_resynth.distance
        );
    }

    #[test]
    fn stretched_piano_like_partials_tracked_accurately() {
        let f0 = 220.0; // A3
        let b_inharm = 0.0008; // strong piano-like inharmonicity
        let truth: Vec<(f64, f64, f64)> = (1..=12)
            .map(|k| {
                let kf = k as f64;
                let freq = kf * f0 * (1.0 + b_inharm * kf * kf).sqrt();
                let amp = 0.5 / kf.powf(0.7);
                let tau = 0.7 / (1.0 + 0.15 * (k - 1) as f64);
                (freq, amp, tau)
            })
            .collect();
        let target = synth_note(&truth, 0.7, 0.0, 0.0);
        let model = analyze_note(&target, SR).expect("analyze_note");

        for (k, &(true_f, _, _)) in truth.iter().enumerate() {
            let best = model
                .partials
                .iter()
                .min_by(|a, b| {
                    (f64::from(a.mean_freq_hz) - true_f)
                        .abs()
                        .total_cmp(&(f64::from(b.mean_freq_hz) - true_f).abs())
                })
                .unwrap();
            let freq_err = (f64::from(best.mean_freq_hz) - true_f).abs() / true_f;
            assert!(
                freq_err < 0.005,
                "stretched partial k={} true={true_f:.2} Hz measured={:.2} Hz (err {:.3}%)",
                k + 1,
                best.mean_freq_hz,
                freq_err * 100.0
            );
        }

        let rendered = render_note(&model, SR);
        let score = ruler(&target, &rendered, SR);
        let saw_score = ruler(&target, &saw_note(f0, 0.7), SR);
        assert!(score.passed);
        assert!(
            saw_score.distance >= 3.0 * score.distance,
            "saw {:.3} vs resynth {:.3}",
            saw_score.distance,
            score.distance
        );
    }

    #[test]
    fn low_note_c2_resolves_partials() {
        let f0 = 65.4064; // C2
        let truth: Vec<(f64, f64, f64)> = (1..=8)
            .map(|k| (k as f64 * f0, 0.5 / (k as f64).powf(0.6), 0.8))
            .collect();
        let target = synth_note(&truth, 0.9, 0.0, 0.0);
        let model = analyze_note(&target, SR).expect("analyze_note C2");

        for &(true_f, _, _) in &truth {
            let best = model
                .partials
                .iter()
                .min_by(|a, b| {
                    (f64::from(a.mean_freq_hz) - true_f)
                        .abs()
                        .total_cmp(&(f64::from(b.mean_freq_hz) - true_f).abs())
                })
                .unwrap();
            let freq_err = (f64::from(best.mean_freq_hz) - true_f).abs() / true_f;
            assert!(
                freq_err < 0.005,
                "C2 partial {true_f:.2} Hz measured at {:.2} Hz (err {:.3}%)",
                best.mean_freq_hz,
                freq_err * 100.0
            );
        }

        let rendered = render_note(&model, SR);
        let score = ruler(&target, &rendered, SR);
        let saw_score = ruler(&target, &saw_note(f0, 0.9), SR);
        assert!(score.passed);
        assert!(
            saw_score.distance >= 3.0 * score.distance,
            "C2 saw {:.3} vs resynth {:.3}",
            saw_score.distance,
            score.distance
        );
    }

    #[test]
    fn ruler_guards_trip_on_clipping_nan_and_dc() {
        let target = synth_note(&[(440.0, 0.5, 0.5)], 0.2, 0.0, 0.0);

        let mut clipped = target.clone();
        clipped[100] = 1.5;
        let r_clip = ruler(&target, &clipped, SR);
        assert!(r_clip.clipping && !r_clip.passed);

        let mut nan_buf = target.clone();
        nan_buf[50] = f32::NAN;
        let r_nan = ruler(&target, &nan_buf, SR);
        assert!(r_nan.non_finite && !r_nan.passed);

        let dc_buf: Vec<f32> = target.iter().map(|&s| s * 0.5 + 0.1).collect();
        let r_dc = ruler(&target, &dc_buf, SR);
        assert!(r_dc.dc_offset && !r_dc.passed);
    }
}
