//! Insert-effect DSP and the per-slot real-time state
//! [`Engine::process`](crate::Engine::process) walks behind
//! [`process_fx`] — C-179 lands the RBJ-cookbook EQ and a
//! zero-latency peak limiter; C-180 lands the tempo-synced stereo
//! delay and the 8-line FDN reverb; C-181 lands the feed-forward,
//! sidechain-capable compressor.
//!
//! Audio-thread rules for everything on this page: no allocation, no
//! locks, no I/O, no logging. Slot state is preallocated OFF the
//! thread by [`FxStates::for_mixer`] — it rides the same control
//! message as the C-178 mixer scratch — and carried across project
//! swaps by effect id + kind ([`FxStates::carry_from`]), so a param
//! edit mid-play does not click. Displaced state leaves through the
//! host's retire ring like the scratch.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::mem;

use rdaw_core::{effect_params, EffectKind};

use crate::compile::{db_to_lin, FxSlot, Mixer, MIX_CHUNK_FRAMES};

/// EQ coefficient smoothing time constant in milliseconds: a
/// retargeted band eases its biquad coefficients toward the new
/// values over ~2 ms so a param change mid-play never zippers.
const EQ_COEF_SMOOTH_MS: f64 = 2.0;

/// Flush-to-zero threshold on recursive filter state — the denormal
/// guard (a decaying IIR tail lands well under this long before it
/// reaches subnormal range, and it is far below audibility).
const FTZ: f32 = 1e-15;

/// Q for the EQ's fixed-order HPF/LPF sections (a Butterworth
/// second-order — 12 dB/oct — needs 1/√2 ≈ 0.7071).
const EDGE_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// `eq` band slots in signal order: HPF → low shelf → peak 1 →
/// peak 2 → high shelf → LPF.
const EQ_BANDS: usize = 6;

/// Normalized (a0 = 1) biquad coefficients `[b0, b1, b2, a1, a2]`.
type Coefs = [f32; 5];

/// Unity coefficients — the target an "off" band smooths toward.
const IDENTITY_COEFS: Coefs = [1.0, 0.0, 0.0, 0.0, 0.0];

/// Read `id` out of a slot's param map against `kind`'s descriptor
/// table: missing or non-finite values fall back to the default, the
/// rest clamp into the registered range — a hand-built `Strip` can
/// carry anything and the DSP never sees an out-of-range value.
fn param(params: &BTreeMap<String, f64>, kind: EffectKind, id: &str) -> f64 {
    let Some(desc) = effect_params(kind).iter().find(|d| d.id == id) else {
        return 0.0;
    };
    match params.get(id) {
        Some(&v) if v.is_finite() => v.clamp(desc.min, desc.max),
        _ => desc.default,
    }
}

/// `eq`'s params clamped per [`param`]. `PartialEq` drives the
/// retarget check — coefficients rebuild only when a value actually
/// changed, never per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct EqParams {
    hpf_hz: f64,
    lpf_hz: f64,
    low_shelf_hz: f64,
    low_shelf_db: f64,
    peak1_hz: f64,
    peak1_db: f64,
    peak1_q: f64,
    peak2_hz: f64,
    peak2_db: f64,
    peak2_q: f64,
    high_shelf_hz: f64,
    high_shelf_db: f64,
}

impl Default for EqParams {
    /// The descriptor defaults: HPF at 20 Hz (off), LPF at 20 kHz
    /// (off), every band at 0 dB — a transparent chain.
    fn default() -> Self {
        Self {
            hpf_hz: 20.0,
            lpf_hz: 20_000.0,
            low_shelf_hz: 100.0,
            low_shelf_db: 0.0,
            peak1_hz: 500.0,
            peak1_db: 0.0,
            peak1_q: 1.0,
            peak2_hz: 2_500.0,
            peak2_db: 0.0,
            peak2_q: 1.0,
            high_shelf_hz: 8_000.0,
            high_shelf_db: 0.0,
        }
    }
}

impl EqParams {
    fn read(params: &BTreeMap<String, f64>) -> Self {
        let p = |id: &str| param(params, EffectKind::Eq, id);
        Self {
            hpf_hz: p("hpf_hz"),
            lpf_hz: p("lpf_hz"),
            low_shelf_hz: p("low_shelf_hz"),
            low_shelf_db: p("low_shelf_db"),
            peak1_hz: p("peak1_hz"),
            peak1_db: p("peak1_db"),
            peak1_q: p("peak1_q"),
            peak2_hz: p("peak2_hz"),
            peak2_db: p("peak2_db"),
            peak2_q: p("peak2_q"),
            high_shelf_hz: p("high_shelf_hz"),
            high_shelf_db: p("high_shelf_db"),
        }
    }
}

/// One RBJ biquad: normalized coefficients eased toward `target`
/// every frame (no zipper noise on param changes), transposed
/// direct-form-II state per channel, flush-to-zero on the recursive
/// terms.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    /// Working coefficients — where the frame actually evaluates.
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    /// The values the working set eases toward.
    tb0: f32,
    tb1: f32,
    tb2: f32,
    ta1: f32,
    ta2: f32,
    /// Transposed DF-II state, left/right.
    z1l: f32,
    z2l: f32,
    z1r: f32,
    z2r: f32,
}

impl Biquad {
    const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
        tb0: 1.0,
        tb1: 0.0,
        tb2: 0.0,
        ta1: 0.0,
        ta2: 0.0,
        z1l: 0.0,
        z2l: 0.0,
        z1r: 0.0,
        z2r: 0.0,
    };

    /// `true` once the working coefficients have fully settled on
    /// identity — an "off" band in this state is skipped outright and
    /// its state kept at zero (see [`EqState::process`]).
    fn is_identity(&self) -> bool {
        self.b0 == 1.0
            && self.b1 == 0.0
            && self.b2 == 0.0
            && self.a1 == 0.0
            && self.a2 == 0.0
            && self.tb0 == 1.0
            && self.tb1 == 0.0
            && self.tb2 == 0.0
            && self.ta1 == 0.0
            && self.ta2 == 0.0
    }

    /// Set both target and working coefficients in one go — a fresh
    /// state starts AT its target, no sweep-in.
    fn set(&mut self, c: Coefs) {
        [self.tb0, self.tb1, self.tb2, self.ta1, self.ta2] = c;
        [self.b0, self.b1, self.b2, self.a1, self.a2] = c;
    }

    /// Retarget only — the working set keeps easing from wherever it
    /// is (the mid-flight param-change path).
    fn retarget(&mut self, c: Coefs) {
        [self.tb0, self.tb1, self.tb2, self.ta1, self.ta2] = c;
    }

    /// Zero the recursive state — called when an off band has settled
    /// at identity, shedding whatever residue the signal left.
    fn clear_state(&mut self) {
        self.z1l = 0.0;
        self.z2l = 0.0;
        self.z1r = 0.0;
        self.z2r = 0.0;
    }

    /// One frame of `k`-step coefficient smoothing.
    #[inline]
    fn smooth(&mut self, k: f32) {
        #[inline]
        fn at(c: f32, t: f32, k: f32) -> f32 {
            let n = c + (t - c) * k;
            // Snap the last step so `is_identity` eventually fires —
            // the ramp converges asymptotically and would otherwise
            // hover a hair off target forever.
            if (n - t).abs() < 1e-7 {
                t
            } else {
                n
            }
        }
        self.b0 = at(self.b0, self.tb0, k);
        self.b1 = at(self.b1, self.tb1, k);
        self.b2 = at(self.b2, self.tb2, k);
        self.a1 = at(self.a1, self.ta1, k);
        self.a2 = at(self.a2, self.ta2, k);
    }

    /// One stereo frame through the (smoothed) filter.
    #[inline]
    fn frame(&mut self, l: &mut f32, r: &mut f32, k: f32) {
        self.smooth(k);
        let xl = *l;
        let yl = self.b0 * xl + self.z1l;
        self.z1l = ftz(self.b1 * xl - self.a1 * yl + self.z2l);
        self.z2l = ftz(self.b2 * xl - self.a2 * yl);
        *l = yl;
        let xr = *r;
        let yr = self.b0 * xr + self.z1r;
        self.z1r = ftz(self.b1 * xr - self.a1 * yr + self.z2r);
        self.z2r = ftz(self.b2 * xr - self.a2 * yr);
        *r = yr;
    }
}

/// Flush `v` to exact 0 under [`FTZ`] — keeps IIR tails out of the
/// subnormal range on targets without FTZ hardware flags.
#[inline]
fn ftz(v: f32) -> f32 {
    if v.abs() < FTZ {
        0.0
    } else {
        v
    }
}

/// Divide the unnormalized RBJ numerator/denominator through by `a0`.
fn rbj(a0: f64, b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Coefs {
    [
        (b0 / a0) as f32,
        (b1 / a0) as f32,
        (b2 / a0) as f32,
        (a1 / a0) as f32,
        (a2 / a0) as f32,
    ]
}

/// Corner frequency clamped below Nyquist — a 20 kHz edge at a low
/// output rate must not produce garbage coefficients.
fn edge_hz(f0: f64, fs: f64) -> f64 {
    f0.clamp(1.0, fs * 0.49)
}

/// RBJ high-pass (`f0` Hz, `q`) — 12 dB/oct.
fn hpf_coefs(f0: f64, q: f64, fs: f64) -> Coefs {
    let w0 = 2.0 * PI * edge_hz(f0, fs) / fs;
    let (sin, cos) = (w0.sin(), w0.cos());
    let alpha = sin / (2.0 * q);
    rbj(
        1.0 + alpha,
        (1.0 + cos) * 0.5,
        -(1.0 + cos),
        (1.0 + cos) * 0.5,
        -2.0 * cos,
        1.0 - alpha,
    )
}

/// RBJ low-pass (`f0` Hz, `q`) — 12 dB/oct.
fn lpf_coefs(f0: f64, q: f64, fs: f64) -> Coefs {
    let w0 = 2.0 * PI * edge_hz(f0, fs) / fs;
    let (sin, cos) = (w0.sin(), w0.cos());
    let alpha = sin / (2.0 * q);
    rbj(
        1.0 + alpha,
        (1.0 - cos) * 0.5,
        1.0 - cos,
        (1.0 - cos) * 0.5,
        -2.0 * cos,
        1.0 - alpha,
    )
}

/// RBJ peaking EQ (`f0` Hz, `db` gain, `q`) — `db` at the center
/// frequency, `db/2` one octave either side of it.
fn peak_coefs(f0: f64, db: f64, q: f64, fs: f64) -> Coefs {
    let a = 10f64.powf(db / 40.0);
    let w0 = 2.0 * PI * edge_hz(f0, fs) / fs;
    let (sin, cos) = (w0.sin(), w0.cos());
    let alpha = sin / (2.0 * q);
    rbj(
        1.0 + alpha / a,
        1.0 + alpha * a,
        -2.0 * cos,
        1.0 - alpha * a,
        -2.0 * cos,
        1.0 - alpha / a,
    )
}

/// RBJ low shelf (`f0` Hz, `db` gain) with shelf slope S = 1
/// (`alpha = sin(ω0)/√2`).
fn low_shelf_coefs(f0: f64, db: f64, fs: f64) -> Coefs {
    let a = 10f64.powf(db / 40.0);
    let w0 = 2.0 * PI * edge_hz(f0, fs) / fs;
    let (sin, cos) = (w0.sin(), w0.cos());
    let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
    let sa = 2.0 * a.sqrt() * alpha;
    rbj(
        (a + 1.0) + (a - 1.0) * cos + sa,
        a * ((a + 1.0) - (a - 1.0) * cos + sa),
        2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
        a * ((a + 1.0) - (a - 1.0) * cos - sa),
        -2.0 * ((a - 1.0) + (a + 1.0) * cos),
        (a + 1.0) + (a - 1.0) * cos - sa,
    )
}

/// RBJ high shelf (`f0` Hz, `db` gain), S = 1.
fn high_shelf_coefs(f0: f64, db: f64, fs: f64) -> Coefs {
    let a = 10f64.powf(db / 40.0);
    let w0 = 2.0 * PI * edge_hz(f0, fs) / fs;
    let (sin, cos) = (w0.sin(), w0.cos());
    let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
    let sa = 2.0 * a.sqrt() * alpha;
    rbj(
        (a + 1.0) - (a - 1.0) * cos + sa,
        a * ((a + 1.0) + (a - 1.0) * cos + sa),
        -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
        a * ((a + 1.0) + (a - 1.0) * cos - sa),
        2.0 * ((a - 1.0) - (a + 1.0) * cos),
        (a + 1.0) - (a - 1.0) * cos - sa,
    )
}

/// Live `eq` slot state: six band biquads in [`EQ_BANDS`] order plus
/// the clamped params the current coefficient targets were built
/// from.
#[derive(Debug)]
pub struct EqState {
    bands: [Biquad; EQ_BANDS],
    /// Which bands actively filter — the rest target identity and
    /// are skipped once settled (a 0 dB band costs nothing and is
    /// exactly transparent).
    active: [bool; EQ_BANDS],
    /// The clamped params the targets were computed from.
    cached: EqParams,
    /// Per-frame coefficient smoothing step `1 − e^{−1/(τ·sr)}`.
    smooth: f32,
    /// Output rate the state was built for — biquad coefficient math.
    fs: f64,
}

impl EqState {
    /// Fresh state for `params` at `sample_rate` — allocating nothing
    /// itself, called by [`FxStates::for_mixer`] off the audio
    /// thread.
    fn new(params: &BTreeMap<String, f64>, sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate);
        let mut state = Self {
            bands: [Biquad::IDENTITY; EQ_BANDS],
            active: [false; EQ_BANDS],
            cached: EqParams::default(),
            smooth: 1.0 - (-1.0 / (EQ_COEF_SMOOTH_MS * fs / 1000.0)).exp() as f32,
            fs,
        };
        let p = EqParams::read(params);
        // `snap`: a fresh slot starts AT its coefficients — no ramp on
        // first use.
        state.retarget(&p, true);
        state.cached = p;
        state
    }

    /// Point every band's target at `p`'s coefficients — HPF/LPF off
    /// at their band edges (`hpf_hz ≤ 20`, `lpf_hz ≥ 20 k`), gain
    /// bands off at exactly 0 dB. `snap` jumps the working set to the
    /// target (fresh state); live param changes ease over ~2 ms.
    fn retarget(&mut self, p: &EqParams, snap: bool) {
        let fs = self.fs;
        self.active[0] = p.hpf_hz > 20.0;
        self.active[1] = p.low_shelf_db != 0.0;
        self.active[2] = p.peak1_db != 0.0;
        self.active[3] = p.peak2_db != 0.0;
        self.active[4] = p.high_shelf_db != 0.0;
        self.active[5] = p.lpf_hz < 20_000.0;
        let t = [
            if self.active[0] {
                hpf_coefs(p.hpf_hz, EDGE_Q, fs)
            } else {
                IDENTITY_COEFS
            },
            if self.active[1] {
                low_shelf_coefs(p.low_shelf_hz, p.low_shelf_db, fs)
            } else {
                IDENTITY_COEFS
            },
            if self.active[2] {
                peak_coefs(p.peak1_hz, p.peak1_db, p.peak1_q, fs)
            } else {
                IDENTITY_COEFS
            },
            if self.active[3] {
                peak_coefs(p.peak2_hz, p.peak2_db, p.peak2_q, fs)
            } else {
                IDENTITY_COEFS
            },
            if self.active[4] {
                high_shelf_coefs(p.high_shelf_hz, p.high_shelf_db, fs)
            } else {
                IDENTITY_COEFS
            },
            if self.active[5] {
                lpf_coefs(p.lpf_hz, EDGE_Q, fs)
            } else {
                IDENTITY_COEFS
            },
        ];
        for (band, coefs) in self.bands.iter_mut().zip(t) {
            if snap {
                band.set(coefs);
            } else {
                band.retarget(coefs);
            }
        }
    }

    /// Process the interleaved stereo sub-chunk in place.
    fn process(&mut self, buf: &mut [f32], params: &BTreeMap<String, f64>) {
        let p = EqParams::read(params);
        if p != self.cached {
            self.retarget(&p, false);
            self.cached = p;
        }
        let k = self.smooth;
        for f in buf.chunks_exact_mut(2) {
            let (l, r) = f.split_at_mut(1);
            for (band, active) in self.bands.iter_mut().zip(self.active) {
                if active || !band.is_identity() {
                    band.frame(&mut l[0], &mut r[0], k);
                } else {
                    band.clear_state();
                }
            }
        }
    }
}

/// Live `limiter` slot state: the stereo-linked gain envelope.
///
/// Phase 0 is zero-latency (orchestrator call after C-179: the
/// look-ahead line delayed every graph-routed signal while the
/// direct-bus metronome and recording placement were not). The
/// detector reads the CURRENT sample's stereo peak, so the required
/// gain lands on the same frame — instant attack, exponential
/// `release_ms` release, and a final safety clamp keeps output
/// hard-guaranteed ≤ ceiling even with pathological input.
#[derive(Debug)]
pub struct LimiterState {
    /// Stereo-linked gain envelope in linear units, `<= 1`.
    env: f32,
    /// Linear ceiling + release coefficient from the cached params.
    ceil: f32,
    rel: f32,
    /// The clamped params `ceil`/`rel` were built from.
    ceiling_db: f64,
    release_ms: f64,
}

impl LimiterState {
    /// Fresh state for `params` at `sample_rate`; called by
    /// [`FxStates::for_mixer`] off the audio thread.
    fn new(params: &BTreeMap<String, f64>, sample_rate: u32) -> Self {
        let mut state = Self {
            env: 1.0,
            ceil: 1.0,
            rel: 1.0,
            ceiling_db: f64::NAN,
            release_ms: f64::NAN,
        };
        state.update_params(params, f64::from(sample_rate));
        state
    }

    /// Re-derive `ceil`/`rel` when the clamped params change —
    /// never allocates.
    fn update_params(&mut self, params: &BTreeMap<String, f64>, fs: f64) {
        let ceiling_db = param(params, EffectKind::Limiter, "ceiling_db");
        let release_ms = param(params, EffectKind::Limiter, "release_ms");
        if ceiling_db != self.ceiling_db || release_ms != self.release_ms {
            self.ceiling_db = ceiling_db;
            self.release_ms = release_ms;
            self.ceil = db_to_lin(ceiling_db);
            // Envelope approaches its target with time constant
            // `release_ms`: `rel` = e^{−1/(release·sr)}.
            self.rel = (-1000.0 / (release_ms * fs)).exp() as f32;
        }
    }

    /// Process the interleaved stereo sub-chunk in place. `bypass`
    /// leaves every sample untouched but still feeds the detector,
    /// so re-engaging does not snap from a stale envelope.
    fn process(&mut self, buf: &mut [f32], params: &BTreeMap<String, f64>, fs: f64, bypass: bool) {
        self.update_params(params, fs);
        let ceil = self.ceil;
        for f in buf.chunks_exact_mut(2) {
            // Stereo-linked detection on the current frame — no
            // look-ahead, so the gain requirement lands instantly.
            let peak = f[0].abs().max(f[1].abs());
            let req = if peak > ceil { ceil / peak } else { 1.0 };
            if req < self.env {
                self.env = req;
            } else {
                self.env = req + (self.env - req) * self.rel;
            }
            if self.env < FTZ {
                self.env = 0.0;
            }
            if bypass {
                continue;
            }
            // The safety clamp makes the ceiling unconditional —
            // the envelope alone already holds it in normal play.
            f[0] = (f[0] * self.env).clamp(-ceil, ceil);
            f[1] = (f[1] * self.env).clamp(-ceil, ceil);
        }
    }
}

/// `compressor`'s params clamped per [`param`]. `PartialEq` drives
/// the derived-coefficient refresh, like [`DelayParams`]. The
/// sidechain source is not a param — `FxSlot::sidechain` resolves it
/// to a bus index, [`process_fx`] hands the key over.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CompParams {
    threshold_db: f64,
    ratio: f64,
    attack_ms: f64,
    release_ms: f64,
    makeup_db: f64,
    knee_db: f64,
}

impl CompParams {
    fn read(params: &BTreeMap<String, f64>) -> Self {
        let p = |id: &str| param(params, EffectKind::Compressor, id);
        Self {
            threshold_db: p("threshold_db"),
            ratio: p("ratio"),
            attack_ms: p("attack_ms"),
            release_ms: p("release_ms"),
            makeup_db: p("makeup_db"),
            knee_db: p("knee_db"),
        }
    }
}

/// Live `compressor` slot state: the stereo-linked gain-reduction
/// envelope in dB plus the coefficients the clamped params derive.
///
/// Feed-forward and zero-latency like the limiter (the C-181 card
/// rules out look-ahead — it would delay every graph-routed signal,
/// same lesson the limiter learned): the detector reads the CURRENT
/// frame's stereo peak — the slot's own input, or the sidechain
/// bus's post-insert signal when `key` is passed — and the gain
/// lands on the same frame. The static curve is the standard
/// soft-knee one and the reduction itself is smoothed by an
/// attack/release one-pole in the dB domain, so even a 0.1 ms attack
/// stays click-free and the release eases back exponentially.
#[derive(Debug)]
pub struct CompressorState {
    /// Smoothed gain reduction in dB — always `<= 0`.
    env_db: f32,
    /// One-pole coefficients from the cached attack/release times —
    /// `e^{−1000/(ms·fs)}`, the limiter's convention.
    att: f32,
    rel: f32,
    /// Static-curve constants from the cached params: threshold in
    /// dB, `1 − 1/ratio`, the knee width in dB and the linear makeup
    /// gain.
    thr: f32,
    slope: f32,
    knee_w: f32,
    makeup: f32,
    /// The clamped params the coefficients were built from.
    cached: CompParams,
    /// Output rate the state was built for — attack/release math.
    fs: f64,
}

impl CompressorState {
    /// Fresh state for `params` at `sample_rate`; called by
    /// [`FxStates::for_mixer`] off the audio thread.
    fn new(params: &BTreeMap<String, f64>, sample_rate: u32) -> Self {
        let p = CompParams::read(params);
        let mut state = Self {
            env_db: 0.0,
            att: 1.0,
            rel: 1.0,
            thr: 0.0,
            slope: 0.0,
            knee_w: 0.0,
            makeup: 1.0,
            cached: p,
            fs: f64::from(sample_rate),
        };
        state.retarget(&p);
        state
    }

    /// Re-derive the static curve and the one-pole coefficients when
    /// the clamped params change — never allocates.
    fn retarget(&mut self, p: &CompParams) {
        self.thr = p.threshold_db as f32;
        self.slope = (1.0 - 1.0 / p.ratio) as f32;
        self.knee_w = p.knee_db as f32;
        self.makeup = db_to_lin(p.makeup_db);
        self.att = (-1000.0 / (p.attack_ms * self.fs)).exp() as f32;
        self.rel = (-1000.0 / (p.release_ms * self.fs)).exp() as f32;
    }

    /// Process the interleaved stereo sub-chunk in place. `key` is
    /// the sidechain detector input — another bus's post-insert
    /// signal for THIS sub-chunk; `None` (no sidechain, an
    /// unresolved index or a source that has not rendered yet)
    /// self-keys the detector on `buf`. `bypass` leaves every sample
    /// untouched but still feeds the detector, so re-engaging does
    /// not snap from a stale envelope — same contract as the
    /// limiter.
    fn process(
        &mut self,
        buf: &mut [f32],
        key: Option<&[f32]>,
        params: &BTreeMap<String, f64>,
        bypass: bool,
    ) {
        let p = CompParams::read(params);
        if p != self.cached {
            self.retarget(&p);
            self.cached = p;
        }
        let (thr, slope, knee_w, knee_hw) = (self.thr, self.slope, self.knee_w, self.knee_w * 0.5);
        let (att, rel, makeup) = (self.att, self.rel, self.makeup);
        for (i, f) in buf.chunks_exact_mut(2).enumerate() {
            // Stereo-linked peak detection on the current frame — the
            // key when sidechained (bounds-safe: a short or absent
            // slice falls back to the strip's own input), the strip's
            // own input otherwise. `abs`/`max` never propagate a NaN
            // detector value: a NaN sample reads as silence.
            let (dl, dr) = match key.and_then(|k| k.get(2 * i..2 * i + 2)) {
                Some(kf) => (kf[0], kf[1]),
                None => (f[0], f[1]),
            };
            let peak = dl.abs().max(dr.abs());
            // Level in dB, floored at −140 so silence lands below
            // every threshold — never a NaN, never a log(0).
            let in_db = 20.0 * peak.max(1e-7).log10();
            // Standard soft-knee static curve → target gain reduction
            // in dB, `<= 0`. `knee_w` = 0 makes the quadratic branch
            // unreachable — the curve is the hard-knee one and no
            // division by zero can happen.
            let over = in_db - thr;
            let gr = if over <= -knee_hw {
                0.0
            } else if over < knee_hw {
                -slope * (over + knee_hw) * (over + knee_hw) / (2.0 * knee_w)
            } else {
                -slope * over
            };
            // Attack when the reduction deepens, release when it
            // recovers — one pole in the dB domain.
            let coef = if gr < self.env_db { att } else { rel };
            self.env_db = gr + (self.env_db - gr) * coef;
            // Snap the sub-0.1-mdB residue to exact 0: a decaying
            // envelope can't stall or crawl into denormals.
            if self.env_db.abs() < 1e-4 {
                self.env_db = 0.0;
            }
            if bypass {
                continue;
            }
            let g = makeup * 10f32.powf(self.env_db / 20.0);
            f[0] *= g;
            f[1] *= g;
        }
    }
}

/// Delay line cap: 4 s at the build rate. The effective delay —
/// synced (`time_div` beats × 60/BPM) or free (`time_ms`) — clamps
/// into this buffer, so a long division at a slow tempo lands under
/// the requested musical time (documented on the slot's doc comment,
/// [`process_fx`]).
const MAX_DELAY_S: f64 = 4.0;

/// Delay-time glide: the smoothed read offset eases toward its target
/// with this time constant, so a tempo or `time_*` param change
/// slews the tap (tape-style) instead of jumping it — a jump would
/// repeat or skip a slice of the line, i.e. a click.
const DELAY_TIME_SMOOTH_MS: f64 = 30.0;

/// `delay`'s params clamped per [`param`]. `PartialEq` drives the
/// derived-coefficient refresh — like [`EqParams`], the feedback
/// filter coefficient and gains rebuild only on an actual change.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DelayParams {
    /// Int switch: ≥ 0.5 means the delay follows `time_div` × tempo.
    sync: f64,
    time_ms: f64,
    /// Synced delay in beats (0.75 = a dotted 8th).
    time_div: f64,
    /// Loop gain, registered ≤ 0.95 — always < 1, so the line can
    /// never build without bound.
    feedback: f64,
    /// Int switch: ≥ 0.5 crosses the feedback between channels.
    ping_pong: f64,
    /// One-pole low-pass on the feedback signal.
    filter_hz: f64,
    mix: f64,
}

impl DelayParams {
    fn read(params: &BTreeMap<String, f64>) -> Self {
        let p = |id: &str| param(params, EffectKind::Delay, id);
        Self {
            sync: p("sync"),
            time_ms: p("time_ms"),
            time_div: p("time_div"),
            feedback: p("feedback"),
            ping_pong: p("ping_pong"),
            filter_hz: p("filter_hz"),
            mix: p("mix"),
        }
    }
}

/// Live `delay` slot state: one interleaved-stereo ring buffer,
/// preallocated for [`MAX_DELAY_S`] at construction, with a smoothed
/// fractional read offset, a one-pole feedback filter per channel and
/// an optional cross-coupled (ping-pong) write-back.
///
/// The dry side passes at `1 − mix` with zero added latency; the wet
/// side is the delayed tap only.
#[derive(Debug)]
pub struct DelayState {
    /// Interleaved stereo ring, `frames * 2` samples.
    line: Vec<f32>,
    /// Frame capacity of `line` — `⌈fs·MAX_DELAY_S⌉ + 2`, the
    /// interpolation guard included.
    frames: usize,
    /// Write position in frames.
    write: usize,
    /// Smoothed read offset in frames; NaN until the first `process`
    /// call snaps it to the target — a fresh state starts AT its
    /// delay time, no glide-in.
    delay: f32,
    /// One-pole feedback filter state, left/right.
    lp_l: f32,
    lp_r: f32,
    /// Derived per-block coefficients from `cached`.
    a_lp: f32,
    fb: f32,
    mix: f32,
    /// The clamped params the coefficients were derived from.
    cached: DelayParams,
    /// Per-frame delay-time smoothing step `1 − e^{−1/(τ·fs)}`.
    smooth: f32,
    /// Output rate the state was built for — delay/filter math.
    fs: f64,
}

impl DelayState {
    /// Fresh state for `params` at `sample_rate` — allocates the
    /// ring buffer; called by [`FxStates::for_mixer`] off the audio
    /// thread.
    fn new(params: &BTreeMap<String, f64>, sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate);
        let frames = (fs * MAX_DELAY_S).ceil() as usize + 2;
        let p = DelayParams::read(params);
        let mut state = Self {
            line: vec![0.0; frames * 2],
            frames,
            write: 0,
            delay: f32::NAN,
            lp_l: 0.0,
            lp_r: 0.0,
            a_lp: 1.0,
            fb: 0.0,
            mix: 0.0,
            cached: p,
            smooth: 1.0 - (-1.0 / (DELAY_TIME_SMOOTH_MS * fs / 1000.0)).exp() as f32,
            fs,
        };
        state.retarget(&p);
        state
    }

    /// Refresh the filter coefficient and gains from `p` — never
    /// allocates. The delay *time* is not cached: it is resolved
    /// per block from `p` and the live tempo, and the read offset
    /// glides to it through `self.smooth`.
    fn retarget(&mut self, p: &DelayParams) {
        self.a_lp = (1.0 - (-2.0 * PI * edge_hz(p.filter_hz, self.fs) / self.fs).exp()) as f32;
        self.fb = p.feedback.clamp(0.0, 0.95) as f32;
        self.mix = p.mix as f32;
    }

    /// The requested delay in frames: `time_div` beats against the
    /// compiled tempo when `sync` is on, else `time_ms`; clamped to
    /// `[1, frames − 2]` so the interpolated read always stays inside
    /// the ring and never touches the write slot.
    fn target_frames(&self, p: &DelayParams, tempo_bpm: f64) -> f32 {
        let bpm = tempo_bpm.max(1.0);
        let secs = if p.sync >= 0.5 {
            p.time_div * 60.0 / bpm
        } else {
            p.time_ms / 1000.0
        };
        (secs * self.fs).clamp(1.0, (self.frames - 2) as f64) as f32
    }

    /// Process the interleaved stereo sub-chunk in place.
    ///
    /// `tempo_bpm` is the sounding project's compiled tempo — a tempo
    /// swap retargets the tap through `self.smooth`, click-free.
    /// `bypass` passes audio untouched but keeps pumping the line on
    /// silence, so a captured tail drains instead of freezing (and
    /// stale audio can never resurface on re-engage).
    fn process(
        &mut self,
        buf: &mut [f32],
        params: &BTreeMap<String, f64>,
        tempo_bpm: f64,
        bypass: bool,
    ) {
        let p = DelayParams::read(params);
        if p != self.cached {
            self.retarget(&p);
            self.cached = p;
        }
        let target = self.target_frames(&p, tempo_bpm);
        if !self.delay.is_finite() {
            self.delay = target;
        }
        let n = self.frames as f32;
        let pp = p.ping_pong >= 0.5;
        let m = self.mix;
        for f in buf.chunks_exact_mut(2) {
            self.delay += (target - self.delay) * self.smooth;
            // Fractional read `delay` frames behind the write slot,
            // linear-interpolated so the smoothed offset never steps.
            let mut rp = (self.write as f32 - self.delay) % n;
            if rp < 0.0 {
                rp += n;
            }
            let i = rp as usize;
            let fr = rp - i as f32;
            let j = if i + 1 == self.frames { 0 } else { i + 1 };
            let out_l = self.line[i * 2] + (self.line[j * 2] - self.line[i * 2]) * fr;
            let out_r = self.line[i * 2 + 1] + (self.line[j * 2 + 1] - self.line[i * 2 + 1]) * fr;
            self.lp_l = ftz(self.lp_l + self.a_lp * (out_l - self.lp_l));
            self.lp_r = ftz(self.lp_r + self.a_lp * (out_r - self.lp_r));
            let (in_l, in_r) = if bypass { (0.0, 0.0) } else { (f[0], f[1]) };
            let (w_l, w_r) = if pp {
                // Ping-pong: mono-summed input enters only the left
                // line and each channel's filtered tap feeds the
                // OTHER line — echoes alternate L → R → L.
                let mono = (in_l + in_r) * 0.5;
                (mono + self.fb * self.lp_r, self.fb * self.lp_l)
            } else {
                (in_l + self.fb * self.lp_l, in_r + self.fb * self.lp_r)
            };
            self.line[self.write * 2] = ftz(w_l);
            self.line[self.write * 2 + 1] = ftz(w_r);
            self.write += 1;
            if self.write == self.frames {
                self.write = 0;
            }
            if !bypass {
                f[0] = f[0] * (1.0 - m) + out_l * m;
                f[1] = f[1] * (1.0 - m) + out_r * m;
            }
        }
    }
}

/// Reverb FDN line count.
const FDN_LINES: usize = 8;

/// Line lengths in milliseconds at `size` = 1.0, spread so their
/// ratios stay incommensurate; the active length scales by
/// `0.5 + 0.5·size`, so the preallocated capacity is the size-1
/// length (plus interpolation-free guard room).
const FDN_BASE_MS: [f64; FDN_LINES] = [29.7, 33.7, 38.9, 43.5, 49.0, 55.2, 61.6, 69.0];

/// Pre-delay cap in milliseconds — matches `predelay_ms`'s
/// registered max; the line is sized to it at construction.
const PREDELAY_MAX_MS: f64 = 250.0;

/// Input gain into each FDN line: the eight summed loops stay
/// comfortably bounded at `decay_s` = 20 s (`g → 1`) while a send
/// return still hears a solid wet level.
const FDN_IN_GAIN: f32 = 0.25;

/// Per-channel output scale on the four-line sums — halves the
/// worst-case build-up again for the max-params bound.
const FDN_OUT_GAIN: f32 = 0.5;

/// `reverb`'s params clamped per [`param`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct ReverbParams {
    /// Line-length scale (0..1); mapped through `0.5 + 0.5·size`.
    size: f64,
    /// RT60 — seconds for the tail to fall 60 dB.
    decay_s: f64,
    /// High-frequency absorption in the loops (0 = none).
    damping: f64,
    predelay_ms: f64,
    mix: f64,
}

impl ReverbParams {
    fn read(params: &BTreeMap<String, f64>) -> Self {
        let p = |id: &str| param(params, EffectKind::Reverb, id);
        Self {
            size: p("size"),
            decay_s: p("decay_s"),
            damping: p("damping"),
            predelay_ms: p("predelay_ms"),
            mix: p("mix"),
        }
    }
}

/// Live `reverb` slot state: a feedback-delay-network with
/// [`FDN_LINES`] mutually-incommensurate delay lines mixed by a
/// normalized 8×8 Hadamard matrix, per-line RT60 loop gain
/// (`g_i = 10^(−3·L_i/(fs·decay_s))`, always < 1), a damping
/// one-pole and a 20 Hz DC blocker inside each loop, and a mono
/// pre-delay — all preallocated at construction. The dry side
/// passes at `1 − mix` with zero added latency.
#[derive(Debug)]
pub struct ReverbState {
    /// All eight lines in one flat allocation; line `i` occupies
    /// `[offs[i], offs[i] + caps[i])`.
    lines: Vec<f32>,
    offs: [usize; FDN_LINES],
    /// Per-line capacity — the size-1 lengths at the build rate.
    caps: [usize; FDN_LINES],
    /// Active length per line after the `size` scaling, `≤ caps`.
    lens: [usize; FDN_LINES],
    /// Read/write position per line (`< lens[i]`); the slot is both
    /// — read the oldest sample, overwrite it, advance.
    pos: [usize; FDN_LINES],
    /// Per-line loop gain from `decay_s`.
    gains: [f32; FDN_LINES],
    /// Damping one-pole state per line.
    damp_z: [f32; FDN_LINES],
    /// DC-blocker estimate per line (~20 Hz), inside the loop so a
    /// DC component can never accumulate.
    dc_z: [f32; FDN_LINES],
    /// Damping coefficient: 1 at damping 0 (no filtering), 0.1 at 1.
    damp_a: f32,
    /// DC-blocker coefficient `2π·20/fs` (clamped < 1).
    dc_a: f32,
    /// Mono pre-delay ring, `pred_cap` samples.
    pred: Vec<f32>,
    pred_cap: usize,
    pred_pos: usize,
    /// Current pre-delay in samples, `≤ pred_cap`.
    pred_len: usize,
    mix: f32,
    /// The clamped params the derived state was built from.
    cached: ReverbParams,
    /// Output rate the state was built for — length/gain math.
    fs: f64,
}

impl ReverbState {
    /// Fresh state for `params` at `sample_rate` — allocates the
    /// lines; called by [`FxStates::for_mixer`] off the audio thread.
    fn new(params: &BTreeMap<String, f64>, sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate);
        let mut caps = [0usize; FDN_LINES];
        let mut offs = [0usize; FDN_LINES];
        let mut total = 0usize;
        for (i, ms) in FDN_BASE_MS.iter().enumerate() {
            offs[i] = total;
            caps[i] = (ms * fs / 1000.0).ceil() as usize + 2;
            total += caps[i];
        }
        let p = ReverbParams::read(params);
        let mut state = Self {
            lines: vec![0.0; total],
            offs,
            caps,
            lens: [1; FDN_LINES],
            pos: [0; FDN_LINES],
            gains: [0.0; FDN_LINES],
            damp_z: [0.0; FDN_LINES],
            dc_z: [0.0; FDN_LINES],
            damp_a: 1.0,
            dc_a: (2.0 * PI * 20.0 / fs).min(0.999) as f32,
            pred: vec![0.0; (PREDELAY_MAX_MS * fs / 1000.0).ceil() as usize + 2],
            pred_cap: (PREDELAY_MAX_MS * fs / 1000.0).ceil() as usize + 2,
            pred_pos: 0,
            pred_len: 0,
            mix: 0.0,
            cached: p,
            fs,
        };
        state.retarget(&p);
        state
    }

    /// Re-derive line lengths, loop gains, the damping coefficient
    /// and the pre-delay from `p` — never allocates. A shrunk line
    /// wraps its position into the new length; content outside it
    /// simply stops circulating.
    fn retarget(&mut self, p: &ReverbParams) {
        let scale = 0.5 + 0.5 * p.size;
        for i in 0..FDN_LINES {
            let len = ((self.caps[i] as f64 - 2.0) * scale).round().max(1.0) as usize;
            let len = len.min(self.caps[i]);
            self.lens[i] = len;
            self.pos[i] %= len;
            // RT60 loop gain: `g` such that the line's output falls
            // 60 dB over `decay_s` — strictly < 1 for any len ≥ 1.
            self.gains[i] = 10f64.powf(-3.0 * len as f64 / (self.fs * p.decay_s.max(1e-3))) as f32;
        }
        self.damp_a = (1.0 - 0.9 * p.damping) as f32;
        self.pred_len =
            ((p.predelay_ms * self.fs / 1000.0).round() as usize).min(self.pred_cap - 1);
        self.mix = p.mix as f32;
    }

    /// Process the interleaved stereo sub-chunk in place. `bypass`
    /// passes audio untouched while the network drains on silence —
    /// like [`DelayState::process`], a frozen tail can never resurface.
    fn process(&mut self, buf: &mut [f32], params: &BTreeMap<String, f64>, bypass: bool) {
        let p = ReverbParams::read(params);
        if p != self.cached {
            self.retarget(&p);
            self.cached = p;
        }
        let m = self.mix;
        for f in buf.chunks_exact_mut(2) {
            // FDN input is mono: the stereo pair sums to one source.
            let x = if bypass { 0.0 } else { (f[0] + f[1]) * 0.5 };
            self.pred[self.pred_pos] = x;
            let rd = (self.pred_pos + self.pred_cap - self.pred_len) % self.pred_cap;
            let pd = self.pred[rd];
            self.pred_pos += 1;
            if self.pred_pos == self.pred_cap {
                self.pred_pos = 0;
            }
            // Tap the oldest sample of each line, then feed the
            // Hadamard-mixed, damped, DC-blocked, RT60-gained
            // signal back in — every loop gain < 1, so the network
            // is stable for every param in range.
            let mut tap = [0.0f32; FDN_LINES];
            for ((t, &off), &pos) in tap.iter_mut().zip(&self.offs).zip(&self.pos) {
                *t = self.lines[off + pos];
            }
            let mut v = tap;
            hadamard8(&mut v);
            // Indexed on purpose: the loop walks six parallel
            // fixed-size arrays at once — a zip tuple is less
            // readable here.
            #[allow(clippy::needless_range_loop)]
            for i in 0..FDN_LINES {
                self.damp_z[i] = ftz(self.damp_z[i] + self.damp_a * (v[i] - self.damp_z[i]));
                let w = pd * FDN_IN_GAIN + self.gains[i] * self.damp_z[i];
                self.dc_z[i] = ftz(self.dc_z[i] + self.dc_a * (w - self.dc_z[i]));
                self.lines[self.offs[i] + self.pos[i]] = ftz(w - self.dc_z[i]);
                self.pos[i] += 1;
                if self.pos[i] == self.lens[i] {
                    self.pos[i] = 0;
                }
            }
            if !bypass {
                // Alternate lines to L/R for a decorrelated stereo
                // image from the mono network input.
                let wet_l = (tap[0] + tap[2] + tap[4] + tap[6]) * FDN_OUT_GAIN;
                let wet_r = (tap[1] + tap[3] + tap[5] + tap[7]) * FDN_OUT_GAIN;
                f[0] = f[0] * (1.0 - m) + wet_l * m;
                f[1] = f[1] * (1.0 - m) + wet_r * m;
            }
        }
    }
}

/// In-place normalized 8-point Walsh-Hadamard transform (`v ← H·v/√8`):
/// a unitary feedback matrix, so the FDN's loop gain is bounded by the
/// per-line `g_i` alone — never amplified by the mixing.
#[inline]
fn hadamard8(v: &mut [f32; FDN_LINES]) {
    let mut s = 1;
    while s < FDN_LINES {
        let mut i = 0;
        while i < FDN_LINES {
            for j in i..i + s {
                let (a, b) = (v[j], v[j + s]);
                v[j] = a + b;
                v[j + s] = a - b;
            }
            i += 2 * s;
        }
        s *= 2;
    }
    for x in v.iter_mut() {
        *x *= std::f32::consts::FRAC_1_SQRT_2 * 0.5; // 1/√8
    }
}

/// Real-time state for an [`EffectKind::Pandora`] slot.
///
/// Holds the active [`rdaw_pandora::PandoraVm`], an optional fading-out VM used
/// during smooth program replacement (~15 ms cosine crossfade), and pre-allocated
/// scratch buffers so `process` and `carry_from` perform zero allocations and
/// zero drops on the audio thread.
#[derive(Debug)]
pub struct PandoraState {
    active: Option<rdaw_pandora::PandoraVm>,
    fading_out: Option<rdaw_pandora::PandoraVm>,
    crossfade_pos: u32,
    crossfade_len: u32,
    sample_rate: u32,
    param_scratch: Vec<f64>,
    fade_buf: Vec<f32>,
}

impl PandoraState {
    fn new(slot: &FxSlot, sample_rate: u32) -> Self {
        let active = slot
            .pandora
            .as_ref()
            .map(|p| rdaw_pandora::PandoraVm::new(std::sync::Arc::clone(&p.program), sample_rate));
        let crossfade_len = ((sample_rate as u64 * 15) / 1000).max(64) as u32;
        Self {
            active,
            fading_out: None,
            crossfade_pos: crossfade_len,
            crossfade_len,
            sample_rate,
            param_scratch: vec![0.0; rdaw_pandora::MAX_PARAMS],
            fade_buf: vec![0.0; MIX_CHUNK_FRAMES * 2],
        }
    }

    /// Zero-allocation audio-thread handoff from `old` into `self`:
    /// - Same program hash → swap `old` into `self` so persistent DSP state continues unbroken.
    /// - Different program hash → move `old.active` into `self.fading_out` (leaving `None` in
    ///   `old` to be retired off-thread) and start a ~15 ms smooth crossfade.
    fn carry_from(&mut self, old: &mut PandoraState) {
        let same = match (&self.active, &old.active) {
            (Some(new_vm), Some(old_vm)) => new_vm.program_hash() == old_vm.program_hash(),
            _ => false,
        };
        if same {
            mem::swap(self, old);
        } else if old.active.is_some() {
            mem::swap(&mut self.fading_out, &mut old.active);
            self.crossfade_pos = 0;
            self.crossfade_len = ((self.sample_rate as u64 * 15) / 1000).max(64) as u32;
        }
    }

    fn process(&mut self, buf: &mut [f32], slot: &FxSlot, tempo_bpm: f64, playing: bool) {
        if slot.bypass || buf.len() < 2 {
            return;
        }
        let Some(active) = self.active.as_mut() else {
            return;
        };
        active.set_playing(playing);
        if let Some(old) = self.fading_out.as_mut() {
            old.set_playing(playing);
        }
        let n_params = active.program().params.len().min(self.param_scratch.len());
        for i in 0..n_params {
            let decl = &active.program().params[i];
            self.param_scratch[i] = slot
                .params
                .get(&decl.id)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(decl.default)
                .clamp(decl.min, decl.max);
        }
        let telemetry = slot.pandora.as_ref().map(|p| p.telemetry.as_ref());

        let is_fading = self.fading_out.is_some() && self.crossfade_pos < self.crossfade_len;
        if is_fading && buf.len() <= self.fade_buf.len() {
            let n = buf.len();
            let fade_slice = &mut self.fade_buf[..n];
            fade_slice.copy_from_slice(buf);
            if let Some(old_vm) = self.fading_out.as_mut() {
                // Old VM runs with its existing smoothed targets (empty slice keeps defaults/targets).
                old_vm.process_block(fade_slice, &[], tempo_bpm, false, None);
            }
            active.process_block(
                buf,
                &self.param_scratch[..n_params],
                tempo_bpm,
                false,
                telemetry,
            );
            let frames = n / 2;
            let len_f = self.crossfade_len.max(1) as f32;
            for f in 0..frames {
                if self.crossfade_pos < self.crossfade_len {
                    let progress = self.crossfade_pos as f32 / len_f;
                    // Smooth raised-cosine crossfade
                    let t = 0.5 - 0.5 * (std::f32::consts::PI * progress).cos();
                    let inv = 1.0 - t;
                    buf[f * 2] = fade_slice[f * 2] * inv + buf[f * 2] * t;
                    buf[f * 2 + 1] = fade_slice[f * 2 + 1] * inv + buf[f * 2 + 1] * t;
                    self.crossfade_pos += 1;
                }
            }
        } else {
            active.process_block(
                buf,
                &self.param_scratch[..n_params],
                tempo_bpm,
                false,
                telemetry,
            );
        }
    }
}

/// One insert slot's mutable DSP state — allocated off the audio
/// thread by [`FxStates::for_mixer`] and carried across project swaps
/// by [`FxStates::carry_from`].
// Inline rather than boxed: the states are preallocated once per
// project, and the audio path prefers one flat block over a second
// heap hop per slot.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum FxState {
    /// [`EqState`] for `EffectKind::Eq`.
    Eq(EqState),
    /// [`ReverbState`] for `EffectKind::Reverb` — FDN.
    Reverb(ReverbState),
    /// [`DelayState`] for `EffectKind::Delay` — tempo-synced.
    Delay(DelayState),
    /// [`CompressorState`] for `EffectKind::Compressor` —
    /// feed-forward, optionally sidechained.
    Compressor(CompressorState),
    /// [`LimiterState`] for `EffectKind::Limiter` — zero-latency.
    Limiter(LimiterState),
    /// [`PandoraState`] for `EffectKind::Pandora` — programmable DSP VM.
    Pandora(Box<PandoraState>),
    /// A hosted plugin keeps its own state — the engine holds none.
    Plugin,
}

impl FxState {
    /// Fresh zeroed state for `slot` at `sample_rate`.
    fn new(slot: &FxSlot, sample_rate: u32) -> Self {
        match slot.kind {
            EffectKind::Eq => Self::Eq(EqState::new(&slot.params, sample_rate)),
            EffectKind::Reverb => Self::Reverb(ReverbState::new(&slot.params, sample_rate)),
            EffectKind::Delay => Self::Delay(DelayState::new(&slot.params, sample_rate)),
            EffectKind::Compressor => {
                Self::Compressor(CompressorState::new(&slot.params, sample_rate))
            }
            EffectKind::Limiter => Self::Limiter(LimiterState::new(&slot.params, sample_rate)),
            EffectKind::Pandora => Self::Pandora(Box::new(PandoraState::new(slot, sample_rate))),
            EffectKind::Plugin => Self::Plugin,
        }
    }

    /// `true` when `self` and `other` hold the same kind of
    /// processor — a carried-over state only ever pairs with the
    /// slot kind it was built for.
    fn same_kind(&self, other: &FxState) -> bool {
        mem::discriminant(self) == mem::discriminant(other)
    }
}

/// Per-slot DSP state for one [`Mixer`]'s whole insert graph:
/// `buses[b][s]` pairs with `mixer.buses[b].fx[s]`.
///
/// Built off the audio thread ([`Self::for_mixer`]) and shipped with
/// the project swap like the mixer scratch; on the swap,
/// [`Self::carry_from`] moves live state into slots that kept their
/// effect id + kind so mid-play param edits do not click, and the
/// remainder retires through the host's garbage ring.
#[derive(Debug, Default)]
pub struct FxStates {
    /// Per-bus slot states, indexed exactly like `Mixer::buses[*].fx`.
    pub buses: Vec<Vec<FxState>>,
}

impl FxStates {
    /// Build zeroed state for every slot in `mixer` — allocates; call
    /// on the control side (or the offline path), never inside
    /// `process`.
    pub fn for_mixer(mixer: &Mixer, sample_rate: u32) -> Self {
        Self {
            buses: mixer
                .buses
                .iter()
                .map(|strip| {
                    strip
                        .fx
                        .iter()
                        .map(|s| FxState::new(s, sample_rate))
                        .collect()
                })
                .collect(),
        }
    }

    /// Move live state from `old` (built for `old_mixer`) into this
    /// freshly built set (for `new_mixer`): a slot that kept its
    /// effect id and kind keeps its DSP state — biquad z-state,
    /// limiter envelope — so a param-only edit is continuous. Slots
    /// with no match start zeroed; consumed `old` entries are left
    /// inert for the retire ring. A slot is matched within the same
    /// bus index AND the same effect id — an insert from a different
    /// document (an A/B alternative switch) or one that moved buses
    /// is a new slot to the graph.
    ///
    /// Allocation-free and panic-free: bounds-checked throughout
    /// (hand-built mixers and states may not line up), and a `u64`
    /// per-bus bitmask caps adoption at 64 slots per bus.
    pub fn carry_from(&mut self, new_mixer: &Mixer, old_mixer: &Mixer, old: &mut FxStates) {
        for (bus, new_bus) in self.buses.iter_mut().enumerate() {
            let (Some(old_strip), Some(old_bus)) =
                (old_mixer.buses.get(bus), old.buses.get_mut(bus))
            else {
                break;
            };
            let mut taken: u64 = 0;
            for (slot_index, state) in new_bus.iter_mut().enumerate() {
                let Some(new_slot) = new_mixer.buses[bus].fx.get(slot_index) else {
                    break;
                };
                for (k, old_slot) in old_strip.fx.iter().enumerate().take(64) {
                    if taken & (1 << k) != 0
                        || old_slot.effect_id != new_slot.effect_id
                        || old_slot.kind != new_slot.kind
                    {
                        continue;
                    }
                    let old_state = &mut old_bus[k];
                    match (state, old_state) {
                        (FxState::Pandora(new_pan), FxState::Pandora(old_pan)) => {
                            new_pan.carry_from(old_pan);
                        }
                        (s, o) if s.same_kind(o) => {
                            mem::swap(s, o);
                        }
                        _ => {}
                    }
                    taken |= 1 << k;
                    break;
                }
            }
        }
    }
}

/// One insert slot over a bus sub-chunk, in place. `state` is the
/// slot's preallocated [`FxState`] — `None` (a hand-built
/// [`FxStates`] that ran short) is plain passthrough, and so is a
/// state whose variant does not match the slot's kind. `key` is the
/// compressor's resolved sidechain detector input — the source bus's
/// post-insert signal for this same sub-chunk; `None` self-keys it —
/// and is ignored by every other kind. Bypassed slots pass audio
/// untouched; the limiter and compressor still feed their detectors
/// and the delay/reverb keep draining their lines, so re-engaging
/// never snaps from stale state.
///
/// `sample_rate` is the output rate the state was built for (a
/// mismatched hand-built `FxStates` still works — coefficients simply
/// track the slot's own build rate). `tempo_bpm` is the sounding
/// project's compiled tempo — the synced delay resolves its time
/// against it every block, and an untrusted non-finite value is
/// clamped away by the DSP. `playing` is the transport state, read by
/// Pandora programs as the `playing` global.
pub fn process_fx(
    slot: &FxSlot,
    state: Option<&mut FxState>,
    buf: &mut [f32],
    key: Option<&[f32]>,
    sample_rate: u32,
    tempo_bpm: f64,
    playing: bool,
) {
    let Some(state) = state else {
        return;
    };
    match (slot.kind, state) {
        (EffectKind::Eq, FxState::Eq(eq)) => {
            if !slot.bypass {
                eq.process(buf, &slot.params);
            }
        }
        (EffectKind::Reverb, FxState::Reverb(reverb)) => {
            reverb.process(buf, &slot.params, slot.bypass);
        }
        (EffectKind::Delay, FxState::Delay(delay)) => {
            delay.process(buf, &slot.params, tempo_bpm, slot.bypass);
        }
        (EffectKind::Compressor, FxState::Compressor(comp)) => {
            comp.process(buf, key, &slot.params, slot.bypass);
        }
        (EffectKind::Limiter, FxState::Limiter(limiter)) => {
            limiter.process(buf, &slot.params, f64::from(sample_rate), slot.bypass);
        }
        (EffectKind::Pandora, FxState::Pandora(pandora)) => {
            pandora.process(buf, slot, tempo_bpm, playing);
        }
        _ => {}
    }
}
