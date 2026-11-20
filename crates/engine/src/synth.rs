//! The polyphonic subtractive synth: a fixed pool of [`SynthVoice`]s
//! consuming [`SynthEvent`](crate::compile::SynthEvent)s compiled from
//! `Instrument::Synth` tracks (docs/architecture.md §4: "Synth with
//! PolyBLEP, SVF, ADSRs, pitch env, tanh drive").
//!
//! Voice chain per output frame: pitch envelope → PolyBLEP oscillator
//! (f64 phase accumulator — the 440 Hz acceptance test measures sub-cent
//! accuracy) → TPT SVF lowpass (cutoff modulated in octaves by the
//! filter ADSR) → optional tanh drive → amp ADSR → mono sample added to
//! both channels (center).
//!
//! `mono`/`glide` patch fields compile through for C-85 (legato +
//! glide); until then a mono patch simply plays polyphonic.
//!
//! Real-time rules hold throughout: fixed pool, scalar state, no
//! allocation, locks, I/O or logging.

use crate::compile::SynthPatch;

/// Fixed synth voice pool size. On overflow the oldest voice (lowest
/// `seq`) is stolen — same policy as the sampler pool.
pub(crate) const SYNTH_VOICES: usize = 32;

/// Fade substituted for a 0 ms release so a hard note-off never
/// clicks — same policy the sampler voices use.
const MIN_FADE: u32 = 64;

/// Flush-to-zero bound for recursive state (SVF integrators, pitch
/// env): well above f32 denormal range, far below audibility — keeps
/// denormals off the audio thread.
#[inline]
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

/// PolyBLEP residual at phase `t` (0..1) with per-frame increment `dt`:
/// subtracted/added at each waveform discontinuity to kill aliasing.
#[inline]
fn poly_blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// Envelope stage. `Done` means the release has finished — the owning
/// voice deactivates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum EnvStage {
    /// Linear 0→1 over `attack` frames.
    Attack,
    /// Linear 1→`sustain` over `decay` frames.
    Decay,
    /// Hold `sustain` until note-off.
    #[default]
    Sustain,
    /// Linear `release_from`→0 over `release_total` frames, then `Done`.
    Release,
    /// The envelope is silent forever.
    Done,
}

/// A linear ADSR — used for both amp and filter env. The stage lengths
/// are copied from the patch at trigger so per-sample advance is a
/// handful of comparisons.
#[derive(Debug, Default, Clone, Copy)]
struct Adsr {
    stage: EnvStage,
    /// Frames elapsed inside the current stage.
    pos: u32,
    /// Last emitted level — where a release starts from.
    level: f32,
    /// Level captured when the release began.
    release_from: f32,
    /// Length of the active release in frames (≥ [`MIN_FADE`]).
    release_total: u32,
    attack: u32,
    decay: u32,
    sustain: f32,
    release: u32,
}

impl Adsr {
    /// Arm the envelope from the patch's stage lengths; a 0-frame
    /// attack or decay skips straight past that stage.
    fn start(&mut self, attack: u32, decay: u32, sustain: f32, release: u32) {
        let (stage, level) = if attack > 0 {
            (EnvStage::Attack, 0.0)
        } else if decay > 0 {
            (EnvStage::Decay, 1.0)
        } else {
            (EnvStage::Sustain, sustain)
        };
        *self = Self {
            stage,
            pos: 0,
            level,
            release_from: 0.0,
            release_total: release.max(MIN_FADE),
            attack,
            decay,
            sustain,
            release,
        };
    }

    /// Enter the release stage from the current level. Idempotent and
    /// ignored once `Done`.
    fn release(&mut self) {
        if matches!(self.stage, EnvStage::Release | EnvStage::Done) {
            return;
        }
        self.stage = EnvStage::Release;
        self.release_from = self.level;
        self.release_total = self.release.max(MIN_FADE);
        self.pos = 0;
    }

    /// Whether the release has run out — the voice may deactivate.
    fn is_done(&self) -> bool {
        self.stage == EnvStage::Done
    }

    /// Current level; advances the stage machine by one output frame.
    fn next(&mut self) -> f32 {
        let level = match self.stage {
            EnvStage::Attack => (self.pos as f32 + 1.0) / self.attack.max(1) as f32,
            EnvStage::Decay => {
                let t = (self.pos as f32 / self.decay.max(1) as f32).min(1.0);
                1.0 + (self.sustain - 1.0) * t
            }
            EnvStage::Sustain => self.sustain,
            EnvStage::Release => {
                let t = (self.pos as f32 / self.release_total.max(1) as f32).min(1.0);
                self.release_from * (1.0 - t)
            }
            EnvStage::Done => 0.0,
        };
        self.level = level;
        self.pos += 1;
        match self.stage {
            EnvStage::Attack if self.pos >= self.attack => {
                self.stage = if self.decay > 0 {
                    EnvStage::Decay
                } else {
                    EnvStage::Sustain
                };
                self.pos = 0;
                self.level = if self.decay > 0 { 1.0 } else { self.sustain };
            }
            EnvStage::Decay if self.pos >= self.decay => {
                self.stage = EnvStage::Sustain;
                self.pos = 0;
                self.level = self.sustain;
            }
            EnvStage::Release if self.pos >= self.release_total => {
                self.stage = EnvStage::Done;
            }
            _ => {}
        }
        level
    }
}

/// One playing (or scheduled-to-start) synth voice. Fully POD: the
/// patch is copied in by value, so stealing or killing a voice never
/// frees anything on the audio thread.
#[derive(Debug, Default)]
pub(crate) struct SynthVoice {
    active: bool,
    /// Output frames left before the voice sounds (in-block event
    /// offset — this is what makes scheduling sample-accurate).
    delay: u32,
    /// Output frames until note-off, counted down on the same block
    /// base as `delay` so it lands exactly on `off_frame`.
    off: Option<u32>,
    /// Monotonic trigger stamp; lowest is stolen first.
    seq: u64,
    /// The patch this voice plays (copied at trigger).
    patch: SynthPatch,
    /// Output rate the patch was resolved for — needed per frame for
    /// the SVF coefficient.
    sample_rate: u32,
    /// Oscillator phase 0..1 in f64: the phase increment for A4 is
    /// 440/48000 = 0.00916…, and f32 accumulation would cost cents.
    phase: f64,
    /// Phase increment per frame at the note's base pitch
    /// (`440·2^((key+detune-69)/12) / sr`); the pitch env multiplies it.
    base_step: f64,
    /// Pitch env state: 1.0 at note-on, decaying exponentially by
    /// `patch.pitch_env_coeff` per frame; multiplies `pitch_env_semis`.
    penv: f64,
    amp: Adsr,
    filt: Adsr,
    /// SVF integrator states (TPT / Chamberlin-stable form).
    ic1: f32,
    ic2: f32,
    /// Linear voice gain: `patch.gain` (dB→lin) × note velocity.
    gain: f32,
}

impl SynthVoice {
    /// Start the voice on `patch`: `delay` frames into the block, note
    /// off `off` frames after `delay` begins counting.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        patch: SynthPatch,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune: f32,
        sample_rate: u32,
        seq: u64,
    ) {
        // Untrusted note fields: a hand-built EngineProject may carry
        // non-finite scalars — sanitize, never panic.
        let detune = if detune.is_finite() {
            f64::from(detune)
        } else {
            0.0
        };
        let vel = if vel.is_finite() { vel } else { 1.0 }.max(0.0);
        let base_step = 440.0 * ((f64::from(key) + detune - 69.0) / 12.0).exp2()
            / f64::from(sample_rate.max(1));
        *self = Self {
            active: true,
            delay,
            off: Some(off),
            seq,
            patch,
            sample_rate,
            phase: 0.0,
            base_step: if base_step.is_finite() {
                base_step
            } else {
                0.0
            },
            penv: 1.0,
            gain: patch.gain * vel,
            ..Self::default()
        };
        self.amp.start(
            patch.amp_attack,
            patch.amp_decay,
            patch.amp_sustain,
            patch.amp_release,
        );
        self.filt.start(
            patch.filt_attack,
            patch.filt_decay,
            patch.filt_sustain,
            patch.filt_release,
        );
    }

    /// Emit one output frame (mono, pre-pan). Handles the note-off
    /// countdown and the in-block delay before sounding — same ordering
    /// as the sampler voice (off counts down even during the delay, so
    /// a note fully inside one block still plays and releases).
    fn render(&mut self) -> f32 {
        if self.off == Some(0) {
            self.off = None;
            self.amp.release();
            self.filt.release();
        } else if let Some(off) = &mut self.off {
            *off -= 1;
        }
        if self.delay > 0 {
            self.delay -= 1;
            return 0.0;
        }

        // Pitch: pitch_env_semis × exponentially decaying penv, in
        // semitones on top of key+detune. Skip the exp2 when the patch
        // has no pitch env (the common case and the 440 Hz test path).
        let step = if self.patch.pitch_env_semis == 0.0 {
            self.base_step
        } else {
            let step =
                self.base_step * (self.penv * f64::from(self.patch.pitch_env_semis) / 12.0).exp2();
            self.penv *= self.patch.pitch_env_coeff;
            if self.penv < 1e-20 {
                self.penv = 0.0;
            }
            step
        };

        // Oscillator: f64 phase, PolyBLEP on the discontinuous waves.
        let dt = step;
        let osc = match self.patch.wave {
            0 => (self.phase * std::f64::consts::TAU).sin() as f32,
            1 => (2.0 * self.phase - 1.0 - poly_blep(self.phase, dt)) as f32,
            _ => {
                let naive = if self.phase < 0.5 { 1.0 } else { -1.0 };
                (naive + poly_blep(self.phase, dt) - poly_blep((self.phase + 0.5).fract(), dt))
                    as f32
            }
        };
        self.phase = (self.phase + dt).fract();

        // Filter env → instantaneous cutoff in Hz, clamped to
        // 0.45·sample_rate (the "below Nyquist" margin: at 48 kHz the
        // 20 kHz param ceiling stays fully usable at ≈21.6 kHz max).
        let fenv = self.filt.next();
        let sr = self.sample_rate as f32;
        let fc = (self.patch.cutoff_hz * (self.patch.filter_env_oct * fenv).exp2())
            .clamp(10.0, sr * 0.45);
        // TPT SVF (Zavalishin): g = tan(π·fc/sr) pre-warped; damping
        // k maps resonance 0..1 → Q 0.5…10. State per voice is just
        // ic1/ic2 — stable under per-sample cutoff modulation.
        let g = (std::f32::consts::PI * fc / sr).tan();
        let k = 2.0 - 1.9 * self.patch.resonance;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = osc - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = flush(2.0 * v1 - self.ic1);
        self.ic2 = flush(2.0 * v2 - self.ic2);

        // tanh drive; 0 bypasses the shaper entirely.
        let mut y = v2;
        if self.patch.drive > 0.0 {
            y = (y * (1.0 + 14.0 * self.patch.drive)).tanh();
        }

        let s = y * self.amp.next() * self.gain;
        if self.amp.is_done() {
            self.active = false;
        }
        s
    }
}

/// The synth voice pool: [`SYNTH_VOICES`] preallocated voices, oldest
/// stolen on overflow. Voices are POD — a steal never drops resources.
pub(crate) struct SynthPool {
    voices: [SynthVoice; SYNTH_VOICES],
    seq: u64,
}

impl SynthPool {
    pub(crate) fn new() -> Self {
        Self {
            voices: std::array::from_fn(|_| SynthVoice::default()),
            seq: 0,
        }
    }

    /// Start a voice `delay` frames into the current block; `off` is
    /// the frame offset (same base as `delay`) at which note-off
    /// release begins.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn trigger(
        &mut self,
        patch: SynthPatch,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune: f32,
        sample_rate: u32,
    ) {
        let index = self
            .voices
            .iter()
            .position(|v| !v.active)
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.seq)
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        let seq = self.seq;
        self.voices[index].start(patch, delay, off, key, vel, detune, sample_rate, seq);
        self.seq += 1;
    }

    /// Sum every active voice for this output frame (mono — the caller
    /// adds it to both channels).
    pub(crate) fn render(&mut self) -> f32 {
        let mut sum = 0.0f32;
        for voice in &mut self.voices {
            if voice.active {
                sum += voice.render();
            }
        }
        sum
    }

    /// Silence every voice immediately (stop / seek).
    pub(crate) fn kill_all(&mut self) {
        for voice in &mut self.voices {
            voice.active = false;
        }
    }
}
