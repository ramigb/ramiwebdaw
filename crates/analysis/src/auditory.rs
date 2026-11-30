//! Shared auditory frontend: outer/middle-ear transfer function, dual-resolution
//! STFT, 38-channel ERB-spaced level-dependent `roex` excitation patterns
//! (Glasberg & Moore 1990; Moore, Glasberg & Baer 1997 / ISO 532-2), and
//! time-varying specific/total loudness in sones and phons (Glasberg & Moore 2002).
//!
//! Pure deterministic Rust (`rustfft` only, zero ML dependencies).

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use std::f64::consts::PI;

/// Number of 1.0-Cam ERB auditory channels (~49 Hz to ~14.7 kHz).
pub const N_ERB: usize = 38;
/// Number of 0.5-Cam pre-grouped spectral sub-bins feeding the `roex` bank.
const N_SUB: usize = N_ERB * 2;
/// Lowest ERB-rate center (Cam 1.8 ≈ 49 Hz).
const ERB_START_CAM: f64 = 1.8;
/// Nominal studio playback calibration: 0 dBFS RMS = 94.0 dB SPL
/// (so a −14 LUFS mix plays at ~80 dB SPL and −20 dBFS sine at ~74 dB SPL).
pub const NOMINAL_SPL_AT_0DBFS: f64 = 94.0;
/// Frame hop duration in seconds (10 ms = 480 samples at 48 kHz).
pub const AUDITORY_HOP_SEC: f64 = 0.010;
/// Boundary between high-frequency-resolution (4096) and high-time-resolution (1024) STFTs.
const SPLIT_HZ: f64 = 500.0;

/// Calibration and framing options for [`AuditoryModel`].
#[derive(Debug, Clone, Copy)]
pub struct AuditoryConfig {
    /// Listening SPL (dB SPL) corresponding to a 0 dBFS RMS signal.
    pub spl_at_0dbfs: f64,
}

impl Default for AuditoryConfig {
    fn default() -> Self {
        Self {
            spl_at_0dbfs: NOMINAL_SPL_AT_0DBFS,
        }
    }
}

/// Time-varying auditory representation of a stereo (or mono) signal.
#[derive(Debug, Clone)]
pub struct AuditoryRepresentation {
    pub sample_rate: u32,
    pub hop_sec: f64,
    /// Center frequencies of the `N_ERB` channels, in Hz.
    pub center_hz: [f64; N_ERB],
    /// Per-frame ERB excitation patterns `E(z, t)` in linear SPL power units.
    pub excitation: Vec<[f64; N_ERB]>,
    /// Per-frame specific loudness `N'(z, t)` in sones / Cam.
    pub specific_loudness: Vec<[f64; N_ERB]>,
    /// Instantaneous total loudness `N_inst(t)` in sones.
    pub inst_sones: Vec<f64>,
    /// Temporally integrated short-term loudness `N_ST(t)` in sones
    /// (Glasberg & Moore 2002 asymmetric attack/release smoothing).
    pub short_term_sones: Vec<f64>,
    /// Overall integrated loudness in sones (95th-percentile / active mean) and phons.
    pub mean_active_sones: f64,
    pub max_short_term_sones: f64,
    pub mean_active_phons: f64,
}

/// Glasberg & Moore (1990) equivalent rectangular bandwidth in Hz.
#[inline]
pub fn erb_hz(f_hz: f64) -> f64 {
    24.7 * (4.37e-3 * f_hz.max(0.0) + 1.0)
}

/// Frequency in Hz → ERB-rate (Cam scale, Glasberg & Moore 1990).
#[inline]
pub fn hz_to_cam(f_hz: f64) -> f64 {
    21.4 * (4.37e-3 * f_hz.max(0.0) + 1.0).log10()
}

/// ERB-rate (Cam) → frequency in Hz.
#[inline]
pub fn cam_to_hz(cam: f64) -> f64 {
    (10f64.powf(cam / 21.4) - 1.0) / 4.37e-3
}

/// Convert total loudness in sones to loudness level in phons (ISO 532-2).
pub fn sones_to_phons(sones: f64) -> f64 {
    if !sones.is_finite() || sones <= 0.0 {
        return 0.0;
    }
    if sones >= 1.0 {
        40.0 + 33.21928095 * sones.log10()
    } else {
        40.0 * sones.powf(0.35)
    }
}

/// Combined outer + middle ear transfer function (dB) approximated from
/// Moore, Glasberg & Baer (1997) Table 1 (free-field + middle ear, 0 dB @ 1 kHz).
pub fn outer_middle_ear_db(f_hz: f64) -> f64 {
    const PTS: &[(f64, f64)] = &[
        (20.0, -39.0),
        (31.5, -27.5),
        (50.0, -18.5),
        (63.0, -14.8),
        (80.0, -11.5),
        (100.0, -8.8),
        (125.0, -6.5),
        (160.0, -4.5),
        (200.0, -3.0),
        (250.0, -1.8),
        (315.0, -0.8),
        (400.0, -0.2),
        (500.0, 0.0),
        (800.0, 0.0),
        (1000.0, 0.0),
        (1250.0, 0.4),
        (1600.0, 1.5),
        (2000.0, 3.8),
        (2500.0, 7.2),
        (3150.0, 10.5),
        (4000.0, 9.8),
        (5000.0, 6.2),
        (6300.0, 2.0),
        (8000.0, -1.5),
        (10000.0, -3.5),
        (12500.0, -5.0),
        (16000.0, -11.0),
        (20000.0, -25.0),
    ];
    let f = f_hz.clamp(20.0, 20_000.0);
    let lf = f.ln();
    for w in PTS.windows(2) {
        if f >= w[0].0 && f <= w[1].0 {
            let t = (lf - w[0].0.ln()) / (w[1].0.ln() - w[0].0.ln());
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    PTS.last().unwrap().1
}

/// Quiet-threshold excitation `E_THRQ(f)` in linear SPL power units (Moore,
/// Glasberg & Baer 1997 Fig. 4 internal-noise threshold, ~3 dB SPL at 1 kHz).
pub fn quiet_threshold_excitation(f_hz: f64) -> f64 {
    let f = f_hz.max(20.0);
    let mut db = 3.0;
    if f < 500.0 {
        let oct = (500.0 / f).log2();
        db += 5.5 * oct.powf(1.55);
    } else if f > 8000.0 {
        let oct = (f / 8000.0).log2();
        db += 10.0 * oct.powf(1.4);
    }
    10f64.powf(db / 10.0)
}

/// Precomputed ERB auditory model reusable across all stems of a project.
pub struct AuditoryModel {
    rate: u32,
    cfg: AuditoryConfig,
    center_hz: [f64; N_ERB],
    sub_hz: [f64; N_SUB],
    p51_erb: [f64; N_ERB],
    p51_1k: f64,
    e_thrq: [f64; N_ERB],
    gain_g: [f64; N_ERB],
    /// Calibration scalar `C` chosen so a 1 kHz tone at 40 dB SPL yields 1.00 sone.
    sone_scale: f64,
}

impl AuditoryModel {
    pub fn new(rate: u32, cfg: AuditoryConfig) -> Self {
        let rate = rate.max(1);
        let mut center_hz = [0.0f64; N_ERB];
        let mut p51_erb = [0.0f64; N_ERB];
        let mut e_thrq = [0.0f64; N_ERB];
        let mut gain_g = [0.0f64; N_ERB];
        let thrq_1k = quiet_threshold_excitation(1000.0);
        let p51_1k = 4.0 * 1000.0 / erb_hz(1000.0);

        for z in 0..N_ERB {
            let fc = cam_to_hz(ERB_START_CAM + z as f64);
            center_hz[z] = fc;
            p51_erb[z] = 4.0 * fc / erb_hz(fc);
            e_thrq[z] = quiet_threshold_excitation(fc);
            // Low-level cochlear gain G(z) <= 1.0 (Moore & Glasberg 1997).
            gain_g[z] = (thrq_1k / e_thrq[z]).clamp(0.02, 1.0);
        }

        let mut sub_hz = [0.0f64; N_SUB];
        for (m, dst) in sub_hz.iter_mut().enumerate() {
            *dst = cam_to_hz(ERB_START_CAM - 0.25 + 0.5 * m as f64);
        }

        let mut model = Self {
            rate,
            cfg,
            center_hz,
            sub_hz,
            p51_erb,
            p51_1k,
            e_thrq,
            gain_g,
            sone_scale: 1.0,
        };
        model.calibrate_sone_scale();
        model
    }

    pub fn center_hz(&self) -> &[f64; N_ERB] {
        &self.center_hz
    }

    pub fn quiet_thresholds(&self) -> &[f64; N_ERB] {
        &self.e_thrq
    }

    /// Calibrate `sone_scale` analytically on a 1 kHz, 40 dB SPL pure tone
    /// excitation so 40 dB SPL @ 1 kHz yields exactly 1.000 sone (40 phons).
    fn calibrate_sone_scale(&mut self) {
        let mut sub_pow = [0.0f64; N_SUB];
        // Place 10^4.0 (40 dB SPL) at the sub-bin nearest 1000 Hz.
        let best_m = self
            .sub_hz
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - 1000.0).abs().total_cmp(&(b.1 - 1000.0).abs()))
            .map(|(i, _)| i)
            .unwrap_or(0);
        sub_pow[best_m] = 10f64.powf(40.0 / 10.0);
        let exc = self.sub_power_to_excitation(&sub_pow);
        let spec = self.excitation_to_specific_loudness(&exc);
        let raw_sum: f64 = spec.iter().sum();
        if raw_sum > 1e-12 {
            self.sone_scale = 1.0 / raw_sum;
        }
    }

    /// Convert a 0.5-Cam outer/middle-ear-weighted power vector into a 38-ERB
    /// level-dependent `roex` excitation pattern `E(z)`.
    pub fn sub_power_to_excitation(&self, sub_pow: &[f64; N_SUB]) -> [f64; N_ERB] {
        // Estimate local 1-ERB level (dB SPL/ERB) around each 0.5-Cam bin for
        // the level-dependent lower skirt `p_l`.
        let mut sub_l_erb = [0.0f64; N_SUB];
        for m in 0..N_SUB {
            let p_loc = sub_pow[m]
                + 0.5 * if m > 0 { sub_pow[m - 1] } else { 0.0 }
                + 0.5 * if m + 1 < N_SUB { sub_pow[m + 1] } else { 0.0 };
            sub_l_erb[m] = if p_loc > 1e-12 {
                10.0 * p_loc.log10()
            } else {
                -120.0
            };
        }

        let mut exc = [0.0f64; N_ERB];
        for (z, slot) in exc.iter_mut().enumerate() {
            let fc = self.center_hz[z];
            let p_u = self.p51_erb[z];
            let p_ratio = p_u / self.p51_1k;
            let mut sum = 0.0f64;
            for (m, &pm) in sub_pow.iter().enumerate() {
                if pm <= 1e-12 {
                    continue;
                }
                let fm = self.sub_hz[m];
                let g = ((fm - fc).abs() / fc).min(4.0);
                let p = if fm >= fc {
                    p_u
                } else {
                    // Upward spread of masking: loud lower-frequency components
                    // broaden the lower skirt of higher auditory filters.
                    let l_diff = (sub_l_erb[m] - 51.0).max(-20.0);
                    (p_u - 0.35 * p_ratio * l_diff).clamp(0.15 * p_u, 1.4 * p_u)
                };
                let pg = p * g;
                let w = (1.0 + pg) * (-pg).exp();
                sum += pm * w;
            }
            *slot = sum;
        }
        exc
    }

    /// Map an excitation pattern `E(z)` to Moore–Glasberg specific loudness
    /// `N'(z)` in sones / Cam.
    pub fn excitation_to_specific_loudness(&self, exc: &[f64; N_ERB]) -> [f64; N_ERB] {
        let mut out = [0.0f64; N_ERB];
        for z in 0..N_ERB {
            out[z] = self.channel_specific_loudness(z, exc[z]);
        }
        out
    }

    /// Specific loudness `N'(z)` for a single ERB channel `z` at excitation `e`.
    #[inline]
    pub fn channel_specific_loudness(&self, z: usize, e: f64) -> f64 {
        if !e.is_finite() || e <= 1e-12 {
            return 0.0;
        }
        let g = self.gain_g[z];
        let thr = self.e_thrq[z];
        // Compression exponent ~0.22 at high G (1 kHz), rising gently at low G
        // (bass) to match ISO 226 steep low-frequency loudness growth.
        let alpha = 0.225 + 0.045 * (1.0 - g);
        let a_const = 4.7;
        let raw = if e >= thr {
            (g * e + a_const).powf(alpha) - a_const.powf(alpha)
        } else {
            let base = (g * thr + a_const).powf(alpha) - a_const.powf(alpha);
            let frac = (2.0 * e / (e + thr)).clamp(0.0, 1.0);
            base * frac.powf(1.5)
        };
        (self.sone_scale * raw).max(0.0)
    }

    /// Analyze interleaved stereo audio (`[L0, R0, L1, R1, ...]`) into a full
    /// time-varying auditory representation.
    pub fn analyze_stereo(&self, lr: &[f32]) -> AuditoryRepresentation {
        let frames = lr.len() / 2;
        if frames == 0 {
            return self.empty_rep();
        }
        let mut l = Vec::with_capacity(frames);
        let mut r = Vec::with_capacity(frames);
        for ch in lr.chunks_exact(2) {
            l.push(if ch[0].is_finite() { ch[0] } else { 0.0 });
            r.push(if ch[1].is_finite() { ch[1] } else { 0.0 });
        }
        self.analyze_channels(&l, Some(&r))
    }

    /// Analyze mono audio (presented diotically to both ears).
    pub fn analyze_mono(&self, mono: &[f32]) -> AuditoryRepresentation {
        if mono.is_empty() {
            return self.empty_rep();
        }
        let clean: Vec<f32> = mono
            .iter()
            .map(|&s| if s.is_finite() { s } else { 0.0 })
            .collect();
        self.analyze_channels(&clean, None)
    }

    fn empty_rep(&self) -> AuditoryRepresentation {
        AuditoryRepresentation {
            sample_rate: self.rate,
            hop_sec: AUDITORY_HOP_SEC,
            center_hz: self.center_hz,
            excitation: Vec::new(),
            specific_loudness: Vec::new(),
            inst_sones: Vec::new(),
            short_term_sones: Vec::new(),
            mean_active_sones: 0.0,
            max_short_term_sones: 0.0,
            mean_active_phons: 0.0,
        }
    }

    fn analyze_channels(&self, left: &[f32], right: Option<&[f32]>) -> AuditoryRepresentation {
        let n_samples = left.len();
        let rate_f = f64::from(self.rate);
        let hop = ((AUDITORY_HOP_SEC * rate_f).round() as usize).max(1);
        let hop_sec = hop as f64 / rate_f;

        // Dual-resolution STFT windows scaled to sample rate:
        // ~85 ms (4096 @ 48 kHz) below 500 Hz; ~21 ms (1024 @ 48 kHz) >= 500 Hz.
        let win_hi = ((self.rate as usize * 1024) / 48_000)
            .max(256)
            .next_power_of_two();
        let win_lo = (win_hi * 4).min(8192);
        let n_frames = (n_samples / hop).max(1);

        let mut planner = FftPlanner::<f64>::new();
        let fft_lo = planner.plan_fft_forward(win_lo);
        let fft_hi = planner.plan_fft_forward(win_hi);

        let hann_lo = hann_window(win_lo);
        let hann_hi = hann_window(win_hi);
        let norm_lo = 2.0 / (win_lo as f64 * hann_lo.iter().map(|w| w * w).sum::<f64>());
        let norm_hi = 2.0 / (win_hi as f64 * hann_hi.iter().map(|w| w * w).sum::<f64>());
        let spl_scale = 10f64.powf(self.cfg.spl_at_0dbfs / 10.0);

        // Precompute FFT bin → 0.5-Cam sub-bin index and outer/middle-ear weight.
        let map_lo = build_bin_map(win_lo, rate_f, 20.0, SPLIT_HZ, norm_lo * spl_scale);
        let map_hi = build_bin_map(
            win_hi,
            rate_f,
            SPLIT_HZ,
            (0.49 * rate_f).min(18_000.0),
            norm_hi * spl_scale,
        );

        let mut buf_lo = vec![Complex::new(0.0, 0.0); win_lo];
        let mut buf_hi = vec![Complex::new(0.0, 0.0); win_hi];
        let mut excitation = Vec::with_capacity(n_frames);
        let mut specific_loudness = Vec::with_capacity(n_frames);
        let mut inst_sones = Vec::with_capacity(n_frames);
        let mut cached_lo = [0.0f64; N_SUB];

        for f in 0..n_frames {
            let center = f * hop + hop / 2;
            // Low-frequency (< 500 Hz) window is ~85 ms long; updating every
            // 20 ms (76% overlap) cuts 4096-pt FFT work in half cleanly.
            if f % 2 == 0 {
                cached_lo.fill(0.0);
                accumulate_fft_into_sub(
                    left,
                    right,
                    center,
                    &hann_lo,
                    &*fft_lo,
                    &mut buf_lo,
                    &map_lo,
                    &mut cached_lo,
                );
            }
            let mut sub_pow = cached_lo;
            accumulate_fft_into_sub(
                left,
                right,
                center,
                &hann_hi,
                &*fft_hi,
                &mut buf_hi,
                &map_hi,
                &mut sub_pow,
            );

            let exc = self.sub_power_to_excitation(&sub_pow);
            let spec = self.excitation_to_specific_loudness(&exc);
            let inst: f64 = spec.iter().sum();
            excitation.push(exc);
            specific_loudness.push(spec);
            inst_sones.push(inst);
        }

        // Glasberg & Moore (2002) asymmetric short-term temporal integrator:
        // fast attack (~22 ms) so hits register promptly, slower release (~50 ms).
        let a_att = 1.0 - (-hop_sec / 0.022).exp();
        let a_rel = 1.0 - (-hop_sec / 0.050).exp();
        let mut short_term_sones = Vec::with_capacity(n_frames);
        let mut st = 0.0f64;
        let mut max_st = 0.0f64;
        for &n in &inst_sones {
            let alpha = if n > st { a_att } else { a_rel };
            st += alpha * (n - st);
            max_st = max_st.max(st);
            short_term_sones.push(st);
        }

        // Active mean loudness over frames above 5% of peak (and > 0.05 sones).
        let gate = (0.05 * max_st).max(0.05);
        let (sum_act, cnt_act) = short_term_sones
            .iter()
            .filter(|&&v| v >= gate)
            .fold((0.0, 0usize), |(s, c), &v| (s + v, c + 1));
        let mean_active_sones = if cnt_act > 0 {
            sum_act / cnt_act as f64
        } else {
            0.0
        };
        let mean_active_phons = sones_to_phons(mean_active_sones);

        AuditoryRepresentation {
            sample_rate: self.rate,
            hop_sec,
            center_hz: self.center_hz,
            excitation,
            specific_loudness,
            inst_sones,
            short_term_sones,
            mean_active_sones,
            max_short_term_sones: max_st,
            mean_active_phons,
        }
    }
}

fn hann_window(len: usize) -> Vec<f64> {
    (0..len)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (len - 1).max(1) as f64).cos())
        .collect()
}

struct BinMapEntry {
    bin: usize,
    sub: usize,
    weight: f64,
}

fn build_bin_map(
    win: usize,
    rate_f: f64,
    f_lo: f64,
    f_hi: f64,
    base_scale: f64,
) -> Vec<BinMapEntry> {
    let half = win / 2;
    let mut map = Vec::new();
    for k in 1..half {
        let f = k as f64 * rate_f / win as f64;
        if f < f_lo || f >= f_hi {
            continue;
        }
        let cam = hz_to_cam(f);
        let sub_f = ((cam - (ERB_START_CAM - 0.25)) * 2.0).round();
        if sub_f < 0.0 || sub_f >= N_SUB as f64 {
            continue;
        }
        let om_lin = 10f64.powf(outer_middle_ear_db(f) / 10.0);
        map.push(BinMapEntry {
            bin: k,
            sub: sub_f as usize,
            weight: base_scale * om_lin,
        });
    }
    map
}

/// Compute per-ear FFT power (`|X_L|^2` for mono, `0.5*(|X_L|^2 + |X_R|^2)` for
/// stereo) in a single complex FFT by packing `L + j*R` (using the exact
/// identity `|Z[k]|^2 + |Z[N-k]|^2 = 2*(|X_L[k]|^2 + |X_R[k]|^2)`).
#[allow(clippy::too_many_arguments)]
fn accumulate_fft_into_sub(
    left: &[f32],
    right: Option<&[f32]>,
    center: usize,
    hann: &[f64],
    fft: &dyn rustfft::Fft<f64>,
    buf: &mut [Complex<f64>],
    map: &[BinMapEntry],
    sub_pow: &mut [f64; N_SUB],
) {
    let win = hann.len();
    let half = win / 2;
    let n = left.len();
    let mut peak = 0.0f64;

    match right {
        Some(r) => {
            for (i, (dst, &w)) in buf.iter_mut().zip(hann.iter()).enumerate() {
                let s_idx = (center + i) as isize - half as isize;
                if s_idx >= 0 && (s_idx as usize) < n {
                    let idx = s_idx as usize;
                    let lv = f64::from(left[idx]);
                    let rv = f64::from(r[idx]);
                    peak = peak.max(lv.abs()).max(rv.abs());
                    *dst = Complex::new(lv * w, rv * w);
                } else {
                    *dst = Complex::new(0.0, 0.0);
                }
            }
            if peak < 1e-7 {
                return;
            }
            fft.process(buf);
            for e in map {
                let a = buf[e.bin];
                let b = buf[win - e.bin];
                // 0.25 * (|Z[k]|^2 + |Z[N-k]|^2) == 0.5 * (|X_L[k]|^2 + |X_R[k]|^2)
                let p = 0.25 * (a.re * a.re + a.im * a.im + b.re * b.re + b.im * b.im) * e.weight;
                sub_pow[e.sub] += p;
            }
        }
        None => {
            for (i, (dst, &w)) in buf.iter_mut().zip(hann.iter()).enumerate() {
                let s_idx = (center + i) as isize - half as isize;
                if s_idx >= 0 && (s_idx as usize) < n {
                    let lv = f64::from(left[s_idx as usize]);
                    peak = peak.max(lv.abs());
                    *dst = Complex::new(lv * w, 0.0);
                } else {
                    *dst = Complex::new(0.0, 0.0);
                }
            }
            if peak < 1e-7 {
                return;
            }
            fft.process(buf);
            for e in map {
                let c = buf[e.bin];
                let p = (c.re * c.re + c.im * c.im) * e.weight;
                sub_pow[e.sub] += p;
            }
        }
    }
}
