//! The real-time engine: plays an `EngineProject` block by block through
//! one allocation-free `Engine::process`.
//!
//! Real-time rules for `process`: no allocation, no locks, no I/O, no
//! logging. All events and sample buffers are precomputed by
//! [`crate::compile`]; voices hold an `Arc` clone on their buffer
//! (refcount bump only — no allocation, and a drop never frees memory
//! on this thread: a slot's displaced `Arc` parks in
//! [`Engine::retired_buffers`] for the return ring — see
//! [`crate::compile::AudioBuffers`]).

use std::mem;
use std::sync::Arc;

use rdaw_core::{effect_params, BAR_TICKS, PPQ};

use crate::compile::{
    balance_gains, fader_gain, send_gain, AutoTarget, EngineProject, Event, FadeCurve, LiveParam,
    Mixer, SynthPatch, DIRECT_BUS, MIX_CHUNK_FRAMES,
};
use crate::fx::{process_fx, FxStates};
use crate::meters::SharedMeters;
use crate::perform::Gestures;
use crate::plugin::{PluginClock, PluginNote};
use crate::preview::Preview;
use crate::synth::SynthPool;

/// Fixed voice pool size. Retriggering a pad always spawns a new voice
/// (one-shots overlap unless they share a choke group); when the pool is
/// full the oldest voice is stolen.
const MAX_VOICES: usize = 64;

/// First index of the audio-clip slot range at the tail of `voices`.
/// A long audio clip must never be stolen by a burst of kit hits:
/// kit/click voices live in `voices[..KIT_VOICES]` and steal among
/// themselves; audio-clip voices live in `voices[KIT_VOICES..]` and
/// steal among themselves.
const KIT_VOICES: usize = MAX_VOICES - 8;

/// Preview voice pool size — a dedicated pool so previews never fight
/// transport voices for a slot. Sample previews (`Preview::cuts`)
/// share one choke scope/group, so a new one fades the sounding ones
/// out over `choke_frames` ("cuts the previous one" without a click).
/// Key auditions don't choke, so a PC-keyboard chord sounds whole;
/// 16 slots cover a chord plus the tails of the last one.
const PREVIEW_VOICES: usize = 16;

/// Parked displaced voice buffers between return-ring drains — sized
/// to both voice pools so every slot could hand one home in a single
/// block; overflow leaks instead of freeing on the audio thread (the
/// same policy as [`Engine::retire`]).
const RETIRED_BUFFER_CAP: usize = MAX_VOICES + PREVIEW_VOICES;

/// Choke scope every preview voice shares — distinct from any track
/// scope (track scopes are `track_index as u32`).
const PREVIEW_SCOPE: u32 = u32::MAX;

/// Fade length used wherever a hard cut would click: a pad release of
/// 0 ms and a trimmed sample end both fall back to this.
const MIN_FADE: u32 = 64;

/// Amp envelope stage. `Release` covers every fade-out — a gated
/// note-off (`release_ms`), a trimmed sample end, and a choke (5 ms) —
/// differing only in `release_total`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Linear 0→1 over `attack` frames.
    Attack,
    /// Linear 1→`sustain` over `decay` frames.
    Decay,
    /// Hold `sustain` until note-off or the end index.
    #[default]
    Sustain,
    /// Linear `release_from`→0 over `release_total` frames, then inactive.
    Release,
}

/// One playing (or scheduled-to-start) voice.
///
/// `buffer` is an `Arc` clone of `EngineProject::samples[i]` taken at
/// trigger time — a refcount bump, no allocation — so a voice keeps
/// sounding across a project swap even when the new project's table
/// indexes its buffers differently. A voice's `Arc` may be the last
/// ref once the host's decode cache evicts what the sounding project
/// no longer uses, so a slot never drops it here: the displaced
/// buffer leaves through [`Engine::retired_buffers`] for the return
/// ring (the [`crate::compile::AudioBuffers`] invariant).
#[derive(Debug, Default, Clone)]
struct Voice {
    active: bool,
    /// Frames of silence left before the sample starts (block-internal
    /// event offset — this is what makes scheduling sample-accurate).
    delay: u32,
    /// The sample buffer this voice plays (set at trigger).
    buffer: Option<Arc<[f32]>>,
    /// Fractional read position in the buffer; advances by `rate` per
    /// output frame (linear interpolation when `rate` ≠ 1).
    pos: f32,
    /// Playback rate (2^(pitch/12)); 1.0 = native.
    rate: f32,
    /// Playback stops at this buffer frame (exclusive) — always
    /// `pos` starts below it and `end <= buffer.len()`.
    end: u32,
    /// Pre-end fade length in frames, applied over the last `tail`
    /// frames before `end`; only set when `end` trims a still-sounding
    /// sample (`end < buffer.len()`), so a natural sample end stays a
    /// plain stop. 0 = no fade.
    tail: u32,
    /// Per-channel gains (scalar gain × equal-power pan).
    gain_l: f32,
    gain_r: f32,
    stage: Stage,
    /// Frames elapsed inside the current stage.
    env_pos: u32,
    /// Last emitted envelope level — the level a release starts from.
    env_level: f32,
    /// Attack/decay lengths in frames; `sustain` the held level.
    attack: u32,
    decay: u32,
    sustain: f32,
    /// Note-off release length in frames (≥ 1 after the MIN_FADE
    /// fallback); choke fades set `release_total` directly instead.
    release: u32,
    /// Envelope level captured when the current Release stage began.
    release_from: f32,
    /// Length of the current Release stage in frames.
    release_total: u32,
    /// Choke group (0 = none) and the kit scope it applies in.
    choke: u8,
    group_scope: u32,
    /// Gated pads: output frames left until note-off (counts down on
    /// the same block base as `delay`, so it lands exactly on
    /// `off_frame`). `None` for one-shots, which ignore note-off.
    off: Option<u32>,
    /// Audio-clip voices only: output frames rendered since the clip's
    /// start — the fade-in progress counter (a chase seeds it with the
    /// mid-clip offset). Increments once per rendered frame.
    clip_pos: u64,
    /// Audio-clip fade lengths in output frames; 0 = that fade is off
    /// (pattern/preview voices always carry 0, so the checks cost
    /// two compares).
    fade_in: u32,
    fade_out: u32,
    /// The curve the fades follow.
    fade_curve: FadeCurve,
    /// The mixer bus this voice renders into — a track-bus index into
    /// [`Mixer::buses`] for compiled events. [`DIRECT_BUS`] bypasses
    /// the strip graph (metronome clicks).
    bus: u32,
    /// Monotonically increasing trigger stamp; lowest is stolen first.
    seq: u64,
}

impl Voice {
    /// Begin the release stage from the current envelope level, fading
    /// to 0 over `frames` (`>= 1`) then going inactive.
    fn begin_release(&mut self, frames: u32) {
        self.stage = Stage::Release;
        self.release_from = self.env_level;
        self.release_total = frames.max(1);
        self.env_pos = 0;
    }

    /// Current envelope level; advances the stage machine by one output
    /// frame. Called once per sounding frame — allocation-free, branchy
    /// but trivial.
    fn envelope(&mut self) -> f32 {
        let level = match self.stage {
            Stage::Attack => (self.env_pos as f32 + 1.0) / self.attack.max(1) as f32,
            Stage::Decay => {
                let t = (self.env_pos as f32 / self.decay.max(1) as f32).min(1.0);
                1.0 + (self.sustain - 1.0) * t
            }
            Stage::Sustain => self.sustain,
            Stage::Release => {
                let t = (self.env_pos as f32 / self.release_total.max(1) as f32).min(1.0);
                self.release_from * (1.0 - t)
            }
        };
        self.env_level = level;
        self.env_pos += 1;
        match self.stage {
            Stage::Attack if self.env_pos >= self.attack => {
                self.stage = if self.decay > 0 {
                    Stage::Decay
                } else {
                    Stage::Sustain
                };
                self.env_pos = 0;
            }
            Stage::Decay if self.env_pos >= self.decay => {
                self.stage = Stage::Sustain;
                self.env_pos = 0;
            }
            Stage::Release if self.env_pos >= self.release_total => {
                self.active = false;
            }
            _ => {}
        }
        level
    }

    /// Render one output frame of this voice — sample fetch, envelope,
    /// tail fade and clip fades — returning the stereo contribution
    /// (`gain_l`/`gain_r` already applied). Advances all per-frame
    /// state (`delay`, `off`, `pos`, `clip_pos`, the envelope stages);
    /// the caller keeps calling until `active` clears. Identical math
    /// to the pre-mixer per-frame loop — just relocated so a voice can
    /// sum into its own bus.
    fn render_frame(&mut self) -> (f32, f32) {
        // Gated note-off: `off` counts down on the same base as
        // `delay`, so it fires exactly on `off_frame`. One-shots have
        // `off: None` — they ignore note-off entirely.
        if self.off == Some(0) {
            self.off = None;
            if self.stage != Stage::Release {
                // A clip with a real fade-out is already at gain 0
                // here — the fade ended on the last frame before
                // `off_frame`, so entering Release would reopen the
                // envelope at full level and click. Without one, the
                // release IS the anti-click fade (MIN_FADE).
                if self.fade_out > 0 {
                    self.active = false;
                    return (0.0, 0.0);
                }
                let release = self.release;
                self.begin_release(release);
            }
        } else if let Some(off) = &mut self.off {
            *off -= 1;
        }
        if self.delay > 0 {
            self.delay -= 1;
            return (0.0, 0.0);
        }
        let i = self.pos as usize;
        if i >= self.end as usize {
            self.active = false;
            return (0.0, 0.0);
        }
        let env = self.envelope();
        let Some(buffer) = self.buffer.as_ref() else {
            self.active = false;
            return (0.0, 0.0);
        };
        let frac = self.pos - i as f32;
        // Linear interpolation; at rate 1 pos is integral so the fast
        // path reads the buffer verbatim.
        let s = if frac == 0.0 {
            buffer[i]
        } else {
            let next = if i + 1 < self.end as usize {
                buffer[i + 1]
            } else {
                0.0
            };
            buffer[i] + (next - buffer[i]) * frac
        };
        // `tail` fades the last frames before a trimmed end so the
        // stop never clicks; 0 (natural end) → gain 1.
        let tail = if self.tail > 0 {
            ((self.end as f32 - self.pos) / self.tail as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut g = env * tail;
        // Audio-clip fades: the fade-in runs from the clip start
        // (`clip_pos`), the fade-out lands on the last rendered frame —
        // `off` counts the frames left before `off_frame`, so it ends
        // the fade exactly at the (possibly loop-capped) clip end.
        if self.fade_in > 0 && self.clip_pos < u64::from(self.fade_in) {
            g *= self
                .fade_curve
                .gain(self.clip_pos as f32 / self.fade_in as f32);
        }
        if self.fade_out > 0 {
            if let Some(off) = self.off {
                if off < self.fade_out {
                    g *= self.fade_curve.gain(off as f32 / self.fade_out as f32);
                }
            }
        }
        let s = s * g;
        self.pos += self.rate;
        self.clip_pos += 1;
        (s * self.gain_l, s * self.gain_r)
    }
}

/// Everything [`Engine::trigger`] needs to start a voice. Built on the
/// scheduling path — `Event` fields copy straight across — so `trigger`
/// itself stays a handful of scalar stores.
#[derive(Debug, Clone)]
struct VoiceSpec {
    delay: u32,
    gain_l: f32,
    gain_r: f32,
    rate: f32,
    start: u32,
    end: u32,
    attack: u32,
    decay: u32,
    sustain: f32,
    release: u32,
    choke: u8,
    group_scope: u32,
    off: Option<u32>,
    /// Output frames into the clip at the first rendered frame — 0 for
    /// a scheduled event (the delay positions it at the clip start),
    /// the mid-clip offset for a chase. Pattern/preview voices carry 0.
    clip_pos: u64,
    /// Audio-clip fade lengths in output frames; 0 = off.
    fade_in: u32,
    fade_out: u32,
    fade_curve: FadeCurve,
    /// Mixer destination: the event's track-bus index, or
    /// [`DIRECT_BUS`] for graph-bypassing signals (metronome, previews).
    bus: u32,
}

impl VoiceSpec {
    /// A pad event `delay` frames into the current block.
    fn event(event: &Event, delay: u32) -> Self {
        Self {
            delay,
            gain_l: event.gain * event.pan_l,
            gain_r: event.gain * event.pan_r,
            rate: event.rate,
            start: event.start,
            end: event.end,
            attack: event.attack,
            decay: event.decay,
            sustain: event.sustain,
            release: event.release,
            choke: event.choke,
            group_scope: event.group_scope,
            // `off` counts down from the block start like `delay`, so it
            // adds the event's in-block offset: it reaches 0 exactly on
            // `off_frame`'s output frame.
            off: event.off_frame.map(|o| {
                o.saturating_sub(event.frame)
                    .saturating_add(u64::from(delay))
                    .min(u64::from(u32::MAX)) as u32
            }),
            clip_pos: 0,
            fade_in: event.fade_in,
            fade_out: event.fade_out,
            fade_curve: event.fade_curve,
            bus: event.bus,
        }
    }

    /// A plain one-shot (metronome click): full buffer, flat envelope,
    /// center pan, no choke, ignores note-off — and [`DIRECT_BUS`], so
    /// the click lands straight in the output even with master muted.
    fn oneshot(gain: f32, delay: u32, buf_len: u32) -> Self {
        Self {
            delay,
            gain_l: gain,
            gain_r: gain,
            rate: 1.0,
            start: 0,
            end: buf_len,
            attack: 0,
            decay: 0,
            sustain: 1.0,
            release: 0,
            choke: 0,
            group_scope: 0,
            off: None,
            clip_pos: 0,
            fade_in: 0,
            fade_out: 0,
            fade_curve: FadeCurve::Linear,
            bus: DIRECT_BUS,
        }
    }
}

/// A project swap queued to land on a quantized boundary (C-126):
/// the engine flips inside `process` the moment the playhead reaches
/// `frame` — measured in the CURRENT project's frame units — or on
/// the loop start when the loop wraps first. While it is pending,
/// [`Engine::set_project`] updates the content but keeps `frame`: an
/// unrelated edit during the wait must not make the flip land early.
struct PendingSwap {
    project: Arc<EngineProject>,
    /// Mixer scratch preallocated off the audio thread for `project`'s
    /// strip graph — adopted into `mixer_scratch` when the swap lands.
    scratch: Vec<f32>,
    /// Per-slot FX state preallocated off the audio thread for
    /// `project`'s insert graph — adopted into `fx_states` (carrying
    /// over slots that kept their effect id + kind) when the swap
    /// lands.
    fx: FxStates,
    /// The project's mutable strip-graph copy (automation's write
    /// target), cloned off the audio thread like `scratch`/`fx`.
    live: LiveGraph,
    frame: u64,
}

/// The audio thread's mutable copy of everything automation writes:
/// the whole strip graph (`project.mixer` cloned — lane-evaluated
/// fader/pan/send values land in its `gain*`/`prev_gain*` fields and
/// effect params in `FxSlot.params`) plus the synth patches
/// instrument-param lanes retarget.
///
/// Cloning is a deep allocation, so a `LiveGraph` is built on the
/// control side and shipped with every project swap — exactly like
/// the mixer scratch and [`FxStates`]; the displaced copy leaves
/// through [`Engine::take_retired_live`].
///
/// Automation only ever applies while the transport rolls: lanes are
/// evaluated per sub-chunk inside [`Engine::process`]'s playing
/// branch. Stopped, the live copy keeps its last (or compiled static)
/// values but nothing is audible — `stop` kills every voice and
/// previews bypass the graph — so the compiled statics effectively
/// apply; the first rolling sub-chunk re-evaluates from position
/// anyway.
#[derive(Debug, Default)]
pub struct LiveGraph {
    /// The strip graph automation writes into — bus order identical
    /// to [`Mixer`]'s. `run_mixer` reads this, never the shared
    /// `Arc<EngineProject>` copy.
    pub mixer: Mixer,
    /// Synth patches instrument-param lanes retarget — same index
    /// space as `EngineProject::synth_patches`; `schedule_synth_events`
    /// triggers voices from this copy so a patch-param lane reaches
    /// new notes too.
    pub patches: Vec<SynthPatch>,
}

impl LiveGraph {
    /// The mutable copy of `project`'s automatable graph — a deep
    /// clone; call control-side (it rides the swap bundle), never
    /// inside `process`.
    pub fn for_project(project: &EngineProject) -> Self {
        Self {
            mixer: project.mixer.clone(),
            patches: project.synth_patches.clone(),
        }
    }

    /// `true` when nothing heap-backed is held — a default/empty
    /// graph drops without touching an allocation, so it needs no
    /// retire-ring round-trip.
    fn is_empty(&self) -> bool {
        self.mixer.buses.is_empty() && self.patches.is_empty()
    }
}

/// Most plugin notes one block queues, over all plugin instruments.
const PLUGIN_BLOCK_NOTES: usize = 1024;
/// Most notes one plugin instrument receives per mix sub-chunk.
const PLUGIN_CHUNK_NOTES: usize = 128;

/// Segment-map capacity: `(output offset, timeline frame)` pairs
/// recorded per `process` block. 32 covers a block wrapping ~30
/// loops or holding several mid-block swaps; a pathological block
/// with more (a sub-block-length loop) just degrades the tail's lane
/// evaluation to a linear extrapolation — never a panic.
const SEG_MAP_CAP: usize = 32;

/// One recorded mapping point: output offset `out` of this block
/// corresponds to timeline frame `pos`.
#[derive(Debug, Default, Clone, Copy)]
struct Seg {
    out: u64,
    pos: u64,
}

/// The output-offset → timeline-frame map `process` records while
/// scheduling (a fixed array — the audio thread never allocates).
/// Automation uses it to evaluate lanes at each mixer sub-chunk's
/// true timeline positions, so seeks, loop wraps and mid-block swaps
/// resolve to the correct curve point by position — never by
/// accumulating state.
#[derive(Debug, Default)]
struct SegMap {
    segs: [Seg; SEG_MAP_CAP],
    len: usize,
}

impl SegMap {
    fn push(&mut self, out: u64, pos: u64) {
        if self.len < SEG_MAP_CAP {
            self.segs[self.len] = Seg { out, pos };
            self.len += 1;
        }
    }

    /// The timeline frame output offset `out` falls on: the last
    /// recorded segment at or before it plus the covered distance —
    /// a tail beyond the recorded map (capacity overflow) merely
    /// extrapolates the last segment.
    fn timeline(&self, out: u64) -> u64 {
        let mut pos = 0;
        for s in &self.segs[..self.len] {
            if s.out > out {
                break;
            }
            pos = s.pos + (out - s.out);
        }
        pos
    }
}

/// Plays one `EngineProject` into interleaved stereo f32, block by block.
///
/// Single-threaded by contract: `set_project`/`set_playhead` are plain
/// setters meant to run on the same thread as `process`. Live output
/// serializes them onto the audio thread through
/// [`AudioRenderer`](crate::AudioRenderer)'s lock-free control ring —
/// hosts never call these from the UI thread.
pub struct Engine {
    /// Output sample rate — informational today; scheduling uses
    /// `EngineProject::samples_per_tick` and buffers play at native rate.
    /// shortcut: no resampling. The kit is 48 kHz; when `sample_rate` differs
    /// the buffers still play 1:1 (pitch/tempo shift). Add `rubato`
    /// resampling when non-48 kHz output must be sample-correct (C-37).
    sample_rate: u32,
    project: Option<Arc<EngineProject>>,
    playing: bool,
    /// Absolute playhead position in output frames — the single source of
    /// truth for scheduling (advances by exactly `out.len()/2` per block).
    playhead_frame: u64,
    /// Last tick passed to `set_playhead`; the position only while no
    /// project is loaded (with a project, ticks derive from the frame).
    playhead_tick: u64,
    /// Next event index to consider in `project.events` (sorted by frame).
    /// Maintained incrementally; re-seeded by binary search only in
    /// `set_playhead`/`set_project`.
    cursor: usize,
    /// Same as `cursor`, for `project.synth_events`.
    synth_cursor: usize,
    resynth_cursor: usize,
    /// Same as `cursor`, for `project.plugin_events`.
    plugin_cursor: usize,
    /// This block's `(bus, note)` pairs for plugin instruments —
    /// preallocated, offsets in output frames.
    // Own the gesture in this preallocated heap queue: a project can swap mid-block.
    plugin_notes: Vec<(u32, PluginNote<'static>, Option<Gestures>)>,
    /// Set by stop/seek: the next chunk silences plugin instruments.
    plugin_panic: bool,
    /// Same as `cursor`, for `project.audio_events`.
    audio_cursor: usize,
    voices: [Voice; MAX_VOICES],
    /// The synth voice pool (`Instrument::Synth` tracks): fixed-size,
    /// POD voices — a steal or kill never frees anything.
    synth: SynthPool,
    /// Polyphonic additive + band-noise resynth voice pool (`Instrument::Resynth`).
    resynth: crate::resynth::ResynthPool,
    /// Preview voices (sample browser, key audition): a dedicated pool
    /// rendered even while stopped, never touched by transport
    /// commands — `stop`/`set_playhead` don't cut a sounding preview.
    preview_voices: [Voice; PREVIEW_VOICES],
    /// Next trigger stamp.
    seq: u64,
    /// Choke fade length in frames (5 ms at the output rate, ≥ 1) —
    /// long enough to kill a voice without a click, short enough to
    /// feel like a cut.
    choke_frames: u32,
    /// Quantized swap waiting on its boundary, if any.
    pending_swap: Option<PendingSwap>,
    /// A project retired by a swap inside `process` — parked here for
    /// the caller's return ring (deallocation must not happen on the
    /// audio thread). Drained via [`Engine::take_retired`]; a second
    /// retire before the drain leaks instead of freeing.
    retired: Option<Arc<EngineProject>>,
    /// Buffers voice slots gave up this block (`trigger`/
    /// `trigger_audio` overwriting a slot that still held an `Arc`) —
    /// parked for the caller's return ring, like [`Self::retired`],
    /// because the evicting decode cache can make any of them the
    /// last ref. Drained via [`Engine::take_retired_buffer`]; overflow
    /// leaks instead of freeing on the audio thread.
    retired_buffers: [Option<Arc<[f32]>>; RETIRED_BUFFER_CAP],
    /// Live prefix length of [`Self::retired_buffers`].
    retired_buffers_len: usize,
    /// Per-bus stereo scratch for the mixer graph, sized
    /// `project.mixer.scratch_len()` (= buses × [`MIX_CHUNK_FRAMES`] ×
    /// 2) — allocated off the audio thread and shipped with the
    /// project swap; `process` only slices it.
    mixer_scratch: Vec<f32>,
    /// The scratch a project swap displaced — parked for the caller's
    /// return ring, like [`Self::retired`]. Drained via
    /// [`Engine::take_retired_scratch`].
    retired_scratch: Option<Vec<f32>>,
    /// Per-slot DSP state for the sounding project's insert graph
    /// (biquad states, the limiter's gain envelope) —
    /// built off the audio thread and shipped with the project swap
    /// like the scratch; [`crate::fx::FxStates::carry_from`] keeps the
    /// state of slots that survive the swap with the same effect id +
    /// kind.
    fx_states: FxStates,
    /// The mutable copy of the sounding project's strip graph +
    /// synth patches automation writes into every playing sub-chunk
    /// (`run_mixer` reads `live.mixer`, `schedule_synth_events`
    /// triggers from `live.patches`). Shipped with each swap like
    /// the scratch — the `Arc`'d project stays pristine.
    live: LiveGraph,
    /// The live graph a project swap displaced — parked for the
    /// caller's return ring, like [`Self::retired_fx`]. Drained via
    /// [`Engine::take_retired_live`].
    retired_live: Option<LiveGraph>,
    /// This block's output-offset → timeline-frame map, recorded in
    /// the scheduling pass so the mix pass can evaluate automation
    /// lanes at true positions across seeks/wraps/swaps.
    segs: SegMap,
    /// The FX state a project swap displaced (after carry-over) —
    /// parked for the caller's return ring, like
    /// [`Self::retired_scratch`]. Drained via
    /// [`Engine::take_retired_fx`].
    retired_fx: Option<FxStates>,
    /// The lock-free per-bus peak tap [`run_mixer`] reports into once
    /// each bus's sub-chunk is final (post-insert, post-fader).
    /// Preallocated at construction and `Arc`-shared with the host's
    /// [`crate::EngineHandle`] — publishing costs two `fetch_max`es
    /// per bus per sub-chunk, nothing more.
    meters: Arc<SharedMeters>,
}

impl Engine {
    /// A stopped engine with no project, playhead at tick 0.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            project: None,
            playing: false,
            playhead_frame: 0,
            playhead_tick: 0,
            cursor: 0,
            synth_cursor: 0,
            resynth_cursor: 0,
            plugin_cursor: 0,
            plugin_notes: Vec::with_capacity(PLUGIN_BLOCK_NOTES),
            plugin_panic: false,
            audio_cursor: 0,
            voices: std::array::from_fn(|_| Voice::default()),
            synth: SynthPool::new(),
            resynth: crate::resynth::ResynthPool::new(sample_rate),
            preview_voices: std::array::from_fn(|_| Voice::default()),
            seq: 0,
            choke_frames: ((u64::from(sample_rate) * 5) / 1000).max(1) as u32,
            pending_swap: None,
            retired: None,
            retired_buffers: std::array::from_fn(|_| None),
            retired_buffers_len: 0,
            mixer_scratch: Vec::new(),
            retired_scratch: None,
            fx_states: FxStates::default(),
            retired_fx: None,
            live: LiveGraph::default(),
            retired_live: None,
            segs: SegMap::default(),
            meters: Arc::new(SharedMeters::new()),
        }
    }

    /// Swap the compiled project mid-flight. The playhead keeps its
    /// exact musical position: an identical tempo map keeps the frame
    /// verbatim; a tempo change remaps through the fractional tick
    /// (`frame / old_spt × new_spt`, rounded) — never a rounded `u64`
    /// tick, whose ±half-tick error could retrigger or skip an event.
    /// With no project loaded, the last requested tick maps through the
    /// new tempo. The event cursor re-seeks to the first event at or
    /// after the new playhead frame; anything earlier was already
    /// played. Voices keep sounding across the swap.
    ///
    /// Returns the retired project (`None` when no project was loaded).
    /// The caller — not the engine — decides where it is dropped: the
    /// audio path hands it to a return ring so the control thread frees
    /// it, keeping deallocation out of `process`.
    ///
    /// While a quantized swap is pending this only replaces the pending
    /// project — the switch frame is kept, the sounding project is not
    /// touched — and the return value is the displaced pending project.
    ///
    /// The mixer scratch and per-slot FX state are (re)allocated here
    /// — the direct-call path (offline renders, tests) may allocate;
    /// the live audio path must use
    /// [`set_project_with_scratch`](Self::set_project_with_scratch)
    /// so `process`'s callers never allocate on the audio thread.
    pub fn set_project(&mut self, project: Arc<EngineProject>) -> Option<Arc<EngineProject>> {
        let scratch = vec![0.0; project.mixer.scratch_len()];
        let fx = FxStates::for_mixer(&project.mixer, self.sample_rate);
        let live = LiveGraph::for_project(&project);
        self.set_project_with_scratch(project, scratch, fx, live)
    }

    /// Apply one runtime-only continuous-control value to the live
    /// strip graph. This is the audio-thread endpoint of `preview_param`:
    /// it never touches the immutable compiled project, allocates, or
    /// validates — the control side has already resolved ids to indices.
    ///
    /// Strip gain/pan/send values use the existing per-sample
    /// `prev_*` → target crossfade, so a fast drag cannot zipper. Effect
    /// and synth params write the same fixed-capacity live copies the
    /// automation lanes use; sounding synth voices retarget through the
    /// pool exactly like an automation lane.
    pub fn apply_live_param(&mut self, param: LiveParam) {
        match param {
            LiveParam::StripVolume { bus, value } => {
                if let Some(strip) = self.live.mixer.buses.get_mut(bus as usize) {
                    let gain = fader_gain(value);
                    strip.prev_gain = strip.gain;
                    strip.gain = gain;
                }
            }
            LiveParam::StripPan { bus, value } => {
                if let Some(strip) = self.live.mixer.buses.get_mut(bus as usize) {
                    let (gain_l, gain_r) = balance_gains(value);
                    strip.prev_gain_l = strip.gain_l;
                    strip.prev_gain_r = strip.gain_r;
                    strip.gain_l = gain_l;
                    strip.gain_r = gain_r;
                }
            }
            LiveParam::Send { bus, send, value } => {
                if let Some(s) = self
                    .live
                    .mixer
                    .buses
                    .get_mut(bus as usize)
                    .and_then(|strip| strip.sends.get_mut(send as usize))
                {
                    let gain = send_gain(value);
                    s.prev_gain = s.gain;
                    s.gain = gain;
                }
            }
            LiveParam::EffectParam {
                bus,
                slot,
                param,
                value,
            } => {
                if let Some(slot) = self
                    .live
                    .mixer
                    .buses
                    .get_mut(bus as usize)
                    .and_then(|strip| strip.fx.get_mut(slot as usize))
                {
                    if let Some(desc) = effect_params(slot.kind).get(param as usize) {
                        if let Some(v) = slot.params.get_mut(desc.id) {
                            *v = value;
                        }
                    }
                }
            }
            LiveParam::SynthParam {
                patch,
                field,
                value,
            } => {
                if let Some(p) = self.live.patches.get_mut(patch as usize) {
                    field.apply(p, value, self.sample_rate);
                }
                self.synth
                    .set_patch_param(patch, field, value, self.sample_rate);
            }
        }
    }

    /// End-of-sub-chunk housekeeping for the live graph's gain ramps. A
    /// sub-chunk's DSP uses `prev_*` → target as its per-sample ramp;
    /// once that sub-chunk has mixed, the target is the new current value.
    /// Snapping the previous fields here keeps repeated live drags short
    /// (one sub-chunk at most) instead of re-ramping from the stale value.
    fn settle_live_ramps(&mut self) {
        for strip in &mut self.live.mixer.buses {
            strip.prev_gain = strip.gain;
            strip.prev_gain_l = strip.gain_l;
            strip.prev_gain_r = strip.gain_r;
            for send in &mut strip.sends {
                send.prev_gain = send.gain;
            }
        }
    }

    /// [`set_project`](Self::set_project) with caller-supplied mixer
    /// scratch — sized `project.mixer.scratch_len()` — per-slot
    /// FX state ([`FxStates::for_mixer`]) and the project's live
    /// strip-graph copy ([`LiveGraph::for_project`]) so the swap
    /// stays allocation-free on the audio thread. A slot that kept
    /// its effect id + kind keeps its DSP state across the swap
    /// ([`FxStates::carry_from`]) — a param-only edit does not click;
    /// the displaced scratch, FX state and live graph leave through
    /// [`take_retired_scratch`](Self::take_retired_scratch) /
    /// [`take_retired_fx`](Self::take_retired_fx) /
    /// [`take_retired_live`](Self::take_retired_live) for the return
    /// ring. A short scratch (untrusted caller) is honored as-is:
    /// [`process`](Self::process) bounds-checks every bus access and
    /// drops what doesn't fit.
    pub fn set_project_with_scratch(
        &mut self,
        project: Arc<EngineProject>,
        scratch: Vec<f32>,
        fx: FxStates,
        live: LiveGraph,
    ) -> Option<Arc<EngineProject>> {
        if let Some(p) = &mut self.pending_swap {
            let old_scratch = mem::replace(&mut p.scratch, scratch);
            let mut old_fx = mem::replace(&mut p.fx, fx);
            // Carry within the pending slot: a slot the replacement
            // kept identical (effect id + kind) keeps the state the
            // displaced pending project had banked — the live slots
            // take over when the swap actually lands.
            p.fx.carry_from(&project.mixer, &p.project.mixer, &mut old_fx);
            let old_live = mem::replace(&mut p.live, live);
            let old_project = mem::replace(&mut p.project, project);
            self.retire_scratch(old_scratch);
            self.retire_fx(old_fx);
            self.retire_live(old_live);
            return Some(old_project);
        }
        self.playhead_frame = match &self.project {
            // Identical tempo map: the frame stays exactly where it is.
            Some(old) if old.samples_per_tick == project.samples_per_tick => self.playhead_frame,
            // Tempo change: preserve the fractional tick.
            Some(old) => ((self.playhead_frame as f64 / old.samples_per_tick)
                * project.samples_per_tick)
                .round() as u64,
            None => project.tick_to_frame(self.playhead_tick),
        };
        let frame = self.playhead_frame;
        let old = self.project.replace(project);
        let old_scratch = mem::replace(&mut self.mixer_scratch, scratch);
        self.retire_scratch(old_scratch);
        let mut old_fx = mem::replace(&mut self.fx_states, fx);
        if let (Some(new), Some(old_project)) = (&self.project, &old) {
            self.fx_states
                .carry_from(&new.mixer, &old_project.mixer, &mut old_fx);
        }
        self.retire_fx(old_fx);
        let old_live = mem::replace(&mut self.live, live);
        self.retire_live(old_live);
        self.seek_cursor(frame);
        // If playback is running and a track bus just became unmuted
        // (e.g. unsoloed or unmuted mid-clip) without an active audio
        // voice already running on that bus, chase its audio clips so
        // they enter immediately in sync.
        if self.playing {
            if let (Some(new_proj), Some(old_proj)) = (self.project.as_ref().map(Arc::clone), &old)
            {
                let n = new_proj.mixer.tracks.min(old_proj.mixer.tracks) as usize;
                for bus in 0..n {
                    let was_muted = old_proj.mixer.buses.get(bus).is_some_and(|b| b.mute);
                    let now_muted = new_proj.mixer.buses.get(bus).is_some_and(|b| b.mute);
                    if was_muted && !now_muted {
                        let has_voice = self.voices[KIT_VOICES..]
                            .iter()
                            .any(|v| v.active && v.bus == bus as u32);
                        if !has_voice {
                            self.chase_audio_for_bus(&new_proj, frame, 0, Some(bus as u32));
                        }
                    }
                }
            }
        }
        old
    }

    /// Queue a quantized project swap (C-126): while playing, the new
    /// project takes over on the first frame at or after the playhead
    /// whose tick is a multiple of `quantum_ticks` (bar = 3 840,
    /// beat = 960 at PPQ 960, 4/4) — or on the loop start when the
    /// loop wraps first. Inside `process` the block is split exactly
    /// there: events up to the frame come from the old project, an
    /// event exactly on it comes from the new one, and sounding
    /// voices finish untouched.
    ///
    /// Stopped (or a `quantum_ticks` boundary already reached), this
    /// is a plain [`set_project`](Self::set_project). Calling it again
    /// while a swap is pending replaces the pending project and
    /// re-targets the boundary from the current playhead; the
    /// displaced pending project is returned for the caller's return
    /// ring (`None` when nothing was pending). A pending swap never
    /// survives a transport jump: [`stop`](Self::stop) and
    /// [`set_playhead`](Self::set_playhead) apply it at once — the
    /// document already names the new variant active, and the
    /// quantize only exists to keep a continuously rolling timeline
    /// in time.
    pub fn set_project_quantized(
        &mut self,
        project: Arc<EngineProject>,
        quantum_ticks: u64,
    ) -> Option<Arc<EngineProject>> {
        let scratch = vec![0.0; project.mixer.scratch_len()];
        let fx = FxStates::for_mixer(&project.mixer, self.sample_rate);
        let live = LiveGraph::for_project(&project);
        self.set_project_quantized_with_scratch(project, scratch, fx, live, quantum_ticks)
    }

    /// [`set_project_quantized`](Self::set_project_quantized) with
    /// caller-supplied mixer scratch, FX state and live graph — the
    /// live audio path ships all three off-thread so nothing
    /// allocates inside `process`.
    pub fn set_project_quantized_with_scratch(
        &mut self,
        project: Arc<EngineProject>,
        scratch: Vec<f32>,
        fx: FxStates,
        live: LiveGraph,
        quantum_ticks: u64,
    ) -> Option<Arc<EngineProject>> {
        if !self.playing {
            // Stopped: swap immediately. A queued switch is moot — its
            // project leaves through the retire slot for the ring.
            if let Some(p) = self.pending_swap.take() {
                self.retire(p.project);
                self.retire_scratch(p.scratch);
                self.retire_fx(p.fx);
                self.retire_live(p.live);
            }
            return self.set_project_with_scratch(project, scratch, fx, live);
        }
        let frame = self.quantum_frame(quantum_ticks);
        match self.pending_swap.replace(PendingSwap {
            project,
            scratch,
            fx,
            live,
            frame,
        }) {
            Some(p) => {
                self.retire_scratch(p.scratch);
                self.retire_fx(p.fx);
                self.retire_live(p.live);
                Some(p.project)
            }
            None => None,
        }
    }

    /// The timeline frame — in the sounding project's frame units — at
    /// which the pending quantized swap lands (`None` when no swap is
    /// queued). Diagnostic/test surface.
    pub fn pending_switch_frame(&self) -> Option<u64> {
        self.pending_swap.as_ref().map(|p| p.frame)
    }

    /// The timeline TICK the pending quantized swap lands on, in the
    /// sounding project's tick units (`None` when no swap is queued):
    /// `frame` rounded to the nearest tick — or the loop start's tick
    /// when the loop wraps first (the flip then lands there, per the
    /// wrap branch in [`process`](Self::process)). The host publishes
    /// this once per rendered block next to the playhead, so a read
    /// can lag one block behind the queue/land.
    pub fn pending_switch_tick(&self) -> Option<u64> {
        let p = self.pending_swap.as_ref()?;
        let project = self.project.as_ref()?;
        if let Some(l) = project.loop_region {
            if self.playhead_frame < l.end && p.frame >= l.end {
                return Some(project.frame_to_tick(l.start));
            }
        }
        Some(project.frame_to_tick(p.frame))
    }

    /// Take the project a swap inside `process` retired, so the caller
    /// can send it home through the return ring. Drained once per
    /// `process` call by the live audio path.
    pub fn take_retired(&mut self) -> Option<Arc<EngineProject>> {
        self.retired.take()
    }

    /// Take the mixer scratch a swap displaced, so the caller can send
    /// it home through the return ring — same drain discipline as
    /// [`take_retired`](Self::take_retired).
    pub fn take_retired_scratch(&mut self) -> Option<Vec<f32>> {
        self.retired_scratch.take()
    }

    /// Take the leftover FX state a swap displaced (after
    /// [`FxStates::carry_from`] adopted the surviving slots), so the
    /// caller can send it home through the return ring — same drain
    /// discipline as [`take_retired_scratch`](Self::take_retired_scratch).
    pub fn take_retired_fx(&mut self) -> Option<FxStates> {
        self.retired_fx.take()
    }

    /// Take the live strip-graph copy a swap displaced, so the
    /// caller can send it home through the return ring — same drain
    /// discipline as [`take_retired_fx`](Self::take_retired_fx).
    pub fn take_retired_live(&mut self) -> Option<LiveGraph> {
        self.retired_live.take()
    }

    /// Take one buffer a voice slot gave up, so the caller can send
    /// it home through the return ring — the audio thread hands these
    /// out because a displaced `Arc` may be the last ref (the
    /// Dispatcher's decode cache evicts buffers a swapped-in project
    /// no longer uses). Drained once per `process` call by the live
    /// audio path; `None` when the park is empty.
    pub fn take_retired_buffer(&mut self) -> Option<Arc<[f32]>> {
        if self.retired_buffers_len == 0 {
            return None;
        }
        self.retired_buffers_len -= 1;
        self.retired_buffers[self.retired_buffers_len].take()
    }

    /// First frame at or after the playhead whose tick is a multiple
    /// of `quantum_ticks`, in the sounding project's frame units. The
    /// epsilon (a millionth of a tick, far under a frame) keeps a
    /// playhead sitting numerically a hair over a boundary on that
    /// boundary — the swap then lands on the next block instead of
    /// waiting a whole extra quantum.
    fn quantum_frame(&self, quantum_ticks: u64) -> u64 {
        let Some(project) = &self.project else {
            return self.playhead_frame;
        };
        if quantum_ticks == 0 {
            return self.playhead_frame;
        }
        let tick = self.playhead_frame as f64 / project.samples_per_tick;
        let next = ((tick - 1e-6) / quantum_ticks as f64).ceil().max(0.0) as u64 * quantum_ticks;
        project.tick_to_frame(next).max(self.playhead_frame)
    }

    /// Flip to the pending project at timeline position `pos` (in the
    /// old project's frame units): [`set_project`](Self::set_project)
    /// remaps the playhead through a tempo change and re-seeks the
    /// event cursor; the retired project parks in `retired` for the
    /// return ring.
    fn apply_pending(&mut self, pos: u64) {
        let Some(p) = self.pending_swap.take() else {
            return;
        };
        self.playhead_frame = pos;
        if let Some(old) = self.set_project_with_scratch(p.project, p.scratch, p.fx, p.live) {
            self.retire(old);
        }
    }

    /// Park a swapped-out `Arc` for [`take_retired`](Self::take_retired).
    /// If the slot is still occupied (the caller skipped a drain) the
    /// newcomer leaks — bounded, and better than freeing on the audio
    /// thread.
    fn retire(&mut self, project: Arc<EngineProject>) {
        match self.retired {
            None => self.retired = Some(project),
            Some(_) => mem::forget(project),
        }
    }

    /// Park a buffer a voice slot gave up for
    /// [`take_retired_buffer`](Self::take_retired_buffer) — same
    /// leak-instead-of-free policy as [`retire`](Self::retire) when the
    /// park is full (the caller skipped drains or a block stole every
    /// slot more than once).
    fn retire_buffer(&mut self, buffer: Arc<[f32]>) {
        if self.retired_buffers_len < RETIRED_BUFFER_CAP {
            self.retired_buffers[self.retired_buffers_len] = Some(buffer);
            self.retired_buffers_len += 1;
        } else {
            mem::forget(buffer);
        }
    }

    /// Park displaced mixer scratch for
    /// [`take_retired_scratch`](Self::take_retired_scratch) — same
    /// leak-instead-of-free policy as [`retire`](Self::retire). A
    /// capacity-0 `Vec` owns no heap block, so dropping it right here
    /// costs nothing and skips the ring round-trip.
    fn retire_scratch(&mut self, scratch: Vec<f32>) {
        if scratch.capacity() == 0 {
            return;
        }
        match self.retired_scratch {
            None => self.retired_scratch = Some(scratch),
            Some(_) => mem::forget(scratch),
        }
    }

    /// Park displaced FX state for
    /// [`take_retired_fx`](Self::take_retired_fx) — same
    /// leak-instead-of-free policy as
    /// [`retire_scratch`](Self::retire_scratch). An empty
    /// [`FxStates`] owns no heap block, so it drops right here.
    fn retire_fx(&mut self, fx: FxStates) {
        if fx.buses.is_empty() {
            return;
        }
        match self.retired_fx {
            None => self.retired_fx = Some(fx),
            Some(_) => mem::forget(fx),
        }
    }

    /// Park a displaced live graph for
    /// [`take_retired_live`](Self::take_retired_live) — same
    /// leak-instead-of-free policy as [`retire_fx`](Self::retire_fx);
    /// an empty [`LiveGraph`] owns no heap block and drops right here.
    fn retire_live(&mut self, live: LiveGraph) {
        if live.is_empty() {
            return;
        }
        match self.retired_live {
            None => self.retired_live = Some(live),
            Some(_) => mem::forget(live),
        }
    }

    /// Start playback at the current playhead. A stopped→playing edge
    /// chases audio clips spanning the playhead (starting stopped
    /// mid-clip sounds it from the matching source position, not the
    /// next event).
    pub fn play(&mut self) {
        if !self.playing {
            self.playing = true;
            if let Some(project) = self.project.as_ref().map(Arc::clone) {
                let pos = self.playhead_frame;
                self.chase_audio(&project, pos, 0);
            }
        }
    }

    /// Stop playback and silence all voices. The playhead stays put;
    /// `play` resumes from here. A pending quantized swap applies
    /// first, at the current position: the document already names the
    /// new alternative active, so a stopped engine must not keep the
    /// old one armed for the next `play`.
    pub fn stop(&mut self) {
        self.apply_pending(self.playhead_frame);
        self.playing = false;
        self.kill_voices();
    }

    /// Move the playhead to `tick` (PPQ 960). Voices are killed — a locate
    /// flushes sounding one-shots like a DAW transport seek. While
    /// playing, an audio clip the new position lands inside restarts
    /// mid-source (chase); while stopped nothing is armed — `play`
    /// chases then.
    ///
    /// A pending quantized swap applies first: quantize only matters
    /// while the timeline runs continuously, so the seek computes
    /// frames under the NEW project's tempo map and never hears the
    /// stale variant after a jump.
    pub fn set_playhead(&mut self, tick: u64) {
        self.apply_pending(self.playhead_frame);
        self.playhead_tick = tick;
        if let Some(project) = &self.project {
            self.playhead_frame = project.tick_to_frame(tick);
            self.seek_cursor(self.playhead_frame);
        }
        self.kill_voices();
        if self.playing {
            if let Some(project) = self.project.as_ref().map(Arc::clone) {
                let pos = self.playhead_frame;
                self.chase_audio(&project, pos, 0);
            }
        }
    }

    /// Current playhead position in ticks (PPQ 960).
    pub fn playhead_ticks(&self) -> u64 {
        match &self.project {
            Some(project) => project.frame_to_tick(self.playhead_frame),
            None => self.playhead_tick,
        }
    }

    /// Whether the transport is rolling.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The per-bus peak tap this engine reports into — `Arc`-clonable
    /// so a host channel can keep the control half. The tap survives
    /// project swaps: a bus index always means "the strip at that
    /// position in the CURRENT mixer's order", and the control side
    /// maps indices to ids.
    pub fn meters(&self) -> Arc<SharedMeters> {
        Arc::clone(&self.meters)
    }

    /// Drain the meter tap: `out` is refilled with the linear stereo
    /// peak of each of the first `n` buses — the highest |sample| the
    /// strip produced since the last take ("peak since last read"),
    /// silence reading `(0.0, 0.0)`. `n` is the caller's bus count
    /// (tracks + returns + master, [`Mixer::buses`] order).
    /// Control-thread work — it allocates `out`'s storage.
    pub fn take_meters(&self, n: usize, out: &mut Vec<(f32, f32)>) {
        self.meters.take(n, out)
    }

    /// Output sample rate passed to [`Engine::new`].
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The stereo gain input monitoring adds, summed over the sounding
    /// project's monitored audio tracks (`arm && monitor` in the
    /// document; mute/solo were already applied at compile time — see
    /// [`EngineProject::monitors`]). `None` when nothing is monitored
    /// or no project is loaded. The host reads it once per chunk and
    /// mixes the live input through it; the fold is trivial work on a
    /// tiny list and allocates nothing.
    pub fn monitor_gain(&self) -> Option<(f32, f32)> {
        let project = self.project.as_ref()?;
        if project.monitors.is_empty() {
            return None;
        }
        let (mut l, mut r) = (0.0f32, 0.0f32);
        for m in &project.monitors {
            l += m.gain_l;
            r += m.gain_r;
        }
        Some((l, r))
    }

    /// Render one block into `out` (interleaved stereo f32,
    /// `out.len() = frames * 2`). Always fills `out` completely: silence
    /// when stopped or when no project is loaded.
    ///
    /// With a loop set, the block is split at the wrap point: the
    /// segment up to `loop.end` is scheduled, the playhead jumps back to
    /// `loop.start`, the event cursor is repositioned by binary search,
    /// and filling continues — a block may wrap several times when the
    /// loop is shorter than the block. Voices already sounding ring out
    /// across the wrap untouched. DAW convention: a playhead that starts
    /// at or after `loop.end` never wraps; playback continues past the
    /// loop.
    ///
    /// Allocation-free: the event cursor advances monotonically over the
    /// pre-sorted events (re-seeded by binary search on each wrap),
    /// metronome beats are computed on the fly, voices are a fixed pool,
    /// and buffers are read through the project's table — nothing
    /// allocates, locks, or logs.
    pub fn process(&mut self, out: &mut [f32]) {
        self.process_inner(out, None);
    }

    /// Offline-only variant of [`Self::process`] that also records each
    /// bus's post-fader stereo output and the pre-master-FX stereo sum
    /// into `tap` in the same single render pass. Never used on the live
    /// audio thread.
    pub fn process_with_tap(&mut self, out: &mut [f32], tap: &mut StemTap<'_>) {
        self.process_inner(out, Some(tap));
    }

    fn process_inner(&mut self, out: &mut [f32], mut tap: Option<&mut StemTap<'_>>) {
        out.fill(0.0);
        let frames = out.len() / 2;
        if frames == 0 {
            return;
        }
        self.segs.len = 0;
        self.plugin_notes.clear();
        if self.playing {
            if let Some(project) = self.project.as_ref().map(Arc::clone) {
                // `project` tracks the sounding snapshot — a pending
                // quantized swap replaces it mid-block.
                let mut project = project;
                // Schedule everything that starts within this block.
                // `pos` is the timeline frame of the next unwritten
                // output frame; `written` counts output frames already
                // scheduled.
                let mut pos = self.playhead_frame;
                let mut written = 0u64;
                while written < frames as u64 {
                    // The playhead stands at/past a pending switch
                    // frame: flip before scheduling anything more —
                    // an event exactly on the frame comes from the
                    // NEW project.
                    if self.pending_swap.as_ref().is_some_and(|p| pos >= p.frame) {
                        self.apply_pending(pos);
                        if let Some(p) = self.project.as_ref().map(Arc::clone) {
                            project = p;
                        }
                        // `apply_pending` remapped the playhead into
                        // the new project's frame units (tempo change).
                        pos = self.playhead_frame;
                        continue;
                    }
                    // Record this segment's output→timeline mapping so
                    // the mix pass can evaluate automation lanes at
                    // true positions — a wrap or swap above restarted
                    // `pos`, and this entry is what makes that jump
                    // visible downstream.
                    self.segs.push(written, pos);
                    let remaining = frames as u64 - written;
                    // A playhead below the wrap point caps the segment
                    // at `loop.end`; `pos >= end` never caps (the
                    // play-on-past convention above). A pending switch
                    // caps it at its frame too — whichever comes first
                    // splits the block there.
                    let mut seg_end = match project.loop_region {
                        Some(l) if pos < l.end => (pos + remaining).min(l.end),
                        _ => pos + remaining,
                    };
                    if let Some(p) = &self.pending_swap {
                        seg_end = seg_end.min(p.frame);
                    }
                    self.schedule_events(&project, pos, seg_end, written);
                    self.schedule_synth_events(&project, pos, seg_end, written);
                    self.schedule_resynth_events(&project, pos, seg_end, written);
                    self.schedule_plugin_events(&project, pos, seg_end, written);
                    self.schedule_audio_events(&project, pos, seg_end, written);
                    if project.metronome_enabled {
                        self.schedule_clicks(&project, pos, seg_end, written);
                    }
                    written += seg_end - pos;
                    if let Some(l) = project.loop_region {
                        if seg_end == l.end {
                            if self.pending_swap.is_some() {
                                // The loop wraps before the switch
                                // frame: the flip lands on the loop
                                // start, on the NEW project's own
                                // mapping of `l.start`.
                                self.apply_pending(l.start);
                                if let Some(p) = self.project.as_ref().map(Arc::clone) {
                                    project = p;
                                }
                                pos = self.playhead_frame;
                                self.chase_audio(&project, pos, written as u32);
                            } else {
                                pos = l.start;
                                self.seek_cursor(l.start);
                                // A clip spanning the wrap keeps playing
                                // across it — the chase starts it
                                // mid-source at the loop start.
                                self.chase_audio(&project, l.start, written as u32);
                            }
                            continue;
                        }
                    }
                    pos = seg_end;
                }
                self.playhead_frame = pos;
                self.playhead_tick = project.frame_to_tick(pos);
            }
        }

        // Mix transport and preview voices through the strip graph in
        // sub-chunks of at most MIX_CHUNK_FRAMES so the bus scratch is
        // a fixed size no matter how large `out` is. Voices tagged
        // DIRECT_BUS — metronome clicks, previews (input monitoring is
        // summed by the host one layer up) — bypass the graph and land
        // straight in `out`, so a muted master never kills the click.
        // Each sub-chunk's timeline bounds come from the recorded
        // segment map — automation lanes evaluate there, so a wrap
        // or seek resolves by position, never by accumulation.
        let mut done = 0usize;
        while done < frames {
            let n = (frames - done).min(MIX_CHUNK_FRAMES);
            let tl0 = self.segs.timeline(done as u64);
            let tl1 = self.segs.timeline((done + n) as u64);
            self.mix_chunk(
                &mut out[done * 2..(done + n) * 2],
                n,
                done,
                tl0,
                tl1,
                tap.as_deref_mut(),
            );
            self.settle_live_ramps();
            done += n;
        }
    }

    /// Evaluate every automation lane at this sub-chunk's timeline
    /// bounds `[f0, f1)` (absolute output frames of the sounding
    /// project — already past the segment map, so a loop wrap or a
    /// `set_playhead` jump resolves to the right curve point by
    /// position) and write the result into the live strip graph:
    /// `prev_*` gets the value at `f0`, the `gain*` targets and
    /// `Send.gain` the value at `f1` — `run_bus` then slides
    /// `prev_*` → target per sample, a piecewise-linear ramp at
    /// sub-chunk granularity (≤ ~85 ms at 48 kHz, ~10 ms at a
    /// 512-frame callback) with no zipper and no added smoothing
    /// state; a jump simply evals the new position and snaps.
    /// Effect params are written per sub-chunk (`BTreeMap::get_mut`
    /// — never allocates; the compile-filled defaults guarantee the
    /// key exists) — the DSP's own retarget smoothing (the EQ's ~2 ms
    /// coefficient ease) covers the step. Synth patch params write
    /// the live patch copy AND the pool's sounding voices.
    ///
    /// Only called while playing — stopped, the strips keep their
    /// last (or static) values, which is unobservable: `stop` killed
    /// every voice and previews bypass the graph, so the compiled
    /// statics effectively apply (see [`LiveGraph`]).
    fn apply_lanes(&mut self, f0: u64, f1: u64) {
        let sample_rate = self.sample_rate;
        let Self { live, synth, .. } = self;
        for strip in &mut live.mixer.buses {
            if strip.lanes.is_empty() {
                continue;
            }
            for li in 0..strip.lanes.len() {
                let (target, v0, v1) = {
                    let lane = &strip.lanes[li];
                    (lane.target, lane.eval(f0), lane.eval(f1))
                };
                match target {
                    AutoTarget::Volume => {
                        strip.prev_gain = fader_gain(v0);
                        strip.gain = fader_gain(v1);
                    }
                    AutoTarget::Pan => {
                        (strip.prev_gain_l, strip.prev_gain_r) = balance_gains(v0);
                        (strip.gain_l, strip.gain_r) = balance_gains(v1);
                    }
                    AutoTarget::Send { send } => {
                        if let Some(s) = strip.sends.get_mut(send as usize) {
                            s.prev_gain = send_gain(v0);
                            s.gain = send_gain(v1);
                        }
                    }
                    AutoTarget::FxParam { slot, param } => {
                        // Untrusted indices (a hand-built project) —
                        // every access stays bounds-checked, never a
                        // panic; a missing key simply writes nothing.
                        if let Some(slot) = strip.fx.get_mut(slot as usize) {
                            if let Some(desc) = effect_params(slot.kind).get(param as usize) {
                                if let Some(v) = slot.params.get_mut(desc.id) {
                                    *v = v1;
                                }
                            }
                        }
                    }
                    AutoTarget::SynthParam { patch, field } => {
                        if let Some(p) = live.patches.get_mut(patch as usize) {
                            field.apply(p, v1, sample_rate);
                        }
                        synth.set_patch_param(patch, field, v1, sample_rate);
                    }
                }
            }
        }
    }

    /// Mix `frames` frames of every sounding voice into `out` through
    /// the compiled strip graph. Each voice's `bus` tag selects its
    /// destination: a bus slice inside `mixer_scratch` for track
    /// buses, `out` itself for [`DIRECT_BUS`]. An out-of-range tag
    /// (untrusted — a hand-built project, or a voice surviving a swap
    /// into a smaller graph) renders into silence, never panics and
    /// never leaks into master. `tl0`/`tl1` are this sub-chunk's
    /// timeline bounds for [`Self::apply_lanes`].
    fn mix_chunk(
        &mut self,
        out: &mut [f32],
        frames: usize,
        done: usize,
        tl0: u64,
        tl1: u64,
        tap: Option<&mut StemTap<'_>>,
    ) {
        if self.playing {
            self.apply_lanes(tl0, tl1);
        }
        let stride = frames * 2;
        let n_buses = match &self.project {
            Some(p) => p.mixer.buses.len().min(self.mixer_scratch.len() / stride),
            None => 0,
        };
        let scratch = &mut self.mixer_scratch[..n_buses * stride];
        scratch.fill(0.0);
        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }
            if voice.bus == DIRECT_BUS {
                for stereo in out.chunks_exact_mut(2) {
                    let (l, r) = voice.render_frame();
                    stereo[0] += l;
                    stereo[1] += r;
                }
                continue;
            }
            let base = voice.bus as usize * stride;
            if base + stride > scratch.len() {
                for _ in 0..frames {
                    voice.render_frame();
                }
                continue;
            }
            for stereo in scratch[base..base + stride].chunks_exact_mut(2) {
                let (l, r) = voice.render_frame();
                stereo[0] += l;
                stereo[1] += r;
            }
        }
        // Previews are graph-bypassing by definition — straight into
        // `out` over whatever is playing, even while stopped.
        for voice in &mut self.preview_voices {
            if !voice.active {
                continue;
            }
            for stereo in out.chunks_exact_mut(2) {
                let (l, r) = voice.render_frame();
                stereo[0] += l;
                stereo[1] += r;
            }
        }
        self.synth.render_into(scratch, stride, frames, out);
        if let Some(project) = &self.project {
            if !project.resynth_patches.is_empty() {
                let retired_bufs = &mut self.retired_buffers;
                let retired_len = &mut self.retired_buffers_len;
                let mut retire = |buffer: Arc<[f32]>| {
                    if *retired_len < RETIRED_BUFFER_CAP {
                        retired_bufs[*retired_len] = Some(buffer);
                        *retired_len += 1;
                    } else {
                        mem::forget(buffer);
                    }
                };
                for f in 0..frames {
                    self.resynth.render_sample(
                        &project.resynth_patches,
                        |bus, s| {
                            let base = bus * stride + f * 2;
                            if base + 1 < scratch.len() {
                                scratch[base] += s;
                                scratch[base + 1] += s;
                            }
                        },
                        &mut retire,
                    );
                }
            }
        }
        if let Some(project) = &self.project {
            let clock = PluginClock {
                tempo_bpm: project.tempo_bpm,
                frame: if self.playing {
                    tl0
                } else {
                    self.playhead_frame
                },
                playing: self.playing,
            };
            for (bus, plugin) in &project.plugin_instruments {
                let base = *bus as usize * stride;
                if base + stride > scratch.len() {
                    continue;
                }
                let mut notes = [PluginNote::default(); PLUGIN_CHUNK_NOTES];
                let mut n = 0;
                for (b, note, gestures) in &self.plugin_notes {
                    let at = note.offset as usize;
                    if b == bus && (done..done + frames).contains(&at) && n < notes.len() {
                        notes[n] = PluginNote {
                            offset: (at - done) as u32,
                            gestures: gestures.as_ref(),
                            ..*note
                        };
                        n += 1;
                    }
                }
                let buf = &mut scratch[base..base + stride];
                plugin.process(buf, &notes[..n], self.plugin_panic, clock);
            }
        }
        self.plugin_panic = false;
        if let Some(project) = &self.project {
            run_mixer(
                &self.live.mixer,
                &mut self.fx_states,
                scratch,
                stride,
                out,
                self.sample_rate,
                PluginClock {
                    tempo_bpm: project.tempo_bpm,
                    frame: if self.playing {
                        tl0
                    } else {
                        self.playhead_frame
                    },
                    playing: self.playing,
                },
                &self.meters,
                tap,
                done,
            );
        }
    }

    /// Trigger every event in `[seg_start, seg_end)` of the timeline.
    /// `written` output frames precede the segment, so a voice's delay
    /// is `written + (event.frame - seg_start)`. The cursor only moves
    /// forward; events before `seg_start` cannot remain but the frame
    /// check is free so we guard anyway.
    fn schedule_events(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        let events = &project.events[..];
        while self.cursor < events.len() && events[self.cursor].frame < seg_end {
            let event = &events[self.cursor];
            if event.frame >= seg_start {
                // `sample` indexes the project's buffer table; a
                // hand-built project could hold a bad index — skip,
                // never panic.
                if let Some(buffer) = project.samples.get(event.sample as usize) {
                    let spec =
                        VoiceSpec::event(event, (written + (event.frame - seg_start)) as u32);
                    self.trigger(Arc::clone(buffer), spec);
                }
            }
            self.cursor += 1;
        }
    }

    /// Trigger every synth event in `[seg_start, seg_end)` — the same
    /// sample-accurate block offsets as [`Self::schedule_events`], with
    /// its own cursor over `project.synth_events`. A bad patch index on
    /// a hand-built project skips the event, never panics.
    fn schedule_synth_events(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        let events = &project.synth_events[..];
        while self.synth_cursor < events.len() && events[self.synth_cursor].frame < seg_end {
            let event = &events[self.synth_cursor];
            if event.frame >= seg_start {
                // `live.patches` — the same index space as
                // `project.synth_patches`, but instrument-param
                // automation lands here so a new note triggers on
                // the lane's current value.
                if let Some(patch) = self.live.patches.get(event.patch as usize) {
                    let delay = (written + (event.frame - seg_start)) as u32;
                    // `off` counts down on the same base as `delay`,
                    // reaching 0 exactly on `off_frame`'s output frame.
                    let off = event
                        .off_frame
                        .saturating_sub(event.frame)
                        .saturating_add(u64::from(delay))
                        .min(u64::from(u32::MAX)) as u32;
                    self.synth.trigger(
                        *patch,
                        event.patch,
                        delay,
                        off,
                        event.key,
                        event.vel,
                        event.detune,
                        self.sample_rate,
                        event.bus,
                        event.gestures.as_deref().copied(),
                    );
                }
            }
            self.synth_cursor += 1;
        }
    }

    fn schedule_resynth_events(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        let events = &project.resynth_events[..];
        let retired_bufs = &mut self.retired_buffers;
        let retired_len = &mut self.retired_buffers_len;
        let mut retire = |buffer: Arc<[f32]>| {
            if *retired_len < RETIRED_BUFFER_CAP {
                retired_bufs[*retired_len] = Some(buffer);
                *retired_len += 1;
            } else {
                mem::forget(buffer);
            }
        };
        while self.resynth_cursor < events.len() && events[self.resynth_cursor].frame < seg_end {
            let event = &events[self.resynth_cursor];
            if event.frame >= seg_start {
                if let Some(patch) = project.resynth_patches.get(event.patch as usize) {
                    let delay = (written + (event.frame - seg_start)) as u32;
                    let off = event
                        .off_frame
                        .saturating_sub(event.frame)
                        .saturating_add(u64::from(delay))
                        .min(u64::from(u32::MAX)) as u32;
                    self.resynth.trigger(
                        event.bus as usize,
                        event.patch as usize,
                        patch,
                        delay,
                        off,
                        event.key,
                        event.vel,
                        event.detune,
                        event.gestures.as_deref().copied(),
                        &mut retire,
                    );
                }
            }
            self.resynth_cursor += 1;
        }
    }

    /// Queue every plugin note in `[seg_start, seg_end)` for this block's
    /// mix pass. Notes past the fixed capacity drop.
    fn schedule_plugin_events(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        let events = &project.plugin_events[..];
        while self.plugin_cursor < events.len() && events[self.plugin_cursor].frame < seg_end {
            let e = &events[self.plugin_cursor];
            if e.frame >= seg_start && self.plugin_notes.len() < self.plugin_notes.capacity() {
                let note = PluginNote {
                    offset: (written + (e.frame - seg_start)) as u32,
                    len: e.off_frame.saturating_sub(e.frame).max(1),
                    key: e.key,
                    vel: e.vel,
                    gestures: None,
                };
                self.plugin_notes
                    .push((e.bus, note, e.gestures.as_deref().copied()));
            }
            self.plugin_cursor += 1;
        }
    }

    /// Trigger every audio-clip event in `[seg_start, seg_end)` — the
    /// same sample-accurate block offsets as
    /// [`Self::schedule_events`], with its own cursor over
    /// `project.audio_events`. Clip voices go into the reserved tail
    /// range of the pool (`voices[KIT_VOICES..]`) so kit hits can
    /// never steal a sounding clip.
    fn schedule_audio_events(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        let events = &project.audio_events[..];
        while self.audio_cursor < events.len() && events[self.audio_cursor].frame < seg_end {
            let event = &events[self.audio_cursor];
            if event.frame >= seg_start {
                if let Some(buffer) = project.samples.get(event.sample as usize) {
                    let spec =
                        VoiceSpec::event(event, (written + (event.frame - seg_start)) as u32);
                    self.trigger_audio(Arc::clone(buffer), spec);
                }
            }
            self.audio_cursor += 1;
        }
    }

    /// Start voices for audio clips the playhead landed inside — a
    /// clip plays through a seek, a play-from-stopped, and every loop
    /// wrap: the voice begins `pos - frame` frames into its source
    /// (clip events are rate 1.0) and its own gate counts down to
    /// `off_frame`. `delay` is the in-block output offset of `pos`
    /// (`written` at a loop wrap, 0 from `set_playhead`/`play`).
    /// Called only from seek/play/wrap — never `set_project`, where
    /// sounding voices survive the swap and a chase would double the
    /// audio. Allocation-free: scans the short `audio_events` list
    /// into the reserved voice slots.
    fn chase_audio(&mut self, project: &EngineProject, pos: u64, delay: u32) {
        self.chase_audio_for_bus(project, pos, delay, None);
    }

    fn chase_audio_for_bus(
        &mut self,
        project: &EngineProject,
        pos: u64,
        delay: u32,
        only_bus: Option<u32>,
    ) {
        for event in &project.audio_events {
            if let Some(bus) = only_bus {
                if event.bus != bus {
                    continue;
                }
            }
            let Some(off_frame) = event.off_frame else {
                continue;
            };
            if !event.chase || pos <= event.frame || pos >= off_frame {
                continue;
            }
            // The source position `pos - frame` frames in; at or past
            // the end the file already ran out inside this clip —
            // stay silent rather than blip one frame.
            let start = event
                .start
                .saturating_add((pos - event.frame).min(u64::from(u32::MAX)) as u32);
            if start >= event.end {
                continue;
            }
            let Some(buffer) = project.samples.get(event.sample as usize) else {
                continue;
            };
            let spec = VoiceSpec {
                delay,
                gain_l: event.gain * event.pan_l,
                gain_r: event.gain * event.pan_r,
                rate: event.rate,
                start,
                end: event.end,
                // A mid-sample entry at full level clicks, so the
                // chase fades in over MIN_FADE (the clip event itself
                // needs no attack).
                attack: MIN_FADE,
                decay: 0,
                sustain: event.sustain,
                release: event.release,
                choke: 0,
                group_scope: event.group_scope,
                // `off` counts down per output frame on the same base
                // as `delay`: it reaches 0 exactly on `off_frame`.
                off: Some(
                    off_frame
                        .saturating_sub(pos)
                        .saturating_add(u64::from(delay))
                        .min(u64::from(u32::MAX)) as u32,
                ),
                // The chase enters mid-clip: the fade-in progress
                // continues from the entry offset, the fade-out is
                // already covered by `off` counting to `off_frame`.
                clip_pos: pos - event.frame,
                fade_in: event.fade_in,
                fade_out: event.fade_out,
                fade_curve: event.fade_curve,
                bus: event.bus,
            };
            self.trigger_audio(Arc::clone(buffer), spec);
        }
    }

    /// Trigger a click on every beat (tick multiple of `PPQ`) whose
    /// rounded frame lands in `[seg_start, seg_end)`. Beat frames derive
    /// from the absolute tick — never accumulated — so a beat right
    /// after a wrap (the loop-start beat) clicks at the wrap output
    /// frame. Bar downbeats (`tick % BAR_TICKS == 0`) use the accent.
    fn schedule_clicks(
        &mut self,
        project: &EngineProject,
        seg_start: u64,
        seg_end: u64,
        written: u64,
    ) {
        // First beat index whose rounded frame is >= seg_start. The
        // float estimate may be off by one near a rounding boundary, so
        // correct it exactly in both directions — a few iterations at
        // most, no allocation.
        let span = f64::from(PPQ) * project.samples_per_tick;
        let mut beat = ((seg_start as f64 - 0.5) / span).ceil().max(0.0) as u64;
        while beat > 0 && project.tick_to_frame((beat - 1) * u64::from(PPQ)) >= seg_start {
            beat -= 1;
        }
        while project.tick_to_frame(beat * u64::from(PPQ)) < seg_start {
            beat += 1;
        }
        loop {
            let frame = project.tick_to_frame(beat * u64::from(PPQ));
            if frame >= seg_end {
                break;
            }
            let sample = if (beat * u64::from(PPQ)).is_multiple_of(BAR_TICKS) {
                project.metronome_accent_click
            } else {
                project.metronome_click
            };
            if let Some(buffer) = project.samples.get(sample as usize) {
                let spec = VoiceSpec::oneshot(
                    1.0,
                    (written + (frame - seg_start)) as u32,
                    buffer.len() as u32,
                );
                self.trigger(Arc::clone(buffer), spec);
            }
            beat += 1;
        }
    }

    /// Start a voice `spec.delay` frames into the current block. Choke
    /// comes first — every active voice sharing the spec's `group_scope`
    /// and choke group enters a fast fade, then the new voice takes a
    /// free slot (or steals the oldest). `buffer` is cloned from the
    /// project's table — a refcount bump, not an allocation.
    fn trigger(&mut self, buffer: Arc<[f32]>, spec: VoiceSpec) {
        // A stolen slot's displaced `Arc` may be the last ref — the
        // decode cache evicts buffers the sounding project no longer
        // uses — so it parks for the return ring instead of dropping
        // on this thread (kit/click buffers are `OnceLock`-pinned, but
        // a parked slot only costs a drain anyway).
        if let Some(retired) = Self::trigger_in(
            &mut self.voices[..KIT_VOICES],
            buffer,
            spec,
            self.choke_frames,
            &mut self.seq,
        ) {
            self.retire_buffer(retired);
        }
    }

    /// [`trigger`](Self::trigger) into the audio-clip slot range
    /// (`voices[KIT_VOICES..]`): compiled clip events and chases only —
    /// a burst of kit hits can never steal a sounding clip, and clips
    /// steal only among themselves. Same retired-buffer park rule.
    fn trigger_audio(&mut self, buffer: Arc<[f32]>, spec: VoiceSpec) {
        if let Some(retired) = Self::trigger_in(
            &mut self.voices[KIT_VOICES..],
            buffer,
            spec,
            self.choke_frames,
            &mut self.seq,
        ) {
            self.retire_buffer(retired);
        }
    }

    /// Start a voice inside `pool` following `trigger`'s rules (choke
    /// same-scope voices first, then a free slot or the oldest steal).
    /// Returns the buffer the overwritten slot still referenced, so
    /// the caller decides where it is dropped — an inactive slot may
    /// still hold its finished voice's `Arc`. The audio path must
    /// never free an unpinned buffer: `preview` hands it to the
    /// retire ring.
    fn trigger_in(
        pool: &mut [Voice],
        buffer: Arc<[f32]>,
        spec: VoiceSpec,
        choke_frames: u32,
        seq: &mut u64,
    ) -> Option<Arc<[f32]>> {
        if spec.choke > 0 {
            for voice in pool.iter_mut() {
                if voice.active
                    && voice.choke == spec.choke
                    && voice.group_scope == spec.group_scope
                {
                    voice.begin_release(choke_frames);
                }
            }
        }
        let index = pool.iter().position(|v| !v.active).or_else(|| {
            pool.iter()
                .enumerate()
                .min_by_key(|(_, v)| v.seq)
                .map(|(i, _)| i)
        })?;
        let buf_len = buffer.len() as u32;
        if buf_len == 0 {
            return None;
        }
        // Compile clamps `start`/`end` into the buffer already; clamp
        // again here — a hand-built EngineProject could carry anything.
        let start = spec.start.min(buf_len - 1);
        let end = spec.end.clamp(start + 1, buf_len);
        // Release of 0 gets a fixed minimum fade so it never clicks.
        let release = if spec.release == 0 {
            MIN_FADE
        } else {
            spec.release
        };
        // A trimmed end (`end < buf_len`) may cut mid-sound: fade the
        // last `tail` frames before it. A natural end needs no fade.
        let tail = if end < buf_len {
            release.min(end - start)
        } else {
            0
        };
        let (stage, env_level) = if spec.attack > 0 {
            (Stage::Attack, 0.0)
        } else if spec.decay > 0 {
            (Stage::Decay, 1.0)
        } else {
            (Stage::Sustain, spec.sustain)
        };
        let rate = if spec.rate.is_finite() && spec.rate > 0.0 {
            spec.rate
        } else {
            1.0
        };
        // `take` the old slot's buffer BEFORE overwriting so its `Arc`
        // goes home to the caller instead of dropping on this thread.
        let retired = pool[index].buffer.take();
        pool[index] = Voice {
            active: true,
            delay: spec.delay,
            buffer: Some(buffer),
            pos: start as f32,
            rate,
            end,
            tail,
            gain_l: spec.gain_l,
            gain_r: spec.gain_r,
            stage,
            env_pos: 0,
            env_level,
            attack: spec.attack,
            decay: spec.decay,
            sustain: spec.sustain,
            release,
            release_from: 0.0,
            release_total: 1,
            choke: spec.choke,
            group_scope: spec.group_scope,
            off: spec.off,
            clip_pos: spec.clip_pos,
            fade_in: spec.fade_in,
            fade_out: spec.fade_out,
            fade_curve: spec.fade_curve,
            bus: spec.bus,
            seq: *seq,
        };
        *seq += 1;
        retired
    }

    /// Play `p` once through the preview pool — immediately, mixed
    /// over whatever is playing (and while stopped:
    /// [`process`](Self::process) renders preview voices either way).
    /// Every sounding preview enters the fast choke fade — a new
    /// preview "cuts" the previous one without a click. Preview voices
    /// ignore `stop`/`set_playhead` and never steal transport slots.
    ///
    /// Returns the buffer a stolen slot still referenced. Previewed
    /// folder `.wav` buffers are NOT `OnceLock`-pinned like kit
    /// buffers, so the last `Arc` must not drop on the audio thread —
    /// the live path hands it to the retire ring (offline callers can
    /// just drop it).
    pub fn preview(&mut self, p: Preview) -> Option<Arc<[f32]>> {
        // A hand-built Preview may carry non-finite scalars — sanitize
        // everything that isn't already clamped inside `trigger_in`.
        let fin = |v: f32, fallback: f32| {
            if v.is_finite() {
                v
            } else {
                fallback
            }
        };
        let spec = VoiceSpec {
            delay: 0,
            gain_l: fin(p.gain, 0.0) * fin(p.pan_l, 1.0),
            gain_r: fin(p.gain, 0.0) * fin(p.pan_r, 1.0),
            rate: p.rate,
            start: p.start,
            end: p.end,
            attack: p.attack,
            decay: p.decay,
            sustain: fin(p.sustain, 1.0),
            release: p.release,
            choke: u8::from(p.cuts),
            group_scope: PREVIEW_SCOPE,
            off: None,
            clip_pos: 0,
            fade_in: 0,
            fade_out: 0,
            fade_curve: FadeCurve::Linear,
            bus: DIRECT_BUS,
        };
        Self::trigger_in(
            &mut self.preview_voices,
            p.buffer,
            spec,
            self.choke_frames,
            &mut self.seq,
        )
    }

    /// Re-seed the event cursor to the first event at or after `frame`.
    /// Binary search — called on seek/swap and once per loop wrap, never
    /// per output frame.
    fn seek_cursor(&mut self, frame: u64) {
        match &self.project {
            Some(project) => {
                self.cursor = project.events.partition_point(|e| e.frame < frame);
                self.synth_cursor = project.synth_events.partition_point(|e| e.frame < frame);
                self.resynth_cursor = project.resynth_events.partition_point(|e| e.frame < frame);
                self.plugin_cursor = project.plugin_events.partition_point(|e| e.frame < frame);
                self.audio_cursor = project.audio_events.partition_point(|e| e.frame < frame);
            }
            None => {
                self.cursor = 0;
                self.synth_cursor = 0;
                self.resynth_cursor = 0;
                self.plugin_cursor = 0;
                self.audio_cursor = 0;
            }
        }
    }

    fn kill_voices(&mut self) {
        for voice in &mut self.voices {
            voice.active = false;
        }
        self.synth.kill_all();
        let retired_bufs = &mut self.retired_buffers;
        let retired_len = &mut self.retired_buffers_len;
        self.resynth.clear(|buffer| {
            if *retired_len < RETIRED_BUFFER_CAP {
                retired_bufs[*retired_len] = Some(buffer);
                *retired_len += 1;
            } else {
                mem::forget(buffer);
            }
        });
        self.plugin_panic = true;
    }
}

/// Run one sub-chunk of the compiled strip graph — the
/// docs/architecture.md §4 order: insert chain → post-fader sends →
/// fader/pan into master → (master bus) master fader/pan → master
/// inserts into `out`. Track buses run in the compiled
/// [`Mixer::track_order`] — a stable topological sort by compressor
/// sidechain dependencies, so a keyed bus's source has already run
/// its inserts when its signal is read as a key (sources render
/// first); a Mixer whose `track_order` is `None` — never adopted, or
/// a hand-built non-permutation [`Mixer::set_track_order`] refused —
/// falls back to ascending index order.
/// Return buses then run in ascending index order, so a return's own
/// inserts and fader see every send already routed into it; a send
/// targeting an earlier bus is simply late by a sub-chunk —
/// deterministic, never feedback. The master bus's own sends are not
/// routed — a send leaving master would loop back through a return
/// on a one-sub-chunk delay.
///
/// `scratch` holds each bus's interleaved stereo sub-chunk
/// (`bus * stride`, `stride = frames * 2`); `n_buses` caps it to what
/// fits so a short scratch can never panic. `fx_states` holds the
/// per-slot DSP state — a state list that runs short (untrusted,
/// hand-built) leaves those slots passthrough. `tempo_bpm` is the
/// compiled project tempo — the synced delay resolves its time
/// against it. `meters` gets each bus's post-fader absolute peak the
/// moment its block is final — inside the same pass that sums it
/// downstream, so metering adds no extra walk over the buffer. A
/// muted strip feeds nothing and reports nothing; its inserts still
/// run, so a compressor sidechained to a muted strip keeps keying.
#[allow(clippy::too_many_arguments)]
fn run_mixer(
    mixer: &Mixer,
    fx_states: &mut FxStates,
    scratch: &mut [f32],
    stride: usize,
    out: &mut [f32],
    sample_rate: u32,
    clock: PluginClock,
    meters: &SharedMeters,
    mut tap: Option<&mut StemTap<'_>>,
    chunk_frame_offset: usize,
) {
    let n_buses = mixer.buses.len().min(scratch.len() / stride.max(1));
    let master = mixer.master_index();
    if master >= n_buses {
        return;
    }
    let scratch = &mut scratch[..n_buses * stride];

    // `rendered` marks each bus once its inserts ran — it is what
    // makes a sidechain key "post-insert": a slot whose source has
    // not run yet this sub-chunk (a backwards edge in a hand-built
    // graph, an out-of-range index) self-keys instead, never panics,
    // never reads stale scratch.
    let n_tracks = (mixer.tracks as usize).min(master);
    let mut rendered = 0u64;
    // `track_order` is `Some` only when `Mixer::set_track_order`
    // proved it an exact permutation of `0..tracks` at compile/swap
    // time — the check itself stays off this thread. The length
    // re-check is the free guard against a `tracks` count a
    // hand-built Mixer mutated afterwards; anything else renders
    // index order — the same fallback the per-chunk check picked.
    if let Some(order) = mixer.track_order().filter(|o| o.len() == n_tracks) {
        for (pos, &b) in order.iter().enumerate() {
            run_bus(
                mixer,
                fx_states,
                scratch,
                stride,
                b as usize,
                master,
                Some(&order[..pos]),
                &mut rendered,
                sample_rate,
                clock,
                meters,
                tap.as_deref_mut(),
                chunk_frame_offset,
            );
        }
    } else {
        for bus in 0..n_tracks {
            run_bus(
                mixer,
                fx_states,
                scratch,
                stride,
                bus,
                master,
                None,
                &mut rendered,
                sample_rate,
                clock,
                meters,
                tap.as_deref_mut(),
                chunk_frame_offset,
            );
        }
    }
    // Return buses: every track bus has run — index order, as before.
    for bus in n_tracks..master {
        run_bus(
            mixer,
            fx_states,
            scratch,
            stride,
            bus,
            master,
            None,
            &mut rendered,
            sample_rate,
            clock,
            meters,
            tap.as_deref_mut(),
            chunk_frame_offset,
        );
    }
    // Master fader/pan on the summed signal, then master inserts
    // (so the master limiter is the last word), then into `out` —
    // unless master is muted.
    let strip = &mixer.buses[master];
    let inv_n = 1.0 / (stride / 2).max(1) as f32;
    for (i, s) in scratch[master * stride..master * stride + stride]
        .chunks_exact_mut(2)
        .enumerate()
    {
        let (gl, gr) = fader_at(strip, i, inv_n);
        s[0] *= gl;
        s[1] *= gr;
    }
    if let Some(tap) = tap {
        let base = (tap.frame_offset + chunk_frame_offset) * 2;
        if base + stride <= tap.pre_master_fx.len() {
            tap.pre_master_fx[base..base + stride]
                .copy_from_slice(&scratch[master * stride..master * stride + stride]);
        }
    }
    run_fx_slots(
        strip,
        fx_states.buses.get_mut(master),
        scratch,
        master,
        stride,
        None,
        rendered,
        sample_rate,
        clock,
    );
    if strip.mute {
        return;
    }
    let mut peak = (0.0f32, 0.0f32);
    for (d, s) in out
        .chunks_exact_mut(2)
        .zip(scratch[master * stride..master * stride + stride].chunks_exact(2))
    {
        let (l, r) = (s[0], s[1]);
        peak.0 = peak.0.max(l.abs());
        peak.1 = peak.1.max(r.abs());
        d[0] += l;
        d[1] += r;
    }
    meters.report(master, peak.0, peak.1);
}

/// The strip's applied stereo fader `(gl, gr)` at output frame `i` of
/// the sub-chunk: a linear ramp from the `prev_*` triple (the
/// lane-evaluated value at the sub-chunk's first frame) to the `gain*`
/// triple (the value at its end) — `t` reaches 1.0 on the last frame
/// so the chunk lands exactly on the evaluation. When no lane drives
/// the strip `prev_* == gain*` and this degenerates to the constant
/// it always was — bit-identical.
#[inline]
fn fader_at(strip: &crate::compile::BusStrip, i: usize, inv_n: f32) -> (f32, f32) {
    let t = (i + 1) as f32 * inv_n;
    let g = strip.prev_gain + (strip.gain - strip.prev_gain) * t;
    let l = strip.prev_gain_l + (strip.gain_l - strip.prev_gain_l) * t;
    let r = strip.prev_gain_r + (strip.gain_r - strip.prev_gain_r) * t;
    (g * l, g * r)
}

/// Run one non-master strip over its accumulated bus sub-chunk:
/// inserts (with sidechain-key resolution) → post-fader sends →
/// fader/pan into the master buffer → meter. `prefix` is this bus's
/// prefix inside the render order — `Some(order[..pos])` under the
/// compiled order, `None` under index order — used to resolve
/// sidechain keys on buses `>= 64` that `rendered` cannot bit-mark;
/// under `None` "already rendered" means "lower bus index", which is
/// exactly what the index-order loops guarantee. `rendered` is
/// updated once this bus's inserts ran — a muted strip still marks:
/// its post-insert signal is a valid key even though it feeds
/// nothing downstream.
#[allow(clippy::too_many_arguments)]
fn run_bus(
    mixer: &Mixer,
    fx_states: &mut FxStates,
    scratch: &mut [f32],
    stride: usize,
    bus: usize,
    master: usize,
    prefix: Option<&[u32]>,
    rendered: &mut u64,
    sample_rate: u32,
    clock: PluginClock,
    meters: &SharedMeters,
    tap: Option<&mut StemTap<'_>>,
    chunk_frame_offset: usize,
) {
    let strip = &mixer.buses[bus];
    // Inserts run on this bus's accumulated signal — for a return
    // bus that includes every send already routed into it.
    run_fx_slots(
        strip,
        fx_states.buses.get_mut(bus),
        scratch,
        bus,
        stride,
        prefix,
        *rendered,
        sample_rate,
        clock,
    );
    if bus < 64 {
        *rendered |= 1 << bus;
    }
    if strip.mute {
        return;
    }
    let inv_n = 1.0 / (stride / 2).max(1) as f32;
    // Post-fader sends: the signal AFTER inserts and volume/pan,
    // scaled by the send gain — turning a track down lowers what
    // it sends.
    for send in &strip.sends {
        let target = send.bus as usize;
        // A send silent at both ramp ends carries nothing; either
        // end nonzero keeps it — a lane ramping up from 0 still has
        // somewhere to go.
        if target * stride + stride > scratch.len()
            || target == bus
            || (send.gain == 0.0 && send.prev_gain == 0.0)
        {
            continue;
        }
        // Source and target bus slices are disjoint (self-sends
        // were dropped at compile); `split_at_mut` keeps both
        // borrows safe.
        let (src, dst) = if target > bus {
            let (a, b) = scratch.split_at_mut(target * stride);
            (&a[bus * stride..bus * stride + stride], &mut b[..stride])
        } else {
            let (a, b) = scratch.split_at_mut(bus * stride);
            (
                &b[..stride],
                &mut a[target * stride..target * stride + stride],
            )
        };
        let sg_step = (send.gain - send.prev_gain) * inv_n;
        for (i, (d, s)) in dst.chunks_exact_mut(2).zip(src.chunks_exact(2)).enumerate() {
            let (gl, gr) = fader_at(strip, i, inv_n);
            let sg = send.prev_gain + sg_step * (i + 1) as f32;
            d[0] += s[0] * gl * sg;
            d[1] += s[1] * gr * sg;
        }
    }
    // Fader + balance pan into the master buffer; a muted bus
    // routes nothing. Track mute/solo already filtered the events
    // at compile time — this covers returns and reinforces a
    // muted track strip. The strip's meter reads this same
    // post-fader signal (its absolute peak over the sub-chunk).
    let (buses, master_buf) = scratch.split_at_mut(master * stride);
    let mut peak = (0.0f32, 0.0f32);
    let tap_slice = tap.and_then(|t| {
        let base = (t.frame_offset + chunk_frame_offset) * 2;
        t.buses
            .get_mut(bus)
            .and_then(|b| b.get_mut(base..base + stride))
    });
    match tap_slice {
        Some(dst_tap) => {
            for (i, ((d, s), t)) in master_buf[..stride]
                .chunks_exact_mut(2)
                .zip(buses[bus * stride..bus * stride + stride].chunks_exact(2))
                .zip(dst_tap.chunks_exact_mut(2))
                .enumerate()
            {
                let (gl, gr) = fader_at(strip, i, inv_n);
                let (l, r) = (s[0] * gl, s[1] * gr);
                peak.0 = peak.0.max(l.abs());
                peak.1 = peak.1.max(r.abs());
                d[0] += l;
                d[1] += r;
                t[0] = l;
                t[1] = r;
            }
        }
        None => {
            for (i, (d, s)) in master_buf[..stride]
                .chunks_exact_mut(2)
                .zip(buses[bus * stride..bus * stride + stride].chunks_exact(2))
                .enumerate()
            {
                let (gl, gr) = fader_at(strip, i, inv_n);
                let (l, r) = (s[0] * gl, s[1] * gr);
                peak.0 = peak.0.max(l.abs());
                peak.1 = peak.1.max(r.abs());
                d[0] += l;
                d[1] += r;
            }
        }
    }
    meters.report(bus, peak.0, peak.1);
}

/// Walk one strip's insert chain over its bus sub-chunk inside
/// `scratch` (`bus * stride` .. `+ stride`): `slot` carries the
/// compiled effect id/kind/params/bypass/sidechain and `states` the
/// matching preallocated [`crate::fx::FxState`] list (a short or
/// absent list — untrusted — leaves those slots passthrough). Every
/// slot is iterated, bypassed ones included — DSP lives in
/// [`crate::fx`]. `clock` feeds the synced delay's time
/// resolution.
///
/// A compressor's `sidechain` names its detector bus: the key is
/// that bus's post-insert signal for THIS sub-chunk, read through a
/// disjoint scratch slice — resolvable only when the source already
/// ran (bit-marked in `rendered` for buses < 64, or found in the
/// `prefix` order prefix past that). A `None` sidechain, an
/// out-of-range index, a self-key or a source that has not rendered
/// yet — a backwards edge in a hand-built graph — self-keys the
/// detector on the strip's own input instead: deterministic, never
/// a panic, never a borrow conflict.
#[allow(clippy::too_many_arguments)]
fn run_fx_slots(
    strip: &crate::compile::BusStrip,
    states: Option<&mut Vec<crate::fx::FxState>>,
    scratch: &mut [f32],
    bus: usize,
    stride: usize,
    prefix: Option<&[u32]>,
    rendered: u64,
    sample_rate: u32,
    clock: PluginClock,
) {
    let mut states = states;
    for (s, slot) in strip.fx.iter().enumerate() {
        let state = states
            .as_deref_mut()
            .and_then(|bus_states| bus_states.get_mut(s));
        let key_bus = slot.sidechain.and_then(|k| {
            let k = k as usize;
            let ready = k != bus
                && k * stride + stride <= scratch.len()
                && if k < 64 {
                    rendered & (1u64 << k) != 0
                } else {
                    match prefix {
                        Some(p) => p.contains(&(k as u32)),
                        None => k < bus,
                    }
                };
            ready.then_some(k)
        });
        // Key and bus slices are disjoint (self-keys resolved to
        // None above); `split_at_mut` keeps both borrows safe, like
        // the sends code — `buf` is always this bus's own slice,
        // `key` the source's.
        let (key, buf) = match key_bus {
            Some(k) if k > bus => {
                let (a, b) = scratch.split_at_mut(k * stride);
                (
                    Some(&b[..stride] as &[f32]),
                    &mut a[bus * stride..bus * stride + stride],
                )
            }
            Some(k) => {
                let (a, b) = scratch.split_at_mut(bus * stride);
                (
                    Some(&a[k * stride..k * stride + stride] as &[f32]),
                    &mut b[..stride],
                )
            }
            None => (None, &mut scratch[bus * stride..bus * stride + stride]),
        };
        if let Some(plugin) = &slot.plugin {
            if !slot.bypass {
                plugin.process(buf, &[], false, clock);
            }
            continue;
        }
        process_fx(
            slot,
            state,
            buf,
            key,
            sample_rate,
            clock.tempo_bpm,
            clock.playing,
        );
    }
}

/// Offline render: a fresh `Engine` plays `project` from tick 0 for
/// `frames` output frames, in `block_frames`-sized `process` calls —
/// the exact same code path as live playback, so it is deterministic and
/// independent of `block_frames`. Returns interleaved stereo f32
/// (`frames * 2` samples).
///
/// `project` should have been compiled at `sample_rate`
/// ([`crate::compile`]); a mismatch shifts event times. `block_frames`
/// of 0 is treated as 1.
pub fn render_offline(
    project: &EngineProject,
    sample_rate: u32,
    frames: usize,
    block_frames: usize,
) -> Vec<f32> {
    let mut engine = Engine::new(sample_rate);
    engine.set_project(Arc::new(project.clone()));
    engine.play();
    let mut out = vec![0.0f32; frames * 2];
    let block = block_frames.max(1);
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(block);
        engine.process(&mut out[done * 2..(done + n) * 2]);
        done += n;
    }
    out
}

/// [`render_offline`] with a quantized alternative switch (C-126):
/// plays `project_a` from tick 0 and calls
/// [`Engine::set_project_quantized`] with `project_b` at the first
/// block boundary at or after `request_frame` — so a test can request
/// the switch at an arbitrary mid-bar position. The engine picks the
/// real switch frame from `quantum_ticks` exactly like the live path.
/// `request_frame` past the end of the render never sends the request.
pub fn render_offline_with_switch(
    project_a: &EngineProject,
    project_b: &EngineProject,
    request_frame: u64,
    quantum_ticks: u64,
    sample_rate: u32,
    frames: usize,
    block_frames: usize,
) -> Vec<f32> {
    let mut engine = Engine::new(sample_rate);
    engine.set_project(Arc::new(project_a.clone()));
    engine.play();
    let mut out = vec![0.0f32; frames * 2];
    let block = block_frames.max(1);
    let mut done = 0;
    let mut sent = false;
    while done < frames {
        if !sent && done as u64 >= request_frame {
            engine.set_project_quantized(Arc::new(project_b.clone()), quantum_ticks);
            sent = true;
        }
        let n = (frames - done).min(block);
        engine.process(&mut out[done * 2..(done + n) * 2]);
        done += n;
    }
    out
}

/// Borrowed offline tap passed to [`Engine::process_with_tap`].
/// `buses` has one pre-allocated stereo buffer (`frames * 2`) per non-master
/// bus (`0..master`: tracks first, then returns); `pre_master_fx` holds the
/// post-fader, pre-master-inserts stereo master sum.
pub struct StemTap<'a> {
    pub buses: &'a mut [Vec<f32>],
    pub pre_master_fx: &'a mut [f32],
    pub frame_offset: usize,
}

/// Single-pass offline render capturing per-track, per-return, pre-master-FX,
/// and final stereo master buffers with exact sidechain and automation state.
#[derive(Debug, Clone)]
pub struct OfflineStems {
    /// Final stereo master output (interleaved f32, `frames * 2`), bit-identical
    /// to [`render_offline`].
    pub master: Vec<f32>,
    /// Stereo master signal after the master fader/pan and immediately before
    /// master inserts (e.g. master limiter).
    pub pre_master_fx: Vec<f32>,
    /// Post-fader stereo contribution of each track bus entering the master sum,
    /// in compiled track order (`0..mixer.tracks`).
    pub tracks: Vec<Vec<f32>>,
    /// Post-fader stereo contribution of each return bus entering the master sum.
    pub returns: Vec<Vec<f32>>,
}

/// Offline single-pass stem render: plays `project` from `start_tick` for
/// `frames` output frames and returns the stereo master alongside the track
/// and return buses `tap_bus(bus)` selects, and the pre-master-FX sum when
/// `tap_pre_master`. Untapped buses come back empty (each tap costs
/// `frames * 8` bytes).
///
/// Sidechain compressors and return sends see the true full-mix signals, so
/// each stem matches its exact contribution to the mix without $N+1$ solo passes.
pub fn render_offline_stems(
    project: &EngineProject,
    sample_rate: u32,
    start_tick: u64,
    frames: usize,
    block_frames: usize,
    tap_bus: &dyn Fn(usize) -> bool,
    tap_pre_master: bool,
) -> OfflineStems {
    let mut engine = Engine::new(sample_rate);
    engine.set_project(Arc::new(project.clone()));
    engine.set_playhead(start_tick);
    engine.play();

    let master_idx = project.mixer.master_index();
    let n_tracks = (project.mixer.tracks as usize).min(master_idx);
    // run_bus/run_mixer skip a tap slot that is too short, so an empty Vec
    // means "not tapped".
    let mut buses: Vec<Vec<f32>> = (0..master_idx)
        .map(|b| {
            if tap_bus(b) {
                vec![0.0f32; frames * 2]
            } else {
                Vec::new()
            }
        })
        .collect();
    let mut pre_master_fx = if tap_pre_master {
        vec![0.0f32; frames * 2]
    } else {
        Vec::new()
    };
    let mut master = vec![0.0f32; frames * 2];

    let block = block_frames.max(1);
    let mut done = 0usize;
    while done < frames {
        let n = (frames - done).min(block);
        let mut tap = StemTap {
            buses: &mut buses,
            pre_master_fx: &mut pre_master_fx,
            frame_offset: done,
        };
        engine.process_with_tap(&mut master[done * 2..(done + n) * 2], &mut tap);
        done += n;
    }

    let returns = buses.split_off(n_tracks);
    OfflineStems {
        master,
        pre_master_fx,
        tracks: buses,
        returns,
    }
}
