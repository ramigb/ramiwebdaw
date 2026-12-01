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
//! `mono` patches play a single voice per track: an overlapping
//! note-on (the previous gate still held) is a legato handoff — the
//! envelopes keep running, the oscillator phase is never reset, and
//! the pitch slides to the new key over `glide_frames` (exponential —
//! linear in semitones). A note-on after the gate closed retriggers in
//! the same slot (fresh attack + pitch env), so a mono track still
//! never occupies more than one voice. Same-block note-ons queue as
//! [`Pending`]s and take effect on their own output frame.
//!
//! Real-time rules hold throughout: fixed pool, scalar state, no
//! allocation, locks, I/O or logging.

use crate::compile::{SynthField, SynthPatch, DIRECT_BUS};
use crate::osmium::OsmiumState;
use crate::perform::{Follower, Gestures};

/// Fixed synth voice pool size. On overflow the oldest voice (lowest
/// `seq`) is stolen — same policy as the sampler pool.
pub(crate) const SYNTH_VOICES: usize = 32;

/// Fade substituted for a 0 ms release so a hard note-off never
/// clicks — same policy the sampler voices use.
pub(crate) const MIN_FADE: u32 = 64;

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

/// Queued mono note-ons per voice — a block can hold several events
/// for one track's mono patch; four is far beyond any real pattern
/// density. On overflow the earliest is dropped (it was superseded by
/// the newer note-ons anyway).
const MAX_PENDING: usize = 4;

/// A mono patch's next note-on parked until its output frame: the
/// current note keeps rendering until `in_frames` reaches zero, then
/// `legato` decides — glide to `step` (overlapping handoff: envelopes,
/// velocity gain and phase untouched) or retrigger in place with the
/// stored note fields (the gate had closed: fresh attack + pitch env,
/// same slot — still one voice). Fully POD.
#[derive(Debug, Default, Clone, Copy)]
struct Pending {
    /// Output frames left until this note-on takes effect — counted
    /// down on the same block base as `delay`/`off`.
    in_frames: u32,
    /// This note's note-off on the same block base — the overlap check
    /// for later same-block note-ons reads the newest entry's value.
    off: u32,
    /// Note-off length relative to this note's own frame
    /// (`off - in_frames`), handed to the voice at activation.
    off_rel: u32,
    /// Legato target: phase increment at the new key (sanitized).
    step: f64,
    /// `true` = legato handoff, `false` = in-place retrigger.
    legato: bool,
    key: u8,
    vel: f32,
    detune: f32,
    seq: u64,
    /// The mixer bus the retriggered voice renders into (same track
    /// → same bus; kept so `start` re-inits it, not 0).
    bus: u32,
    /// This note's performed gestures (they replace the old note's).
    gestures: Option<Gestures>,
}

/// Phase increment for `key`+`detune` at `sample_rate`
/// (`440·2^((key+detune-69)/12) / sr`) — shared by [`SynthVoice::start`]
/// and the legato target. Untrusted note fields: non-finite → 0,
/// never panic.
fn key_step(key: u8, detune: f32, sample_rate: u32) -> f64 {
    let detune = if detune.is_finite() {
        f64::from(detune)
    } else {
        0.0
    };
    let step =
        440.0 * ((f64::from(key) + detune - 69.0) / 12.0).exp2() / f64::from(sample_rate.max(1));
    if step.is_finite() {
        step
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
    /// The voice's `synth_patches` index — the mono discriminator:
    /// legato handoffs only ever happen between notes of one track's
    /// patch.
    patch_id: u32,
    /// MIDI key currently sounding (the newest held note).
    key: u8,
    /// Output rate the patch was resolved for — needed per frame for
    /// the SVF coefficient.
    sample_rate: u32,
    /// Oscillator phase 0..1 in f64: the phase increment for A4 is
    /// 440/48000 = 0.00916…, and f32 accumulation would cost cents.
    phase: f64,
    /// Destination phase increment per frame at the newest note's base
    /// pitch (`440·2^((key+detune-69)/12) / sr`); the pitch env
    /// multiplies the *current* step.
    base_step: f64,
    /// Oscillator step in use this frame — equals `base_step` unless a
    /// legato glide is running, in which case it moves by `glide_mul`
    /// per frame.
    cur_step: f64,
    /// Glide frames left; 0 = hold `cur_step`.
    glide_left: u32,
    /// Per-frame multiplier moving `cur_step` to `base_step`
    /// (exponential — linear in semitones).
    glide_mul: f64,
    /// Pitch env state: 1.0 at note-on, decaying exponentially by
    /// `patch.pitch_env_coeff` per frame; multiplies `pitch_env_semis`.
    penv: f64,
    amp: Adsr,
    filt: Adsr,
    /// SVF integrator states (TPT / Chamberlin-stable form).
    ic1: f32,
    ic2: f32,
    /// Linear voice gain: `patch.gain` (dB→lin) × note velocity. A
    /// legato handoff keeps the first note's level — this is not
    /// retouched until a real retrigger, except a `gain_db`
    /// automation lane re-applies `patch.gain` through [`vel`].
    gain: f32,
    /// The triggering note's velocity — kept so a `gain_db` lane can
    /// rescale `gain` (`patch.gain × vel`) on the sounding voice.
    vel: f32,
    /// Same-block mono note-ons waiting for their frame (see
    /// [`Pending`]); `pending_len` entries are live.
    pending: [Pending; MAX_PENDING],
    pending_len: u8,
    /// DVN-1 oscillator/filter/modulation state. Kept in the voice so
    /// mono legato handoffs preserve analog state instead of resetting
    /// it; reinitialized only on a real trigger.
    osmium: OsmiumState,
    /// The mixer bus this voice renders into — its track's bus index
    /// ([`crate::compile::Mixer::buses`]); [`DIRECT_BUS`] bypasses the
    /// graph.
    bus: u32,
    /// The sounding note's performed pitch/loudness gestures.
    follow: Follower,
}

impl SynthVoice {
    /// Start the voice on `patch`: `delay` frames into the block, note
    /// off `off` frames after `delay` begins counting.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        patch: SynthPatch,
        patch_id: u32,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune: f32,
        sample_rate: u32,
        seq: u64,
        bus: u32,
        gestures: Option<Gestures>,
    ) {
        // Untrusted note fields: a hand-built EngineProject may carry
        // non-finite scalars — sanitize, never panic.
        let vel = if vel.is_finite() { vel } else { 1.0 }.max(0.0);
        let base_step = key_step(key, detune, sample_rate);
        *self = Self {
            active: true,
            delay,
            off: Some(off),
            seq,
            patch,
            patch_id,
            key,
            sample_rate,
            phase: 0.0,
            base_step,
            cur_step: base_step,
            glide_mul: 1.0,
            penv: 1.0,
            gain: patch.gain * vel,
            vel,
            bus,
            follow: Follower::new(gestures, sample_rate),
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
        self.osmium = OsmiumState::seeded(seq, patch_id, key);
    }

    /// A new note-on for this voice's mono patch, `delay` frames into
    /// the block (`off` on the same base). The gate for the overlap
    /// check is the *newest scheduled* note's off — a queued note-on
    /// may already have moved it past `self.off`. Gate still held at
    /// `delay` → legato: the new note takes over pitch (glided) and
    /// ownership of `off`, so the old note-off can never cut it.
    /// Otherwise an in-place retrigger on `delay`'s frame — the old
    /// note keeps sounding (and releasing) until then.
    #[allow(clippy::too_many_arguments)]
    fn mono_note_on(
        &mut self,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune: f32,
        sample_rate: u32,
        seq: u64,
        bus: u32,
        gestures: Option<Gestures>,
    ) {
        self.seq = seq;
        let held = if self.pending_len > 0 {
            Some(self.pending[self.pending_len as usize - 1].off)
        } else {
            self.off
        };
        let legato = matches!(held, Some(rem) if rem > delay);
        self.push_pending(Pending {
            in_frames: delay,
            off,
            off_rel: off.saturating_sub(delay),
            step: key_step(key, detune, sample_rate),
            legato,
            key,
            vel,
            detune,
            seq,
            bus,
            gestures,
        });
    }

    /// Queue a mono note-on; a full queue drops the earliest entry.
    fn push_pending(&mut self, p: Pending) {
        if usize::from(self.pending_len) == MAX_PENDING {
            self.pending.copy_within(1..MAX_PENDING, 0);
            self.pending[MAX_PENDING - 1] = p;
        } else {
            self.pending[usize::from(self.pending_len)] = p;
            self.pending_len += 1;
        }
    }

    /// Fire a queued mono note-on on its output frame.
    fn activate(&mut self, p: Pending) {
        if p.legato {
            // Envelopes, phase and gain keep running — only the pitch
            // target and the held note change.
            self.key = p.key;
            self.off = Some(p.off_rel);
            self.follow = Follower::new(p.gestures, self.sample_rate);
            self.begin_glide(p.step);
        } else {
            // Full retrigger in this slot; the rest of the queue
            // survives the re-init.
            let (pending, pending_len, patch, patch_id, sample_rate) = (
                self.pending,
                self.pending_len,
                self.patch,
                self.patch_id,
                self.sample_rate,
            );
            self.start(
                patch,
                patch_id,
                0,
                p.off_rel,
                p.key,
                p.vel,
                p.detune,
                sample_rate,
                p.seq,
                p.bus,
                p.gestures,
            );
            self.pending = pending;
            self.pending_len = pending_len;
        }
    }

    /// Begin the glide to `target` over `patch.glide_frames`:
    /// exponential (linear in semitones) from wherever `cur_step`
    /// currently is — a glide cut short by a new note bends from
    /// mid-travel. 0 frames or a degenerate step → jump.
    fn begin_glide(&mut self, target: f64) {
        self.base_step = target;
        if self.patch.glide_frames == 0
            || !(self.cur_step.is_finite()
                && self.cur_step > 0.0
                && target.is_finite()
                && target > 0.0)
        {
            self.cur_step = if target.is_finite() {
                target.max(0.0)
            } else {
                0.0
            };
            self.glide_left = 0;
        } else {
            self.glide_mul =
                (target / self.cur_step).powf(1.0 / f64::from(self.patch.glide_frames));
            self.glide_left = self.patch.glide_frames;
        }
    }

    /// This frame's oscillator step, then advance the glide — the last
    /// glide frame lands on `base_step` exactly.
    fn osc_step(&mut self) -> f64 {
        let step = self.cur_step;
        if self.glide_left > 0 {
            self.glide_left -= 1;
            self.cur_step = if self.glide_left == 0 {
                self.base_step
            } else {
                self.cur_step * self.glide_mul
            };
        }
        step
    }

    /// Emit one output frame as stereo gain pair. Handles the note-off
    /// countdown and the in-block delay before sounding — same ordering
    /// as the sampler voice (off counts down even during the delay, so
    /// a note fully inside one block still plays and releases).
    fn render(&mut self) -> (f32, f32) {
        if self.off == Some(0) {
            self.off = None;
            self.amp.release();
            self.filt.release();
        } else if let Some(off) = &mut self.off {
            *off -= 1;
        }
        // Queued mono note-ons fire on their own output frame (the
        // same block base as `off`/`delay`): activate everything due —
        // the queue isn't ordered (a post-wrap event can carry a
        // smaller in-block offset), so scan rather than pop the front —
        // then count the rest down.
        let mut i = 0;
        while i < usize::from(self.pending_len) {
            if self.pending[i].in_frames == 0 {
                let p = self.pending[i];
                self.pending
                    .copy_within(i + 1..usize::from(self.pending_len), i);
                self.pending_len -= 1;
                self.activate(p);
            } else {
                i += 1;
            }
        }
        for p in &mut self.pending[..usize::from(self.pending_len)] {
            p.in_frames -= 1;
        }
        if self.delay > 0 {
            self.delay -= 1;
            return (0.0, 0.0);
        }

        // Pitch: pitch_env_semis × exponentially decaying penv, in
        // semitones on top of key+detune; the glide rides inside
        // `osc_step`. Skip the exp2 when the patch has no pitch env
        // (the common case and the 440 Hz test path).
        let (ratio, expr) = self.follow.next();
        let step = ratio
            * if self.patch.pitch_env_semis == 0.0 {
                self.osc_step()
            } else {
                let step = self.osc_step()
                    * (self.penv * f64::from(self.patch.pitch_env_semis) / 12.0).exp2();
                self.penv *= self.patch.pitch_env_coeff;
                if self.penv < 1e-20 {
                    self.penv = 0.0;
                }
                step
            };

        let fenv = self.filt.next();
        if self.patch.model == 1 {
            let amp = self.amp.next();
            let out = self.osmium.render(
                &self.patch,
                self.key,
                self.vel,
                self.gain * expr,
                step,
                fenv,
                amp,
                self.sample_rate,
            );
            if self.amp.is_done() {
                self.active = false;
            }
            return out;
        }

        // Oscillator: f64 phase, PolyBLEP on the discontinuous waves.
        let dt = step;
        let osc = match self.patch.wave {
            0 => (self.phase * std::f64::consts::TAU).sin() as f32,
            1 => (2.0 * self.phase - 1.0 - poly_blep(self.phase, dt)) as f32,
            3 => (1.0 - 4.0 * (self.phase - 0.5).abs()) as f32,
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

        let s = y * self.amp.next() * self.gain * expr;
        if self.amp.is_done() {
            self.active = false;
        }
        (s, s)
    }
}

/// The synth voice pool: [`SYNTH_VOICES`] preallocated voices, oldest
/// stolen on overflow. Voices are POD — a steal never drops resources.
pub(crate) struct SynthPool {
    /// Boxed: each voice carries its gesture curves (~3 KB), too much
    /// for small thread stacks. Allocated once, at construction.
    voices: Box<[SynthVoice]>,
    seq: u64,
}

impl SynthPool {
    pub(crate) fn new() -> Self {
        Self {
            voices: (0..SYNTH_VOICES).map(|_| SynthVoice::default()).collect(),
            seq: 0,
        }
    }

    /// Start a voice `delay` frames into the current block; `off` is
    /// the frame offset (same base as `delay`) at which note-off
    /// release begins. `patch_id` is the event's `synth_patches` index:
    /// a mono patch routes every note-on to that patch's one voice —
    /// legato handoff or in-place retrigger inside
    /// [`SynthVoice::mono_note_on`].
    /// `bus` is the voice's mixer destination: a track-bus index into
    /// the compiled [`crate::compile::Mixer`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn trigger(
        &mut self,
        patch: SynthPatch,
        patch_id: u32,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune: f32,
        sample_rate: u32,
        bus: u32,
        gestures: Option<Gestures>,
    ) {
        let seq = self.seq;
        self.seq += 1;
        if patch.mono {
            if let Some(index) = self
                .voices
                .iter()
                .position(|v| v.active && v.patch_id == patch_id)
            {
                self.voices[index].mono_note_on(
                    delay,
                    off,
                    key,
                    vel,
                    detune,
                    sample_rate,
                    seq,
                    bus,
                    gestures,
                );
                return;
            }
        }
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
        self.voices[index].start(
            patch,
            patch_id,
            delay,
            off,
            key,
            vel,
            detune,
            sample_rate,
            seq,
            bus,
            gestures,
        );
    }

    /// Render `frames` frames of every active voice into its bus's
    /// interleaved stereo buffer: `scratch` is the whole mixer scratch
    /// (`bus * stride` is that bus's start, `stride = frames * 2`), and
    /// [`DIRECT_BUS`] voices sum into `direct` — the bypass tap for
    /// signals that skip the strip graph entirely. A bus index past the
    /// scratch (untrusted — a hand-built project can carry anything)
    /// renders into silence instead of panicking or leaking.
    pub(crate) fn render_into(
        &mut self,
        scratch: &mut [f32],
        stride: usize,
        frames: usize,
        direct: &mut [f32],
    ) {
        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }
            if voice.bus == DIRECT_BUS {
                for stereo in direct.chunks_exact_mut(2) {
                    let (l, r) = voice.render();
                    stereo[0] += l;
                    stereo[1] += r;
                }
                continue;
            }
            let base = voice.bus as usize * stride;
            if base + frames * 2 > scratch.len() {
                for _ in 0..frames {
                    voice.render();
                }
                continue;
            }
            for stereo in scratch[base..base + stride].chunks_exact_mut(2) {
                let (l, r) = voice.render();
                stereo[0] += l;
                stereo[1] += r;
            }
        }
    }

    /// Retarget one [`SynthField`] on every active voice playing
    /// patch `patch` — the sounding half of an instrument-param
    /// automation lane (new triggers read the engine's live patch
    /// copy; this reaches voices already on the clock). Params the
    /// DSP reads per sample — cutoff, resonance, filter-env amount,
    /// drive, wave, the pitch env — move the running voice;
    /// envelope stage lengths baked into `amp`/`filt` at trigger
    /// apply from its next retrigger. `gain_db` rescales the
    /// voice's applied gain now (`patch.gain × vel`). Per-lane,
    /// per-sub-chunk, allocation-free.
    pub(crate) fn set_patch_param(
        &mut self,
        patch: u32,
        field: SynthField,
        v: f64,
        sample_rate: u32,
    ) {
        for voice in &mut self.voices {
            if voice.active && voice.patch_id == patch {
                field.apply(&mut voice.patch, v, sample_rate);
                if matches!(field, SynthField::GainDb) {
                    voice.gain = voice.patch.gain * voice.vel;
                }
            }
        }
    }

    /// Silence every voice immediately (stop / seek).
    pub(crate) fn kill_all(&mut self) {
        for voice in &mut self.voices {
            voice.active = false;
        }
    }
}
