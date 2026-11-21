//! Insert-effect DSP and the per-slot real-time state
//! [`Engine::process`](crate::Engine::process) walks behind
//! [`process_fx`] — C-179 lands the RBJ-cookbook EQ and a
//! zero-latency peak limiter; reverb, delay and compressor slots
//! stay passthrough until their own cards.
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

use crate::compile::{db_to_lin, FxSlot, Mixer};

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

/// One insert slot's mutable DSP state — allocated off the audio
/// thread by [`FxStates::for_mixer`] and carried across project swaps
/// by [`FxStates::carry_from`]. Variants for kinds whose processors
/// have not landed yet are placeholders: those slots passthrough.
// Inline rather than boxed: the states are preallocated once per
// project, and the audio path prefers one flat block over a second
// heap hop per slot.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum FxState {
    /// [`EqState`] for `EffectKind::Eq`.
    Eq(EqState),
    /// Reverb — lands in a later card; passthrough today.
    Reverb,
    /// Delay — lands in a later card; passthrough today.
    Delay,
    /// Compressor — lands in a later card; passthrough today.
    Compressor,
    /// [`LimiterState`] for `EffectKind::Limiter` — zero-latency.
    Limiter(LimiterState),
}

impl FxState {
    /// Fresh zeroed state for `slot` at `sample_rate`.
    fn new(slot: &FxSlot, sample_rate: u32) -> Self {
        match slot.kind {
            EffectKind::Eq => Self::Eq(EqState::new(&slot.params, sample_rate)),
            EffectKind::Reverb => Self::Reverb,
            EffectKind::Delay => Self::Delay,
            EffectKind::Compressor => Self::Compressor,
            EffectKind::Limiter => Self::Limiter(LimiterState::new(&slot.params, sample_rate)),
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
                    if state.same_kind(old_state) {
                        mem::swap(state, old_state);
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
/// state whose variant does not match the slot's kind. Slots of
/// kinds with no DSP yet (reverb, delay, compressor — C-180/181)
/// passthrough too. Bypassed slots pass audio untouched; the limiter
/// still feeds its detector so re-engaging does not snap from a
/// stale envelope.
///
/// `sample_rate` is the output rate the state was built for (a
/// mismatched hand-built `FxStates` still works — coefficients simply
/// track the slot's own build rate).
pub fn process_fx(slot: &FxSlot, state: Option<&mut FxState>, buf: &mut [f32], sample_rate: u32) {
    let Some(state) = state else {
        return;
    };
    match (slot.kind, state) {
        (EffectKind::Eq, FxState::Eq(eq)) => {
            if !slot.bypass {
                eq.process(buf, &slot.params);
            }
        }
        (EffectKind::Limiter, FxState::Limiter(limiter)) => {
            limiter.process(buf, &slot.params, f64::from(sample_rate), slot.bypass);
        }
        _ => {}
    }
}
