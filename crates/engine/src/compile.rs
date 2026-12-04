//! Compile a materialized core `Project` into an `EngineProject`: a flat,
//! sample-accurate event list plus decoded sample buffers. All decoding and
//! allocation happens here — never inside `Engine::process`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rdaw_core::model::swing_warp;
use rdaw_core::{
    effect_params, AutomationTarget, Clip, EffectKind, Instrument, Pad, PadMode, Project,
    SamplerMode, Strip, TrackKind, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, PPQ, SEND_MAX_DB,
    SEND_MIN_DB, SLICER_EDGE_MS, STRIP_PAN_MAX, STRIP_PAN_MIN, STRIP_VOLUME_MAX_DB,
    STRIP_VOLUME_MIN_DB,
};

use crate::plugin::PluginProcessor;
use crate::{click, gm, kit};

/// [`SynthEvent::patch`] of a plugin instrument note.
const PLUGIN_PATCH: u32 = u32::MAX;

/// `bus` tag for voices that bypass the mixer graph entirely —
/// metronome clicks and preview/audition voices sum straight into the
/// final output (input monitoring lands there too, one layer up in
/// `AudioRenderer`), so a muted master never kills the click.
pub const DIRECT_BUS: u32 = u32::MAX;

/// Frames of stereo audio one mixer sub-chunk covers: `Engine::process`
/// splits `out` into pieces of at most this many frames so the per-bus
/// scratch is a fixed size no matter how large the callback's `out` is
/// (see [`Mixer::scratch_len`]).
pub const MIX_CHUNK_FRAMES: usize = 4096;

/// One scheduled note-on: start `samples[sample]` at absolute `frame`.
///
/// Everything a voice needs is precomputed here — the audio thread only
/// ever reads these fields, so pan law, pitch ratio, trim points and
/// envelope lengths cost nothing inside `Engine::process`.
#[derive(Debug, Clone)]
pub struct Event {
    /// Absolute position in ticks (PPQ 960) the event was scheduled at —
    /// swing-warped (see [`swing_warp`]) when its pattern swings; kept
    /// for debugging/tooling.
    pub tick: u64,
    /// Absolute output frame at which the voice starts, computed as
    /// `round(tick * samples_per_tick)` from the absolute (possibly
    /// swing-warped) tick — never from a running float sum, so block
    /// boundaries cannot drift.
    pub frame: u64,
    /// Index into [`EngineProject::samples`].
    pub sample: u32,
    /// Linear voice gain: pad `gain_db` (dB → lin) × note velocity.
    /// Multiply by [`Self::pan_l`]/[`Self::pan_r`] for the stereo gains.
    pub gain: f32,
    /// Equal-power stereo multipliers, both 1.0 at pan 0 so a centered
    /// pad keeps its full amplitude on both channels. `pan` −1..1 maps
    /// to `theta` 0..π/2; `pan_l = √2·cos(theta)`, `pan_r = √2·sin(theta)`
    /// — constant power, unity at center.
    pub pan_l: f32,
    /// See [`Self::pan_l`].
    pub pan_r: f32,
    /// Playback rate; a fractional read position advances by `rate`
    /// per output frame (linear interp). Pads: `2^(pad.pitch/12)`;
    /// melodic notes: `2^((key − root)/12)`; both then ×
    /// `2^(note.detune/12)`. 1.0 = native.
    pub rate: f32,
    /// First frame of `samples[sample]` to play: `floor(pad.start × len)`.
    pub start: u32,
    /// Frame of `samples[sample]` where playback stops (exclusive):
    /// `floor(pad.end × len)`, clamped to `(start, len]`.
    pub end: u32,
    /// Amp attack length in output frames (`pad.attack_ms` × sr/1000).
    /// Linear 0→1; 0 = no attack stage.
    pub attack: u32,
    /// Amp decay length in output frames: linear 1→[`Self::sustain`];
    /// 0 = no decay stage.
    pub decay: u32,
    /// Sustain level 0..=1 held until note-off (gated) or the end index.
    pub sustain: f32,
    /// Amp release length in output frames (`pad.release_ms` × sr/1000):
    /// linear fade from the level at release time to 0. 0 = the engine
    /// uses a fixed 64-frame fade instead, so a 0 release never clicks.
    pub release: u32,
    /// Choke group 0–16 from the pad (0 = none). Triggering a pad chokes
    /// every active voice with the same `group_scope` and `choke`.
    pub choke: u8,
    /// Choke scope: an id unique to the track's instrument, so choke
    /// groups are per kit — pads on another track never cut these.
    pub group_scope: u32,
    /// Gated voices only (gated pads, every melodic note): absolute
    /// output frame of the note-off — `round(warp(start + len) ×
    /// samples_per_tick)` through the same swing warp the note-on
    /// uses, capped at the loop end when the playhead wraps before
    /// note-off. `None` for one-shot pads.
    pub off_frame: Option<u64>,
    /// `true` only for audio-clip events (which live in
    /// [`EngineProject::audio_events`]): a seek, play-from-stopped or
    /// loop wrap landing inside `[frame, off_frame)` starts the voice
    /// mid-source (chase). Pattern events are `false` — they never
    /// chase.
    pub chase: bool,
    /// Audio-clip events only: fade-in length in output frames from
    /// `frame`; 0 = none. Pattern events always carry 0.
    pub fade_in: u32,
    /// Audio-clip events only: fade-out length in output frames ending
    /// at `off_frame`; 0 = the voice's fixed anti-click release at
    /// note-off (pattern events always carry 0).
    pub fade_out: u32,
    /// The curve an audio clip's fades follow; `Linear` for pattern
    /// events and fade-less clips.
    pub fade_curve: FadeCurve,
    /// The mixer bus the voice renders into — an index into
    /// [`Mixer::buses`], always a track bus (the event's `track_index`)
    /// for compiled events. [`DIRECT_BUS`] bypasses the graph.
    pub bus: u32,
}

/// The gain shape an audio clip's fades follow — compiled from the
/// clip's `fade_curve` id (`rdaw_core::FADE_CURVES`); an unknown id
/// falls back to linear, never errors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FadeCurve {
    /// `g = x`.
    #[default]
    Linear,
    /// `g = √x` — equal-power.
    EqualPower,
    /// `g = x²`.
    Exponential,
}

impl FadeCurve {
    /// Maps a `fade_curve` id to a curve; unknown or empty ids are
    /// linear (materialize already repairs them — this guards
    /// hand-built projects).
    pub fn from_id(id: &str) -> Self {
        match id {
            "equal_power" => Self::EqualPower,
            "exponential" => Self::Exponential,
            _ => Self::Linear,
        }
    }

    /// Fade level at progress `x` (0 = the silent end, 1 = full
    /// level). Audio-thread safe: two branches, no allocation.
    pub fn gain(self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Self::Linear => x,
            Self::EqualPower => x.sqrt(),
            Self::Exponential => x * x,
        }
    }
}

/// One scheduled synth note: `frame` is note-on, `off_frame` note-off
/// (synth notes are always gated). Everything the voice needs that is
/// per-note lives here; everything per-track lives in
/// [`EngineProject::synth_patches`] at index [`Self::patch`].
#[derive(Debug, Clone)]
pub struct SynthEvent {
    /// Absolute position in ticks (PPQ 960) the event was scheduled at —
    /// swing-warped like [`Event::tick`]; kept for debugging/tooling.
    pub tick: u64,
    /// Absolute output frame of the note-on — same
    /// `round(tick * samples_per_tick)` math as [`Event::frame`].
    pub frame: u64,
    /// Absolute output frame of the note-off — `start + len` through the
    /// same swing warp and rounding, `>= frame`, capped at the loop end.
    pub off_frame: u64,
    /// MIDI key 0–127; the voice pitches to
    /// `440·2^((key + detune - 69)/12)` Hz.
    pub key: u8,
    /// Note velocity 0..=1 (unclamped like [`Event::gain`]'s factor).
    pub vel: f32,
    /// Per-note fine pitch offset in semitones.
    pub detune: f32,
    /// Index into [`EngineProject::synth_patches`].
    pub patch: u32,
    /// The mixer bus the voice renders into — a track-bus index into
    /// [`Mixer::buses`] (the event's `track_index`).
    pub bus: u32,
    /// Performed pitch/loudness gestures (boxed: most notes have none).
    pub gestures: Option<Box<crate::perform::Gestures>>,
}

/// One DVN-1 "Osmium" modulation-matrix slot. Source ids: 0 off,
/// 1 LFO 1, 2 LFO 2, 3 filter envelope, 4 velocity, 5 key, 6 per-voice
/// random. Destination ids: 0 none, 1 pitch, 2 osc 2 pitch,
/// 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsmiumModSlot {
    /// Modulation source id (see type docs).
    pub src: u8,
    /// Modulation destination id (see type docs).
    pub dst: u8,
    /// Signed modulation depth −1..=1; the voice scales it by the
    /// destination's musical range.
    pub amt: f32,
}

/// The DVN-1 "Osmium" portion of a synth patch: three oscillator
/// levels (two PolyBLEP oscillators plus a fixed sub), noise, a
/// nonlinearly driven zero-delay-feedback ladder filter, two LFOs, a
/// three-slot modulation matrix and deterministic stereo voice spread.
/// Times/pitch/filter amounts shared with the basic synth stay in
/// [`SynthPatch`]'s original fields.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsmiumPatch {
    /// Oscillator 1 octave offset −2..=2.
    pub osc1_octave: i8,
    /// Oscillator 1 fine detune in cents.
    pub osc1_detune: f32,
    /// Oscillator 1 pulse width 0.05..=0.95 (square wave only).
    pub osc1_pw: f32,
    /// Oscillator 1 mixer level.
    pub osc1_level: f32,
    /// Oscillator 2 wave id: 0 sine, 1 saw, 2 square, 3 triangle.
    pub osc2_wave: u8,
    /// Oscillator 2 octave offset −2..=2.
    pub osc2_octave: i8,
    /// Oscillator 2 fine detune in cents.
    pub osc2_detune: f32,
    /// Oscillator 2 pulse width 0.05..=0.95.
    pub osc2_pw: f32,
    /// Oscillator 2 mixer level.
    pub osc2_level: f32,
    /// Hard-sync oscillator 2's phase to oscillator 1's wrap.
    pub osc2_sync: bool,
    /// Fixed square sub oscillator level, one octave below osc 1.
    pub sub_level: f32,
    /// Noise mixer level.
    pub noise_level: f32,
    /// Noise color 0 white .. 1 dark/lowpassed.
    pub noise_color: f32,
    /// Cutoff key tracking 0..=1 (1 = one octave per octave).
    pub filter_keytrack: f32,
    /// LFO 1 rate in Hz.
    pub lfo1_rate: f32,
    /// LFO 1 shape: 0 sine, 1 triangle, 2 saw, 3 square, 4 random.
    pub lfo1_shape: u8,
    /// LFO 2 rate in Hz.
    pub lfo2_rate: f32,
    /// LFO 2 shape: 0 sine, 1 triangle, 2 saw, 3 square, 4 random.
    pub lfo2_shape: u8,
    /// Three modulation-matrix slots.
    pub mods: [OsmiumModSlot; 3],
    /// Deterministic per-voice stereo spread 0..=1.
    pub spread: f32,
}

/// An `Instrument::Synth` param map resolved to plain numbers plus the
/// per-sample coefficients the voice would otherwise have to derive on
/// the audio thread. Every param was read by its
/// [`SYNTH_PARAMS`](rdaw_core::SYNTH_PARAMS) id, defaulted when missing
/// and clamped into the descriptor range — the voice never re-validates.
/// `Copy` so a voice can hold it by value (no `Arc`, no refcount).
#[derive(Debug, Default, Clone, Copy)]
pub struct SynthPatch {
    /// Oscillator wave: 0 sine, 1 saw, 2 square (PolyBLEP on 1 and 2).
    pub wave: u8,
    /// `gain_db` → linear, multiplied by note velocity at trigger.
    pub gain: f32,
    /// SVF base cutoff in Hz; the filter env raises it by
    /// `2^(filter_env_oct × env)` per frame, clamped below `0.45·sr`.
    pub cutoff_hz: f32,
    /// Resonance 0..1 → SVF damping `2.0 − 1.9·res` (Q 0.5 … 10).
    pub resonance: f32,
    /// Filter env amount in octaves above `cutoff_hz` at env peak.
    pub filter_env_oct: f32,
    /// Amp ADSR stage lengths in output frames (`0` = stage skipped);
    /// `amp_sustain` is the held level 0..=1.
    pub amp_attack: u32,
    /// See [`Self::amp_attack`].
    pub amp_decay: u32,
    /// Held amp level until note-off.
    pub amp_sustain: f32,
    /// Amp release length in frames (0 → a fixed minimum fade in the
    /// voice so a hard note-off never clicks).
    pub amp_release: u32,
    /// Filter env ADSR stage lengths in output frames.
    pub filt_attack: u32,
    /// See [`Self::filt_attack`].
    pub filt_decay: u32,
    /// Held filter env level.
    pub filt_sustain: f32,
    /// Filter env release length in frames.
    pub filt_release: u32,
    /// Pitch envelope amount in semitones (−24..24), applied with an
    /// exponential decay from note-on.
    pub pitch_env_semis: f32,
    /// Per-sample multiplier for the pitch envelope:
    /// `exp(−1/pitch_env_decay_frames)` — a decay of `pitch_env_decay_ms`
    /// reaches 1/e of the amount.
    pub pitch_env_coeff: f64,
    /// tanh drive 0..1; 0 bypasses the shaper entirely.
    pub drive: f32,
    /// `mono` != 0: the track plays a single legato voice — an
    /// overlapping note-on glides (`glide_frames`) without restarting
    /// the envelopes; a non-overlapping one retriggers in the same
    /// slot.
    pub mono: bool,
    /// `glide_ms` → output frames: legato pitch-slide length
    /// (exponential — linear in semitones); 0 jumps.
    pub glide_frames: u32,
    /// Synth engine model: 0 = the original basic subtractive voice,
    /// 1 = DVN-1 "Osmium". Shared fields keep their meaning in both.
    pub model: u8,
    /// Osmium-only oscillator/mixer/filter/modulation controls.
    pub osmium: OsmiumPatch,
}

/// One audio track's input-monitor route — the live input mixed into
/// the output through this track's channel (see
/// [`EngineProject::monitors`]).
#[derive(Debug, Clone, Copy)]
pub struct MonitorTrack {
    /// Left-channel multiplier for the mono input — unity: monitoring
    /// bypasses the mixer graph ([`DIRECT_BUS`]), it does not run
    /// through the track's strip.
    pub gain_l: f32,
    /// See [`Self::gain_l`].
    pub gain_r: f32,
}

/// A loop region converted to output frames: `start` inclusive, `end`
/// exclusive. The playhead reaching `end` jumps back to `start` —
/// exactly, since both ends derive from absolute ticks via
/// `round(tick * samples_per_tick)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopFrames {
    /// First frame of the loop (inclusive).
    pub start: u64,
    /// Wrap point (exclusive): the frame at which the playhead returns
    /// to `start`. Events and metronome beats at or past it never play.
    pub end: u64,
}

/// One compiled send: the post-insert, post-fader signal of its
/// source bus is added into the target return bus's buffer scaled by
/// `gain`, before the target's own strip runs — turning a track down
/// also lowers what it sends.
#[derive(Debug, Clone, Copy)]
pub struct Send {
    /// Target bus index inside [`Mixer::buses`] — always a return bus.
    pub bus: u32,
    /// Linear send gain from `sends[id]` dB; exact 0 at the −120 dB
    /// floor ("off"). When a send-level lane drives this send it is
    /// the value the lane evaluated at the sub-chunk's END — the ramp
    /// target [`crate::engine`]'s `run_bus` slides toward.
    pub gain: f32,
    /// The send gain the current sub-chunk's ramp starts from — the
    /// lane-evaluated value at its first frame; equal to `gain`
    /// whenever the send is not automated.
    pub prev_gain: f32,
}

/// Compiled Pandora DSP program plus its lock-free telemetry handle.
#[derive(Debug, Clone)]
pub struct PandoraCompiledSlot {
    /// Immutable compiled bytecode & param schema (built off-thread).
    pub program: Arc<rdaw_pandora::CompiledProgram>,
    /// Lock-free atomic telemetry updated by the audio thread.
    pub telemetry: Arc<rdaw_pandora::PandoraTelemetry>,
}

/// One insert-FX slot on a compiled [`BusStrip`]: the effect id, the
/// kind, its materialized params, bypass flag and the sidechain
/// source's bus index. `Engine::process` walks these through the
/// `process_fx` hook — the C-179 EQ/Limiter, C-180 Reverb/Delay and
/// C-181 feed-forward Compressor DSP.
#[derive(Debug, Clone)]
pub struct FxSlot {
    /// The doc's `Effect::id` — the key [`crate::fx::FxStates`]
    /// matches slots by when carrying DSP state across a swap.
    pub effect_id: String,
    /// Which processor the slot runs; drives `process_fx`'s dispatch.
    pub kind: EffectKind,
    /// Param values by id, exactly as materialize validated them
    /// (a hand-built `Strip` may carry anything — the DSP clamps).
    pub params: BTreeMap<String, f64>,
    /// Bypassed slots pass audio through untouched.
    pub bypass: bool,
    /// Compressor sidechain source: the source track's bus index (its
    /// `project.tracks` position); `None` when the effect has no
    /// sidechain or its id does not resolve to a track.
    pub sidechain: Option<u32>,
    /// The hosted processor when `kind` is `Plugin` — set by
    /// [`EngineProject::attach_plugins`]; `None` passes audio through.
    pub plugin: Option<Arc<dyn PluginProcessor>>,
    /// Compiled Pandora DSP program when `kind` is `Pandora`.
    pub pandora: Option<PandoraCompiledSlot>,
}

/// One compiled mixer strip: fader/pan gains, sends and the insert
/// chain, resolved to plain numbers/`u32` indices so the audio thread
/// never looks up ids or re-validates.
#[derive(Debug, Clone)]
pub struct BusStrip {
    /// Linear fader gain from `volume_db`; exact 0 at the −120 dB
    /// floor ("off" — −inf), `db_to_lin` otherwise. On the engine's
    /// live copy this is the value a volume lane evaluated at the
    /// sub-chunk's END — the ramp target `run_bus` slides toward from
    /// `prev_gain` (equal to `prev_gain` whenever no volume lane
    /// drives the strip).
    pub gain: f32,
    /// Balance-law left multiplier `min(1, 1 − pan)` — 1.0 at center,
    /// 0.0 panned hard right. Like `gain`, the sub-chunk-END value
    /// when a pan lane drives the strip.
    pub gain_l: f32,
    /// Balance-law right multiplier `min(1, 1 + pan)` — 1.0 at center.
    /// See [`Self::gain_l`].
    pub gain_r: f32,
    /// The fader gain the current sub-chunk's ramp starts from — the
    /// lane-evaluated value at its first frame; equal to `gain`
    /// whenever the strip is not volume-automated, so an unautomated
    /// strip's ramp is the constant it always was.
    pub prev_gain: f32,
    /// See [`Self::prev_gain`] — the pan lane's left multiplier.
    pub prev_gain_l: f32,
    /// See [`Self::prev_gain`] — the pan lane's right multiplier.
    pub prev_gain_r: f32,
    /// Post-fader sends into return buses, resolved to bus indices.
    pub sends: Vec<Send>,
    /// Insert chain in signal order (`process_fx`).
    pub fx: Vec<FxSlot>,
    /// A muted bus routes nothing. Authoritative on returns/master;
    /// on track buses it can only reinforce the compile-time
    /// `Track.mute`/`solo` filter (a muted track compiles no events —
    /// its bus stays silent anyway).
    pub mute: bool,
    /// The track's compiled automation lanes ([`AutoLane`]) —
    /// `Track::automation` resolved to plain indices and breakpoint
    /// frames. Always empty on return and master strips (lanes only
    /// exist on tracks).
    pub lanes: Vec<AutoLane>,
}

/// One runtime-only parameter move on the live engine.
///
/// These are the values the UI sends while a fader/knob is still being
/// dragged. They mutate only the live graph — never the compiled project
/// handed back by a later project swap — and use the same native units as
/// the document (`volume_db`/send level in dB, pan −1–1, native effect
/// and synth param units). Indices are resolved on the control thread
/// against the currently compiled project so the audio thread performs
/// only fixed-capacity writes.
#[derive(Debug, Clone, Copy)]
pub enum LiveParam {
    /// Strip fader value in dB.
    StripVolume {
        /// Compiled mixer bus index.
        bus: u32,
        /// Volume in dB.
        value: f64,
    },
    /// Strip pan value, −1 left … 1 right.
    StripPan {
        /// Compiled mixer bus index.
        bus: u32,
        /// Pan, −1–1.
        value: f64,
    },
    /// Send level in dB.
    Send {
        /// Source strip's compiled mixer bus index.
        bus: u32,
        /// Position in the strip's compiled send list.
        send: u32,
        /// Send level in dB.
        value: f64,
    },
    /// Static built-in effect param value.
    EffectParam {
        /// Compiled mixer bus index.
        bus: u32,
        /// Position in the strip's compiled effect chain.
        slot: u32,
        /// Position in `effect_params(slot.kind)`.
        param: u32,
        /// Native effect param value.
        value: f64,
    },
    /// Synth param value for one compiled synth track.
    SynthParam {
        /// Compiled synth patch index.
        patch: u32,
        /// Which patch field the value drives.
        field: SynthField,
        /// Native synth param value.
        value: f64,
    },
}

/// One compiled automation lane: a `Track::automation` breakpoint
/// curve with its [`AutomationTarget`] resolved to plain indices — a
/// send's position inside [`BusStrip::sends`], an effect's slot index
/// plus its param's descriptor index, a synth patch index plus its
/// [`SynthField`] — so the audio thread never looks up ids or
/// re-validates. Lanes whose target does not resolve at compile (a
/// dead send/effect/param reference, an instrument param the
/// instrument does not have) are dropped with the lane — never a
/// panic.
///
/// Points are stored as `(absolute output frame, value in the
/// target's native units)` sorted by frame — native units (dB, pan
/// −1–1, the param's units) because the model's interpolation
/// contract is linear in native units; the unit transform
/// (dB → linear gain, pan → balance law, ms → frames) happens where
/// the value is applied.
#[derive(Debug, Clone)]
pub struct AutoLane {
    /// What the lane drives, resolved to indices.
    pub target: AutoTarget,
    /// `(frame, value)` breakpoints sorted by frame, always non-empty
    /// (a lane with no points is dropped at compile).
    pub points: Vec<(u64, f64)>,
}

impl AutoLane {
    /// The lane's value at absolute output `frame`: linear between
    /// consecutive breakpoints, the outermost value held before the
    /// first and after the last — the `AutomationLane` contract in
    /// core model.rs. Equal-frame duplicates (a hand-built lane, or
    /// two ticks rounding to one frame) take the later point's value.
    pub fn eval(&self, frame: u64) -> f64 {
        let pts = &self.points;
        let i = pts.partition_point(|p| p.0 <= frame);
        if i == 0 {
            pts[0].1
        } else if i >= pts.len() {
            pts[pts.len() - 1].1
        } else {
            let (t0, v0) = pts[i - 1];
            let (t1, v1) = pts[i];
            if t1 == t0 {
                v1
            } else {
                let x = (frame - t0) as f64 / (t1 - t0) as f64;
                v0 + (v1 - v0) * x
            }
        }
    }
}

/// What a compiled [`AutoLane`] drives — every id resolved to a plain
/// index at compile time so the audio thread only ever reads numbers.
/// `Copy` so a lane's eval + apply inside `Engine::process` never
/// touches the heap.
#[derive(Debug, Clone, Copy)]
pub enum AutoTarget {
    /// The strip's fader: lane value in dB → `gain`/`prev_gain`.
    Volume,
    /// The strip's balance pan: lane value −1–1 → the
    /// `gain_l`/`gain_r` and `prev_gain_l`/`prev_gain_r` pairs.
    Pan,
    /// One send's level in dB: `send` is the index into
    /// [`BusStrip::sends`].
    Send {
        /// Index into the lane's strip's `sends` vec.
        send: u32,
    },
    /// One param of one insert slot in native param units: `slot`
    /// indexes `BusStrip::fx`, `param` indexes
    /// [`effect_params`](rdaw_core::effect_params)`(slot.kind)` — the
    /// descriptor table is what maps the index back to the
    /// `FxSlot.params` key at apply time.
    FxParam {
        /// Index into the lane's strip's `fx` vec.
        slot: u32,
        /// Index into the slot kind's `effect_params` table.
        param: u8,
    },
    /// One param of the track's synth patch in native param units:
    /// `patch` indexes `EngineProject::synth_patches`, `field` the
    /// [`SynthPatch`] field the param resolves to.
    SynthParam {
        /// Index into `EngineProject::synth_patches` (and the engine's
        /// live copy).
        patch: u32,
        /// The patch field this param id drives.
        field: SynthField,
    },
}

/// An Osmium-only param id resolved to the [`OsmiumPatch`] field (or
/// the model selector) an automation lane drives.
#[derive(Debug, Clone, Copy)]
pub enum OsmiumField {
    /// `synth_model` → `patch.model`.
    SynthModel,
    /// `os_osc1_octave` → `patch.osmium.osc1_octave`.
    Osc1Octave,
    /// `os_osc1_detune` → `patch.osmium.osc1_detune`.
    Osc1Detune,
    /// `os_osc1_pw` → `patch.osmium.osc1_pw`.
    Osc1Pw,
    /// `os_osc1_level` → `patch.osmium.osc1_level`.
    Osc1Level,
    /// `os_osc2_wave` → `patch.osmium.osc2_wave`.
    Osc2Wave,
    /// `os_osc2_octave` → `patch.osmium.osc2_octave`.
    Osc2Octave,
    /// `os_osc2_detune` → `patch.osmium.osc2_detune`.
    Osc2Detune,
    /// `os_osc2_pw` → `patch.osmium.osc2_pw`.
    Osc2Pw,
    /// `os_osc2_level` → `patch.osmium.osc2_level`.
    Osc2Level,
    /// `os_osc2_sync` → `patch.osmium.osc2_sync`.
    Osc2Sync,
    /// `os_sub_level` → `patch.osmium.sub_level`.
    SubLevel,
    /// `os_noise_level` → `patch.osmium.noise_level`.
    NoiseLevel,
    /// `os_noise_color` → `patch.osmium.noise_color`.
    NoiseColor,
    /// `os_filter_keytrack` → `patch.osmium.filter_keytrack`.
    FilterKeytrack,
    /// `os_lfo1_rate_hz` → `patch.osmium.lfo1_rate`.
    Lfo1RateHz,
    /// `os_lfo1_shape` → `patch.osmium.lfo1_shape`.
    Lfo1Shape,
    /// `os_lfo2_rate_hz` → `patch.osmium.lfo2_rate`.
    Lfo2RateHz,
    /// `os_lfo2_shape` → `patch.osmium.lfo2_shape`.
    Lfo2Shape,
    /// `os_mod1_src` → `patch.osmium.mods[0].src`.
    Mod1Src,
    /// `os_mod1_dst` → `patch.osmium.mods[0].dst`.
    Mod1Dst,
    /// `os_mod1_amt` → `patch.osmium.mods[0].amt`.
    Mod1Amt,
    /// `os_mod2_src` → `patch.osmium.mods[1].src`.
    Mod2Src,
    /// `os_mod2_dst` → `patch.osmium.mods[1].dst`.
    Mod2Dst,
    /// `os_mod2_amt` → `patch.osmium.mods[1].amt`.
    Mod2Amt,
    /// `os_mod3_src` → `patch.osmium.mods[2].src`.
    Mod3Src,
    /// `os_mod3_dst` → `patch.osmium.mods[2].dst`.
    Mod3Dst,
    /// `os_mod3_amt` → `patch.osmium.mods[2].amt`.
    Mod3Amt,
    /// `os_spread` → `patch.osmium.spread`.
    Spread,
}

impl OsmiumField {
    /// Write one lane value (already descriptor-clamped) into an
    /// Osmium patch, applying the same int/bool conversions as
    /// [`synth_patch`].
    fn apply(&self, patch: &mut SynthPatch, v: f64) {
        let o = &mut patch.osmium;
        match self {
            Self::SynthModel => patch.model = v.round().clamp(0.0, 1.0) as u8,
            Self::Osc1Octave => o.osc1_octave = v.round().clamp(-2.0, 2.0) as i8,
            Self::Osc1Detune => o.osc1_detune = v as f32,
            Self::Osc1Pw => o.osc1_pw = v as f32,
            Self::Osc1Level => o.osc1_level = v as f32,
            Self::Osc2Wave => o.osc2_wave = v.round().clamp(0.0, 3.0) as u8,
            Self::Osc2Octave => o.osc2_octave = v.round().clamp(-2.0, 2.0) as i8,
            Self::Osc2Detune => o.osc2_detune = v as f32,
            Self::Osc2Pw => o.osc2_pw = v as f32,
            Self::Osc2Level => o.osc2_level = v as f32,
            Self::Osc2Sync => o.osc2_sync = v >= 0.5,
            Self::SubLevel => o.sub_level = v as f32,
            Self::NoiseLevel => o.noise_level = v as f32,
            Self::NoiseColor => o.noise_color = v as f32,
            Self::FilterKeytrack => o.filter_keytrack = v as f32,
            Self::Lfo1RateHz => o.lfo1_rate = v as f32,
            Self::Lfo1Shape => o.lfo1_shape = v.round().clamp(0.0, 4.0) as u8,
            Self::Lfo2RateHz => o.lfo2_rate = v as f32,
            Self::Lfo2Shape => o.lfo2_shape = v.round().clamp(0.0, 4.0) as u8,
            Self::Mod1Src => o.mods[0].src = v.round().clamp(0.0, 6.0) as u8,
            Self::Mod1Dst => o.mods[0].dst = v.round().clamp(0.0, 8.0) as u8,
            Self::Mod1Amt => o.mods[0].amt = v as f32,
            Self::Mod2Src => o.mods[1].src = v.round().clamp(0.0, 6.0) as u8,
            Self::Mod2Dst => o.mods[1].dst = v.round().clamp(0.0, 8.0) as u8,
            Self::Mod2Amt => o.mods[1].amt = v as f32,
            Self::Mod3Src => o.mods[2].src = v.round().clamp(0.0, 6.0) as u8,
            Self::Mod3Dst => o.mods[2].dst = v.round().clamp(0.0, 8.0) as u8,
            Self::Mod3Amt => o.mods[2].amt = v as f32,
            Self::Spread => o.spread = v as f32,
        }
    }
}

/// A [`SYNTH_PARAMS`](rdaw_core::SYNTH_PARAMS) id resolved to the
/// [`SynthPatch`] field `synth_patch` would derive from it, so an
/// instrument-param lane writes numbers, not string lookups.
#[derive(Debug, Clone, Copy)]
pub enum SynthField {
    /// `wave` → `patch.wave`.
    Wave,
    /// `gain_db` → `patch.gain` (dB → linear).
    GainDb,
    /// `cutoff_hz` → `patch.cutoff_hz`.
    CutoffHz,
    /// `resonance` → `patch.resonance`.
    Resonance,
    /// `filter_env_oct` → `patch.filter_env_oct`.
    FilterEnvOct,
    /// `amp_attack_ms` → `patch.amp_attack` (ms → frames).
    AmpAttackMs,
    /// `amp_decay_ms` → `patch.amp_decay`.
    AmpDecayMs,
    /// `amp_sustain` → `patch.amp_sustain`.
    AmpSustain,
    /// `amp_release_ms` → `patch.amp_release`.
    AmpReleaseMs,
    /// `filt_attack_ms` → `patch.filt_attack`.
    FiltAttackMs,
    /// `filt_decay_ms` → `patch.filt_decay`.
    FiltDecayMs,
    /// `filt_sustain` → `patch.filt_sustain`.
    FiltSustain,
    /// `filt_release_ms` → `patch.filt_release`.
    FiltReleaseMs,
    /// `pitch_env_semis` → `patch.pitch_env_semis`.
    PitchEnvSemis,
    /// `pitch_env_decay_ms` → `patch.pitch_env_coeff` (ms → exp coef).
    PitchEnvDecayMs,
    /// `drive` → `patch.drive`.
    Drive,
    /// `mono` → `patch.mono`.
    Mono,
    /// `glide_ms` → `patch.glide_frames`.
    GlideMs,
    /// An Osmium-only parameter.
    Osmium(OsmiumField),
}

impl SynthField {
    /// Write a lane-evaluated value — in the param's native units
    /// (dB, ms, Hz, …) and already clamped to its descriptor range —
    /// into `patch`'s matching field, applying the same unit
    /// transforms [`synth_patch`] does at compile time.
    pub(crate) fn apply(&self, patch: &mut SynthPatch, v: f64, sample_rate: u32) {
        match self {
            Self::Wave => patch.wave = v.round().clamp(0.0, 2.0) as u8,
            Self::GainDb => patch.gain = db_to_lin(v),
            Self::CutoffHz => patch.cutoff_hz = v as f32,
            Self::Resonance => patch.resonance = v as f32,
            Self::FilterEnvOct => patch.filter_env_oct = v as f32,
            Self::AmpAttackMs => patch.amp_attack = ms_to_frames(v, 5_000.0, sample_rate),
            Self::AmpDecayMs => patch.amp_decay = ms_to_frames(v, 10_000.0, sample_rate),
            Self::AmpSustain => patch.amp_sustain = v as f32,
            Self::AmpReleaseMs => patch.amp_release = ms_to_frames(v, 10_000.0, sample_rate),
            Self::FiltAttackMs => patch.filt_attack = ms_to_frames(v, 5_000.0, sample_rate),
            Self::FiltDecayMs => patch.filt_decay = ms_to_frames(v, 10_000.0, sample_rate),
            Self::FiltSustain => patch.filt_sustain = v as f32,
            Self::FiltReleaseMs => patch.filt_release = ms_to_frames(v, 10_000.0, sample_rate),
            Self::PitchEnvSemis => patch.pitch_env_semis = v as f32,
            Self::PitchEnvDecayMs => {
                let frames = f64::from(ms_to_frames(v, 2_000.0, sample_rate)).max(1.0);
                patch.pitch_env_coeff = (-1.0 / frames).exp();
            }
            Self::Drive => patch.drive = v as f32,
            Self::Mono => patch.mono = v >= 0.5,
            Self::GlideMs => patch.glide_frames = ms_to_frames(v, 2_000.0, sample_rate),
            Self::Osmium(field) => field.apply(patch, v),
        }
    }
}

/// A [`SYNTH_PARAMS`](rdaw_core::SYNTH_PARAMS) id → its
/// [`SynthField`]; `None` for an id the registry does not know —
/// the lane is dropped, never a panic.
pub fn synth_field(param: &str) -> Option<SynthField> {
    Some(match param {
        "wave" => SynthField::Wave,
        "gain_db" => SynthField::GainDb,
        "cutoff_hz" => SynthField::CutoffHz,
        "resonance" => SynthField::Resonance,
        "filter_env_oct" => SynthField::FilterEnvOct,
        "amp_attack_ms" => SynthField::AmpAttackMs,
        "amp_decay_ms" => SynthField::AmpDecayMs,
        "amp_sustain" => SynthField::AmpSustain,
        "amp_release_ms" => SynthField::AmpReleaseMs,
        "filt_attack_ms" => SynthField::FiltAttackMs,
        "filt_decay_ms" => SynthField::FiltDecayMs,
        "filt_sustain" => SynthField::FiltSustain,
        "filt_release_ms" => SynthField::FiltReleaseMs,
        "pitch_env_semis" => SynthField::PitchEnvSemis,
        "pitch_env_decay_ms" => SynthField::PitchEnvDecayMs,
        "drive" => SynthField::Drive,
        "mono" => SynthField::Mono,
        "glide_ms" => SynthField::GlideMs,
        "synth_model" => SynthField::Osmium(OsmiumField::SynthModel),
        "os_osc1_octave" => SynthField::Osmium(OsmiumField::Osc1Octave),
        "os_osc1_detune" => SynthField::Osmium(OsmiumField::Osc1Detune),
        "os_osc1_pw" => SynthField::Osmium(OsmiumField::Osc1Pw),
        "os_osc1_level" => SynthField::Osmium(OsmiumField::Osc1Level),
        "os_osc2_wave" => SynthField::Osmium(OsmiumField::Osc2Wave),
        "os_osc2_octave" => SynthField::Osmium(OsmiumField::Osc2Octave),
        "os_osc2_detune" => SynthField::Osmium(OsmiumField::Osc2Detune),
        "os_osc2_pw" => SynthField::Osmium(OsmiumField::Osc2Pw),
        "os_osc2_level" => SynthField::Osmium(OsmiumField::Osc2Level),
        "os_osc2_sync" => SynthField::Osmium(OsmiumField::Osc2Sync),
        "os_sub_level" => SynthField::Osmium(OsmiumField::SubLevel),
        "os_noise_level" => SynthField::Osmium(OsmiumField::NoiseLevel),
        "os_noise_color" => SynthField::Osmium(OsmiumField::NoiseColor),
        "os_filter_keytrack" => SynthField::Osmium(OsmiumField::FilterKeytrack),
        "os_lfo1_rate_hz" => SynthField::Osmium(OsmiumField::Lfo1RateHz),
        "os_lfo1_shape" => SynthField::Osmium(OsmiumField::Lfo1Shape),
        "os_lfo2_rate_hz" => SynthField::Osmium(OsmiumField::Lfo2RateHz),
        "os_lfo2_shape" => SynthField::Osmium(OsmiumField::Lfo2Shape),
        "os_mod1_src" => SynthField::Osmium(OsmiumField::Mod1Src),
        "os_mod1_dst" => SynthField::Osmium(OsmiumField::Mod1Dst),
        "os_mod1_amt" => SynthField::Osmium(OsmiumField::Mod1Amt),
        "os_mod2_src" => SynthField::Osmium(OsmiumField::Mod2Src),
        "os_mod2_dst" => SynthField::Osmium(OsmiumField::Mod2Dst),
        "os_mod2_amt" => SynthField::Osmium(OsmiumField::Mod2Amt),
        "os_mod3_src" => SynthField::Osmium(OsmiumField::Mod3Src),
        "os_mod3_dst" => SynthField::Osmium(OsmiumField::Mod3Dst),
        "os_mod3_amt" => SynthField::Osmium(OsmiumField::Mod3Amt),
        "os_spread" => SynthField::Osmium(OsmiumField::Spread),
        _ => return None,
    })
}

/// The compiled strip graph `Engine::process` renders voices through
/// (docs/architecture.md §4 "Graph order"): `buses[0..tracks]` are the
/// project tracks in arrange order — a voice's `bus` tag indexes here —
/// then the return buses in `project.returns` order, and
/// `buses[tracks + returns]` — always present — is the master strip.
///
/// Per-sub-chunk audio lives in the engine's preallocated scratch, not
/// here: [`Self::scratch_len`] is the `f32` count it needs.
#[derive(Debug, Clone, Default)]
pub struct Mixer {
    /// Per-bus strips in graph order (tracks, returns, master).
    pub buses: Vec<BusStrip>,
    /// How many leading `buses` are track buses — bus index ==
    /// `project.tracks` index, matching every event's `bus` tag.
    pub tracks: u32,
    /// How many `buses` after the tracks are return buses.
    pub returns: u32,
    /// Track-bus render order for the mixer pass: `Some` only after
    /// [`Self::set_track_order`] proved it an exact permutation of
    /// `0..tracks` — the compiled order is a stable topological sort
    /// by compressor sidechain dependencies, so a keyed bus's source
    /// runs before it and the detector reads the source's post-insert
    /// signal from the same sub-chunk (see [`track_render_order`]).
    /// `None` — never set, or a rejected non-permutation — makes the
    /// mixer pass render track buses in ascending index order. Private
    /// so the validating setter is the only way in: no caller can
    /// leave a stale "valid" flag next to a rewritten order. Return
    /// buses always run after every track bus, in index order.
    track_order: Option<Vec<u32>>,
}

impl Mixer {
    /// Index of the master bus inside [`Self::buses`].
    pub fn master_index(&self) -> usize {
        self.tracks as usize + self.returns as usize
    }

    /// The proven-valid track-bus render order — `None` when none was
    /// adopted or the last [`Self::set_track_order`] input was not an
    /// exact permutation of `0..tracks`; the mixer pass renders index
    /// order then, exactly like a rejected order always did.
    pub fn track_order(&self) -> Option<&[u32]> {
        self.track_order.as_deref()
    }

    /// Adopt `order` as the track-bus render order after proving —
    /// here, off the audio thread — that it is an exact permutation
    /// of `0..tracks`: right length, every entry in range, no
    /// duplicates. A rejected order stores `None`, which renders
    /// index order. The check allocates `tracks` flags and must stay
    /// out of `Engine::process`; unlike the old >64-track
    /// sum/sum-of-squares cross-check, a duplicate-heavy order still
    /// misses a `seen` mark and is refused.
    pub fn set_track_order(&mut self, order: Vec<u32>) {
        self.track_order = valid_track_order(&order, self.tracks as usize).then_some(order);
    }

    /// `f32` samples of engine scratch this graph's buses need per
    /// sub-chunk: `buses × 2 × MIX_CHUNK_FRAMES`, interleaved stereo.
    /// The control side allocates this when it ships a project swap so
    /// `Engine::process` never allocates.
    pub fn scratch_len(&self) -> usize {
        self.buses.len() * MIX_CHUNK_FRAMES * 2
    }
}

/// A project frozen for playback: sorted events + shared sample buffers.
/// Cheap to `Clone` into an `Arc` (events copy, buffers refcount-bump).
#[derive(Debug, Clone)]
pub struct EngineProject {
    /// Project tempo at compile time (BPM).
    pub tempo_bpm: f64,
    /// Output sample rate the event frames were computed for.
    pub sample_rate: u32,
    /// `sample_rate * 60 / (tempo_bpm * PPQ)` — 25.0 at 120 BPM / 48 kHz.
    pub samples_per_tick: f64,
    /// Note-on events sorted by `frame` (stable within equal frames).
    pub events: Vec<Event>,
    /// Synth note events sorted by `frame` — a separate list because the
    /// synth pool, not the sampler, consumes them.
    pub synth_events: Vec<SynthEvent>,
    /// Resynth note events sorted by `frame` — consumed by `ResynthPool`.
    pub resynth_events: Vec<SynthEvent>,
    /// Compiled resynth patches indexed by `SynthEvent::patch`.
    pub resynth_patches: Vec<crate::resynth::ResynthPatch>,
    /// Notes for hosted plugin instruments, sorted by `frame`. `patch`
    /// is unused; `bus` picks the instrument.
    pub plugin_events: Vec<SynthEvent>,
    /// `(track bus, processor)` per plugin instrument that is loaded.
    pub plugin_instruments: Vec<(u32, Arc<dyn PluginProcessor>)>,
    /// Audio-clip events sorted by `frame` — a separate list so the
    /// chase scan on a seek or loop wrap walks only clips, not every
    /// note. They trigger sampler voices (a reserved slot range) like
    /// [`Self::events`], through their own cursor.
    pub audio_events: Vec<Event>,
    /// Resolved synth patches, one per compiled synth track, referenced
    /// by [`SynthEvent::patch`]. `Copy` values — a voice holds its patch
    /// by value, so a project swap never leaves a dangling reference.
    pub synth_patches: Vec<SynthPatch>,
    /// Mono sample buffers referenced by `Event::sample`. Kit buffers are
    /// `Arc`s into a process-wide `OnceLock`, so cloning is a refcount bump.
    pub samples: Vec<Arc<[f32]>>,
    /// Loop region in output frames. `None` when the project has no loop
    /// or the loop is invalid (`end <= start`) — ignored, never panicked.
    pub loop_region: Option<LoopFrames>,
    /// Whether the metronome clicks on the beats while playing.
    pub metronome_enabled: bool,
    /// Index into `samples` of the normal-beat click buffer.
    pub metronome_click: u32,
    /// Index into `samples` of the accented downbeat click buffer
    /// (beat ticks that are multiples of `BAR_TICKS`).
    pub metronome_accent_click: u32,
    /// Input-monitor routes, one per audio track that is record-armed
    /// AND monitored in the document and not muted or solo-ed out —
    /// mute/solo are compile-time filters here exactly like they are
    /// for the track's clips, so an entry is already allowed to sound.
    /// The live path mixes the chunk's mono input into the output once
    /// per entry.
    pub monitors: Vec<MonitorTrack>,
    /// The compiled strip graph: one bus per `project.tracks` entry
    /// (index = track index — every event's `bus` tag), one per
    /// `project.returns` entry, and the master strip last.
    pub mixer: Mixer,
    /// Track index → live synth patch index for tracks whose instrument
    /// is a compiled [`crate::synth::Synth`]. `None` for audio tracks,
    /// sample-based instruments, plugins, resynths and tracks skipped
    /// by mute/solo. Lets the control thread resolve an
    /// instrument-param preview without recompiling the project.
    pub synth_track_patches: Vec<Option<u32>>,
}

impl EngineProject {
    /// Wire loaded plugins into the compiled graph: `plugins` maps an
    /// effect id, or the track id of a plugin instrument, to its
    /// processor. Ids with no entry stay passthrough / silent.
    pub fn attach_plugins(
        &mut self,
        project: &Project,
        plugins: &HashMap<String, Arc<dyn PluginProcessor>>,
    ) {
        for slot in self.mixer.buses.iter_mut().flat_map(|b| &mut b.fx) {
            if slot.kind == EffectKind::Plugin {
                slot.plugin = plugins.get(&slot.effect_id).cloned();
            }
        }
        self.plugin_instruments = project
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                matches!(
                    t.kind,
                    TrackKind::Instrument {
                        instrument: Instrument::Plugin { .. }
                    }
                )
            })
            .filter_map(|(i, t)| Some((i as u32, plugins.get(&t.id)?.clone())))
            .collect();
    }

    /// Snapshot live atomic telemetry for Pandora effect `effect_id`, if present.
    pub fn pandora_telemetry(&self, effect_id: &str) -> Option<rdaw_pandora::TelemetrySnapshot> {
        self.mixer
            .buses
            .iter()
            .flat_map(|b| &b.fx)
            .find(|s| s.effect_id == effect_id && s.kind == EffectKind::Pandora)
            .and_then(|s| s.pandora.as_ref())
            .map(|p| p.telemetry.snapshot())
    }

    /// Absolute tick → output frame, rounded. The basis of sample-accurate
    /// scheduling: positions derive from absolute ticks, so the 960th tick
    /// is always `round(960 * spt)` regardless of block boundaries.
    pub fn tick_to_frame(&self, tick: u64) -> u64 {
        (tick as f64 * self.samples_per_tick).round() as u64
    }

    /// Output frame → absolute tick, rounded (inverse of [`Self::tick_to_frame`]).
    pub fn frame_to_tick(&self, frame: u64) -> u64 {
        (frame as f64 / self.samples_per_tick).round() as u64
    }
}

/// dB → linear amplitude.
pub(crate) fn db_to_lin(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// Clamp a possibly non-finite pad field into `lo..=hi`; `fallback` when
/// the value is NaN/∞ (a hand-built `Project` may carry anything —
/// materialize already clamps, but compile never trusts it).
fn clamp_finite(v: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

/// Pad time in ms → output frames, rounded; non-finite → 0.
pub(crate) fn ms_to_frames(ms: f64, max_ms: f64, sample_rate: u32) -> u32 {
    let ms = clamp_finite(ms, 0.0, max_ms, 0.0);
    (ms * f64::from(sample_rate) / 1000.0)
        .round()
        .min(f64::from(u32::MAX)) as u32
}

/// Read one synth param from a materialized `Instrument::Synth` map by
/// its registered id: absent or non-finite → the descriptor's default,
/// then clamped into the descriptor's range (materialize already fills
/// and clamps, but compile never trusts a hand-built `Project`).
fn synth_value(params: &BTreeMap<String, f64>, id: &str) -> f64 {
    let Some(desc) = rdaw_core::synth_param(id) else {
        return 0.0;
    };
    let raw = params.get(id).copied().unwrap_or(desc.default);
    clamp_finite(raw, desc.min, desc.max, desc.default)
}

/// Resolve an `Instrument::Synth` param map into a [`SynthPatch`]:
/// every param by its [`SYNTH_PARAMS`](rdaw_core::SYNTH_PARAMS) id,
/// ms times → output frames, `gain_db` → linear, and the pitch-env
/// decay folded into a per-sample exponential coefficient.
pub(crate) fn synth_patch(params: &BTreeMap<String, f64>, sample_rate: u32) -> SynthPatch {
    let get = |id: &str| synth_value(params, id);
    // Time constant in frames: the env decays to 1/e after
    // `pitch_env_decay_ms` (`exp(-1)` per constant).
    let pitch_decay_frames = f64::from(ms_to_frames(
        get("pitch_env_decay_ms"),
        2_000.0,
        sample_rate,
    ))
    .max(1.0);
    SynthPatch {
        wave: get("wave").round() as u8,
        gain: db_to_lin(get("gain_db")),
        cutoff_hz: get("cutoff_hz") as f32,
        resonance: get("resonance") as f32,
        filter_env_oct: get("filter_env_oct") as f32,
        amp_attack: ms_to_frames(get("amp_attack_ms"), 5_000.0, sample_rate),
        amp_decay: ms_to_frames(get("amp_decay_ms"), 10_000.0, sample_rate),
        amp_sustain: get("amp_sustain") as f32,
        amp_release: ms_to_frames(get("amp_release_ms"), 10_000.0, sample_rate),
        filt_attack: ms_to_frames(get("filt_attack_ms"), 5_000.0, sample_rate),
        filt_decay: ms_to_frames(get("filt_decay_ms"), 10_000.0, sample_rate),
        filt_sustain: get("filt_sustain") as f32,
        filt_release: ms_to_frames(get("filt_release_ms"), 10_000.0, sample_rate),
        pitch_env_semis: get("pitch_env_semis") as f32,
        pitch_env_coeff: (-1.0 / pitch_decay_frames).exp(),
        drive: get("drive") as f32,
        mono: get("mono") >= 0.5,
        glide_frames: ms_to_frames(get("glide_ms"), 2_000.0, sample_rate),
        model: get("synth_model").round().clamp(0.0, 1.0) as u8,
        osmium: OsmiumPatch {
            osc1_octave: get("os_osc1_octave").round().clamp(-2.0, 2.0) as i8,
            osc1_detune: get("os_osc1_detune") as f32,
            osc1_pw: get("os_osc1_pw") as f32,
            osc1_level: get("os_osc1_level") as f32,
            osc2_wave: get("os_osc2_wave").round().clamp(0.0, 3.0) as u8,
            osc2_octave: get("os_osc2_octave").round().clamp(-2.0, 2.0) as i8,
            osc2_detune: get("os_osc2_detune") as f32,
            osc2_pw: get("os_osc2_pw") as f32,
            osc2_level: get("os_osc2_level") as f32,
            osc2_sync: get("os_osc2_sync") >= 0.5,
            sub_level: get("os_sub_level") as f32,
            noise_level: get("os_noise_level") as f32,
            noise_color: get("os_noise_color") as f32,
            filter_keytrack: get("os_filter_keytrack") as f32,
            lfo1_rate: get("os_lfo1_rate_hz") as f32,
            lfo1_shape: get("os_lfo1_shape").round().clamp(0.0, 4.0) as u8,
            lfo2_rate: get("os_lfo2_rate_hz") as f32,
            lfo2_shape: get("os_lfo2_shape").round().clamp(0.0, 4.0) as u8,
            mods: [
                OsmiumModSlot {
                    src: get("os_mod1_src").round().clamp(0.0, 6.0) as u8,
                    dst: get("os_mod1_dst").round().clamp(0.0, 8.0) as u8,
                    amt: get("os_mod1_amt") as f32,
                },
                OsmiumModSlot {
                    src: get("os_mod2_src").round().clamp(0.0, 6.0) as u8,
                    dst: get("os_mod2_dst").round().clamp(0.0, 8.0) as u8,
                    amt: get("os_mod2_amt") as f32,
                },
                OsmiumModSlot {
                    src: get("os_mod3_src").round().clamp(0.0, 6.0) as u8,
                    dst: get("os_mod3_dst").round().clamp(0.0, 8.0) as u8,
                    amt: get("os_mod3_amt") as f32,
                },
            ],
            spread: get("os_spread") as f32,
        },
    }
}

/// The [`PadParams`] a slicer slice plays as — the synthetic pad
/// `compile` builds for slice `key − root_key`: buffer frames
/// `[markers_sec[i], markers_sec[i+1])` (the last slice runs to the
/// buffer end) with the `SLICER_EDGE_MS` click guard at both edges,
/// halved for tiny slices. `None` when `key` maps to no playable
/// slice — the same skips `compile` applies (`key` below `root_key`
/// or past the markers, a non-finite/out-of-buffer marker, a
/// non-increasing next marker). Shared by `compile` and
/// `crate::preview::audition_instrument` so an auditioned slice sounds
/// exactly like the scheduled one.
pub(crate) fn slicer_pad_params(
    markers_sec: &[f64],
    root_key: u8,
    key: u8,
    sample: u32,
    buf_len: usize,
    sample_rate: u32,
) -> Option<PadParams> {
    let buf_len = buf_len.min(u32::MAX as usize);
    // Buffer duration in seconds — the marker fractions below are of
    // the buffer, exactly what a converted pad stores.
    let dur = buf_len as f64 / f64::from(sample_rate.max(1));
    let i = usize::from(key.checked_sub(root_key)?);
    let &start_sec = markers_sec.get(i)?;
    if !start_sec.is_finite() || start_sec < 0.0 || start_sec >= dur {
        return None;
    }
    let end_sec = match markers_sec.get(i + 1) {
        Some(&next) if next.is_finite() && next > start_sec => next.min(dur),
        // Unsorted/non-finite markers make this span unplayable.
        Some(_) => return None,
        None => dur,
    };
    let pad = Pad {
        key,
        start: start_sec / dur,
        end: end_sec / dur,
        attack_ms: SLICER_EDGE_MS,
        release_ms: SLICER_EDGE_MS,
        ..Default::default()
    };
    let mut p = pad_params(&pad, sample, buf_len, sample_rate);
    // ~2 ms click guard at each slice edge, halved for tiny slices:
    // `attack` ramps the head in; `release` drives the voice's
    // trimmed-end tail fade out (a one-shot's Event::fade_out never
    // applies — it needs a gate, and slices ignore note-off).
    let edge = ms_to_frames(SLICER_EDGE_MS, SLICER_EDGE_MS, sample_rate)
        .min(((u64::from(p.end) - u64::from(p.start)) / 2).min(u64::from(u32::MAX)) as u32);
    p.attack = edge;
    p.release = edge;
    Some(p)
}

/// How a compiled sampler track turns a note into an [`Event`]: a kit
/// resolves fixed per-pad params by note key; a melodic sampler pitches
/// one shared buffer per note (`rate = 2^((key − root)/12)`).
enum SamplerVoice {
    /// MIDI key → resolved pad params; first pad wins on shared keys.
    Kit(HashMap<u8, PadParams>),
    /// A General MIDI instrument rendered note-by-note through the bundled
    /// SoundFont backend. Program/percussion are identities only; render
    /// implementation remains replaceable.
    Gm {
        /// User font blob hash; `None` = the bundled GM font.
        font: Option<String>,
        /// Bank (≥ 128 = drum kit); 0 for the bundled GM identities.
        bank: u16,
        /// GM melodic program / font preset 0–127.
        program: u8,
        /// Percussion (drum-kit) channel semantics when true.
        percussion: bool,
    },
    /// One buffer pitched across the keyboard, always gated.
    Melodic {
        /// Index into [`EngineProject::samples`].
        sample: u32,
        /// MIDI note 0–127 at which the buffer plays unpitched.
        root: u8,
        /// Buffer frame count — every event plays `0..len`.
        len: u32,
    },
}

/// Everything one kit pad contributes to an [`Event`], resolved once at
/// compile time. `group_scope` is the loop's track index — unique per
/// track, so choke groups can never cross kits.
pub(crate) struct PadParams {
    sample: u32,
    pub(crate) gain: f32,
    pub(crate) pan_l: f32,
    pub(crate) pan_r: f32,
    pub(crate) rate: f32,
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) attack: u32,
    pub(crate) decay: u32,
    pub(crate) sustain: f32,
    pub(crate) release: u32,
    choke: u8,
    gated: bool,
}

/// Resolve a pad's playback fields into [`PadParams`]. Every
/// untrusted/hand-built value is clamped; `buf_len` is the decoded
/// buffer's frame count (≥ 1 — decoding rejects empty).
pub(crate) fn pad_params(
    pad: &rdaw_core::Pad,
    sample: u32,
    buf_len: usize,
    sample_rate: u32,
) -> PadParams {
    let len = buf_len as u64;
    // Trim indices: floor, then clamp so `start < end <= len` always holds.
    let start = (clamp_finite(pad.start, 0.0, 1.0, 0.0) * len as f64) as u64;
    let start = start.min(len.saturating_sub(1));
    let end = ((clamp_finite(pad.end, 0.0, 1.0, 1.0) * len as f64) as u64).clamp(start + 1, len);
    // Equal-power pan with unity center: pan −1..1 → theta 0..π/2;
    // √2·cos/sin keeps a centered pad at full amplitude on both channels.
    let pan = clamp_finite(pad.pan, -1.0, 1.0, 0.0);
    let theta = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
    let semis = clamp_finite(pad.pitch, -24.0, 24.0, 0.0);
    PadParams {
        sample,
        gain: db_to_lin(pad.gain_db),
        pan_l: (theta.cos() * std::f64::consts::SQRT_2) as f32,
        pan_r: (theta.sin() * std::f64::consts::SQRT_2) as f32,
        rate: 2f64.powf(semis / 12.0) as f32,
        start: start as u32,
        end: end as u32,
        attack: ms_to_frames(pad.attack_ms, rdaw_core::PAD_ATTACK_MAX_MS, sample_rate),
        decay: ms_to_frames(pad.decay_ms, rdaw_core::PAD_DECAY_MAX_MS, sample_rate),
        sustain: clamp_finite(pad.sustain, 0.0, 1.0, 1.0) as f32,
        release: ms_to_frames(pad.release_ms, rdaw_core::PAD_RELEASE_MAX_MS, sample_rate),
        choke: pad.choke,
        gated: pad.mode == PadMode::Gated,
    }
}

/// Strip volume dB → linear fader gain: −120 dB stands in for −inf
/// (docs/product.md §6.6) — exact silence, not a 1e-6 residue —
/// `db_to_lin` otherwise. Shared by [`compile_strip`] and the engine's
/// volume/send automation apply.
pub(crate) fn fader_gain(db: f64) -> f32 {
    if db <= STRIP_VOLUME_MIN_DB {
        0.0
    } else {
        db_to_lin(db)
    }
}

/// Send level dB → linear send gain — the same −120 dB floor as the
/// fader. Shared by [`compile_strip`] and the send automation apply.
pub(crate) fn send_gain(db: f64) -> f32 {
    if db <= SEND_MIN_DB {
        0.0
    } else {
        db_to_lin(db)
    }
}

/// Balance pan −1–1 → `(gain_l, gain_r)`: the panned-to side stays
/// full, the opposite side attenuates linearly — `pan` −1 → (1, 0),
/// 0 → (1, 1), +1 → (0, 1). Shared by [`compile_strip`] and the pan
/// automation apply.
pub(crate) fn balance_gains(pan: f64) -> (f32, f32) {
    ((1.0 - pan).min(1.0) as f32, (1.0 + pan).min(1.0) as f32)
}

/// Compile one `Strip` into a [`BusStrip`]: linear fader gain (a
/// `volume_db` at the −120 dB floor compiles to exact 0 — "off"),
/// balance-law pan (unity on both channels at center, so a default
/// strip changes nothing), post-fader sends resolved to return-bus
/// indices, and the insert chain as [`FxSlot`]s. `own_bus` is this
/// strip's index inside [`Mixer::buses`] — a send to its own bus drops
/// (a 1-frame feedback loop), as does a send or sidechain whose id
/// does not resolve. Never panics: every untrusted scalar is clamped.
fn compile_strip(
    strip: &Strip,
    own_bus: u32,
    n_tracks: u32,
    return_ids: &HashMap<&str, u32>,
    track_ids: &HashMap<&str, u32>,
) -> BusStrip {
    let volume_db = clamp_finite(
        strip.volume_db,
        STRIP_VOLUME_MIN_DB,
        STRIP_VOLUME_MAX_DB,
        0.0,
    );
    let gain = fader_gain(volume_db);
    let pan = clamp_finite(strip.pan, STRIP_PAN_MIN, STRIP_PAN_MAX, 0.0);
    let (gain_l, gain_r) = balance_gains(pan);
    let sends = strip
        .sends
        .iter()
        .filter_map(|(id, db)| {
            let bus = n_tracks + *return_ids.get(id.as_str())?;
            if bus == own_bus {
                return None;
            }
            let db = clamp_finite(*db, SEND_MIN_DB, SEND_MAX_DB, SEND_MIN_DB);
            let gain = send_gain(db);
            Some(Send {
                bus,
                gain,
                prev_gain: gain,
            })
        })
        .collect();
    let fx = strip
        .fx
        .iter()
        .map(|e| {
            // Fill every declared param id at its default: a `get_mut`
            // on the engine's live copy — an effect-param lane write —
            // can then never miss (or allocate) on the audio thread.
            let mut params = e.params.clone();
            for d in effect_params(e.kind) {
                params.entry(d.id.to_string()).or_insert(d.default);
            }
            let pandora = if e.kind == EffectKind::Pandora {
                let src = e
                    .pandora
                    .as_ref()
                    .map(|p| p.source.as_str())
                    .unwrap_or(rdaw_pandora::DEFAULT_PANDORA_SOURCE);
                let (program, _) = rdaw_pandora::compile(src).unwrap_or_else(|_| {
                    rdaw_pandora::compile(rdaw_pandora::DEFAULT_PANDORA_SOURCE)
                        .expect("default pandora source must compile")
                });
                for d in &program.params {
                    params.entry(d.id.clone()).or_insert(d.default);
                }
                Some(PandoraCompiledSlot {
                    program,
                    telemetry: Arc::new(rdaw_pandora::PandoraTelemetry::default()),
                })
            } else {
                None
            };
            FxSlot {
                effect_id: e.id.clone(),
                kind: e.kind,
                params,
                bypass: e.bypass,
                sidechain: e
                    .sidechain
                    .as_deref()
                    .and_then(|id| track_ids.get(id).copied()),
                plugin: None,
                pandora,
            }
        })
        .collect();
    BusStrip {
        gain,
        gain_l,
        gain_r,
        prev_gain: gain,
        prev_gain_l: gain_l,
        prev_gain_r: gain_r,
        sends,
        fx,
        mute: strip.mute,
        lanes: Vec::new(),
    }
}

/// Compile one `AutomationLane` onto `strip`'s bus: resolve the target
/// to plain indices and convert each point to `(frame, clamped native
/// value)`. `None` — the lane drops — when the target does not resolve
/// (a send/effect/param id that doesn't exist, an instrument param the
/// instrument does not have — a melodic sampler's `"root"` included,
/// whose baked event rates cannot retune live), or when the lane has
/// no points. Never panics: values are clamped into the target's
/// range, non-finite → the range minimum.
#[allow(clippy::too_many_arguments)]
fn compile_lane(
    lane: &rdaw_core::AutomationLane,
    track_index: u32,
    n_tracks: u32,
    strip: &BusStrip,
    return_ids: &HashMap<&str, u32>,
    synth_patch_of: &HashMap<u32, u32>,
    samples_per_tick: f64,
) -> Option<AutoLane> {
    if lane.points.is_empty() {
        return None;
    }
    let (target, range) = match &lane.target {
        AutomationTarget::Volume => (
            AutoTarget::Volume,
            (STRIP_VOLUME_MIN_DB, STRIP_VOLUME_MAX_DB),
        ),
        AutomationTarget::Pan => (AutoTarget::Pan, (STRIP_PAN_MIN, STRIP_PAN_MAX)),
        AutomationTarget::Send { return_id } => {
            let bus = n_tracks + *return_ids.get(return_id.as_str())?;
            let send = strip.sends.iter().position(|s| s.bus == bus)? as u32;
            (AutoTarget::Send { send }, (SEND_MIN_DB, SEND_MAX_DB))
        }
        AutomationTarget::EffectParam { effect, param } => {
            let slot = strip.fx.iter().position(|s| s.effect_id == *effect)? as u32;
            let descs = effect_params(strip.fx[slot as usize].kind);
            let pidx = descs.iter().position(|d| d.id == param.as_str())? as u8;
            let d = &descs[pidx as usize];
            (AutoTarget::FxParam { slot, param: pidx }, (d.min, d.max))
        }
        AutomationTarget::InstrumentParam { param } => {
            let patch = *synth_patch_of.get(&track_index)?;
            let field = synth_field(param)?;
            let d = rdaw_core::synth_param(param)?;
            (AutoTarget::SynthParam { patch, field }, (d.min, d.max))
        }
    };
    // Materialize sorts; a hand-built Project may not — sort so eval's
    // partition_point sees order, then ticks → frames through the same
    // rounding every event uses.
    let mut points: Vec<(u64, f64)> = lane
        .points
        .iter()
        .map(|p| (p.ticks, clamp_finite(p.value, range.0, range.1, range.0)))
        .collect();
    points.sort_by_key(|p| p.0);
    for p in &mut points {
        p.0 = (p.0 as f64 * samples_per_tick).round() as u64;
    }
    Some(AutoLane { target, points })
}

/// `true` when `order` is an exact permutation of `0..n` — the only
/// shape [`Mixer::set_track_order`] adopts. Runs once per
/// compile/swap off the audio thread, so it may allocate the `n`
/// `seen` flags: any `n` — a duplicate-carrying order that fools a
/// checksum still misses a mark and is refused.
fn valid_track_order(order: &[u32], n: usize) -> bool {
    if order.len() != n || order.iter().any(|&b| b as usize >= n) {
        return false;
    }
    let mut seen = vec![false; n];
    for &b in order {
        let s = &mut seen[b as usize];
        if *s {
            return false;
        }
        *s = true;
    }
    true
}

/// The track-bus render order [`Mixer::track_order`]: a stable
/// topological sort by compressor sidechain dependencies — every
/// keyed bus's source before it, so the detector reads the source's
/// post-insert signal from the same sub-chunk — ascending index
/// otherwise. Runs at compile time, off the audio thread.
///
/// `set_compressor_sidechain` refuses cycles and materialize breaks
/// merged ones, so a cycle can only come from a hand-built
/// [`Mixer`]: the loop members then land at the tail in index order
/// and the engine's runtime key check self-keys whichever edge ends
/// up backwards — never a panic, never an unbounded loop.
fn track_render_order(buses: &[BusStrip], n_tracks: u32) -> Vec<u32> {
    let n = (n_tracks as usize).min(buses.len());
    // deps[a] = the track buses a's slots key on — deduped, in range,
    // never self (a self-keyed compressor is the None case anyway).
    let mut deps: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (a, strip) in buses.iter().enumerate().take(n) {
        for slot in &strip.fx {
            let Some(b) = slot.sidechain else {
                continue;
            };
            if (b as usize) < n && b as usize != a && !deps[a].contains(&b) {
                deps[a].push(b);
            }
        }
    }
    let mut placed = vec![false; n];
    let mut order = Vec::with_capacity(n);
    // Each round takes the lowest-indexed unplaced bus whose deps all
    // placed — plain ascending index whenever nothing constrains it.
    while let Some(a) = (0..n).find(|&a| !placed[a] && deps[a].iter().all(|&b| placed[b as usize]))
    {
        placed[a] = true;
        order.push(a as u32);
    }
    // Cycle leftovers — unreachable from `compile`'s checked input —
    // keep index order; the engine self-keys the backwards edge.
    order.extend((0..n as u32).filter(|&a| !placed[a as usize]));
    order
}

/// Decoded user audio for [`compile_with_audio`]: `AudioFile::hash` →
/// mono buffer already resampled to the engine sample rate (see
/// [`crate::audio_file::decode_mono`]). Clips whose hash is absent
/// compile silent.
///
/// INVARIANT: the caller may evict a buffer only after the project
/// that referenced it has been swapped OUT of the engine (the
/// Dispatcher's decode cache drops entries the new project no longer
/// uses, right after the swap lands). A voice still holding an
/// evicted buffer then owns the last `Arc`, so the engine parks
/// displaced buffers for the return ring — the free always lands on
/// the control thread, never the audio thread.
pub type AudioBuffers = HashMap<String, Arc<[f32]>>;

/// Compile `project` into an `EngineProject` for `sample_rate`.
///
/// Never panics: anything unresolved is skipped rather than reported —
/// unknown `kit:<name>` refs, pad/melodic sample refs that are neither
/// `kit:` names nor AudioIds in `project.audio` with a buffer, notes whose
/// key has no pad, `Slot::active` out of range, missing slot/pattern ids,
/// a slot owned by another track, muted clips, muted tracks, and (when
/// any track is solo) every non-solo track.
///
/// Pattern repeats are unrolled inside each clip: a clip `len` longer than
/// its pattern's `length_ticks` loops the pattern; notes landing at or
/// past the clip end are cut.
///
/// A pattern's `swing` (0–1) is applied at schedule time via
/// [`swing_warp`]: every 2nd 16th within each 8th-note cell is delayed
/// by up to `swing × 80` ticks before ticks→frames conversion (f64
/// ticks, the same rounding every event uses). It is per-pattern and
/// never baked into the document.
pub fn compile(project: &Project, sample_rate: u32) -> EngineProject {
    compile_with_audio(project, sample_rate, &AudioBuffers::new())
}

/// [`compile`] plus user audio: `audio` maps `AudioFile::hash` → a
/// decoded mono buffer at `sample_rate`. Each non-muted `AudioClip`
/// on a non-muted audio track emits one gated sampler event into
/// [`EngineProject::audio_events`]: it starts on the clip's tick at
/// the take's `src_offset_sec` into the buffer, plays at rate 1.0
/// (Phase 0 — no time-stretch: a tempo change still starts it on its
/// tick and cuts it at the clip's new end), and gates at the clip
/// end or the buffer end, whichever comes first. A clip whose take,
/// `AudioFile` or buffer can't resolve stays silent — an unsynced
/// blob or a decode failure must never panic.
pub fn compile_with_audio(
    project: &Project,
    sample_rate: u32,
    audio: &AudioBuffers,
) -> EngineProject {
    let samples_per_tick =
        sample_rate as f64 * 60.0 / (project.tempo_bpm.max(1.0) * f64::from(PPQ));
    let ms_per_tick = samples_per_tick * 1000.0 / f64::from(sample_rate.max(1));
    let mut ep = EngineProject {
        tempo_bpm: project.tempo_bpm,
        sample_rate,
        samples_per_tick,
        events: Vec::new(),
        synth_events: Vec::new(),
        resynth_events: Vec::new(),
        resynth_patches: Vec::new(),
        plugin_events: Vec::new(),
        plugin_instruments: Vec::new(),
        audio_events: Vec::new(),
        synth_patches: Vec::new(),
        samples: Vec::new(),
        loop_region: None,
        metronome_enabled: project.metronome.enabled,
        metronome_click: 0,
        metronome_accent_click: 0,
        monitors: Vec::new(),
        mixer: Mixer::default(),
        synth_track_patches: vec![None; project.tracks.len()],
    };
    // Ticks → frames with the same rounding every event uses, so the
    // wrap lands on exactly `round(end * spt)`. A loop with `end <=
    // start` is invalid: ignore it rather than panic.
    ep.loop_region = project
        .loop_region
        .filter(|l| l.end > l.start)
        .map(|l| LoopFrames {
            start: ep.tick_to_frame(l.start),
            end: ep.tick_to_frame(l.end),
        });
    let any_solo = project.tracks.iter().any(|t| t.solo);
    // kit sample name → index in ep.samples, so all pads and melodic
    // tracks referencing the same kit sample share one buffer.
    let mut kit_indices: HashMap<&str, u32> = HashMap::new();
    // AudioFile hash → index in ep.samples, deduped like kit_indices:
    // slicer slices and audio clips referencing the same file share
    // one buffer.
    let mut audio_indices: HashMap<&str, u32> = HashMap::new();
    // GM render key → ep.samples index. The global renderer cache shares
    // the underlying buffer across projects; this local table avoids
    // duplicate entries in this compiled project.
    let mut gm_indices: HashMap<gm::CacheKey, u32> = HashMap::new();
    // Track index → `synth_patches` index, filled in the synth pass:
    // what an instrument-param automation lane resolves its `patch`
    // index through.
    let mut synth_patch_of: HashMap<u32, u32> = HashMap::new();

    for (track_index, track) in project.tracks.iter().enumerate() {
        if track.mute || (any_solo && !track.solo) {
            continue;
        }
        // Audio tracks emit their events in the audio pass below.
        let TrackKind::Instrument { instrument } = &track.kind else {
            continue;
        };

        // Resolve the track's voice before walking notes. Kit: MIDI
        // key → resolved pad playback params — a "kit:<name>" pad
        // uses a bundled buffer, an AudioId pad the imported file's
        // buffer; anything else is skipped, first pad wins when two
        // pads share a key. Melodic: the one shared buffer — a
        // non-`kit:` ref (AudioId, library path — M7) or an unknown
        // kit name leaves the whole track silent, never a panic.
        // Slicer: a synthetic kit — slice i is a pad on key
        // `root_key + i` trimmed to [markers_sec[i], markers_sec[i+1])
        // (the last runs to the buffer end), one-shot, unity gain and
        // rate, center pan; an unknown audio id or a missing buffer
        // silences the whole track, bad markers just lose their slice.
        let sampler = match instrument {
            Instrument::Sampler { mode } => match mode {
                SamplerMode::Kit { pads } => {
                    let any_pad_solo = pads.iter().any(|p| p.solo);
                    let mut pads_by_key: HashMap<u8, PadParams> = HashMap::new();
                    for pad in pads {
                        if pad.mute || (any_pad_solo && !pad.solo) {
                            continue;
                        }
                        // "kit:<name>" → a bundled buffer deduped via
                        // kit_indices; an AudioId (a project.audio
                        // key, written e.g. by slicer_to_kit) → the
                        // file's buffer through the same hash→index
                        // map slicers and audio clips use. Anything
                        // else leaves the pad silent.
                        let (index, len) = if let Some(name) = pad.sample.strip_prefix("kit:") {
                            let Some(buf) = kit::buffer(name) else {
                                continue;
                            };
                            let len = buf.len();
                            let index = *kit_indices.entry(name).or_insert_with(|| {
                                ep.samples.push(buf);
                                (ep.samples.len() - 1) as u32
                            });
                            (index, len)
                        } else {
                            let Some(file) = project.audio.get(&pad.sample) else {
                                continue;
                            };
                            let Some(buf) = audio.get(&file.hash) else {
                                continue;
                            };
                            let len = buf.len();
                            if len == 0 {
                                continue;
                            }
                            let index =
                                *audio_indices.entry(file.hash.as_str()).or_insert_with(|| {
                                    ep.samples.push(Arc::clone(buf));
                                    (ep.samples.len() - 1) as u32
                                });
                            (index, len)
                        };
                        pads_by_key
                            .entry(pad.key)
                            .or_insert_with(|| pad_params(pad, index, len, sample_rate));
                    }
                    if pads_by_key.is_empty() {
                        continue;
                    }
                    SamplerVoice::Kit(pads_by_key)
                }
                SamplerMode::Melodic { sample, root } => {
                    let Some(name) = sample.strip_prefix("kit:") else {
                        continue;
                    };
                    let Some(buf) = kit::buffer(name) else {
                        continue;
                    };
                    let index = *kit_indices.entry(name).or_insert_with(|| {
                        ep.samples.push(buf.clone());
                        (ep.samples.len() - 1) as u32
                    });
                    SamplerVoice::Melodic {
                        sample: index,
                        root: *root,
                        len: buf.len().min(u32::MAX as usize) as u32,
                    }
                }
            },
            Instrument::Gm { .. } | Instrument::SoundFont { .. } => {
                let v =
                    gm::voice_of(instrument).expect("GM and SoundFont instruments have a voice");
                SamplerVoice::Gm {
                    font: v.font.map(str::to_string),
                    bank: v.bank,
                    program: v.program,
                    percussion: v.percussion,
                }
            }
            Instrument::Slicer {
                audio: audio_id,
                markers_sec,
                root_key,
                ..
            } => {
                // Slice i is a pad on `root_key + i` playing buffer
                // frames [markers_sec[i], markers_sec[i+1]) — see
                // [`slicer_pad_params`]. Each slice goes through
                // pad_params — the same fraction→frame mapping a
                // slicer_to_kit conversion's pads use — so a converted
                // slicer renders identically.
                let Some(file) = project.audio.get(audio_id) else {
                    continue;
                };
                let Some(buf) = audio.get(&file.hash) else {
                    continue;
                };
                let buf_len = buf.len().min(u32::MAX as usize) as u32;
                if buf_len == 0 {
                    continue;
                }
                let index = *audio_indices.entry(file.hash.as_str()).or_insert_with(|| {
                    ep.samples.push(Arc::clone(buf));
                    (ep.samples.len() - 1) as u32
                });
                let mut pads_by_key: HashMap<u8, PadParams> = HashMap::new();
                for i in 0..markers_sec.len() {
                    let Ok(key) = u8::try_from(usize::from(*root_key) + i) else {
                        // Keys only grow with i — no later slice maps.
                        break;
                    };
                    if let Some(p) = slicer_pad_params(
                        markers_sec,
                        *root_key,
                        key,
                        index,
                        buf.len(),
                        sample_rate,
                    ) {
                        pads_by_key.entry(key).or_insert(p);
                    }
                }
                if pads_by_key.is_empty() {
                    continue;
                }
                SamplerVoice::Kit(pads_by_key)
            }
            _ => continue,
        };

        for clip in &track.clips {
            // Audio clips produce no sound on an instrument track —
            // materialize drops one placed here; a hand-built Project
            // is skipped the same way (compile never trusts it).
            let Clip::PatternClip {
                slot,
                start,
                len,
                offset,
                muted,
                ..
            } = clip
            else {
                continue;
            };
            if *muted || *len == 0 {
                continue;
            }
            let Some(slot) = project.slots.get(slot) else {
                continue;
            };
            if slot.track != track.id {
                continue;
            }
            let Some(pattern_id) = slot.variants.get(slot.active) else {
                continue;
            };
            let Some(pattern) = project.patterns.get(pattern_id) else {
                continue;
            };
            if pattern.length_ticks == 0 {
                continue;
            }
            // Swing delay in ticks; a hand-built Project may carry a
            // non-finite or out-of-range swing — clamp, never panic.
            let swing_d = if pattern.swing.is_finite() {
                pattern.swing.clamp(0.0, 1.0) * 80.0
            } else {
                0.0
            };
            // The clip plays loop positions [offset, offset + len) of
            // the unrolled pattern; rep r covers [r*plen, (r+1)*plen).
            // Wrap the offset first — a hand-built Project may carry a
            // value materialize never emits — then one extra rep
            // covers a mid-loop start.
            let offset = offset % pattern.length_ticks;
            let span_end = offset.saturating_add(*len);
            // Saturating arithmetic: a hand-built Project may carry values
            // materialize would never emit — skip rather than overflow.
            // Slurs join into one rendered note; kits have no pitch to bend.
            let slurring = matches!(sampler, SamplerVoice::Gm { .. });
            for rep in 0..span_end.div_ceil(pattern.length_ticks) {
                let rep_base = rep.saturating_mul(pattern.length_ticks);
                let slurs = window_slurs(
                    slurring,
                    pattern,
                    rep_base,
                    offset,
                    span_end,
                    swing_d,
                    ms_per_tick,
                );
                for note in &pattern.notes {
                    if note.start >= pattern.length_ticks {
                        continue;
                    }
                    let Some((note_len, perf)) = sounding(pattern, &slurs, note) else {
                        continue;
                    };
                    // The onset's position inside the unrolled loop,
                    // swing-warped like every event (swing only ever
                    // delays, so a pos at or past the span end stays
                    // cut; positions before the offset belong to the
                    // previous loop pass).
                    let pos = rep_base as f64 + swing_warp(note.start, swing_d);
                    if pos < offset as f64 || pos >= span_end as f64 {
                        continue;
                    }
                    let tick_f = *start as f64 + pos - offset as f64;
                    let frame = (tick_f * ep.samples_per_tick).round() as u64;
                    // The note-off frame for gated voices: `start + len`
                    // through the same swing warp, converted with the
                    // same rounding. When a loop wraps before note-off,
                    // cap at the wrap frame — a note must not gate past
                    // the loop end.
                    let off_pos =
                        rep_base as f64 + swing_warp(note.start.saturating_add(note_len), swing_d);
                    let off = ((*start as f64 + off_pos - offset as f64) * ep.samples_per_tick)
                        .round()
                        .max(frame as f64) as u64;
                    let (frame, off) = crate::perform::frames(perf, frame, off, sample_rate);
                    let off_frame = match ep.loop_region {
                        Some(l) if frame < l.end => off.min(l.end),
                        _ => off,
                    };
                    // Per-step pitch: `note.detune` (semitones) shifts
                    // the rate by 2^(detune/12) — kit pads and melodic
                    // notes alike. Untrusted notes can carry NaN/∞ or
                    // absurd values: clamp, never panic.
                    let detune = clamp_finite(f64::from(note.detune), -96.0, 96.0, 0.0);
                    let tick = tick_f.round() as u64;
                    let event = match &sampler {
                        SamplerVoice::Kit(pads_by_key) => {
                            let Some(pad) = pads_by_key.get(&note.key) else {
                                continue;
                            };
                            Event {
                                tick,
                                frame,
                                sample: pad.sample,
                                gain: pad.gain * note.vel as f32,
                                pan_l: pad.pan_l,
                                pan_r: pad.pan_r,
                                rate: (f64::from(pad.rate) * 2f64.powf(detune / 12.0)) as f32,
                                start: pad.start,
                                end: pad.end,
                                attack: pad.attack,
                                decay: pad.decay,
                                sustain: pad.sustain,
                                release: pad.release,
                                choke: pad.choke,
                                group_scope: track_index as u32,
                                off_frame: if pad.gated { Some(off_frame) } else { None },
                                chase: false,
                                fade_in: 0,
                                fade_out: 0,
                                fade_curve: FadeCurve::Linear,
                                bus: track_index as u32,
                            }
                        }
                        SamplerVoice::Gm {
                            font,
                            bank,
                            program,
                            percussion,
                        } => {
                            let note_frames = off_frame.saturating_sub(frame).max(1);
                            let gate = gm::gate_frames(*percussion, note_frames, sample_rate);
                            let voice = gm::Voice {
                                font: font.as_deref(),
                                bank: *bank,
                                program: *program,
                                percussion: *percussion,
                            };
                            let parts =
                                gm::key_for(voice, note.key, note.vel, gate, sample_rate, perf);
                            let index = match gm_indices.entry(parts.clone()) {
                                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                                std::collections::hash_map::Entry::Vacant(e) => {
                                    let Some(buf) = gm::render_note(parts, perf) else {
                                        continue;
                                    };
                                    ep.samples.push(buf);
                                    let index = (ep.samples.len() - 1) as u32;
                                    e.insert(index);
                                    index
                                }
                            };
                            let len =
                                ep.samples[index as usize].len().min(u32::MAX as usize) as u32;
                            Event {
                                tick,
                                frame,
                                sample: index,
                                // Velocity is already baked into the SoundFont render.
                                gain: 1.0,
                                pan_l: 1.0,
                                pan_r: 1.0,
                                rate: 2f64.powf(detune / 12.0) as f32,
                                start: 0,
                                end: len,
                                attack: 0,
                                decay: 0,
                                sustain: 1.0,
                                release: 0,
                                choke: 0,
                                group_scope: track_index as u32,
                                // The render includes the SoundFont release tail;
                                // play it as a one-shot so overlapping GM notes ring naturally.
                                off_frame: None,
                                chase: false,
                                fade_in: 0,
                                fade_out: 0,
                                fade_curve: FadeCurve::Linear,
                                bus: track_index as u32,
                            }
                        }
                        SamplerVoice::Melodic { sample, root, len } => Event {
                            tick,
                            frame,
                            sample: *sample,
                            gain: note.vel as f32,
                            pan_l: 1.0,
                            pan_r: 1.0,
                            // `root` plays the buffer unpitched; every
                            // semitone above multiplies by 2^(1/12).
                            rate: 2f64
                                .powf((f64::from(note.key) - f64::from(*root) + detune) / 12.0)
                                as f32,
                            start: 0,
                            end: *len,
                            attack: 0,
                            decay: 0,
                            sustain: 1.0,
                            // 0 → the engine's fixed 64-frame fade at
                            // note-off, so the gate never clicks.
                            release: 0,
                            choke: 0,
                            group_scope: track_index as u32,
                            // Melodic notes are always gated: the sample
                            // stops at the note end.
                            off_frame: Some(off_frame),
                            chase: false,
                            fade_in: 0,
                            fade_out: 0,
                            fade_curve: FadeCurve::Linear,
                            bus: track_index as u32,
                        },
                    };
                    ep.events.push(event);
                }
            }
        }
    }

    // Synth tracks: the same tick→frame math, swing warp, pattern
    // looping and loop-end capping as kit events, into a separate list
    // the synth voice pool consumes. Every note produces an event —
    // a synth plays every key — and every event is gated (`off_frame`
    // is required, never `Option`).
    for (track_index, track) in project.tracks.iter().enumerate() {
        if track.mute || (any_solo && !track.solo) {
            continue;
        }
        // Audio tracks emit their events in the audio pass below.
        let TrackKind::Instrument { instrument } = &track.kind else {
            continue;
        };
        let (patch, is_resynth) = match instrument {
            Instrument::Synth { params } => {
                let patch = ep.synth_patches.len() as u32;
                ep.synth_patches.push(synth_patch(params, sample_rate));
                ep.synth_track_patches[track_index] = Some(patch);
                synth_patch_of.insert(track_index as u32, patch);
                (patch, false)
            }
            Instrument::Resynth { model } => {
                let patch = ep.resynth_patches.len() as u32;
                let atk = model.attack_audio.as_ref().and_then(|id| {
                    project
                        .audio
                        .get(id)
                        .and_then(|f| audio.get(&f.hash))
                        .or_else(|| audio.get(id))
                        .cloned()
                });
                ep.resynth_patches
                    .push(crate::resynth::ResynthPatch::compile(model, atk));
                (patch, true)
            }
            // Same notes, delivered to the hosted plugin instead.
            Instrument::Plugin { .. } => (PLUGIN_PATCH, false),
            _ => continue,
        };

        for clip in &track.clips {
            // Audio clips produce no sound on an instrument track —
            // materialize drops one placed here; a hand-built Project
            // is skipped the same way (compile never trusts it).
            let Clip::PatternClip {
                slot,
                start,
                len,
                offset,
                muted,
                ..
            } = clip
            else {
                continue;
            };
            if *muted || *len == 0 {
                continue;
            }
            let Some(slot) = project.slots.get(slot) else {
                continue;
            };
            if slot.track != track.id {
                continue;
            }
            let Some(pattern_id) = slot.variants.get(slot.active) else {
                continue;
            };
            let Some(pattern) = project.patterns.get(pattern_id) else {
                continue;
            };
            if pattern.length_ticks == 0 {
                continue;
            }
            let swing_d = if pattern.swing.is_finite() {
                pattern.swing.clamp(0.0, 1.0) * 80.0
            } else {
                0.0
            };
            // The clip plays loop positions [offset, offset + len) —
            // same math as the sampler events above.
            let offset = offset % pattern.length_ticks;
            let span_end = offset.saturating_add(*len);
            // Saturating arithmetic: a hand-built Project may carry values
            // materialize would never emit — skip rather than overflow.
            for rep in 0..span_end.div_ceil(pattern.length_ticks) {
                let rep_base = rep.saturating_mul(pattern.length_ticks);
                let slurs = window_slurs(
                    true,
                    pattern,
                    rep_base,
                    offset,
                    span_end,
                    swing_d,
                    ms_per_tick,
                );
                for note in &pattern.notes {
                    if note.start >= pattern.length_ticks {
                        continue;
                    }
                    let Some((note_len, perf)) = sounding(pattern, &slurs, note) else {
                        continue;
                    };
                    let pos = rep_base as f64 + swing_warp(note.start, swing_d);
                    if pos < offset as f64 || pos >= span_end as f64 {
                        continue;
                    }
                    let tick_f = *start as f64 + pos - offset as f64;
                    let frame = (tick_f * ep.samples_per_tick).round() as u64;
                    // Synth notes are always gated: `start + len` through
                    // the same swing warp, capped at the loop end.
                    let off_pos =
                        rep_base as f64 + swing_warp(note.start.saturating_add(note_len), swing_d);
                    let off = ((*start as f64 + off_pos - offset as f64) * ep.samples_per_tick)
                        .round()
                        .max(frame as f64) as u64;
                    let (frame, off) = crate::perform::frames(perf, frame, off, sample_rate);
                    let len_ms = off.saturating_sub(frame) as f64 * 1000.0 / f64::from(sample_rate);
                    let gestures = crate::perform::Gestures::new(perf, len_ms).map(Box::new);
                    let off_frame = match ep.loop_region {
                        Some(l) if frame < l.end => off.min(l.end),
                        _ => off,
                    };
                    let events = if is_resynth {
                        &mut ep.resynth_events
                    } else if patch == PLUGIN_PATCH {
                        &mut ep.plugin_events
                    } else {
                        &mut ep.synth_events
                    };
                    events.push(SynthEvent {
                        tick: tick_f.round() as u64,
                        frame,
                        off_frame,
                        key: note.key,
                        vel: note.vel as f32,
                        detune: note.detune,
                        patch,
                        bus: track_index as u32,
                        gestures,
                    });
                }
            }
        }
    }

    // Audio tracks: one gated, chasable sampler event per non-muted
    // AudioClip, into `audio_events`. The event starts on the clip's
    // tick, begins the buffer at `src_offset_sec`, plays at rate 1.0
    // to the buffer end, and gates at the clip end — the file end
    // stops it first when the clip outlasts the audio. Anything that
    // can't resolve (active take out of range, missing AudioFile,
    // buffer not in `audio`, an AudioClip a hand-built Project put on
    // an instrument track — materialize drops those) stays silent,
    // never a panic.
    for (track_index, track) in project.tracks.iter().enumerate() {
        if track.mute || (any_solo && !track.solo) {
            continue;
        }
        let TrackKind::Audio { arm, monitor } = &track.kind else {
            continue;
        };
        // Input monitoring: an armed AND monitored track passes the
        // live input through its channel — the same mute/solo filter
        // as the track's clips already ran above; unity stereo like
        // a clip (audio tracks have no gain/pan field yet).
        if *arm && *monitor {
            ep.monitors.push(MonitorTrack {
                gain_l: 1.0,
                gain_r: 1.0,
            });
        }
        for clip in &track.clips {
            let Clip::AudioClip {
                takes,
                active,
                start,
                len,
                gain_db,
                fade_in,
                fade_out,
                fade_curve,
                muted,
                ..
            } = clip
            else {
                continue;
            };
            if *muted || *len == 0 {
                continue;
            }
            let Some(take) = takes.get(*active) else {
                continue;
            };
            let Some(file) = project.audio.get(&take.audio) else {
                continue;
            };
            let Some(buf) = audio.get(&file.hash) else {
                continue;
            };
            let buf_len = buf.len().min(u32::MAX as usize) as u32;
            if buf_len == 0 {
                continue;
            }
            // Source start in buffer frames. An offset at or past the
            // end means the clip was trimmed beyond the file — silent
            // rather than a one-frame blip.
            let offset = clamp_finite(take.src_offset_sec, 0.0, f64::MAX, 0.0);
            let src_start = (offset * f64::from(sample_rate)).round();
            if src_start >= f64::from(buf_len) {
                continue;
            }
            let index = *audio_indices.entry(file.hash.as_str()).or_insert_with(|| {
                ep.samples.push(Arc::clone(buf));
                (ep.samples.len() - 1) as u32
            });
            let frame = ep.tick_to_frame(*start);
            let off = ep.tick_to_frame(start.saturating_add(*len));
            // The same loop-end capping as pattern events: a clip must
            // not gate past the wrap point. A capped off_frame ends
            // the fade-out early too — it is measured back from the
            // gate the voice actually gets.
            let off_frame = match ep.loop_region {
                Some(l) if frame < l.end => off.min(l.end),
                _ => off,
            };
            // Ticks → frames through the same absolute-tick mapping
            // `frame`/`off_frame` use, so a swing-free clip's fades
            // line up exactly with its edges.
            let fade_in_frames = ep
                .tick_to_frame(start.saturating_add(*fade_in))
                .saturating_sub(frame)
                .min(u64::from(u32::MAX)) as u32;
            let fade_out_frames = off
                .saturating_sub(
                    ep.tick_to_frame(start.saturating_add(*len).saturating_sub(*fade_out)),
                )
                .min(u64::from(u32::MAX)) as u32;
            ep.audio_events.push(Event {
                tick: *start,
                frame,
                sample: index,
                gain: db_to_lin(clamp_finite(
                    f64::from(*gain_db),
                    CLIP_GAIN_MIN_DB,
                    CLIP_GAIN_MAX_DB,
                    0.0,
                )),
                pan_l: 1.0,
                pan_r: 1.0,
                rate: 1.0,
                start: src_start as u32,
                end: buf_len,
                attack: 0,
                decay: 0,
                sustain: 1.0,
                // 0 → the engine's fixed 64-frame fade at the clip end,
                // so a mid-audio cut never clicks.
                release: 0,
                choke: 0,
                group_scope: track_index as u32,
                off_frame: Some(off_frame),
                chase: true,
                fade_in: fade_in_frames,
                fade_out: fade_out_frames,
                fade_curve: FadeCurve::from_id(fade_curve),
                bus: track_index as u32,
            });
        }
    }

    // The strip graph: every `project.tracks` entry gets a bus (even a
    // muted/soloed-out one — bus index must equal the track index every
    // event carries), then `project.returns` in order, then master.
    // Track mute/solo both filter compiled events AND mute the track's
    // bus so already-sounding voices (long audio clips, synth tails,
    // plugins, insert FX) fall silent immediately on solo/mute.
    let n_tracks = project.tracks.len() as u32;
    let track_ids: HashMap<&str, u32> = project
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i as u32))
        .collect();
    let return_ids: HashMap<&str, u32> = project
        .returns
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i as u32))
        .collect();
    ep.mixer.tracks = n_tracks;
    ep.mixer.returns = project.returns.len() as u32;
    ep.mixer.buses = project
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut bus = compile_strip(&t.strip, i as u32, n_tracks, &return_ids, &track_ids);
            bus.mute = t.mute || (any_solo && !t.solo);
            bus
        })
        .chain(project.returns.iter().enumerate().map(|(i, r)| {
            compile_strip(
                &r.strip,
                n_tracks + i as u32,
                n_tracks,
                &return_ids,
                &track_ids,
            )
        }))
        .chain(std::iter::once(compile_strip(
            &project.master,
            n_tracks + ep.mixer.returns,
            n_tracks,
            &return_ids,
            &track_ids,
        )))
        .collect();
    ep.mixer
        .set_track_order(track_render_order(&ep.mixer.buses, n_tracks));

    // Automation lanes: each `Track::automation` lane compiles onto
    // its track's bus with the target resolved to plain indices —
    // the strips exist now, so send positions and effect slots are
    // findable; `synth_patch_of` maps instrument params to patches.
    // Anything that doesn't resolve drops with the lane (never a
    // panic — a hand-built Project can carry dangling lanes).
    let spt = ep.samples_per_tick;
    for (track_index, track) in project.tracks.iter().enumerate() {
        if track.automation.is_empty() {
            continue;
        }
        let strip = &ep.mixer.buses[track_index];
        let lanes = track
            .automation
            .iter()
            .filter_map(|lane| {
                compile_lane(
                    lane,
                    track_index as u32,
                    n_tracks,
                    strip,
                    &return_ids,
                    &synth_patch_of,
                    spt,
                )
            })
            .collect();
        ep.mixer.buses[track_index].lanes = lanes;
    }

    // Metronome clicks live in the same buffer table so they trigger
    // through the voice pool like any one-shot (synthesized once
    // process-wide in `crate::click` — not kit samples).
    ep.metronome_click = ep.samples.len() as u32;
    ep.samples.push(click::buffer(false));
    ep.metronome_accent_click = ep.samples.len() as u32;
    ep.samples.push(click::buffer(true));

    ep.events.sort_by_key(|e| e.frame);
    ep.synth_events.sort_by_key(|e| e.frame);
    ep.resynth_events.sort_by_key(|e| e.frame);
    ep.plugin_events.sort_by_key(|e| e.frame);
    ep.audio_events.sort_by_key(|e| e.frame);
    ep
}

/// Slurs among the notes one loop pass of a clip plays (`[offset,
/// span_end)`), so a split or trimmed clip never joins notes it cuts off.
fn window_slurs(
    enabled: bool,
    pattern: &rdaw_core::Pattern,
    rep_base: u64,
    offset: u64,
    span_end: u64,
    swing_d: f64,
    ms_per_tick: f64,
) -> std::collections::BTreeMap<String, rdaw_core::phrase::Slurred> {
    let perf = &pattern.performance;
    if !enabled || !perf.on || !perf.notes.values().any(|p| p.slur) {
        return Default::default();
    }
    let mut shown = pattern.clone();
    shown.notes.retain(|n| {
        let pos = rep_base as f64 + swing_warp(n.start, swing_d);
        pos >= offset as f64 && pos < span_end as f64
    });
    rdaw_core::phrase::slurs(&shown, ms_per_tick)
}

/// A note's sounding length (ticks) and gestures, slurs joined; `None`
/// when it plays inside an earlier slurred note.
fn sounding<'a>(
    pattern: &'a rdaw_core::Pattern,
    slurs: &'a std::collections::BTreeMap<String, rdaw_core::phrase::Slurred>,
    note: &rdaw_core::Note,
) -> Option<(u64, Option<&'a rdaw_core::NotePerformance>)> {
    use rdaw_core::phrase::Slurred;
    match slurs.get(&note.id) {
        Some(Slurred::Absorbed) => None,
        Some(Slurred::Head { len, perf }) => Some((*len, Some(perf))),
        None => Some((note.len, performed(pattern, &note.id))),
    }
}

/// The note's gestures when its pattern's performance is on.
fn performed<'a>(
    pattern: &'a rdaw_core::Pattern,
    note_id: &str,
) -> Option<&'a rdaw_core::NotePerformance> {
    let perf = &pattern.performance;
    if perf.on {
        perf.notes.get(note_id)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rdaw_core::{
        Clip, Instrument, Note, Pad, Pattern, PatternOrigin, Project, SamplerMode, Slot, Strip,
        Track, TrackKind, TrackRole, BAR_TICKS, STEP_TICKS,
    };

    use super::*;

    /// One Drums track with a kick pad on key 36, one clip playing the
    /// given pattern for `clip_len` ticks.
    fn project_with(pattern: Pattern, clip_len: u64) -> Project {
        let mut project = Project {
            tempo_bpm: 120.0,
            ..Project::default()
        };
        project.tracks.push(Track {
            id: "t1".to_string(),
            name: "Drums".to_string(),
            color: 0,
            role: TrackRole::Drums,
            kind: TrackKind::Instrument {
                instrument: Instrument::Sampler {
                    mode: SamplerMode::Kit {
                        pads: vec![Pad {
                            id: "pad1".to_string(),
                            key: 36,
                            sample: "kit:kick".to_string(),
                            ..Pad::default()
                        }],
                    },
                },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: clip_len,
                offset: 0,
                muted: false,
            }],
            strip: Strip::default(),
            automation: vec![],
            mute: false,
            solo: false,
        });
        project.slots.insert(
            "s1".to_string(),
            Slot {
                id: "s1".to_string(),
                track: "t1".to_string(),
                variants: vec![pattern.id.clone()],
                active: 0,
                keeper: None,
            },
        );
        project.patterns.insert(pattern.id.clone(), pattern);
        project
    }

    fn note(id: &str, key: u8, start: u64) -> Note {
        Note {
            id: id.to_string(),
            key,
            start,
            len: STEP_TICKS,
            vel: 1.0,
            detune: 0.0,
        }
    }

    /// `set_pattern_length` is non-destructive: notes with
    /// `start >= length_ticks` stay in the document but must never be
    /// scheduled — including on pattern repetitions inside a longer clip.
    #[test]
    fn notes_at_or_past_pattern_length_do_not_play() {
        let pattern = Pattern {
            id: "p1".to_string(),
            name: "P".to_string(),
            length_ticks: BAR_TICKS, // 16 steps, 3840 ticks
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes: vec![
                note("n0", 36, 0),
                note("n1", 36, 15 * STEP_TICKS),
                note("n2", 36, BAR_TICKS),
                note("n3", 36, BAR_TICKS + STEP_TICKS),
            ],
            origin: PatternOrigin::Manual,
            performance: Default::default(),
        };
        // Clip is two pattern lengths: even unrolled, the out-of-range
        // notes must not appear (the repetition base is a multiple of
        // length_ticks, so start ≥ length_ticks can never land inside).
        let ep = compile(&project_with(pattern, 2 * BAR_TICKS), 48_000);
        let ticks: Vec<u64> = ep.events.iter().map(|e| e.tick).collect();
        assert_eq!(
            ticks,
            [0, 15 * STEP_TICKS, BAR_TICKS, BAR_TICKS + 15 * STEP_TICKS]
        );
    }

    /// A hand-built (or synced) Project may carry a `swing` outside
    /// 0–1 or non-finite: it is clamped — never a panic — and the warp
    /// stays inside its 8th-note cell.
    #[test]
    fn out_of_range_swing_is_clamped() {
        let pattern = |swing: f64| Pattern {
            id: "p1".to_string(),
            name: "P".to_string(),
            length_ticks: BAR_TICKS,
            swing,
            row_lengths: BTreeMap::new(),
            notes: vec![note("n0", 36, 0), note("n1", 36, STEP_TICKS)],
            origin: PatternOrigin::Manual,
            performance: Default::default(),
        };
        // Non-finite and negative swing behave as straight.
        for swing in [f64::NAN, f64::INFINITY, -1.0] {
            let ep = compile(&project_with(pattern(swing), BAR_TICKS), 48_000);
            let ticks: Vec<u64> = ep.events.iter().map(|e| e.tick).collect();
            assert_eq!(ticks, [0, STEP_TICKS], "swing {swing}");
        }
        // swing > 1 clamps to 1.0: the 2nd 16th (t' = 240) lands at
        // 240 + 80 = 320 ticks — never past the cell end at 480.
        let ep = compile(&project_with(pattern(2.0), BAR_TICKS), 48_000);
        assert_eq!(ep.events[1].tick, 320);
    }
}
