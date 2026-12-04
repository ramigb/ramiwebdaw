//! The Loro document schema and the materialize trust boundary.
//!
//! # Document layout
//!
//! The whole project is one [`LoroDoc`]. At the root there is a single
//! `LoroMap` container named `"project"` holding:
//!
//! - `"schema_version"`: `i64`, see [`SCHEMA_VERSION`]
//! - `"name"`: string
//! - `"tempo_bpm"`: `f64`, clamped to [`TEMPO_MIN`]..=[`TEMPO_MAX`] at materialize
//! - `"key"`: plain value map `{root: string, scale: string}` — the
//!   project key. `root` is a canonical sharp spelling (`"C#"`, never
//!   `"Db"`), `scale` one of the ids in [`crate::theory::SCALES`]. A
//!   value (not a container) because `set_key` always writes both
//!   fields atomically.
//! - `"tracks"`: `LoroMovableList` of track maps (arrange order). Created
//!   via `ensure_mergeable_movable_list` so concurrent first creation on
//!   two peers merges instead of one side's map winning.
//! - `"sections"`: `LoroMap` section-id → section map (mergeable root
//!   child): named ranges on the ruler. Materialize returns them sorted
//!   by `start`.
//! - `"energy"`: `LoroMap` tick-as-decimal-string → `f64` 0–1
//!   (mergeable root child): the project's energy curve breakpoints.
//!   `set_energy_points` rewrites the curve wholesale. Materialize
//!   drops non-numeric keys and non-finite values, clamps to 0–1,
//!   sorts by tick and caps at [`ENERGY_POINTS_MAX`] points.
//! - `"patterns"`: `LoroMap` pattern-id → pattern map (mergeable root child).
//! - `"slots"`: `LoroMap` slot-id → slot map (mergeable root child).
//! - `"loop_region"`: plain value map `{start: i64, end: i64}` in ticks,
//!   or absent/`null` for "no loop". A value (not a container) because the
//!   region is always written atomically.
//! - `"metronome"`: plain value map `{enabled: bool}`.
//! - `"audio"`: `LoroMap` audio-id → audio-file map (mergeable root
//!   child): imported project media metadata. The blob bytes live
//!   outside the doc under the media dir named by `hash`.
//! - `"chat"`: `LoroList` of chat-message maps (oldest first). Created
//!   via `ensure_mergeable_list` so concurrent first creation on two
//!   peers merges. Written only by `add_chat_message`, under the
//!   undo-excluded `chat:` origin prefix.
//! - `"returns"`: `LoroMovableList` of return-bus maps (mixer order).
//!   Created via `ensure_mergeable_movable_list` so concurrent first
//!   creation on two peers merges. A doc without it materializes to
//!   an empty list — the stock "Reverb"/"Delay" returns exist only in
//!   projects seeded by `Core::new`.
//! - `"master"`: `LoroMap` strip (mergeable root child): the master
//!   channel. A doc without it materializes the stock master — a
//!   limiter at [`crate::model::MASTER_LIMITER_CEILING_DB`] dBFS.
//!
//! Strip map — on a track map as `"strip"`, inside a return-bus map as
//! `"strip"`, and at the root as `"master"` itself:
//! `"volume_db"` `f64` ([`STRIP_VOLUME_MIN_DB`]..=[`STRIP_VOLUME_MAX_DB`];
//! −120 stands in for −inf), `"pan"` `f64` −1–1, `"mute"`/`"solo"`
//! bools (return/master strips only — a track's strip ignores them;
//! `Track.mute`/`solo` stay authoritative), `"sends"` `LoroMap`
//! return-id → `f64` dB ([`SEND_MIN_DB`]..=[`SEND_MAX_DB`]; a send to
//! a return that did not materialize is dropped), `"fx"`
//! `LoroMovableList` of effect maps (signal order, at most
//! [`STRIP_FX_MAX`]).
//!
//! Effect map (`strip.fx[i]`): `"id"` string, `"kind"` string
//! (`"eq"`|`"reverb"`|`"delay"`|`"compressor"`|`"limiter"` — an
//! unknown kind drops the effect), `"params"` `LoroMap` param-id →
//! `f64`, `"bypass"` bool, `"sidechain"` string track id or `null`
//! (a dangling one materializes to `None`).
//!
//! Chat-message map: `"id"` string, `"role"` string
//! (`"user"`|`"assistant"`), `"text"` string, `"chips"` plain value
//! list of strings (absent = none), `"origin"` string
//! (`user:<peer>`|`agent:<peer>`), `"timestamp"` `i64` unix seconds.
//!
//! Track map: `"id"` string, `"name"` string, `"color"` `i64` palette
//! index, `"role"` string (`drums|bass|chords|lead|fx|vocal|other`),
//! `"kind"` string (`"instrument"`|`"audio"`), `"instrument"` map
//! (instrument tracks only, see below), `"arm"`/`"monitor"` bools
//! (audio tracks only), `"clips"` `LoroList` of clip maps, `"strip"`
//! map (mixer strip, see below; absent → defaults), `"automation"`
//! `LoroMovableList` of lane maps (absent → no lanes), `"mute"` bool,
//! `"solo"` bool.
//!
//! Automation-lane map: `"id"` string, `"target"` plain value map
//! `{"kind":"volume"|"pan"}` | `{"kind":"send","return_id":<id>}` |
//! `{"kind":"instrument_param","param":<id>}` |
//! `{"kind":"effect_param","effect":<id>,"param":<id>}` (a value, not a
//! container — a lane's target never changes), `"points"` plain value
//! list of `{ticks:i64 ≥ 0, value:f64}` maps in the target's units
//! (always replaced wholesale by `set_automation_points`). A lane
//! whose target does not resolve against its own track — a send to a
//! return that did not materialize, an instrument/effect param that
//! does not exist — drops at materialize, as do lanes past the first
//! for one target; points sort by `ticks`, dedupe (last wins) and
//! clamp to the target's range.
//!
//! Audio-file map (`project.audio.<id>`): `"id"` string (informational
//! — the map key is canonical), `"hash"` string (exactly 64 lowercase
//! hex chars — the BLAKE3 of the file's bytes and its name inside the
//! media dir), `"name"` string (a basename, never a path),
//! `"sample_rate"`/`"channels"`/`"frames"` `i64` (> 0 for rate and
//! channels), `"derived_from"` plain value map `{audio, kind}` or
//! `null`, `"order"` `i64` (import order: 1 = first, the latest import
//! has the highest value; missing or invalid reads as 0 = unknown).
//!
//! Instrument map — one of:
//! - `{type:"sampler", mode:{type:"kit", pads:[pad…]}}`
//! - `{type:"sampler", mode:{type:"melodic", sample:string, root:i64 0–127}}`
//! - `{type:"gm", program:i64 0–127, percussion:bool}` — a portable
//!   General MIDI instrument identity independent of its sound backend.
//! - `{type:"synth", params:{<id>:f64}}` where `<id>` is a
//!   [`crate::params::SYNTH_PARAMS`] id; ids the map does not store
//!   materialize to their descriptor defaults.
//!
//! Pad map: `"id"` string, `"key"` `i64` (MIDI 0–127), `"sample"` string,
//! `"gain_db"` `f64`, `"pan"` `f64` −1–1, `"pitch"` `f64` semitones
//! −24–24, `"start"`/`"end"` `f64` 0–1 sample fractions (start < end),
//! `"attack_ms"`/`"decay_ms"` `f64` 0–5000, `"sustain"` `f64` 0–1,
//! `"release_ms"` `f64` 0–10000, `"choke"` `i64` 0–16 (0 = none),
//! `"mode"` string (`one_shot`|`gated`). Every field after `gain_db`
//! defaults when absent, so pads written before M2 still load.
//!
//! Clip map — one of:
//! - `{type:"pattern_clip", id, slot, start, len, offset, muted}`:
//!   `"slot"` string (slot id), `"start"`/`"len"` `i64` ticks (len > 0),
//!   `"offset"` `i64` ticks into the pattern loop (absent = 0, wrapped
//!   into the active pattern's length at materialize), `"muted"` bool.
//!   Instrument tracks only — one on an audio track is dropped.
//! - `{type:"audio_clip", id, takes, active, start, len, gain_db,
//!   fade_in, fade_out, fade_curve, muted}`: `"takes"` `LoroList` of
//!   take maps `{audio: string (audio id), src_offset_sec: f64 ≥ 0}`,
//!   `"active"` `i64` (< takes.len), `"start"`/`"len"` `i64` ticks
//!   (len > 0), `"gain_db"` `f64` (≥ 0), `"fade_in"`/`"fade_out"` `i64`
//!   ticks (≥ 0), `"fade_curve"` string (default `"linear"`),
//!   `"muted"` bool. Audio tracks only — one on an instrument track is
//!   dropped; so is one whose takes are all missing or dangling.
//!
//! Pattern map: `"id"` string (informational — the map key is canonical),
//! `"name"` string, `"length_ticks"` `i64`, `"swing"` `f64`, `"origin"`
//! string (`"manual"` or a serialized [`PatternOrigin`] JSON like
//! `{"type":"dice","parent":…,"seed":…,"strength":…,"focus":…}`),
//! `"row_lengths"` `LoroMap` of `"<midi-key>"` →
//! `i64` row step counts (absent = every row uses the pattern's step
//! count), `"notes"` `LoroList` of note maps, `"perf_on"` bool
//! (absent = true) and `"perf"` `LoroMap` of note id → [`NotePerformance`]
//! JSON string (the performance layer, `set_performance`).
//!
//! Note map: `"id"` string, `"key"` `i64` (0–127), `"start"` `i64` ticks,
//! `"len"` `i64` ticks (> 0), `"vel"` `f64` 0–1, `"detune"` `f64` semitones.
//!
//! Slot map: `"id"` string (informational — the map key is canonical),
//! `"track"` string (track id), `"variants"` `LoroList` of pattern-id
//! strings, `"active"` `i64`, `"keeper"` `i64` or `null`.
//!
//! Section map: `"id"` string (informational — the map key is
//! canonical), `"name"` string (non-empty, at most
//! [`NAME_MAX_CHARS`]), `"start"` `i64` ticks ≥ 0, `"end"` `i64` ticks
//! > `start`.
//!
//! Later milestones extend the same doc the same way: entity collections
//! are nested maps keyed by ID (e.g. `"audio"`), ordered things are
//! `LoroMovableList` (e.g. FX chains), and notes/points are plain lists
//! inside their pattern/lane map.
//!
//! # Origins and commit messages
//!
//! Every local mutation goes through [`ProjectDoc::commit`], which writes ops
//! in ONE Loro transaction and commits it with both a Loro commit origin
//! (event-only, not persisted) and a persisted commit message. The persisted
//! message is a JSON envelope `{"origin":"user:<peer>","msg":"<text>","c":<counter>}`
//! so the origin survives snapshot/export; [`ProjectDoc::history`] unwraps it.
//! `c` makes every envelope distinct — without it, contiguous same-label
//! changes merge into one change when pushed onto another doc's store.
//! Foreign commit messages that are not this envelope are passed through as
//! the label with `origin: None`.
//!
//! # Materialize is the trust boundary
//!
//! Remote ops and imported snapshots are untrusted. [`ProjectDoc::materialize`]
//! never panics on doc data: missing keys fall back to defaults silently,
//! wrong-typed values fall back to defaults with a warning, and
//! non-finite/out-of-range tempos are clamped with a warning.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;
use std::str::FromStr;

use loro::event::{Diff, DiffBatch};
use loro::{
    ChangeMeta, CommitOptions, Container, ContainerID, ContainerTrait, ExportMode, Frontiers,
    Index, JsonListOp, JsonMapOp, JsonMovableListOp, JsonOp, JsonOpContent, LoroDoc,
    LoroEncodeError, LoroError, LoroList, LoroMap, LoroMapValue, LoroResult, LoroValue,
    ValueOrContainer, VersionVector, ID,
};
use serde::Deserialize;

use crate::effects::{effect_params, instrument_param_range, sidechain_path};
use crate::model::MELODIC_ROOT_DEFAULT;
use crate::model::{
    slicer_max_markers, AudioDerivation, AudioFile, AutomationLane, AutomationPoint,
    AutomationTarget, ChatMsg, ChatRole, Clip, Effect, EffectKind, EnergyPoint, Instrument,
    KeySignature, LoopRegion, Metronome, Note, NotePerformance, Pad, PadMode, Pattern,
    PatternOrigin, Performance, PluginRef, Project, ResynthModel, ResynthMorphTarget,
    ResynthPartial, ReturnBus, SamplerMode, Section, Slot, Strip, Take, Track, TrackKind,
    TrackRole, AUTOMATION_LANES_MAX, AUTOMATION_POINTS_MAX, CHAT_CHIP_MAX_CHARS, CHAT_MAX_CHIPS,
    CHAT_TEXT_MAX_CHARS, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, DEFAULT_FADE_CURVE, DEFAULT_KEY_ROOT,
    DEFAULT_KEY_SCALE, DEFAULT_NAME, DEFAULT_PATTERN_LEN, DEFAULT_TEMPO, DEFAULT_VELOCITY,
    ENERGY_POINTS_MAX, FADE_CURVES, NAME_MAX_CHARS, PAD_ATTACK_MAX_MS, PAD_CHOKE_MAX,
    PAD_DECAY_MAX_MS, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB, PAD_PAN_MAX, PAD_PAN_MIN, PAD_PITCH_MAX,
    PAD_PITCH_MIN, PAD_RELEASE_DEFAULT_MS, PAD_RELEASE_MAX_MS, PATTERN_LEN_MAX, PATTERN_LEN_MIN,
    PATTERN_LEN_STEP, RESYNTH_ATTACK_MAX_MS, RESYNTH_BRIGHTNESS_MAX, RESYNTH_BRIGHTNESS_MIN,
    RESYNTH_DECAY_MAX, RESYNTH_DECAY_MIN, RESYNTH_MAX_ENV_POINTS, RESYNTH_MAX_PARTIALS,
    RESYNTH_NOISE_BANDS, RESYNTH_PARTIAL_GAIN_MAX, SCHEMA_VERSION, SEND_MAX_DB, SEND_MIN_DB,
    SLICER_ROOT_DEFAULT, STEP_TICKS, STRIP_FX_MAX, STRIP_PAN_MAX, STRIP_PAN_MIN,
    STRIP_VOLUME_MAX_DB, STRIP_VOLUME_MIN_DB, TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};
use crate::params::{synth_param, ParamKind, SYNTH_PARAMS};
use crate::theory;

/// Name of the root `LoroMap` holding project header fields.
const ROOT_PROJECT: &str = "project";
/// Root key of the `LoroMovableList` holding tracks in arrange order.
pub(crate) const K_TRACKS: &str = "tracks";
/// Root key of the `LoroMap` pattern-id → pattern.
pub(crate) const K_PATTERNS: &str = "patterns";
/// Root key of the `LoroMap` slot-id → slot.
pub(crate) const K_SLOTS: &str = "slots";
/// Root key of the `LoroMap` section-id → section (named ruler ranges).
pub(crate) const K_SECTIONS: &str = "sections";
/// Root key of the `LoroMap` tick-as-decimal-string → `f64` holding the
/// project's energy curve breakpoints (see [`crate::model::EnergyPoint`]).
pub(crate) const K_ENERGY: &str = "energy";
/// Root key of the `LoroMap` audio-id → audio file (imported media
/// metadata; the blob bytes live under the media dir named by `hash`).
pub(crate) const K_AUDIO: &str = "audio";
/// Root key of the loop-region value map.
pub(crate) const K_LOOP_REGION: &str = "loop_region";
/// Root key of the metronome value map.
pub(crate) const K_METRONOME: &str = "metronome";
/// Root key of the `LoroList` holding chat messages (oldest first).
pub(crate) const K_CHAT: &str = "chat";
/// Root key of the project-key value map (`{root, scale}`).
pub(crate) const K_KEY: &str = "key";
/// Root key of the `LoroMovableList` holding return buses in mixer
/// order.
pub(crate) const K_RETURNS: &str = "returns";
/// Root key of the master [`Strip`] map.
pub(crate) const K_MASTER: &str = "master";
/// The strip-map key on a track map and inside a return-bus map (the
/// root's master strip is the [`K_MASTER`] map itself).
pub(crate) const K_STRIP: &str = "strip";
/// The track-map key of the `LoroMovableList` holding the track's
/// automation lanes (docs/product.md §6.7).
pub(crate) const K_AUTOMATION: &str = "automation";

/// Prefix on the Loro commit origin for changes that live in the synced
/// doc but must stay out of the undo stack — transport commands such as
/// `set_loop`/`set_metronome` (see `.epoptes/state/decisions.md`). `Core`
/// registers it with `UndoManager::add_exclude_origin_prefix`, and
/// [`ProjectDoc::commit_transport`] writes it.
pub(crate) const TRANSPORT_ORIGIN_PREFIX: &str = "transport:";

/// Same mechanism as [`TRANSPORT_ORIGIN_PREFIX`] for `add_chat_message`:
/// chat lives in the synced doc but Ctrl+Z must never remove a message.
/// `Core` registers it with `UndoManager::add_exclude_origin_prefix`,
/// [`ProjectDoc::commit_chat`] writes it, and the persisted envelope
/// carries `"hidden":true` so `list_history` skips chat commits (the
/// history scrubber is for project moments).
pub(crate) const CHAT_ORIGIN_PREFIX: &str = "chat:";

/// Same mechanism as [`TRANSPORT_ORIGIN_PREFIX`] for `merge_branch`'s
/// merge record: the record lives in the synced doc and in
/// `list_history` (the ONE `"Merge …"` entry per merge), but a merge is
/// not undoable — the imported branch ops are remote ops (undo is
/// local-peer-scoped), so an undo step that reverted only the record
/// would mislead. `Core` registers it with
/// `UndoManager::add_exclude_origin_prefix`,
/// [`ProjectDoc::commit_merge`] writes it.
pub(crate) const MERGE_ORIGIN_PREFIX: &str = "merge:";

/// Root key of the `LoroList` holding merge records (provenance for the
/// branch UI and C-130's semantic-conflict pass): `merge_branch` pushes
/// `{from, into, at}` so `list_history` shows ONE labeled entry per
/// merge. Lives at the doc root, outside `"project"` — like
/// `project.chat` it is excluded from `restore_moment`'s diff
/// ([`ProjectDoc::diff_without_chat`]).
pub(crate) const K_MERGES: &str = "merges";

/// Who wrote a change: a human (`user:<peer>`) or an agent (`agent:<peer>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A human user; payload is their stable peer/device ID.
    User(String),
    /// An automated agent; payload is the peer/device ID it ran on.
    Agent(String),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Origin::User(peer) => write!(f, "user:{peer}"),
            Origin::Agent(peer) => write!(f, "agent:{peer}"),
        }
    }
}

/// Error returned when parsing an [`Origin`] string fails.
///
/// Expected format is `user:<peer>` or `agent:<peer>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginParseError;

impl fmt::Display for OriginParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid origin: expected \"user:<peer>\" or \"agent:<peer>\"")
    }
}

impl std::error::Error for OriginParseError {}

impl FromStr for Origin {
    type Err = OriginParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let Some((kind, peer)) = s.split_once(':') else {
            return Err(OriginParseError);
        };
        match kind {
            "user" => Ok(Origin::User(peer.to_string())),
            "agent" => Ok(Origin::Agent(peer.to_string())),
            _ => Err(OriginParseError),
        }
    }
}

/// Errors from document I/O (snapshot import/export and Loro writes).
#[derive(Debug)]
pub enum DocError {
    /// A Loro operation or import failed.
    Loro(LoroError),
    /// A snapshot export failed.
    Encode(LoroEncodeError),
    /// `since` was not an encoded version vector. Valid input comes only
    /// from [`ProjectDoc::version`] (or `Core::version`).
    BadVersion(LoroError),
    /// The blob was not a decodable update/snapshot. Valid input comes only
    /// from [`ProjectDoc::export_updates`] or [`ProjectDoc::snapshot`].
    BadUpdates(LoroError),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::Loro(e) => write!(f, "loro error: {e}"),
            DocError::Encode(e) => write!(f, "loro encode error: {e}"),
            DocError::BadVersion(e) => write!(
                f,
                "invalid version vector ({e}); pass bytes returned by version()/Core::version() or an empty slice for \"everything\""
            ),
            DocError::BadUpdates(e) => write!(
                f,
                "invalid update/snapshot blob ({e}); pass bytes returned by export_updates()/snapshot() or a project.loro file"
            ),
        }
    }
}

impl std::error::Error for DocError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DocError::Loro(e) => Some(e),
            DocError::Encode(e) => Some(e),
            DocError::BadVersion(e) => Some(e),
            DocError::BadUpdates(e) => Some(e),
        }
    }
}

impl From<LoroError> for DocError {
    fn from(e: LoroError) -> Self {
        DocError::Loro(e)
    }
}

impl From<LoroEncodeError> for DocError {
    fn from(e: LoroEncodeError) -> Self {
        DocError::Encode(e)
    }
}

/// Result of [`ProjectDoc::materialize`]: a valid typed [`Project`] plus a
/// warning for every doc value that had to be defaulted, clamped, or dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Materialized {
    /// The materialized project. Always valid; never partially populated.
    pub project: Project,
    /// Human/LLM-readable descriptions of doc data that did not match the schema.
    pub warnings: Vec<String>,
}

/// A `list_history` id resolved to a checkout target: the version
/// right after that change, its label, and whether the change is
/// hidden from project history (`chat` commits — not project
/// moments). `preview_moment`/`restore_moment` validate their `moment`
/// arg against this.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    /// Frontiers naming the doc version right after the change (the
    /// change's LAST op) — the `fork_at`/`diff` argument.
    pub frontiers: Frontiers,
    /// The change's commit label (never empty — [`history_entry`]'s
    /// fallback covers unlabeled foreign commits).
    pub message: String,
    /// `true` for commits hidden from `list_history` (`chat:`) — not a
    /// project-history moment.
    pub hidden: bool,
}

/// One entry in the change history, as returned by [`ProjectDoc::history`].
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// The change's first op ID, formatted as `"<counter>@<peer>"`.
    pub id: String,
    /// Parsed origin (`user:<peer>` / `agent:<peer>`), or `None` for changes
    /// committed without a RamiWebDAW origin envelope (e.g. foreign tools).
    pub origin: Option<Origin>,
    /// The human-readable commit label, or the raw commit message when it was
    /// not stored in the RamiWebDAW envelope format.
    pub message: String,
    /// Unix timestamp (seconds) recorded at commit time.
    pub timestamp: i64,
    /// Peer ID that authored the change.
    pub peer: u64,
    /// `true` when the change is not a project-history moment (`chat`
    /// commits): `history` still returns it but `list_history` skips it.
    pub hidden: bool,
}

/// One remote author's share of the changes an import merged — a
/// `list_peers` `recent_edits` row: which doc peer (or its agent)
/// touched which entities.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteEdit {
    /// Loro peer id that authored the imported changes.
    pub doc_peer: u64,
    /// `true` when the change's commit envelope origin is `agent:`
    /// (vs `user:`); foreign or unparsable envelopes read as `false`.
    pub agent: bool,
    /// Entity ids the changes touched — track, pattern, slot, clip,
    /// note, effect, automation-lane and section ids (plus audio and
    /// pad ids where a path resolves them) as `get_context`/
    /// `get_pattern` name them. Creating, editing or moving an entity
    /// reports its id; a deleted one is reported only when the op
    /// itself names the id (a keyed-collection map delete). Deduped in
    /// first-seen order, capped at [`REMOTE_EDIT_ENTITIES_MAX`].
    pub entities: Vec<String>,
}

/// Entity-id cap per [`RemoteEdit`] — a bigger burst still names its
/// author; the tail just isn't itemized for `list_peers`.
const REMOTE_EDIT_ENTITIES_MAX: usize = 64;

/// A RamiWebDAW project document backed by a single [`LoroDoc`].
///
/// All mutations go through [`ProjectDoc::commit`] so every change carries an
/// origin and a persisted commit message. Read the typed model with
/// [`ProjectDoc::materialize`].
#[derive(Debug)]
pub struct ProjectDoc {
    doc: LoroDoc,
}

impl Default for ProjectDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectDoc {
    /// Creates a fresh document with all defaults written as the first change
    /// (commit message `"New project"`, origin `user:<this doc's peer ID>`).
    pub fn new() -> Self {
        let doc = LoroDoc::new();
        doc.set_record_timestamp(true);
        // Never merge back-to-back commits: one command must stay one change,
        // even when the same command runs twice within the same second.
        doc.set_change_merge_interval(-1);
        let root = doc.get_map(ROOT_PROJECT);
        // These writes target a fresh attached map and cannot fail in practice;
        // if they ever did, the map just stays empty and materialize yields defaults.
        let _ = root.insert("schema_version", i64::from(SCHEMA_VERSION));
        let _ = root.insert("name", DEFAULT_NAME);
        let _ = root.insert("tempo_bpm", DEFAULT_TEMPO);
        let _ = root.insert(K_KEY, key_value(DEFAULT_KEY_ROOT, DEFAULT_KEY_SCALE));
        let origin = Origin::User(doc.peer_id().to_string());
        let first_counter = doc
            .oplog_vv()
            .get_last(doc.peer_id())
            .map(|c| c + 1)
            .unwrap_or(0);
        doc.commit_with(
            CommitOptions::new()
                .origin(&origin.to_string())
                .commit_msg(&commit_envelope(&origin, "New project", first_counter)),
        );
        Self { doc }
    }

    /// Loads a document from a snapshot produced by [`ProjectDoc::snapshot`].
    ///
    /// Returns `Err` for bytes that are not a valid Loro snapshot — this
    /// never panics on arbitrary input.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self, DocError> {
        let doc = LoroDoc::from_snapshot(bytes)?;
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(-1);
        Ok(Self { doc })
    }

    /// Exports the full document (history included) as snapshot bytes.
    ///
    /// Returns `Err` when the Loro export fails, so callers never write an
    /// empty or truncated snapshot to disk.
    pub fn snapshot(&self) -> Result<Vec<u8>, DocError> {
        Ok(self.doc.export(ExportMode::snapshot())?)
    }

    /// This document's Loro peer ID.
    pub fn peer_id(&self) -> u64 {
        self.doc.peer_id()
    }

    /// The oplog version vector, encoded as opaque bytes — "what this doc
    /// already knows".
    ///
    /// This is the sync token peers exchange: pass a peer's `version()` bytes
    /// to this doc's [`ProjectDoc::export_updates`] to get exactly the ops
    /// that peer is missing. Persist it, don't parse it.
    pub fn version(&self) -> Vec<u8> {
        self.doc.oplog_vv().encode()
    }

    /// Exports the ops `since` does not cover as a Loro update blob.
    ///
    /// `since` is an encoded version vector from a peer's
    /// [`ProjectDoc::version`]; an empty slice exports the whole history.
    /// Returns `Err` for `since` bytes that are not a valid version vector —
    /// nothing is partially written. Pass the blob to a peer's
    /// [`ProjectDoc::import_updates`].
    pub fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, DocError> {
        let vv = if since.is_empty() {
            VersionVector::default()
        } else {
            VersionVector::decode(since).map_err(DocError::BadVersion)?
        };
        Ok(self.doc.export(ExportMode::updates(&vv))?)
    }

    /// Merges a remote update/snapshot blob (from a peer's
    /// [`ProjectDoc::export_updates`] or [`ProjectDoc::snapshot`]) into this
    /// document.
    ///
    /// Garbage bytes return `Err` and change nothing: Loro validates the blob
    /// before applying any op, and a failed import rolls back atomically.
    /// The *content* stays untrusted — always read state through
    /// [`ProjectDoc::materialize`], which clamps and warns.
    pub fn import_updates(&self, bytes: &[u8]) -> Result<(), DocError> {
        self.doc.import(bytes).map_err(DocError::BadUpdates)?;
        Ok(())
    }

    /// Duplicates this document: same content and history, but a NEW random
    /// Loro peer id, so ops the fork writes never collide with the source
    /// doc's. This is how branches diverge (see architecture §3.2); merge
    /// back later with [`ProjectDoc::export_updates`] +
    /// [`ProjectDoc::import_updates`].
    pub fn fork(&self) -> ProjectDoc {
        let doc = self.doc.fork();
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(-1);
        Self { doc }
    }

    /// Forks this document at `frontiers`: a new [`ProjectDoc`] (new
    /// random peer id) holding only the history up to that version —
    /// the read-only snapshot `preview_moment` materializes (see
    /// architecture §3.2). The source doc is untouched.
    ///
    /// `Err` for frontiers this doc does not know — callers resolve
    /// them through [`ProjectDoc::moment`], which only yields frontiers
    /// from this doc's own history.
    pub fn fork_at(&self, frontiers: &Frontiers) -> Result<Self, DocError> {
        let doc = self.doc.fork_at(frontiers).map_err(DocError::Loro)?;
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(-1);
        Ok(Self { doc })
    }

    /// The current state frontiers — the "now" end of a restore diff.
    pub fn state_frontiers(&self) -> Frontiers {
        self.doc.state_frontiers()
    }

    /// Runs `write` against the root `"project"` map inside ONE Loro
    /// transaction, then commits it with `origin` (both as the Loro commit
    /// origin and embedded in the persisted commit message envelope) and
    /// `message` as the human-readable label.
    ///
    /// This is the only way commands write state: one command = one change =
    /// one history entry / one undo step.
    pub fn commit<F>(&self, origin: Origin, message: &str, write: F) -> Result<(), DocError>
    where
        F: FnOnce(&LoroMap) -> LoroResult<()>,
    {
        let root = self.doc.get_map(ROOT_PROJECT);
        write(&root)?;
        self.doc.commit_with(
            CommitOptions::new()
                .origin(&origin.to_string())
                .commit_msg(&commit_envelope(&origin, message, self.next_op_counter())),
        );
        Ok(())
    }

    /// Like [`ProjectDoc::commit`] but the Loro commit origin is
    /// `"{TRANSPORT_ORIGIN_PREFIX}{origin}"`, so an `UndoManager`
    /// configured with `add_exclude_origin_prefix(TRANSPORT_ORIGIN_PREFIX)`
    /// never records the change — `undo`/`redo` skip it. The persisted
    /// envelope still carries the true `origin`, so history attribution
    /// and labels are unchanged.
    pub(crate) fn commit_transport<F>(
        &self,
        origin: Origin,
        message: &str,
        write: F,
    ) -> Result<(), DocError>
    where
        F: FnOnce(&LoroMap) -> LoroResult<()>,
    {
        let root = self.doc.get_map(ROOT_PROJECT);
        write(&root)?;
        self.doc.commit_with(
            CommitOptions::new()
                .origin(&format!("{TRANSPORT_ORIGIN_PREFIX}{origin}"))
                .commit_msg(&commit_envelope(&origin, message, self.next_op_counter())),
        );
        Ok(())
    }

    /// Like [`ProjectDoc::commit_transport`] but for `add_chat_message`:
    /// the Loro commit origin is `"{CHAT_ORIGIN_PREFIX}{origin}"`, so an
    /// `UndoManager` configured with
    /// `add_exclude_origin_prefix(CHAT_ORIGIN_PREFIX)` never records the
    /// change — undo/redo never remove chat, not even inside a
    /// `begin_tx`/`end_tx` group. The persisted envelope keeps the true
    /// `origin` and is marked hidden so `list_history` skips the commit
    /// while [`ProjectDoc::history`] still shows it.
    pub(crate) fn commit_chat<F>(
        &self,
        origin: Origin,
        message: &str,
        write: F,
    ) -> Result<(), DocError>
    where
        F: FnOnce(&LoroMap) -> LoroResult<()>,
    {
        let root = self.doc.get_map(ROOT_PROJECT);
        write(&root)?;
        self.doc.commit_with(
            CommitOptions::new()
                .origin(&format!("{CHAT_ORIGIN_PREFIX}{origin}"))
                .commit_msg(&commit_envelope_hidden(
                    &origin,
                    message,
                    self.next_op_counter(),
                )),
        );
        Ok(())
    }

    /// `merge_branch`'s record commit: appends `record` (a
    /// `{from, into, at}` map) to the root [`K_MERGES`] list as ONE
    /// change labeled `message` (`"Merge <from> into <into>"`) — the
    /// single history entry a merge leaves. The Loro commit origin is
    /// `"{MERGE_ORIGIN_PREFIX}{origin}"` so the record never becomes an
    /// undo step: the merge itself cannot be undone (the imported
    /// branch ops are remote ops on this doc), so an undoable record
    /// would only remove the log line, not the merge.
    pub(crate) fn commit_merge(
        &self,
        origin: Origin,
        message: &str,
        record: LoroValue,
    ) -> Result<(), DocError> {
        self.doc.get_list(K_MERGES).push(record)?;
        self.doc.commit_with(
            CommitOptions::new()
                .origin(&format!("{MERGE_ORIGIN_PREFIX}{origin}"))
                .commit_msg(&commit_envelope(&origin, message, self.next_op_counter())),
        );
        Ok(())
    }

    /// The change history of this document, oldest first, newest last.
    ///
    /// Powers the `list_history` command / history scrubber: each entry has a
    /// stable change ID, the persisted origin + label, a commit timestamp, and
    /// the authoring peer.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let ids: Vec<loro::ID> = self.doc.oplog_frontiers().iter().collect();
        let mut entries = Vec::new();
        let mut visit = |meta: ChangeMeta| {
            entries.push(history_entry(&meta));
            ControlFlow::Continue(())
        };
        // Traversal order is newest→oldest; reverse for newest-last.
        let _ = self.doc.travel_change_ancestors(&ids, &mut visit);
        entries.reverse();
        entries
    }

    /// Resolves a `list_history` id (`"<counter>@<peer>"`, a change's
    /// FIRST op) to its [`Moment`]: the frontiers right after the
    /// change, its label, and its hidden flag.
    ///
    /// `None` for ids that do not parse, that name no change this doc
    /// knows, or that land mid-change (moment ids are change starts,
    /// exactly what `history`/`list_history` report). Never panics on
    /// bad input — callers turn `None` into an error listing the valid
    /// ids.
    pub fn moment(&self, id: &str) -> Option<Moment> {
        let id = ID::try_from(id).ok()?;
        let meta = self.doc.get_change(id)?;
        // `get_change` resolves any op id inside a change to that
        // change; a moment id must name the change's first op.
        if meta.id != id {
            return None;
        }
        let last = meta
            .id
            .counter
            .saturating_add(meta.len.min(i32::MAX as usize) as i32 - 1);
        let (_, message, hidden) = parse_commit_envelope(meta.message.as_deref().unwrap_or(""));
        Some(Moment {
            frontiers: Frontiers::from_id(ID::new(meta.id.peer, last)),
            message: label_or_fallback(message, meta.id),
            hidden,
        })
    }

    /// The remote-authored changes merged since `before` — one entry
    /// per authoring doc peer + agent flag, in order, with the entity
    /// ids the ops touched.
    ///
    /// `before` is this doc's version BEFORE an import (bytes from
    /// [`ProjectDoc::version`]); an empty slice means all known
    /// history. The op stream comes from Loro's JSON update export
    /// between the two versions; each op's container path
    /// (`get_path_to_container`) maps it to the entity ids the UI
    /// knows, and op payloads add ids a path alone cannot name (a
    /// keyed-collection delete's key, a list insert's new member).
    /// Changes authored by this doc's own peer are never reported.
    ///
    /// Cosmetic sync metadata: never fails and never panics on
    /// untrusted or foreign ops — a bad `before` or an unexportable
    /// history just yields an empty list.
    pub fn remote_edits(&self, before: &[u8]) -> Vec<RemoteEdit> {
        let start = if before.is_empty() {
            VersionVector::default()
        } else {
            match VersionVector::decode(before) {
                Ok(v) => v,
                Err(_) => return Vec::new(),
            }
        };
        let Ok(schema) = self
            .doc
            .export_json_updates_without_peer_compression(&start, &self.doc.oplog_vv())
        else {
            return Vec::new();
        };
        let own = self.doc.peer_id();
        let mut edits: Vec<RemoteEdit> = Vec::new();
        let mut seen: Vec<HashSet<String>> = Vec::new();
        let mut index: HashMap<(u64, bool), usize> = HashMap::new();
        for change in &schema.changes {
            let peer = change.id.peer;
            if peer == own {
                continue;
            }
            let (origin, _, _) = parse_commit_envelope(change.msg.as_deref().unwrap_or(""));
            let agent = matches!(origin, Some(Origin::Agent(_)));
            let i = *index.entry((peer, agent)).or_insert_with(|| {
                edits.push(RemoteEdit {
                    doc_peer: peer,
                    agent,
                    entities: Vec::new(),
                });
                seen.push(HashSet::new());
                edits.len() - 1
            });
            for op in &change.ops {
                self.op_entities(op, &mut edits[i].entities, &mut seen[i]);
            }
        }
        edits
    }

    /// Every entity id one imported op touches: the ids its
    /// container's path passes through plus ids the op payload itself
    /// names.
    fn op_entities(&self, op: &JsonOp, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        if let Some(path) = self.doc.get_path_to_container(&op.container) {
            let indices: Vec<Index> = path.into_iter().map(|(_, i)| i).collect();
            self.path_entities(&indices, out, seen);
        }
        match &op.content {
            JsonOpContent::Map(map) => {
                let (key, value) = match map {
                    JsonMapOp::Insert { key, value } => (key, Some(value)),
                    JsonMapOp::Delete { key } => (key, None),
                };
                // A write on a keyed collection map names the member
                // id — insert or delete (a delete is the only place a
                // removed entity's id is still known).
                if self.is_entity_key_map(&op.container) {
                    push_entity(out, seen, key.clone());
                }
                if let Some(LoroValue::Container(cid)) = value {
                    self.entities_at(cid, out, seen);
                }
            }
            JsonOpContent::List(JsonListOp::Insert { value, .. })
            | JsonOpContent::MovableList(JsonMovableListOp::Insert { value, .. }) => {
                for v in value {
                    if let LoroValue::Container(cid) = v {
                        self.entities_at(cid, out, seen);
                    }
                }
            }
            JsonOpContent::MovableList(JsonMovableListOp::Set {
                value: LoroValue::Container(cid),
                ..
            }) => self.entities_at(cid, out, seen),
            JsonOpContent::MovableList(JsonMovableListOp::Move { to, .. }) => {
                // The element landed at `to` — reading that slot in
                // the current doc names the moved entity.
                if let Some(path) = self.doc.get_path_to_container(&op.container) {
                    let mut indices: Vec<Index> = path.into_iter().map(|(_, i)| i).collect();
                    indices.push(Index::Seq(*to as usize));
                    self.push_id_at(&indices, out, seen);
                }
            }
            // List/text/tree deletes (the removed id is not in the
            // op) and tree/future ops: nothing else to name.
            _ => {}
        }
    }

    /// Whether `cid` is one of the entity-keyed collection maps
    /// (`project.patterns`/`slots`/`sections`/`audio`) — where a Map
    /// op's key IS the member's entity id.
    fn is_entity_key_map(&self, cid: &ContainerID) -> bool {
        let Some(path) = self.doc.get_path_to_container(cid) else {
            return false;
        };
        path.len() == 2
            && matches!(&path[0].1, Index::Key(k) if k.as_str() == ROOT_PROJECT)
            && matches!(&path[1].1, Index::Key(k) if is_entity_collection(k.as_str()))
    }

    /// Entity ids implied by a touched container's path: a member of
    /// a keyed collection reports its map key; every `Seq`-addressed
    /// map on the path (list and movable-list members) reports its
    /// own `"id"` field.
    fn path_entities(&self, indices: &[Index], out: &mut Vec<String>, seen: &mut HashSet<String>) {
        if !matches!(indices.first(), Some(Index::Key(k)) if k.as_str() == ROOT_PROJECT) {
            return;
        }
        let Some(Index::Key(collection)) = indices.get(1) else {
            return;
        };
        let collection = collection.as_str();
        // Chat is synced but is not a project entity the UI flashes.
        if collection == K_CHAT {
            return;
        }
        if is_entity_collection(collection) {
            if let Some(Index::Key(id)) = indices.get(2) {
                push_entity(out, seen, id.to_string());
            }
        }
        for (level, index) in indices.iter().enumerate().skip(2) {
            if matches!(index, Index::Seq(_)) {
                self.push_id_at(&indices[..=level], out, seen);
            }
        }
    }

    /// The entity ids a container value's own path names — a list
    /// insert's new member map or a map-inserted child container.
    fn entities_at(&self, cid: &ContainerID, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        let Some(path) = self.doc.get_path_to_container(cid) else {
            return;
        };
        let indices: Vec<Index> = path.into_iter().map(|(_, i)| i).collect();
        self.path_entities(&indices, out, seen);
    }

    /// The `"id"` of the map at `indices` (a `Seq`-addressed entity:
    /// track, clip, note, effect, lane, pad, return) — or a string
    /// list member (`slot.variants` holds pattern ids).
    fn push_id_at(&self, indices: &[Index], out: &mut Vec<String>, seen: &mut HashSet<String>) {
        match self.doc.get_by_path(indices) {
            Some(ValueOrContainer::Container(Container::Map(m))) => {
                if let Some(ValueOrContainer::Value(LoroValue::String(id))) = m.get("id") {
                    push_entity(out, seen, id.to_string());
                }
            }
            Some(ValueOrContainer::Value(LoroValue::String(id))) => {
                push_entity(out, seen, id.to_string());
            }
            _ => {}
        }
    }

    /// `diff(from, to)` minus every op touching `project.chat` and the
    /// root [`K_MERGES`] list: the batch `restore_moment` applies so
    /// chat messages and merge records logged after the moment survive
    /// — restore rewrites project state only (the merge's imported ops
    /// are remote ops a restore cannot revert either way, so keeping
    /// their records is the consistent choice).
    ///
    /// Chat is a mergeable list on the root map: the list's own diff
    /// entry is dropped by its container id, and the `"chat"` key is
    /// stripped from the root map's delta (the marker the first message
    /// created — deleting it would orphan the list). The merge log is
    /// a root list: its diff entry is dropped by its container id, and
    /// diffs on its children become unreachable so `apply_diff` skips
    /// them. `is_full_state` is preserved so re-activated
    /// mergeable children apply exactly like a plain
    /// [`LoroDoc::diff`] batch.
    pub(crate) fn diff_without_chat(
        &self,
        from: &Frontiers,
        to: &Frontiers,
    ) -> Result<DiffBatch, DocError> {
        let batch = self.doc.diff(from, to).map_err(DocError::Loro)?;
        let root = self.doc.get_map(ROOT_PROJECT);
        let root_id = root.id();
        let chat_id = match root.get(K_CHAT) {
            Some(ValueOrContainer::Container(c)) => Some(c.id()),
            _ => None,
        };
        // Root containers exist implicitly — reading the id emits no op.
        let merges_id = self.doc.get_list(K_MERGES).id();
        let mut out = DiffBatch::default();
        out.set_full_state(batch.is_full_state());
        for (cid, diff) in batch.iter() {
            if Some(cid) == chat_id.as_ref() || cid == &merges_id {
                continue;
            }
            let diff = match (cid == &root_id, diff) {
                (true, Diff::Map(delta)) => {
                    let mut delta = delta.clone();
                    delta.updated.remove(K_CHAT);
                    Diff::Map(delta)
                }
                (_, d) => d.clone(),
            };
            // `push` only fails on a duplicate container id, which the
            // batch's own iteration can never yield.
            let _ = out.push(cid.clone(), diff);
        }
        Ok(out)
    }

    /// Applies `diff` as ONE commit carrying `origin` + `message` — the
    /// way `restore_moment` writes the reverted state as new ops
    /// through the normal commit path: one change, one history entry,
    /// one undo step. `apply_diff` is all-or-nothing, so `Err` leaves
    /// the doc (and the staged commit options) untouched.
    pub(crate) fn commit_diff(
        &self,
        origin: Origin,
        message: &str,
        diff: DiffBatch,
    ) -> Result<(), DocError> {
        let raw = self.raw_doc();
        raw.set_next_commit_options(self.commit_options(&origin, message));
        if let Err(e) = raw.apply_diff(diff) {
            // The batch rolled back; drop the staged options so they
            // cannot leak into an unrelated commit.
            raw.clear_next_commit_options();
            return Err(DocError::Loro(e));
        }
        raw.commit();
        Ok(())
    }

    /// Materializes the doc into a typed [`Project`].
    ///
    /// This is the trust boundary for remote ops and loaded snapshots: it
    /// never panics on doc data. Missing keys become defaults, wrong-typed
    /// values become defaults + a warning, tempo is clamped to
    /// [`TEMPO_MIN`]..=[`TEMPO_MAX`] (NaN → [`DEFAULT_TEMPO`]) with a warning,
    /// and a name that is empty/whitespace or longer than [`NAME_MAX_CHARS`]
    /// is defaulted/truncated with a warning. Entities with invalid
    /// structure (no id, non-positive lengths, unknown kinds) or dangling
    /// references (slot → missing track/pattern, clip → missing slot) are
    /// dropped with a warning; out-of-range numbers are clamped with a
    /// warning. The returned [`Project`] always satisfies the command-side
    /// validity invariants.
    pub fn materialize(&self) -> Materialized {
        let mut warnings = Vec::new();
        let mut project = Project::default();

        let root = match self.doc.get_by_str_path(ROOT_PROJECT) {
            Some(ValueOrContainer::Container(Container::Map(m))) => Some(m),
            Some(other) => {
                warnings.push(format!(
                    "root \"{ROOT_PROJECT}\" is {}, expected a map; using default project",
                    describe(&other)
                ));
                None
            }
            // Root map absent (never written): every key defaults below.
            None => Some(self.doc.get_map(ROOT_PROJECT)),
        };

        let Some(root) = root else {
            return Materialized { project, warnings };
        };

        project.schema_version = read_schema_version(&root, &mut warnings);
        project.name = read_name(&root, &mut warnings);
        project.tempo_bpm = read_tempo(&root, &mut warnings);
        project.key = read_key(&root, &mut warnings);
        project.loop_region = read_loop_region(&root, &mut warnings);
        project.metronome = read_metronome(&root, &mut warnings);
        project.chat = read_chat(&root, &mut warnings);
        project.sections = read_sections(&root, &mut warnings);
        project.energy = read_energy(&root, &mut warnings);
        project.audio = read_audio(&root, &mut warnings);

        // Returns and master before tracks: send levels inside strips
        // validate against the materialized return ids.
        project.returns = read_returns(&root, &mut warnings);
        let return_ids: HashSet<&str> = project.returns.iter().map(|r| r.id.as_str()).collect();
        project.master = read_master(&root, &return_ids, &mut warnings);

        // Tracks first (their clips are cross-checked once slots exist),
        // then patterns, then slots whose cross-references are validated
        // against both. Audio clips and slicer instruments validate their
        // audio refs against the files read just above.
        let mut tracks = read_tracks(&root, &mut warnings, &project.audio, &return_ids);
        project.patterns = read_patterns(&root, &mut warnings);
        let track_ids: HashSet<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
        let pattern_ids: HashSet<&str> = project.patterns.keys().map(String::as_str).collect();
        project.slots = read_slots(&root, &mut warnings, &track_ids, &pattern_ids);

        // Sidechain sources point at tracks — a dangling one clears.
        // (An owned id set: `track_ids` borrows `tracks` for `read_slots`.)
        let track_id_set: HashSet<String> = tracks.iter().map(|t| t.id.clone()).collect();
        for track in &mut tracks {
            let ctx = format!("track \"{}\"", track.id);
            fix_sidechains(&mut track.strip, &ctx, &track_id_set, &mut warnings);
        }
        for bus in &mut project.returns {
            let ctx = format!("return \"{}\"", bus.id);
            fix_sidechains(&mut bus.strip, &ctx, &track_id_set, &mut warnings);
        }
        fix_sidechains(
            &mut project.master,
            "project.master",
            &track_id_set,
            &mut warnings,
        );

        // Commands reject sidechain cycles, but remote/merged ops can
        // still write one — break it deterministically before the
        // engine ever sees it.
        break_sidechain_cycles(&mut tracks, &mut warnings);

        // Clips are the last link: drop duplicates and pattern clips
        // pointing at a slot that did not materialize.
        let slot_ids: HashSet<&str> = project.slots.keys().map(String::as_str).collect();
        let mut clip_ids: HashSet<String> = HashSet::new();
        for track in &mut tracks {
            let tid = track.id.clone();
            track.clips.retain(|c| {
                let (id, slot) = match c {
                    Clip::PatternClip { id, slot, .. } => (id, Some(slot.as_str())),
                    Clip::AudioClip { id, .. } => (id, None),
                };
                if !clip_ids.insert(id.clone()) {
                    warnings.push(format!(
                        "clip \"{id}\" on track \"{tid}\": duplicate clip id; dropped"
                    ));
                    return false;
                }
                if let Some(slot) = slot {
                    if !slot_ids.contains(slot) {
                        warnings.push(format!(
                            "clip \"{id}\" on track \"{tid}\" references missing slot \"{slot}\"; dropped"
                        ));
                        return false;
                    }
                }
                true
            });
            // The pattern offset is only meaningful inside the loop:
            // wrap it into the active pattern's length. The pattern
            // loops, so wrapping (not clamping to len-1) keeps the
            // intended audio. Nothing is dropped here — the clip stays.
            for c in &mut track.clips {
                let Clip::PatternClip {
                    id, slot, offset, ..
                } = c
                else {
                    continue;
                };
                let plen = project
                    .slots
                    .get(slot.as_str())
                    .and_then(|s| s.variants.get(s.active))
                    .and_then(|pid| project.patterns.get(pid))
                    .map(|p| p.length_ticks);
                if let Some(plen) = plen {
                    if *offset >= plen {
                        let wrapped = *offset % plen;
                        warnings.push(format!(
                            "clip \"{id}\" on track \"{tid}\" offset is {offset}, outside 0–{}; wrapped to {wrapped}",
                            plen - 1
                        ));
                        *offset = wrapped;
                    }
                }
            }
        }
        project.tracks = tracks;

        if project.schema_version > SCHEMA_VERSION {
            warnings.push(format!(
                "project.schema_version is {}, newer than supported {SCHEMA_VERSION}",
                project.schema_version
            ));
        }

        Materialized { project, warnings }
    }

    /// Commit options carrying `origin` plus the persisted message envelope.
    ///
    /// For writes that cannot go through [`ProjectDoc::commit`] because the
    /// ops are generated elsewhere (undo/redo), stage these on the doc with
    /// `raw_doc().set_next_commit_options(...)` before the change lands so the
    /// history entry keeps its origin and label.
    pub(crate) fn commit_options(&self, origin: &Origin, message: &str) -> CommitOptions {
        CommitOptions::new()
            .origin(&origin.to_string())
            .commit_msg(&commit_envelope(origin, message, self.next_op_counter()))
    }

    /// The counter this peer's next op will take — unique per commit, used
    /// to make every persisted envelope distinct.
    fn next_op_counter(&self) -> i32 {
        self.doc
            .oplog_vv()
            .get_last(self.doc.peer_id())
            .map(|c| c + 1)
            .unwrap_or(0)
    }

    /// Escape hatch to the underlying [`LoroDoc`].
    ///
    /// For tests (writing invalid data to exercise materialize) and the sync
    /// layer only. Commands must use [`ProjectDoc::commit`], never this.
    pub fn raw_doc(&self) -> &LoroDoc {
        &self.doc
    }
}

/// Builds the persisted commit message envelope `{"origin":"…","msg":"…","c":<counter>}`.
///
/// `c` is the counter the peer's next op takes, making every commit's
/// envelope distinct: Loro merges contiguous same-message changes within
/// its timestamp window when ops are PUSHED onto another doc's store
/// (merge_interval is 0 there), which would partition history differently
/// on each peer and break convergence. `history` parses only
/// `origin`/`msg`, so `c` is invisible in labels.
fn commit_envelope(origin: &Origin, message: &str, counter: i32) -> String {
    serde_json::json!({ "origin": origin.to_string(), "msg": message, "c": counter }).to_string()
}

/// [`commit_envelope`] plus `"hidden":true` — the change stays in the
/// doc and in [`ProjectDoc::history`] but `list_history` skips it (chat
/// is not a project-history moment). Undo exclusion is a separate
/// mechanism: the Loro commit origin prefix.
fn commit_envelope_hidden(origin: &Origin, message: &str, counter: i32) -> String {
    serde_json::json!({ "origin": origin.to_string(), "msg": message, "c": counter, "hidden": true })
        .to_string()
}

/// The `"key"` root value: a plain value map `{root, scale}` — a value
/// (not a container) because `set_key` always writes both fields
/// atomically, like `loop_region`/`metronome`.
pub(crate) fn key_value(root: &str, scale: &str) -> LoroValue {
    LoroValue::Map(
        vec![
            ("root".to_string(), LoroValue::String(root.into())),
            ("scale".to_string(), LoroValue::String(scale.into())),
        ]
        .into(),
    )
}

/// Sets `key = value` guaranteeing the change contains at least one op even
/// when the value is unchanged: Loro skips an `insert` whose value equals the
/// current one, and a change with no ops leaves no history entry — one
/// command must stay one change even when the same command repeats
/// back-to-back. `delete` always emits an op.
pub(crate) fn insert_forcing_op(
    root: &LoroMap,
    key: &str,
    value: impl Into<LoroValue>,
) -> LoroResult<()> {
    root.delete(key)?;
    root.insert(key, value)
}

/// Splits a persisted commit message into `(origin, label, hidden)`.
/// Messages that are not RamiWebDAW envelopes pass through with
/// `origin: None`, `hidden: false`.
fn parse_commit_envelope(raw: &str) -> (Option<Origin>, String, bool) {
    #[derive(Deserialize)]
    struct Envelope {
        origin: Option<String>,
        msg: Option<String>,
        hidden: Option<bool>,
    }

    match serde_json::from_str::<Envelope>(raw) {
        Ok(e) if e.origin.is_some() || e.msg.is_some() => (
            e.origin.and_then(|s| s.parse().ok()),
            e.msg.unwrap_or_default(),
            e.hidden.unwrap_or(false),
        ),
        _ => (None, raw.to_string(), false),
    }
}

fn history_entry(meta: &ChangeMeta) -> HistoryEntry {
    let (origin, message, hidden) = parse_commit_envelope(meta.message.as_deref().unwrap_or(""));
    HistoryEntry {
        id: meta.id.to_string(),
        origin,
        message: label_or_fallback(message, meta.id),
        timestamp: meta.timestamp,
        peer: meta.id.peer,
        hidden,
    }
}

/// The `project.*` collections whose member map keys ARE entity ids.
/// Everything else keyed under `project` (`energy` tick keys, `sends`
/// return ids, `row_lengths` midi keys) is not an entity and reports
/// nothing.
fn is_entity_collection(key: &str) -> bool {
    matches!(key, K_PATTERNS | K_SLOTS | K_SECTIONS | K_AUDIO)
}

/// Appends `id` to `out` deduped (via `seen`), honoring
/// [`REMOTE_EDIT_ENTITIES_MAX`].
fn push_entity(out: &mut Vec<String>, seen: &mut HashSet<String>, id: String) {
    if out.len() >= REMOTE_EDIT_ENTITIES_MAX || !seen.insert(id.clone()) {
        return;
    }
    out.push(id);
}

/// A change's display label: the envelope `msg`, or a
/// `"Change <counter>@<peer>"` fallback when the commit carried no
/// label (a foreign tool committing without our envelope, or an
/// envelope missing `msg`) — `list_history` never shows a blank row.
fn label_or_fallback(message: String, id: ID) -> String {
    if message.is_empty() {
        format!("Change {id}")
    } else {
        message
    }
}

fn describe(voc: &ValueOrContainer) -> String {
    match voc {
        ValueOrContainer::Value(v) => describe_value(v),
        ValueOrContainer::Container(c) => format!("a {:?} container", c.get_type()),
    }
}

fn describe_value(v: &LoroValue) -> String {
    match v {
        LoroValue::Null => "null".to_string(),
        LoroValue::Bool(_) => "a bool".to_string(),
        LoroValue::I64(_) | LoroValue::Double(_) => "a number".to_string(),
        LoroValue::String(_) => "a string".to_string(),
        LoroValue::Binary(_) => "binary data".to_string(),
        LoroValue::List(_) => "a list".to_string(),
        LoroValue::Map(_) => "a map".to_string(),
        LoroValue::Container(id) => format!("a container reference ({id:?})"),
    }
}

fn read_schema_version(root: &LoroMap, warnings: &mut Vec<String>) -> u32 {
    match root.get("schema_version") {
        None => SCHEMA_VERSION,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) if (0..=u32::MAX as i64).contains(&v) => {
            v as u32
        }
        Some(other) => {
            warnings.push(format!(
                "project.schema_version is {}, expected an integer 0..={}; using {SCHEMA_VERSION}",
                describe(&other),
                u32::MAX
            ));
            SCHEMA_VERSION
        }
    }
}

fn read_name(root: &LoroMap, warnings: &mut Vec<String>) -> String {
    let raw = match root.get("name") {
        None => return DEFAULT_NAME.to_string(),
        Some(ValueOrContainer::Value(LoroValue::String(s))) => s.to_string(),
        Some(other) => {
            warnings.push(format!(
                "project.name is {}, expected a string; using \"{DEFAULT_NAME}\"",
                describe(&other)
            ));
            return DEFAULT_NAME.to_string();
        }
    };

    if raw.trim().is_empty() {
        warnings.push(format!(
            "project.name is empty or whitespace; using \"{DEFAULT_NAME}\""
        ));
        return DEFAULT_NAME.to_string();
    }
    let len = raw.chars().count();
    if len > NAME_MAX_CHARS {
        warnings.push(format!(
            "project.name is {len} characters, above {NAME_MAX_CHARS}; truncated"
        ));
        return raw.chars().take(NAME_MAX_CHARS).collect();
    }
    raw
}

fn read_tempo(root: &LoroMap, warnings: &mut Vec<String>) -> f64 {
    let raw = match root.get("tempo_bpm") {
        None => return DEFAULT_TEMPO,
        Some(ValueOrContainer::Value(LoroValue::Double(v))) => v,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) => v as f64,
        Some(other) => {
            warnings.push(format!(
                "project.tempo_bpm is {}, expected a number; using {DEFAULT_TEMPO}",
                describe(&other)
            ));
            return DEFAULT_TEMPO;
        }
    };

    if raw.is_nan() {
        warnings.push(format!("project.tempo_bpm is NaN; using {DEFAULT_TEMPO}"));
        DEFAULT_TEMPO
    } else if raw < TEMPO_MIN {
        warnings.push(format!(
            "project.tempo_bpm is {raw}, below {TEMPO_MIN}; clamped to {TEMPO_MIN}"
        ));
        TEMPO_MIN
    } else if raw > TEMPO_MAX {
        warnings.push(format!(
            "project.tempo_bpm is {raw}, above {TEMPO_MAX}; clamped to {TEMPO_MAX}"
        ));
        TEMPO_MAX
    } else {
        raw
    }
}

// ---------- entity readers (materialize trust boundary) ----------
//
// Convention: a missing field falls back silently, a wrong-typed or
// out-of-range field is repaired (defaulted/clamped) with a warning, and a
// structurally invalid or dangling entity is dropped with a warning. All
// warnings name the entity (`track "abc".notes[2].len`) so a peer bug is
// easy to find in `get_context` → `warnings`.

/// `Some` for a map-container element, `None` + warning otherwise.
fn element_map<'a>(
    el: &'a ValueOrContainer,
    ctx: &str,
    warnings: &mut Vec<String>,
) -> Option<&'a LoroMap> {
    match el {
        ValueOrContainer::Container(Container::Map(m)) => Some(m),
        other => {
            warnings.push(format!(
                "{ctx} is {}, expected a map; dropped",
                describe(other)
            ));
            None
        }
    }
}

/// Required string field: missing or wrong-typed → `None` + warning.
fn req_str(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<String> {
    match m.get(key) {
        Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {
            warnings.push(format!("{ctx}.{key} is missing, expected a string"));
            None
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a string",
                describe(&other)
            ));
            None
        }
    }
}

/// Required non-empty id field; `None` means drop the entity.
fn req_id(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Option<String> {
    match req_str(m, "id", ctx, warnings) {
        Some(s) if !s.is_empty() => Some(s),
        Some(_) => {
            warnings.push(format!("{ctx}.id is empty; dropped"));
            None
        }
        None => None,
    }
}

/// Optional string field: missing → `None` silently; wrong type → warn.
fn opt_str(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<String> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a string",
                describe(&other)
            ));
            None
        }
    }
}

/// Optional integer field (accepts integral doubles).
fn opt_i64(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<i64> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) => Some(v),
        Some(ValueOrContainer::Value(LoroValue::Double(v)))
            if v.fract() == 0.0 && v >= i64::MIN as f64 && v <= i64::MAX as f64 =>
        {
            Some(v as i64)
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected an integer",
                describe(&other)
            ));
            None
        }
    }
}

/// Optional float field (accepts integers).
fn opt_f64(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<f64> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) => Some(v as f64),
        Some(ValueOrContainer::Value(LoroValue::Double(v))) => Some(v),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a number",
                describe(&other)
            ));
            None
        }
    }
}

/// Optional bool field.
fn opt_bool(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<bool> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Value(LoroValue::Bool(b))) => Some(b),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a bool",
                describe(&other)
            ));
            None
        }
    }
}

/// Optional list-container field.
fn opt_list(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<LoroList> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Container(Container::List(l))) => Some(l),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a list; using []",
                describe(&other)
            ));
            None
        }
    }
}

/// Required list-container field.
fn req_list(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<LoroList> {
    match m.get(key) {
        Some(ValueOrContainer::Container(Container::List(l))) => Some(l),
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {
            warnings.push(format!("{ctx}.{key} is missing, expected a list; dropped"));
            None
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a list; dropped",
                describe(&other)
            ));
            None
        }
    }
}

/// Optional map-container field: missing → `None` silently; wrong
/// type → warn + `None`.
fn opt_map(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<LoroMap> {
    match m.get(key) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Container(Container::Map(mm))) => Some(mm),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a map; using defaults",
                describe(&other)
            ));
            None
        }
    }
}

/// Required map-container field.
fn req_map(m: &LoroMap, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<LoroMap> {
    match m.get(key) {
        Some(ValueOrContainer::Container(Container::Map(mm))) => Some(mm),
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {
            warnings.push(format!("{ctx}.{key} is missing, expected a map; dropped"));
            None
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a map; dropped",
                describe(&other)
            ));
            None
        }
    }
}

/// String field inside a plain value map (`key`).
fn vmap_str(mv: &LoroMapValue, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<String> {
    match mv.get(key) {
        None | Some(LoroValue::Null) => None,
        Some(LoroValue::String(s)) => Some(s.to_string()),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a string",
                describe_value(other)
            ));
            None
        }
    }
}

/// Integer field inside a plain value map (`loop_region`, `metronome`).
fn vmap_i64(mv: &LoroMapValue, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<i64> {
    match mv.get(key) {
        None | Some(LoroValue::Null) => None,
        Some(LoroValue::I64(v)) => Some(*v),
        Some(LoroValue::Double(v))
            if v.fract() == 0.0 && *v >= i64::MIN as f64 && *v <= i64::MAX as f64 =>
        {
            Some(*v as i64)
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected an integer",
                describe_value(other)
            ));
            None
        }
    }
}

/// Numeric field inside a plain value map (automation breakpoints) —
/// same pattern as [`opt_f64`]: accepts `I64` and `Double`, anything
/// else warns and reads as missing.
fn vmap_f64(mv: &LoroMapValue, key: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<f64> {
    match mv.get(key) {
        None | Some(LoroValue::Null) => None,
        Some(LoroValue::I64(v)) => Some(*v as f64),
        Some(LoroValue::Double(v)) => Some(*v),
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{key} is {}, expected a number",
                describe_value(other)
            ));
            None
        }
    }
}

/// Entity name: non-empty, at most [`NAME_MAX_CHARS`] chars (truncated with
/// a warning), else `default`.
fn entity_name(m: &LoroMap, ctx: &str, default: &str, warnings: &mut Vec<String>) -> String {
    match opt_str(m, "name", ctx, warnings) {
        Some(s) if s.trim().is_empty() => {
            warnings.push(format!("{ctx}.name is empty; using \"{default}\""));
            default.to_string()
        }
        Some(s) if s.chars().count() > NAME_MAX_CHARS => {
            warnings.push(format!(
                "{ctx}.name is {} characters, above {NAME_MAX_CHARS}; truncated",
                s.chars().count()
            ));
            s.chars().take(NAME_MAX_CHARS).collect()
        }
        Some(s) => s,
        None => default.to_string(),
    }
}

/// `loop_region` root key → `Some(LoopRegion)` only for a value map with
/// `0 <= start < end`; anything else that is present warns and yields `None`.
fn read_loop_region(root: &LoroMap, warnings: &mut Vec<String>) -> Option<LoopRegion> {
    let mv = match root.get(K_LOOP_REGION) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return None,
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => mv,
        Some(other) => {
            warnings.push(format!(
                "project.{K_LOOP_REGION} is {}, expected a map {{start,end}}; ignored",
                describe(&other)
            ));
            return None;
        }
    };
    let ctx = format!("project.{K_LOOP_REGION}");
    let present = mv.get("start").is_some() && mv.get("end").is_some();
    let start = vmap_i64(&mv, "start", &ctx, warnings);
    let end = vmap_i64(&mv, "end", &ctx, warnings);
    match (start, end) {
        (Some(s), Some(e)) if s >= 0 && e > s => Some(LoopRegion {
            start: s as u64,
            end: e as u64,
        }),
        (Some(s), Some(e)) => {
            warnings.push(format!(
                "{ctx} needs 0 <= start < end (got start {s}, end {e}); ignored"
            ));
            None
        }
        _ => {
            if present {
                // vmap_i64 already warned about the wrong-typed field.
            } else {
                warnings.push(format!(
                    "{ctx} needs \"start\" and \"end\" integers; ignored"
                ));
            }
            None
        }
    }
}

/// `key` root key → `KeySignature`. Missing → the default key silently;
/// a present non-map value or a field that is not a valid root/scale →
/// the default + a warning. Remote values that parse but are not
/// canonical (`"db"`, `"Dorian"`) are canonicalized.
fn read_key(root: &LoroMap, warnings: &mut Vec<String>) -> KeySignature {
    let mv = match root.get(K_KEY) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return KeySignature::default(),
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => mv,
        Some(other) => {
            warnings.push(format!(
                "project.{K_KEY} is {}, expected a map {{root,scale}}; using {DEFAULT_KEY_ROOT} {DEFAULT_KEY_SCALE}",
                describe(&other)
            ));
            return KeySignature::default();
        }
    };
    let ctx = format!("project.{K_KEY}");
    let root_name = match vmap_str(&mv, "root", &ctx, warnings) {
        Some(s) => match theory::parse_root(&s) {
            Some((_, canonical)) => canonical.to_string(),
            None => {
                warnings.push(format!(
                    "{ctx}.root \"{s}\" is not a valid root; using {DEFAULT_KEY_ROOT}"
                ));
                DEFAULT_KEY_ROOT.to_string()
            }
        },
        None => DEFAULT_KEY_ROOT.to_string(),
    };
    let scale = match vmap_str(&mv, "scale", &ctx, warnings) {
        Some(s) => match theory::parse_scale(&s) {
            Some((id, _)) => id.to_string(),
            None => {
                warnings.push(format!(
                    "{ctx}.scale \"{s}\" is not a valid scale; using {DEFAULT_KEY_SCALE}"
                ));
                DEFAULT_KEY_SCALE.to_string()
            }
        },
        None => DEFAULT_KEY_SCALE.to_string(),
    };
    KeySignature {
        root: root_name,
        scale,
    }
}

/// `metronome` root key → `Metronome`; a present non-map value warns.
fn read_metronome(root: &LoroMap, warnings: &mut Vec<String>) -> Metronome {
    match root.get(K_METRONOME) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => Metronome::default(),
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => {
            let enabled = match mv.get("enabled") {
                None | Some(LoroValue::Null) => false,
                Some(LoroValue::Bool(b)) => *b,
                Some(other) => {
                    warnings.push(format!(
                        "project.{K_METRONOME}.enabled is {}, expected a bool; using false",
                        describe_value(other)
                    ));
                    false
                }
            };
            Metronome { enabled }
        }
        Some(other) => {
            warnings.push(format!(
                "project.{K_METRONOME} is {}, expected a map; using defaults",
                describe(&other)
            ));
            Metronome::default()
        }
    }
}

/// `chat` root key (a `LoroList` of message maps) → ordered `Vec<ChatMsg>`.
/// Entries without a non-empty `id`, a valid `role`, or a string `text`
/// are malformed and dropped with a warning; over-long text and chips are
/// truncated with a warning. Never panics on remote ops.
fn read_chat(root: &LoroMap, warnings: &mut Vec<String>) -> Vec<ChatMsg> {
    let list = match root.get(K_CHAT) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return Vec::new(),
        Some(ValueOrContainer::Container(Container::List(l))) => l,
        Some(other) => {
            warnings.push(format!(
                "project.{K_CHAT} is {}, expected a list; using []",
                describe(&other)
            ));
            return Vec::new();
        }
    };
    let mut msgs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut i = 0usize;
    list.for_each(|el| {
        if let Some(m) = read_chat_msg(&el, &format!("project.{K_CHAT}[{i}]"), warnings) {
            if seen.insert(m.id.clone()) {
                msgs.push(m);
            } else {
                warnings.push(format!(
                    "project.{K_CHAT}[{i}] has duplicate id \"{}\"; dropped",
                    m.id
                ));
            }
        }
        i += 1;
    });
    msgs
}

fn read_chat_msg(el: &ValueOrContainer, ctx: &str, warnings: &mut Vec<String>) -> Option<ChatMsg> {
    let m = element_map(el, ctx, warnings)?;
    let id = req_id(m, ctx, warnings)?;
    let role = match req_str(m, "role", ctx, warnings) {
        Some(r) if r == "user" => ChatRole::User,
        Some(r) if r == "assistant" => ChatRole::Assistant,
        Some(r) => {
            warnings.push(format!(
                "{ctx}.role is \"{r}\", expected \"user\" or \"assistant\"; dropped"
            ));
            return None;
        }
        None => return None,
    };
    let text = match req_str(m, "text", ctx, warnings) {
        Some(t) if t.chars().count() > CHAT_TEXT_MAX_CHARS => {
            warnings.push(format!(
                "{ctx}.text is {} characters, above {CHAT_TEXT_MAX_CHARS}; truncated",
                t.chars().count()
            ));
            t.chars().take(CHAT_TEXT_MAX_CHARS).collect()
        }
        Some(t) => t,
        None => return None,
    };
    let chips = read_chat_chips(m, ctx, warnings);
    let origin = opt_str(m, "origin", ctx, warnings).unwrap_or_default();
    let timestamp = opt_i64(m, "timestamp", ctx, warnings).unwrap_or(0);
    Some(ChatMsg {
        id,
        role,
        text,
        chips,
        origin,
        timestamp,
    })
}

/// A message's `chips` (a plain value list of strings, or a `LoroList`
/// container): absent → `[]` silently; wrong-typed → `[]` + warning.
/// Non-string elements are skipped, over-long chips truncated, and the
/// list capped at [`CHAT_MAX_CHIPS`] — each repair warns.
fn read_chat_chips(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Vec<String> {
    let raw: Vec<String> = match m.get("chips") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => Vec::new(),
        Some(ValueOrContainer::Value(LoroValue::List(items))) => {
            let mut out = Vec::new();
            for (i, v) in items.iter().enumerate() {
                match v {
                    LoroValue::String(s) => out.push(s.to_string()),
                    other => warnings.push(format!(
                        "{ctx}.chips[{i}] is {}, expected a string; skipped",
                        describe_value(other)
                    )),
                }
            }
            out
        }
        Some(ValueOrContainer::Container(Container::List(l))) => {
            let mut out = Vec::new();
            let mut i = 0usize;
            l.for_each(|el| {
                match el {
                    ValueOrContainer::Value(LoroValue::String(s)) => out.push(s.to_string()),
                    other => warnings.push(format!(
                        "{ctx}.chips[{i}] is {}, expected a string; skipped",
                        describe(&other)
                    )),
                }
                i += 1;
            });
            out
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.chips is {}, expected a list of strings; using []",
                describe(&other)
            ));
            Vec::new()
        }
    };
    let raw_len = raw.len();
    let mut chips = Vec::new();
    for mut chip in raw {
        if chip.chars().count() > CHAT_CHIP_MAX_CHARS {
            warnings.push(format!(
                "{ctx}.chips has a {}-character label, above {CHAT_CHIP_MAX_CHARS}; truncated",
                chip.chars().count()
            ));
            chip = chip.chars().take(CHAT_CHIP_MAX_CHARS).collect();
        }
        chips.push(chip);
        if chips.len() == CHAT_MAX_CHIPS {
            break;
        }
    }
    if raw_len > CHAT_MAX_CHIPS {
        warnings.push(format!(
            "{ctx}.chips has {raw_len} labels, above {CHAT_MAX_CHIPS}; truncated"
        ));
    }
    chips
}

/// `tracks` root key (a `LoroMovableList` of track maps) → ordered `Vec<Track>`.
fn read_tracks(
    root: &LoroMap,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
    return_ids: &HashSet<&str>,
) -> Vec<Track> {
    let ml = match root.get(K_TRACKS) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return Vec::new(),
        Some(ValueOrContainer::Container(Container::MovableList(ml))) => ml,
        Some(other) => {
            warnings.push(format!(
                "project.{K_TRACKS} is {}, expected a list; using []",
                describe(&other)
            ));
            return Vec::new();
        }
    };
    let mut tracks = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pos = 0usize;
    ml.for_each(|el| {
        if let Some(t) = read_track(&el, pos, warnings, media, return_ids) {
            if seen.insert(t.id.clone()) {
                tracks.push(t);
            } else {
                warnings.push(format!("duplicate track id \"{}\"; dropped", t.id));
            }
        }
        pos += 1;
    });
    tracks
}

fn read_track(
    el: &ValueOrContainer,
    pos: usize,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
    return_ids: &HashSet<&str>,
) -> Option<Track> {
    let pos_ctx = format!("project.{K_TRACKS}[{pos}]");
    let m = element_map(el, &pos_ctx, warnings)?;
    let id = req_id(m, &pos_ctx, warnings)?;
    let ctx = format!("track \"{id}\"");

    let name = entity_name(m, &ctx, &format!("Track {}", pos + 1), warnings);
    let color = match opt_i64(m, "color", &ctx, warnings) {
        None => (pos as i64 % i64::from(TRACK_COLOR_COUNT)) as u8,
        Some(v) if (0..i64::from(TRACK_COLOR_COUNT)).contains(&v) => v as u8,
        Some(v) => {
            let clamped = v.clamp(0, i64::from(TRACK_COLOR_COUNT) - 1) as u8;
            warnings.push(format!(
                "{ctx}.color is {v}, outside 0–{}; clamped to {clamped}",
                TRACK_COLOR_COUNT - 1
            ));
            clamped
        }
    };
    let role = match opt_str(m, "role", &ctx, warnings).as_deref() {
        None => TrackRole::Other,
        Some(r) => match parse_role(r) {
            Some(role) => role,
            None => {
                warnings.push(format!(
                    "{ctx}.role is \"{r}\", unknown role; using \"other\""
                ));
                TrackRole::Other
            }
        },
    };
    let kind = match m.get("kind") {
        Some(ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "instrument" => {
            let instrument = read_instrument(m, &ctx, warnings, media)?;
            TrackKind::Instrument { instrument }
        }
        Some(ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "audio" => {
            // arm/monitor are optional bools — absent means false.
            let arm = opt_bool(m, "arm", &ctx, warnings).unwrap_or(false);
            let monitor = opt_bool(m, "monitor", &ctx, warnings).unwrap_or(false);
            TrackKind::Audio { arm, monitor }
        }
        Some(ValueOrContainer::Value(LoroValue::String(s))) => {
            warnings.push(format!(
                "{ctx}.kind is \"{}\", expected \"instrument\" or \"audio\"; dropped",
                s.as_str()
            ));
            return None;
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.kind is {}, expected \"instrument\" or \"audio\"; dropped",
                describe(&other)
            ));
            return None;
        }
        None => {
            warnings.push(format!(
                "{ctx}.kind is missing, expected \"instrument\" or \"audio\"; dropped"
            ));
            return None;
        }
    };
    let mute = opt_bool(m, "mute", &ctx, warnings).unwrap_or(false);
    let solo = opt_bool(m, "solo", &ctx, warnings).unwrap_or(false);
    // Absent → default strip (projects written before M9 still load);
    // the strip's own mute/solo keys are ignored — the track fields
    // are authoritative and the strip only mirrors them.
    let mut strip = match opt_map(m, K_STRIP, &ctx, warnings) {
        Some(sm) => read_strip(&sm, &ctx, return_ids, warnings),
        None => Strip::default(),
    };
    strip.mute = mute;
    strip.solo = solo;
    let clips = read_clips(
        m,
        &ctx,
        warnings,
        matches!(kind, TrackKind::Audio { .. }),
        media,
    );
    // Lanes read after kind + strip: targets resolve against the
    // materialized instrument, fx chain and return ids.
    let automation = read_automation(m, &ctx, warnings, &kind, &strip, return_ids);
    Some(Track {
        id,
        name,
        color,
        role,
        kind,
        clips,
        strip,
        automation,
        mute,
        solo,
    })
}

fn parse_role(s: &str) -> Option<TrackRole> {
    TrackRole::parse(s)
}

/// A strip map (`track.strip`, `return.strip`, `project.master`) →
/// [`Strip`]. Missing scalar fields default; out-of-range values clamp;
/// sends to a return id outside `return_ids` drop with a warning.
/// Sidechain sources are *not* resolved here — the caller clears
/// dangling ones via [`fix_sidechains`] once every track id is known.
fn read_strip(
    sm: &LoroMap,
    ctx: &str,
    return_ids: &HashSet<&str>,
    warnings: &mut Vec<String>,
) -> Strip {
    let mut strip = Strip {
        volume_db: strip_f64(
            sm,
            "volume_db",
            STRIP_VOLUME_MIN_DB,
            STRIP_VOLUME_MAX_DB,
            ctx,
            warnings,
        ),
        pan: strip_f64(sm, "pan", STRIP_PAN_MIN, STRIP_PAN_MAX, ctx, warnings),
        mute: opt_bool(sm, "mute", ctx, warnings).unwrap_or(false),
        solo: opt_bool(sm, "solo", ctx, warnings).unwrap_or(false),
        ..Strip::default()
    };
    read_sends(sm, ctx, return_ids, warnings, &mut strip.sends);
    strip.fx = read_fx(sm, ctx, warnings);
    strip
}

/// A clamped f64 strip field: absent → 0; non-finite → 0 + warning;
/// out of `min..=max` → clamped + warning.
fn strip_f64(
    m: &LoroMap,
    key: &str,
    min: f64,
    max: f64,
    ctx: &str,
    warnings: &mut Vec<String>,
) -> f64 {
    match opt_f64(m, key, ctx, warnings) {
        None => 0.0,
        Some(v) if !v.is_finite() => {
            warnings.push(format!("{ctx}.{key} is {v}, not finite; using 0"));
            0.0
        }
        Some(v) => {
            let clamped = v.clamp(min, max);
            if clamped != v {
                warnings.push(format!(
                    "{ctx}.{key} is {v}, outside {min}–{max}; clamped to {clamped}"
                ));
            }
            clamped
        }
    }
}

/// The `sends` map inside a strip map → dB levels keyed by return id.
/// A send to a return that did not materialize, a non-numeric level and
/// a non-finite level drop with a warning; finite levels clamp to
/// [`SEND_MIN_DB`]..=[`SEND_MAX_DB`].
fn read_sends(
    sm: &LoroMap,
    ctx: &str,
    return_ids: &HashSet<&str>,
    warnings: &mut Vec<String>,
    sends: &mut BTreeMap<String, f64>,
) {
    match sm.get("sends") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {}
        Some(ValueOrContainer::Container(Container::Map(map))) => {
            map.for_each(|k, voc| {
                if !return_ids.contains(k) {
                    warnings.push(format!(
                        "{ctx}.sends.{k}: return \"{k}\" does not exist; dropped"
                    ));
                    return;
                }
                let v = match &voc {
                    ValueOrContainer::Value(LoroValue::I64(v)) => *v as f64,
                    ValueOrContainer::Value(LoroValue::Double(v)) => *v,
                    _ => {
                        warnings.push(format!(
                            "{ctx}.sends.{k} is {}, expected a number; dropped",
                            describe(&voc)
                        ));
                        return;
                    }
                };
                if !v.is_finite() {
                    warnings.push(format!("{ctx}.sends.{k} is {v}, not finite; dropped"));
                    return;
                }
                let clamped = v.clamp(SEND_MIN_DB, SEND_MAX_DB);
                if clamped != v {
                    warnings.push(format!(
                        "{ctx}.sends.{k} is {v}, outside {SEND_MIN_DB}–{SEND_MAX_DB}; clamped to {clamped}"
                    ));
                }
                sends.insert(k.to_string(), clamped);
            });
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.sends is {}, expected a map; using []",
                describe(&other)
            ));
        }
    }
}

/// The `fx` list inside a strip map → ordered effects. Entries that
/// are not maps, have no id or carry an unknown `kind` drop with a
/// warning; the chain truncates to [`STRIP_FX_MAX`].
fn read_fx(sm: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Vec<Effect> {
    let mut fx = Vec::new();
    let mut pos = 0usize;
    match sm.get("fx") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {}
        Some(ValueOrContainer::Container(Container::MovableList(ml))) => {
            ml.for_each(|el| {
                if let Some(e) = read_effect(&el, pos, ctx, warnings) {
                    fx.push(e);
                }
                pos += 1;
            });
        }
        // A plain list is not what commands write, but a remote peer
        // could have produced one — read it rather than drop the chain.
        Some(ValueOrContainer::Container(Container::List(l))) => {
            l.for_each(|el| {
                if let Some(e) = read_effect(&el, pos, ctx, warnings) {
                    fx.push(e);
                }
                pos += 1;
            });
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.fx is {}, expected a list; using []",
                describe(&other)
            ));
        }
    }
    if fx.len() > STRIP_FX_MAX {
        warnings.push(format!(
            "{ctx}.fx has {} effects, above {STRIP_FX_MAX}; dropped the tail",
            fx.len()
        ));
        fx.truncate(STRIP_FX_MAX);
    }
    fx
}

/// One `fx` element map → [`Effect`]; `None` + warning on any structural
/// problem (not a map, no id, missing or unknown `kind`).
fn read_effect(
    el: &ValueOrContainer,
    pos: usize,
    ctx: &str,
    warnings: &mut Vec<String>,
) -> Option<Effect> {
    let pos_ctx = format!("{ctx}.fx[{pos}]");
    let m = element_map(el, &pos_ctx, warnings)?;
    let id = req_id(m, &pos_ctx, warnings)?;
    let ectx = format!("effect \"{id}\"");
    let kind = match opt_str(m, "kind", &pos_ctx, warnings).as_deref() {
        Some(k) => match EffectKind::parse(k) {
            Some(kind) => kind,
            None => {
                warnings.push(format!(
                    "{ectx}.kind is \"{k}\", expected one of eq|reverb|delay|compressor|limiter; dropped"
                ));
                return None;
            }
        },
        None => {
            warnings.push(format!(
                "{ectx}.kind is missing, expected one of eq|reverb|delay|compressor|limiter; dropped"
            ));
            return None;
        }
    };
    // Params start at the kind's registered defaults (a missing map or
    // missing ids materialize to them — commands write every id, but
    // remote/older docs may not), then each stored id is checked
    // against [`effect_params`]: unknown ids drop, non-numbers and
    // non-finite values fall back to the default, out-of-range values
    // clamp, `int` params round — never a panic on untrusted data.
    if kind == EffectKind::Plugin {
        return Some(Effect {
            id,
            kind,
            plugin: Some(read_plugin_ref(m, &ectx, warnings)?),
            params: read_plugin_params(m, &ectx, warnings),
            bypass: opt_bool(m, "bypass", &ectx, warnings).unwrap_or(false),
            sidechain: None,
            pandora: None,
        });
    }
    if kind == EffectKind::Pandora {
        let raw_source = opt_str(m, "pandora_source", &ectx, warnings);
        let (source, report) = match raw_source {
            Some(src) if src.len() <= rdaw_pandora::MAX_SOURCE_BYTES => {
                match rdaw_pandora::compile(&src) {
                    Ok((_, rep)) => (src, rep),
                    Err(e) => {
                        warnings.push(format!(
                            "{ectx}.pandora_source failed to compile ({e}); using default passthrough"
                        ));
                        let (_, rep) = rdaw_pandora::compile(rdaw_pandora::DEFAULT_PANDORA_SOURCE)
                            .expect("default pandora source must compile");
                        (rdaw_pandora::DEFAULT_PANDORA_SOURCE.to_string(), rep)
                    }
                }
            }
            Some(_) => {
                warnings.push(format!(
                    "{ectx}.pandora_source exceeds max size; using default passthrough"
                ));
                let (_, rep) = rdaw_pandora::compile(rdaw_pandora::DEFAULT_PANDORA_SOURCE)
                    .expect("default pandora source must compile");
                (rdaw_pandora::DEFAULT_PANDORA_SOURCE.to_string(), rep)
            }
            None => {
                let (_, rep) = rdaw_pandora::compile(rdaw_pandora::DEFAULT_PANDORA_SOURCE)
                    .expect("default pandora source must compile");
                (rdaw_pandora::DEFAULT_PANDORA_SOURCE.to_string(), rep)
            }
        };
        let params_schema = crate::effects::pandora_params_from_decls(&report.params);
        let name = opt_str(m, "pandora_name", &ectx, warnings)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(report.name);
        let preset_id = opt_str(m, "pandora_preset_id", &ectx, warnings);
        let mut params: BTreeMap<String, f64> = params_schema
            .iter()
            .map(|d| (d.id.clone(), d.default))
            .collect();
        if let Some(ValueOrContainer::Container(Container::Map(pm))) = m.get("params") {
            pm.for_each(|k, voc| {
                let Some(d) = params_schema.iter().find(|d| d.id == k) else {
                    return;
                };
                let v = match &voc {
                    ValueOrContainer::Value(LoroValue::I64(v)) => *v as f64,
                    ValueOrContainer::Value(LoroValue::Double(v)) => *v,
                    _ => return,
                };
                if v.is_finite() {
                    params.insert(d.id.clone(), v.clamp(d.min, d.max));
                }
            });
        }
        return Some(Effect {
            id,
            kind,
            params,
            bypass: opt_bool(m, "bypass", &ectx, warnings).unwrap_or(false),
            sidechain: None,
            plugin: None,
            pandora: Some(crate::model::PandoraEffect {
                name,
                source,
                params_schema,
                preset_id,
            }),
        });
    }
    let table = effect_params(kind);
    let mut params: BTreeMap<String, f64> = table
        .iter()
        .map(|d| (d.id.to_string(), d.default))
        .collect();
    match m.get("params") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {}
        Some(ValueOrContainer::Container(Container::Map(pm))) => {
            pm.for_each(|k, voc| {
                let Some(d) = table.iter().find(|d| d.id == k) else {
                    warnings.push(format!(
                        "{ectx}.params.{k} is not a {} param; dropped",
                        kind.as_str()
                    ));
                    return;
                };
                let mut v = match &voc {
                    ValueOrContainer::Value(LoroValue::I64(v)) => *v as f64,
                    ValueOrContainer::Value(LoroValue::Double(v)) => *v,
                    _ => {
                        warnings.push(format!(
                            "{ectx}.params.{k} is {}, expected a number; using {}",
                            describe(&voc),
                            d.default
                        ));
                        return;
                    }
                };
                if !v.is_finite() {
                    warnings.push(format!(
                        "{ectx}.params.{k} is {v}, not finite; using {}",
                        d.default
                    ));
                    return;
                }
                if !(d.min..=d.max).contains(&v) {
                    let clamped = v.clamp(d.min, d.max);
                    warnings.push(format!(
                        "{ectx}.params.{k} is {v}, outside {}–{}; clamped to {clamped}",
                        d.min, d.max
                    ));
                    v = clamped;
                }
                if d.kind == ParamKind::Int && v.fract() != 0.0 {
                    let rounded = v.round();
                    warnings.push(format!(
                        "{ectx}.params.{k} is {v}, expected an integer; rounded to {rounded}"
                    ));
                    v = rounded;
                }
                params.insert(d.id.to_string(), v);
            });
        }
        Some(other) => {
            warnings.push(format!(
                "{ectx}.params is {}, expected a map; using defaults",
                describe(&other)
            ));
        }
    }
    let bypass = opt_bool(m, "bypass", &ectx, warnings).unwrap_or(false);
    let sidechain = opt_str(m, "sidechain", &ectx, warnings);
    Some(Effect {
        id,
        kind,
        params,
        bypass,
        sidechain,
        plugin: None,
        pandora: None,
    })
}

/// Most plugin params one slot may store, and the largest base64 state:
/// both come from peers.
const PLUGIN_PARAMS_MAX: usize = 4096;
/// See [`PLUGIN_PARAMS_MAX`].
pub(crate) const PLUGIN_STATE_MAX: usize = 32 * 1024 * 1024;

/// `uid`/`name`/`state` on a plugin effect or instrument map. A bad uid
/// drops the slot; an oversized state drops only the state.
fn read_plugin_ref(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Option<PluginRef> {
    let uid = opt_str(m, "uid", ctx, warnings)
        .unwrap_or_default()
        .to_uppercase();
    if uid.len() != 32 || !uid.bytes().all(|b| b.is_ascii_hexdigit()) {
        warnings.push(format!("{ctx}.uid is not a 32-hex VST3 class id; dropped"));
        return None;
    }
    let name: String = opt_str(m, "name", ctx, warnings)
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    let state = opt_str(m, "state", ctx, warnings).filter(|s| {
        let ok = s.len() <= PLUGIN_STATE_MAX;
        if !ok {
            warnings.push(format!("{ctx}.state is too large; dropped"));
        }
        ok
    });
    Some(PluginRef { uid, name, state })
}

/// `params` on a plugin map: u32 ids with finite values clamped to 0–1.
fn read_plugin_params(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> BTreeMap<String, f64> {
    let mut params = BTreeMap::new();
    if let Some(ValueOrContainer::Container(Container::Map(pm))) = m.get("params") {
        pm.for_each(|k, voc| {
            let v = match voc {
                ValueOrContainer::Value(LoroValue::I64(v)) => v as f64,
                ValueOrContainer::Value(LoroValue::Double(v)) => v,
                _ => f64::NAN,
            };
            if k.parse::<u32>().is_err() || !v.is_finite() || params.len() >= PLUGIN_PARAMS_MAX {
                warnings.push(format!("{ctx}.params has an invalid entry; dropped"));
                return;
            }
            params.insert(k.to_string(), v.clamp(0.0, 1.0));
        });
    }
    params
}

/// The `automation` list inside a track map → lanes. Entries that are
/// not maps, lack an id, or carry an unknown/dangling target drop with
/// a warning; duplicate lane ids drop, a second lane for an already
/// taken target drops (at most one lane per target — remote merges can
/// produce two), and the list truncates to [`AUTOMATION_LANES_MAX`].
/// `kind`/`strip` are the track's already-materialized fields — a
/// lane's target resolves against them and the materialized return ids.
fn read_automation(
    tm: &LoroMap,
    ctx: &str,
    warnings: &mut Vec<String>,
    kind: &TrackKind,
    strip: &Strip,
    return_ids: &HashSet<&str>,
) -> Vec<AutomationLane> {
    let mut lanes: Vec<AutomationLane> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    match tm.get(K_AUTOMATION) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {}
        Some(ValueOrContainer::Container(Container::MovableList(ml))) => {
            let mut pos = 0usize;
            ml.for_each(|el| {
                take_automation_lane(
                    &el,
                    pos,
                    ctx,
                    warnings,
                    kind,
                    strip,
                    return_ids,
                    &mut lanes,
                    &mut seen_ids,
                );
                pos += 1;
            });
        }
        // A plain list is not what commands write, but a remote peer
        // could have produced one — read it rather than drop the lanes.
        Some(ValueOrContainer::Container(Container::List(l))) => {
            let mut pos = 0usize;
            l.for_each(|el| {
                take_automation_lane(
                    &el,
                    pos,
                    ctx,
                    warnings,
                    kind,
                    strip,
                    return_ids,
                    &mut lanes,
                    &mut seen_ids,
                );
                pos += 1;
            });
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.{K_AUTOMATION} is {}, expected a list; using []",
                describe(&other)
            ));
        }
    }
    if lanes.len() > AUTOMATION_LANES_MAX {
        warnings.push(format!(
            "{ctx}.{K_AUTOMATION} has {} lanes, above {AUTOMATION_LANES_MAX}; dropped the tail",
            lanes.len()
        ));
        lanes.truncate(AUTOMATION_LANES_MAX);
    }
    lanes
}

/// Materialize one automation-list element into `lanes`: the element
/// must be a lane map whose target resolves; duplicate lane ids and a
/// second lane for an already automated target drop with a warning.
#[allow(clippy::too_many_arguments)]
fn take_automation_lane(
    el: &ValueOrContainer,
    pos: usize,
    ctx: &str,
    warnings: &mut Vec<String>,
    kind: &TrackKind,
    strip: &Strip,
    return_ids: &HashSet<&str>,
    lanes: &mut Vec<AutomationLane>,
    seen_ids: &mut HashSet<String>,
) {
    let Some(l) = read_automation_lane(el, pos, ctx, warnings, kind, strip, return_ids) else {
        return;
    };
    if !seen_ids.insert(l.id.clone()) {
        warnings.push(format!(
            "{ctx}.{K_AUTOMATION}[{pos}] has duplicate lane id \"{}\"; dropped",
            l.id
        ));
        return;
    }
    if lanes.iter().any(|other| other.target == l.target) {
        warnings.push(format!(
            "{ctx}.{K_AUTOMATION}[{pos}] lane \"{}\" duplicates a target already automated; dropped",
            l.id
        ));
        return;
    }
    lanes.push(l);
}

/// One `automation` element map → [`AutomationLane`]; `None` + warning
/// on any structural problem (not a map, no id) or a target that does
/// not resolve against the track (`kind`/`strip`/`return_ids`).
fn read_automation_lane(
    el: &ValueOrContainer,
    pos: usize,
    ctx: &str,
    warnings: &mut Vec<String>,
    kind: &TrackKind,
    strip: &Strip,
    return_ids: &HashSet<&str>,
) -> Option<AutomationLane> {
    let pos_ctx = format!("{ctx}.{K_AUTOMATION}[{pos}]");
    let m = element_map(el, &pos_ctx, warnings)?;
    let id = req_id(m, &pos_ctx, warnings)?;
    let lctx = format!("automation lane \"{id}\"");
    let (target, min, max) = read_automation_target(m, &lctx, warnings, kind, strip, return_ids)?;
    let points = read_automation_points(m, &lctx, min, max, warnings);
    Some(AutomationLane { id, target, points })
}

/// A lane's `target` map → its [`AutomationTarget`] plus the inclusive
/// value range points clamp to; `None` + warning when the map is
/// missing/malformed or the target dangles. The `kind` field selects
/// the variant; each variant's extra fields are required strings.
fn read_automation_target(
    m: &LoroMap,
    lctx: &str,
    warnings: &mut Vec<String>,
    kind: &TrackKind,
    strip: &Strip,
    return_ids: &HashSet<&str>,
) -> Option<(AutomationTarget, f64, f64)> {
    let fields = read_target_fields(m, lctx, warnings)?;
    let missing = |key: &str, warnings: &mut Vec<String>| {
        warnings.push(format!(
            "{lctx}.target.{key} is missing, expected a string; dropped"
        ));
    };
    let Some(tk) = fields.get("kind") else {
        warnings.push(format!(
            "{lctx}.target.kind is missing, expected one of volume|pan|send|instrument_param|effect_param; dropped"
        ));
        return None;
    };
    match tk.as_str() {
        "volume" => Some((
            AutomationTarget::Volume,
            STRIP_VOLUME_MIN_DB,
            STRIP_VOLUME_MAX_DB,
        )),
        "pan" => Some((AutomationTarget::Pan, STRIP_PAN_MIN, STRIP_PAN_MAX)),
        "send" => {
            let Some(rid) = fields.get("return_id") else {
                missing("return_id", warnings);
                return None;
            };
            if !return_ids.contains(rid.as_str()) {
                warnings.push(format!(
                    "{lctx} targets a send to \"{rid}\", which is not a return; dropped"
                ));
                return None;
            }
            Some((
                AutomationTarget::Send {
                    return_id: rid.clone(),
                },
                SEND_MIN_DB,
                SEND_MAX_DB,
            ))
        }
        "instrument_param" => {
            let Some(p) = fields.get("param") else {
                missing("param", warnings);
                return None;
            };
            match instrument_param_range(kind, p) {
                Some((min, max)) => Some((
                    AutomationTarget::InstrumentParam { param: p.clone() },
                    min,
                    max,
                )),
                None => {
                    warnings.push(format!(
                        "{lctx} targets instrument param \"{p}\", which this instrument does not have; dropped"
                    ));
                    None
                }
            }
        }
        "effect_param" => {
            let Some(e) = fields.get("effect") else {
                missing("effect", warnings);
                return None;
            };
            let Some(p) = fields.get("param") else {
                missing("param", warnings);
                return None;
            };
            let Some(fx) = strip.fx.iter().find(|fx| &fx.id == e) else {
                warnings.push(format!(
                    "{lctx} targets effect \"{e}\", which is not on the track's strip; dropped"
                ));
                return None;
            };
            let range = if fx.kind == EffectKind::Pandora {
                fx.pandora
                    .as_ref()
                    .and_then(|pan| pan.params_schema.iter().find(|d| d.id == p.as_str()))
                    .map(|d| (d.min, d.max))
            } else {
                effect_params(fx.kind)
                    .iter()
                    .find(|d| d.id == p.as_str())
                    .map(|d| (d.min, d.max))
            };
            let Some((min, max)) = range else {
                warnings.push(format!(
                    "{lctx} targets param \"{p}\", which {} \"{e}\" does not have; dropped",
                    fx.kind.as_str()
                ));
                return None;
            };
            Some((
                AutomationTarget::EffectParam {
                    effect: e.clone(),
                    param: p.clone(),
                },
                min,
                max,
            ))
        }
        other => {
            warnings.push(format!(
                "{lctx}.target.kind is \"{other}\", expected one of volume|pan|send|instrument_param|effect_param; dropped"
            ));
            None
        }
    }
}

/// The `target` spec of a lane map → its string fields. Commands write
/// a plain value map; a remote peer could have written a container map
/// — both read. Non-string fields drop with a warning; `None` +
/// warning when `target` is absent or not a map.
fn read_target_fields(
    m: &LoroMap,
    lctx: &str,
    warnings: &mut Vec<String>,
) -> Option<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    match m.get("target") {
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => {
            for (k, v) in mv.iter() {
                match v {
                    LoroValue::String(s) => {
                        fields.insert(k.clone(), s.to_string());
                    }
                    other => warnings.push(format!(
                        "{lctx}.target.{k} is {}, expected a string; dropped",
                        describe_value(other)
                    )),
                }
            }
        }
        Some(ValueOrContainer::Container(Container::Map(cm))) => {
            cm.for_each(|k, voc| {
                if let ValueOrContainer::Value(LoroValue::String(s)) = &voc {
                    fields.insert(k.to_string(), s.to_string());
                } else {
                    warnings.push(format!(
                        "{lctx}.target.{k} is {}, expected a string; dropped",
                        describe(&voc)
                    ));
                }
            });
        }
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {
            warnings.push(format!("{lctx}.target is missing, expected a map; dropped"));
            return None;
        }
        Some(other) => {
            warnings.push(format!(
                "{lctx}.target is {}, expected a map; dropped",
                describe(&other)
            ));
            return None;
        }
    }
    Some(fields)
}

/// A lane's `points` list → sorted, deduped, clamped breakpoints.
/// Commands write a plain value list; a container list reads the same
/// way. A point missing `ticks`/`value` or with a non-finite value
/// drops; a negative tick clamps to 0, an out-of-range value clamps to
/// `min`..=`max`. Duplicate ticks keep the last occurrence; the list
/// truncates to [`AUTOMATION_POINTS_MAX`].
fn read_automation_points(
    m: &LoroMap,
    lctx: &str,
    min: f64,
    max: f64,
    warnings: &mut Vec<String>,
) -> Vec<AutomationPoint> {
    let mut raw: Vec<AutomationPoint> = Vec::new();
    match m.get("points") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {}
        Some(ValueOrContainer::Value(LoroValue::List(list))) => {
            for (i, v) in list.iter().enumerate() {
                if let LoroValue::Map(mv) = v {
                    let ticks = vmap_i64(mv, "ticks", &format!("{lctx}.points[{i}]"), warnings);
                    let value = vmap_f64(mv, "value", &format!("{lctx}.points[{i}]"), warnings);
                    if let Some(p) = read_automation_point(
                        ticks,
                        value,
                        &format!("{lctx}.points[{i}]"),
                        min,
                        max,
                        warnings,
                    ) {
                        raw.push(p);
                    }
                } else {
                    warnings.push(format!(
                        "{lctx}.points[{i}] is {}, expected a map; dropped",
                        describe_value(v)
                    ));
                }
            }
        }
        Some(ValueOrContainer::Container(Container::List(l))) => {
            let mut i = 0usize;
            l.for_each(|el| {
                if let ValueOrContainer::Container(Container::Map(cm)) = el {
                    let ticks = opt_i64(&cm, "ticks", &format!("{lctx}.points[{i}]"), warnings);
                    let value = opt_f64(&cm, "value", &format!("{lctx}.points[{i}]"), warnings);
                    if let Some(p) = read_automation_point(
                        ticks,
                        value,
                        &format!("{lctx}.points[{i}]"),
                        min,
                        max,
                        warnings,
                    ) {
                        raw.push(p);
                    }
                } else {
                    warnings.push(format!(
                        "{lctx}.points[{i}] is {}, expected a map; dropped",
                        describe(&el)
                    ));
                }
                i += 1;
            });
        }
        Some(other) => {
            warnings.push(format!(
                "{lctx}.points is {}, expected a list; using []",
                describe(&other)
            ));
        }
    }
    // Sort by ticks and dedupe: a later entry at the same tick wins
    // (last write wins, like the map insert it resembles).
    let mut by_tick: BTreeMap<u64, f64> = BTreeMap::new();
    for p in raw {
        if by_tick.insert(p.ticks, p.value).is_some() {
            warnings.push(format!(
                "{lctx}.points has more than one breakpoint at tick {}; keeping the last",
                p.ticks
            ));
        }
    }
    let mut points: Vec<AutomationPoint> = by_tick
        .into_iter()
        .map(|(ticks, value)| AutomationPoint { ticks, value })
        .collect();
    if points.len() > AUTOMATION_POINTS_MAX {
        warnings.push(format!(
            "{lctx}.points has {} breakpoints, above {AUTOMATION_POINTS_MAX}; dropped the tail",
            points.len()
        ));
        points.truncate(AUTOMATION_POINTS_MAX);
    }
    points
}

/// `(ticks, value)` as read from a point map → [`AutomationPoint`].
/// Missing/invalid fields or a non-finite value drop the point; a
/// negative tick clamps to 0, an out-of-range value clamps to
/// `min`..=`max` — never a panic on untrusted data.
fn read_automation_point(
    ticks: Option<i64>,
    value: Option<f64>,
    pctx: &str,
    min: f64,
    max: f64,
    warnings: &mut Vec<String>,
) -> Option<AutomationPoint> {
    let Some(t) = ticks else {
        warnings.push(format!("{pctx}.ticks is missing or invalid; dropped"));
        return None;
    };
    let Some(v) = value else {
        warnings.push(format!("{pctx}.value is missing or invalid; dropped"));
        return None;
    };
    let ticks = if t < 0 {
        warnings.push(format!("{pctx}.ticks is {t}, below 0; clamped to 0"));
        0
    } else {
        t as u64
    };
    if !v.is_finite() {
        warnings.push(format!("{pctx}.value is {v}, not finite; dropped"));
        return None;
    }
    let clamped = v.clamp(min, max);
    if clamped != v {
        warnings.push(format!(
            "{pctx}.value is {v}, outside {min}–{max}; clamped to {clamped}"
        ));
    }
    Some(AutomationPoint {
        ticks,
        value: clamped,
    })
}

/// `project.returns` → ordered `Vec<ReturnBus>`; absent → `[]` (the
/// stock returns are seed data, not a materialize default).
fn read_returns(root: &LoroMap, warnings: &mut Vec<String>) -> Vec<ReturnBus> {
    let ml = match root.get(K_RETURNS) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return Vec::new(),
        Some(ValueOrContainer::Container(Container::MovableList(ml))) => ml,
        Some(other) => {
            warnings.push(format!(
                "project.{K_RETURNS} is {}, expected a list; using []",
                describe(&other)
            ));
            return Vec::new();
        }
    };
    // Return ids first: send levels inside strips validate against the
    // whole set (a return's own strip may send to another return).
    let mut ids: HashSet<String> = HashSet::new();
    ml.for_each(|el| {
        if let ValueOrContainer::Container(Container::Map(m)) = el {
            if let Some(ValueOrContainer::Value(LoroValue::String(id))) = m.get("id") {
                ids.insert(id.to_string());
            }
        }
    });
    let id_refs: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut buses = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pos = 0usize;
    ml.for_each(|el| {
        if let Some(r) = read_return(&el, pos, &id_refs, warnings) {
            if seen.insert(r.id.clone()) {
                buses.push(r);
            } else {
                warnings.push(format!("duplicate return id \"{}\"; dropped", r.id));
            }
        }
        pos += 1;
    });
    buses
}

fn read_return(
    el: &ValueOrContainer,
    pos: usize,
    return_ids: &HashSet<&str>,
    warnings: &mut Vec<String>,
) -> Option<ReturnBus> {
    let pos_ctx = format!("project.{K_RETURNS}[{pos}]");
    let m = element_map(el, &pos_ctx, warnings)?;
    let id = req_id(m, &pos_ctx, warnings)?;
    let ctx = format!("return \"{id}\"");
    let name = entity_name(m, &ctx, &format!("Return {}", pos + 1), warnings);
    let strip = match opt_map(m, K_STRIP, &ctx, warnings) {
        Some(sm) => read_strip(&sm, &ctx, return_ids, warnings),
        None => Strip::default(),
    };
    Some(ReturnBus { id, name, strip })
}

/// `project.master` → [`Strip`]; absent → [`Strip::default_master`]
/// (the stock limiter master, so projects written before M9 still
/// load with the product's master).
fn read_master(root: &LoroMap, return_ids: &HashSet<&str>, warnings: &mut Vec<String>) -> Strip {
    match root.get(K_MASTER) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => Strip::default_master(),
        Some(ValueOrContainer::Container(Container::Map(m))) => {
            read_strip(&m, "project.master", return_ids, warnings)
        }
        Some(other) => {
            warnings.push(format!(
                "project.{K_MASTER} is {}, expected a map; using the stock master",
                describe(&other)
            ));
            Strip::default_master()
        }
    }
}

/// Clears sidechain sources that do not point at a materialized track —
/// the engine card relies on `sidechain` being a live track id.
fn fix_sidechains(
    strip: &mut Strip,
    ctx: &str,
    track_ids: &HashSet<String>,
    warnings: &mut Vec<String>,
) {
    for fx in &mut strip.fx {
        if let Some(sc) = &fx.sidechain {
            if !track_ids.contains(sc.as_str()) {
                warnings.push(format!(
                    "{ctx} effect \"{}\" sidechain \"{sc}\" is not a track; cleared",
                    fx.id
                ));
                fx.sidechain = None;
            }
        }
    }
}

/// Breaks compressor-sidechain cycles merged ops could have written —
/// `set_compressor_sidechain` refuses them, but a Loro merge carries
/// whatever the other peer committed. Tracks are walked in
/// `project.tracks` order and each sidechain edge accepted only when
/// the source cannot already reach the track; a closing edge is
/// cleared with a warning, so the later track in order is always the
/// one that loses its sidechain. Returns and the master are not
/// walked: they render after all tracks, so their sidechains can
/// never close a cycle.
fn break_sidechain_cycles(tracks: &mut [Track], warnings: &mut Vec<String>) {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for track in tracks.iter_mut() {
        for fx in &mut track.strip.fx {
            if fx.kind != EffectKind::Compressor {
                continue;
            }
            let Some(src) = fx.sidechain.clone() else {
                continue;
            };
            if sidechain_path(&edges, &src, &track.id).is_some() {
                warnings.push(format!(
                    "track \"{}\" effect \"{}\" sidechain \"{src}\" would close a cycle; cleared",
                    track.id, fx.id
                ));
                fx.sidechain = None;
            } else {
                edges.entry(track.id.clone()).or_default().push(src);
            }
        }
    }
}

/// `instrument` on a track map → `Instrument`; `None` + warning on any
/// structural problem (the caller drops the track).
fn read_instrument(
    tm: &LoroMap,
    ctx: &str,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
) -> Option<Instrument> {
    let im = req_map(tm, "instrument", ctx, warnings)?;
    let ictx = format!("{ctx}.instrument");
    match opt_str(&im, "type", &ictx, warnings).as_deref() {
        Some("sampler") => {
            let mode = read_sampler_mode(&im, &ictx, warnings)?;
            Some(Instrument::Sampler { mode })
        }
        Some("synth") => Some(Instrument::Synth {
            params: read_synth_params(&im, &ictx, warnings),
        }),
        Some("gm") => {
            let program = match opt_i64(&im, "program", &ictx, warnings) {
                Some(v) if (0..=127).contains(&v) => v as u8,
                Some(v) => {
                    let clamped = v.clamp(0, 127) as u8;
                    warnings.push(format!(
                        "{ictx}.program is {v}, outside 0–127; clamped to {clamped}"
                    ));
                    clamped
                }
                None => {
                    warnings.push(format!("{ictx}.program is missing; using 0"));
                    0
                }
            };
            let percussion = opt_bool(&im, "percussion", &ictx, warnings).unwrap_or(false);
            Some(Instrument::Gm {
                program,
                percussion,
            })
        }
        Some("soundfont") => read_soundfont(&im, &ictx, warnings),
        Some("slicer") => Some(read_slicer(&im, &ictx, warnings, media)),
        Some("plugin") => Some(Instrument::Plugin {
            plugin: read_plugin_ref(&im, &ictx, warnings)?,
            params: read_plugin_params(&im, &ictx, warnings),
        }),
        Some("resynth") => Some(read_resynth(&im, &ictx, warnings, media)),
        Some(other) => {
            warnings.push(format!(
                "{ictx}.type is \"{other}\", expected \"sampler\", \"synth\", \"gm\", \"soundfont\", \"slicer\", \"plugin\" or \"resynth\"; dropped"
            ));
            None
        }
        None => {
            warnings.push(format!(
                "{ictx}.type is missing, expected \"sampler\", \"synth\", \"gm\", \"slicer\", \"plugin\" or \"resynth\"; dropped"
            ));
            None
        }
    }
}

/// Materialize `Instrument::SoundFont`: `font` must be a 64-hex blob hash
/// (it names a media file — untrusted data never becomes a path otherwise);
/// bank/preset clamp into range, names are capped.
fn read_soundfont(im: &LoroMap, ictx: &str, warnings: &mut Vec<String>) -> Option<Instrument> {
    let font = opt_str(im, "font", ictx, warnings).unwrap_or_default();
    if font.len() != 64 || !font.bytes().all(|b| b.is_ascii_hexdigit()) {
        warnings.push(format!("{ictx}.font is not a 64-hex blob hash; dropped"));
        return None;
    }
    let mut num = |key: &str, max: i64| match opt_i64(im, key, ictx, warnings) {
        Some(v) if (0..=max).contains(&v) => v,
        Some(v) => {
            let c = v.clamp(0, max);
            warnings.push(format!(
                "{ictx}.{key} is {v}, outside 0–{max}; clamped to {c}"
            ));
            c
        }
        None => 0,
    };
    let bank = num("bank", 128) as u16;
    let preset = num("preset", 127) as u8;
    let name = |key: &str, w: &mut Vec<String>| -> String {
        opt_str(im, key, ictx, w)
            .unwrap_or_default()
            .chars()
            .take(NAME_MAX_CHARS)
            .collect()
    };
    Some(Instrument::SoundFont {
        name: name("name", warnings),
        preset_name: name("preset_name", warnings),
        font: font.to_ascii_lowercase(),
        bank,
        preset,
    })
}

/// Materialize `Instrument::Resynth` defensively: clamps every scalar, caps
/// partials (`RESYNTH_MAX_PARTIALS`) and envelope points (`RESYNTH_MAX_ENV_POINTS`),
/// drops a dangling `attack_audio` with a warning, and never panics on bad data.
fn read_resynth(
    im: &LoroMap,
    ictx: &str,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
) -> Instrument {
    let clamp_f64 = |key: &str, lo: f64, hi: f64, default: f64, w: &mut Vec<String>| -> f32 {
        match opt_f64(im, key, ictx, w) {
            Some(v) if v.is_finite() => {
                let c = v.clamp(lo, hi);
                if (c - v).abs() > 1e-9 {
                    w.push(format!(
                        "{ictx}.{key} is {v}, outside {lo}..={hi}; clamped to {c}"
                    ));
                }
                c as f32
            }
            Some(v) => {
                w.push(format!("{ictx}.{key} is non-finite ({v}); using {default}"));
                default as f32
            }
            None => default as f32,
        }
    };

    let source_name = opt_str(im, "source_name", ictx, warnings)
        .unwrap_or_else(|| "note".to_string())
        .chars()
        .take(NAME_MAX_CHARS)
        .collect();
    let f0_hz = clamp_f64("f0_hz", 20.0, 4000.0, 261.6256, warnings);
    let root_key = match opt_i64(im, "root_key", ictx, warnings) {
        Some(v) => v.clamp(0, 127) as u8,
        None => 60,
    };
    let duration_sec = clamp_f64("duration_sec", 0.02, 10.0, 1.0, warnings);
    let attack_ms = clamp_f64("attack_ms", 0.0, RESYNTH_ATTACK_MAX_MS, 30.0, warnings);
    let brightness = clamp_f64(
        "brightness",
        RESYNTH_BRIGHTNESS_MIN,
        RESYNTH_BRIGHTNESS_MAX,
        0.0,
        warnings,
    );
    let decay_stretch = clamp_f64(
        "decay_stretch",
        RESYNTH_DECAY_MIN,
        RESYNTH_DECAY_MAX,
        1.0,
        warnings,
    );
    let freeze_sec = opt_f64(im, "freeze_sec", ictx, warnings).and_then(|v| {
        if v.is_finite() {
            Some((v as f32).clamp(0.0, duration_sec))
        } else {
            warnings.push(format!("{ictx}.freeze_sec is non-finite; dropped"));
            None
        }
    });
    let morph_amount = clamp_f64("morph_amount", 0.0, 1.0, 0.0, warnings);

    let attack_audio = opt_str(im, "attack_audio", ictx, warnings).and_then(|id| {
        if id.is_empty() {
            None
        } else if !media.contains_key(id.as_str()) {
            warnings.push(format!(
                "{ictx}.attack_audio is \"{id}\", not in project.audio; dropped"
            ));
            None
        } else {
            Some(id)
        }
    });

    let read_partials_val = |val: Option<LoroValue>, w: &mut Vec<String>| -> Vec<ResynthPartial> {
        let mut out = Vec::new();
        let Some(LoroValue::List(list)) = val else {
            return out;
        };
        if list.len() > RESYNTH_MAX_PARTIALS {
            w.push(format!(
                "{ictx}.partials has {} entries, capped at {RESYNTH_MAX_PARTIALS}",
                list.len()
            ));
        }
        for item in list.iter().take(RESYNTH_MAX_PARTIALS) {
            let LoroValue::Map(m) = item else { continue };
            let freq_ratio = match m.get("freq_ratio") {
                Some(LoroValue::Double(v)) if v.is_finite() => (*v as f32).clamp(0.25, 128.0),
                Some(LoroValue::I64(v)) => (*v as f32).clamp(0.25, 128.0),
                _ => continue,
            };
            let gain = match m.get("gain") {
                Some(LoroValue::Double(v)) if v.is_finite() => {
                    (*v as f32).clamp(0.0, RESYNTH_PARTIAL_GAIN_MAX as f32)
                }
                Some(LoroValue::I64(v)) => (*v as f32).clamp(0.0, RESYNTH_PARTIAL_GAIN_MAX as f32),
                _ => 1.0,
            };
            let mut env = Vec::new();
            if let Some(LoroValue::List(elist)) = m.get("env") {
                for ev in elist.iter().take(RESYNTH_MAX_ENV_POINTS) {
                    let v = match ev {
                        LoroValue::Double(x) if x.is_finite() => (*x as f32).clamp(0.0, 2.0),
                        LoroValue::I64(x) => (*x as f32).clamp(0.0, 2.0),
                        _ => 0.0,
                    };
                    env.push(v);
                }
            }
            if env.is_empty() {
                env.push(0.0);
            }
            out.push(ResynthPartial {
                freq_ratio,
                gain,
                env,
            });
        }
        out
    };

    let read_noise_val = |val: Option<LoroValue>| -> Vec<[f32; RESYNTH_NOISE_BANDS]> {
        let mut out = Vec::new();
        let Some(LoroValue::List(list)) = val else {
            return out;
        };
        for item in list.iter().take(RESYNTH_MAX_ENV_POINTS) {
            let LoroValue::List(row) = item else { continue };
            let mut bands = [0.0f32; RESYNTH_NOISE_BANDS];
            for (b, slot) in bands.iter_mut().enumerate() {
                if let Some(v) = row.get(b) {
                    *slot = match v {
                        LoroValue::Double(x) if x.is_finite() => (*x as f32).clamp(0.0, 2.0),
                        LoroValue::I64(x) => (*x as f32).clamp(0.0, 2.0),
                        _ => 0.0,
                    };
                }
            }
            out.push(bands);
        }
        out
    };

    let mut partials = read_partials_val(
        im.get("partials").and_then(|v| v.into_value().ok()),
        warnings,
    );
    if partials.is_empty() {
        partials.push(ResynthPartial {
            freq_ratio: 1.0,
            gain: 1.0,
            env: vec![0.5, 0.25, 0.0],
        });
    }
    let noise_bands = read_noise_val(im.get("noise_bands").and_then(|v| v.into_value().ok()));

    let morph_target = im
        .get("morph_target")
        .and_then(|v| v.into_value().ok())
        .and_then(|v| match v {
            LoroValue::Map(m) => {
                let name = match m.get("source_name") {
                    Some(LoroValue::String(s)) => s.as_str().chars().take(NAME_MAX_CHARS).collect(),
                    _ => "target".to_string(),
                };
                let mp = read_partials_val(m.get("partials").cloned(), warnings);
                let mn = read_noise_val(m.get("noise_bands").cloned());
                if mp.is_empty() {
                    None
                } else {
                    Some(Box::new(ResynthMorphTarget {
                        source_name: name,
                        partials: mp,
                        noise_bands: mn,
                    }))
                }
            }
            _ => None,
        });

    Instrument::Resynth {
        model: ResynthModel {
            source_name,
            f0_hz,
            root_key,
            duration_sec,
            partials,
            noise_bands,
            attack_audio,
            attack_ms,
            brightness,
            decay_stretch,
            freeze_sec,
            morph_amount,
            morph_target,
        },
    }
}

/// `mode` on a sampler instrument map → `SamplerMode`; `None` + warning
/// on any structural problem.
fn read_sampler_mode(im: &LoroMap, ictx: &str, warnings: &mut Vec<String>) -> Option<SamplerMode> {
    let mode = req_map(im, "mode", ictx, warnings)?;
    let mctx = format!("{ictx}.mode");
    match opt_str(&mode, "type", &mctx, warnings).as_deref() {
        Some("kit") => Some(SamplerMode::Kit {
            pads: read_pads(&mode, &mctx, warnings),
        }),
        Some("melodic") => {
            let sample = match req_str(&mode, "sample", &mctx, warnings) {
                Some(s) if !s.is_empty() => s,
                Some(_) => {
                    warnings.push(format!("{mctx}.sample is empty; dropped"));
                    return None;
                }
                None => return None,
            };
            let root = match opt_i64(&mode, "root", &mctx, warnings) {
                Some(v) if (0..=127).contains(&v) => v as u8,
                Some(v) => {
                    let clamped = v.clamp(0, 127) as u8;
                    warnings.push(format!(
                        "{mctx}.root is {v}, outside 0–127; clamped to {clamped}"
                    ));
                    clamped
                }
                None => {
                    warnings.push(format!(
                        "{mctx}.root is missing; using {MELODIC_ROOT_DEFAULT}"
                    ));
                    MELODIC_ROOT_DEFAULT
                }
            };
            Some(SamplerMode::Melodic { sample, root })
        }
        Some(other) => {
            warnings.push(format!(
                "{mctx}.type is \"{other}\", expected \"kit\" or \"melodic\"; dropped"
            ));
            None
        }
        None => {
            warnings.push(format!(
                "{mctx}.type is missing, expected \"kit\" or \"melodic\"; dropped"
            ));
            None
        }
    }
}

/// A `"slicer"` instrument map → `Instrument::Slicer`. The instrument
/// is always kept — a missing or empty `audio` field and an id not in
/// `project.audio` (a blob still syncing) only warn, like the other
/// fields' repairs; nothing here can panic on untrusted ops.
fn read_slicer(
    im: &LoroMap,
    ictx: &str,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
) -> Instrument {
    let audio = match opt_str(im, "audio", ictx, warnings) {
        Some(a) if a.is_empty() => {
            warnings.push(format!("{ictx}.audio is empty; kept"));
            a
        }
        Some(a) => {
            if !media.contains_key(a.as_str()) {
                warnings.push(format!(
                    "{ictx}.audio is \"{a}\", not in project.audio; kept"
                ));
            }
            a
        }
        None => {
            warnings.push(format!(
                "{ictx}.audio is missing, expected an audio id; kept empty"
            ));
            String::new()
        }
    };
    // The duration bound for marker validation only exists when the
    // audio metadata did — the media map may legitimately lag the ops.
    let dur = media
        .get(audio.as_str())
        .map(|f| f.frames as f64 / f64::from(f.sample_rate));
    let root_key = match opt_i64(im, "root_key", ictx, warnings) {
        Some(v) if (0..=127).contains(&v) => v as u8,
        Some(v) => {
            let clamped = v.clamp(0, 127) as u8;
            warnings.push(format!(
                "{ictx}.root_key is {v}, outside 0–127; clamped to {clamped}"
            ));
            clamped
        }
        None => {
            warnings.push(format!(
                "{ictx}.root_key is missing; using {SLICER_ROOT_DEFAULT}"
            ));
            SLICER_ROOT_DEFAULT
        }
    };
    let markers_sec = read_slicer_markers(im, ictx, warnings, dur, root_key);
    let params = read_slicer_params(im, ictx, warnings);
    Instrument::Slicer {
        audio,
        markers_sec,
        root_key,
        params,
    }
}

/// `markers_sec` on a slicer instrument map → the sanitized marker
/// list. Non-numbers, non-finite, negative and past-the-audio-end
/// values drop with a warning; the survivors sort + dedupe (a warning
/// when that changed the input) and truncate to
/// [`slicer_max_markers`]`(root_key)`. Nothing usable → `[0.0]`, the
/// new-slicer default. `dur` is `None` when the audio id did not
/// resolve — no duration bound then.
fn read_slicer_markers(
    im: &LoroMap,
    ictx: &str,
    warnings: &mut Vec<String>,
    dur: Option<f64>,
    root_key: u8,
) -> Vec<f64> {
    let mctx = format!("{ictx}.markers_sec");
    let Some(list) = opt_list(im, "markers_sec", ictx, warnings) else {
        warnings.push(format!("{mctx} is missing; using [0.0]"));
        return vec![0.0];
    };
    let mut raw: Vec<f64> = Vec::new();
    let mut i = 0usize;
    list.for_each(|el| {
        let v = match el {
            ValueOrContainer::Value(LoroValue::I64(v)) => v as f64,
            ValueOrContainer::Value(LoroValue::Double(v)) => v,
            other => {
                warnings.push(format!(
                    "{mctx}[{i}] is {}, expected a number; dropped",
                    describe(&other)
                ));
                i += 1;
                return;
            }
        };
        if !v.is_finite() || v < 0.0 {
            warnings.push(format!(
                "{mctx}[{i}] is {v}, must be finite and ≥ 0; dropped"
            ));
        } else if let Some(d) = dur.filter(|d| v >= *d) {
            warnings.push(format!(
                "{mctx}[{i}] is {v}, at or past the audio duration {d:.3}s; dropped"
            ));
        } else {
            raw.push(v);
        }
        i += 1;
    });
    let mut sorted = raw.clone();
    sorted.sort_by(f64::total_cmp);
    sorted.dedup();
    if sorted != raw {
        warnings.push(format!(
            "{mctx} was not strictly increasing; sorted and deduplicated"
        ));
    }
    let max = slicer_max_markers(root_key);
    if sorted.len() > max {
        warnings.push(format!(
            "{mctx} holds {} markers, over the {max}-slice cap for root_key {root_key}; keeping the first {max}",
            sorted.len()
        ));
        sorted.truncate(max);
    }
    if sorted.is_empty() {
        warnings.push(format!("{mctx} has no usable markers; using [0.0]"));
        vec![0.0]
    } else {
        sorted
    }
}

/// `params` on a slicer instrument map → the stored params. No slicer
/// params are registered yet, so this keeps finite numbers as-is and
/// drops non-numbers and non-finite values with a warning — a
/// placeholder until descriptors land.
fn read_slicer_params(
    im: &LoroMap,
    ictx: &str,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, f64> {
    let mut params = BTreeMap::new();
    let pctx = format!("{ictx}.params");
    let pm = match im.get("params") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return params,
        Some(ValueOrContainer::Container(Container::Map(m))) => m,
        Some(other) => {
            warnings.push(format!(
                "{pctx} is {}, expected a map; using {{}}",
                describe(&other)
            ));
            return params;
        }
    };
    pm.for_each(|key, el| {
        let v = match el {
            ValueOrContainer::Value(LoroValue::I64(v)) => v as f64,
            ValueOrContainer::Value(LoroValue::Double(v)) => v,
            other => {
                warnings.push(format!(
                    "{pctx}.{key} is {}, expected a number; dropped",
                    describe(&other)
                ));
                return;
            }
        };
        if v.is_finite() {
            params.insert(key.to_string(), v);
        } else {
            warnings.push(format!("{pctx}.{key} is {v}, must be finite; dropped"));
        }
    });
    params
}

/// `params` on a synth instrument map → the full param map. Every
/// [`SYNTH_PARAMS`] id starts at its descriptor default; stored entries
/// then override it — unknown ids are dropped, non-numbers and
/// non-finite values keep the default, out-of-range values clamp, and
/// `int`-kind params round — each repair with a warning, never a panic.
fn read_synth_params(
    im: &LoroMap,
    ictx: &str,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, f64> {
    let mut params: BTreeMap<String, f64> = SYNTH_PARAMS
        .iter()
        .map(|d| (d.id.to_string(), d.default))
        .collect();
    let pctx = format!("{ictx}.params");
    let pm = match im.get("params") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => {
            warnings.push(format!("{pctx} is missing, expected a map; using defaults"));
            return params;
        }
        Some(ValueOrContainer::Container(Container::Map(m))) => m,
        Some(other) => {
            warnings.push(format!(
                "{pctx} is {}, expected a map; using defaults",
                describe(&other)
            ));
            return params;
        }
    };
    pm.for_each(|key, el| {
        let Some(d) = synth_param(key) else {
            warnings.push(format!(
                "{pctx}.{key} is not a registered synth param; dropped"
            ));
            return;
        };
        let mut v = match el {
            ValueOrContainer::Value(LoroValue::I64(v)) => v as f64,
            ValueOrContainer::Value(LoroValue::Double(v)) => v,
            other => {
                warnings.push(format!(
                    "{pctx}.{key} is {}, expected a number; using {}",
                    describe(&other),
                    d.default
                ));
                return;
            }
        };
        if !v.is_finite() {
            warnings.push(format!("{pctx}.{key} is {v}; using {}", d.default));
            return;
        }
        if !(d.min..=d.max).contains(&v) {
            let clamped = v.clamp(d.min, d.max);
            warnings.push(format!(
                "{pctx}.{key} is {v}, outside {}–{}; clamped to {clamped}",
                d.min, d.max
            ));
            v = clamped;
        }
        if d.kind == ParamKind::Int && v.fract() != 0.0 {
            let rounded = v.round();
            warnings.push(format!(
                "{pctx}.{key} is {v}, expected an integer; rounded to {rounded}"
            ));
            v = rounded;
        }
        params.insert(d.id.to_string(), v);
    });
    params
}

fn read_pads(mode: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Vec<Pad> {
    let Some(list) = opt_list(mode, "pads", ctx, warnings) else {
        return Vec::new();
    };
    let mut pads = Vec::new();
    let mut keys: HashSet<u8> = HashSet::new();
    let mut i = 0usize;
    list.for_each(|el| {
        if let Some(p) = read_pad(&el, &format!("{ctx}.pads[{i}]"), warnings) {
            if keys.insert(p.key) {
                pads.push(p);
            } else {
                warnings.push(format!(
                    "{ctx}.pads[{i}] has duplicate key {}; dropped",
                    p.key
                ));
            }
        }
        i += 1;
    });
    pads
}

fn read_pad(el: &ValueOrContainer, ctx: &str, warnings: &mut Vec<String>) -> Option<Pad> {
    let m = element_map(el, ctx, warnings)?;
    let id = req_id(m, ctx, warnings)?;
    let key = match opt_i64(m, "key", ctx, warnings) {
        Some(v) if (0..=127).contains(&v) => v as u8,
        Some(v) => {
            let clamped = v.clamp(0, 127) as u8;
            warnings.push(format!(
                "{ctx}.key is {v}, outside 0–127; clamped to {clamped}"
            ));
            clamped
        }
        None => {
            warnings.push(format!("{ctx}.key is missing or invalid; dropped"));
            return None;
        }
    };
    let sample = match req_str(m, "sample", ctx, warnings) {
        Some(s) if !s.is_empty() => s,
        Some(_) => {
            warnings.push(format!("{ctx}.sample is empty; dropped"));
            return None;
        }
        None => return None,
    };
    let gain_db = pad_f64(
        m,
        "gain_db",
        ctx,
        PAD_GAIN_MIN_DB,
        PAD_GAIN_MAX_DB,
        0.0,
        warnings,
    );
    let pan = pad_f64(m, "pan", ctx, PAD_PAN_MIN, PAD_PAN_MAX, 0.0, warnings);
    let pitch = pad_f64(m, "pitch", ctx, PAD_PITCH_MIN, PAD_PITCH_MAX, 0.0, warnings);
    let mut start = pad_f64(m, "start", ctx, 0.0, 1.0, 0.0, warnings);
    let mut end = pad_f64(m, "end", ctx, 0.0, 1.0, 1.0, warnings);
    if start >= end {
        warnings.push(format!(
            "{ctx}: start {start} must be < end {end}; resetting both to 0–1"
        ));
        start = 0.0;
        end = 1.0;
    }
    let attack_ms = pad_f64(m, "attack_ms", ctx, 0.0, PAD_ATTACK_MAX_MS, 0.0, warnings);
    let decay_ms = pad_f64(m, "decay_ms", ctx, 0.0, PAD_DECAY_MAX_MS, 0.0, warnings);
    let sustain = pad_f64(m, "sustain", ctx, 0.0, 1.0, 1.0, warnings);
    let release_ms = pad_f64(
        m,
        "release_ms",
        ctx,
        0.0,
        PAD_RELEASE_MAX_MS,
        PAD_RELEASE_DEFAULT_MS,
        warnings,
    );
    let choke = match opt_i64(m, "choke", ctx, warnings) {
        None => 0,
        Some(v) if (0..=PAD_CHOKE_MAX as i64).contains(&v) => v as u8,
        Some(v) => {
            let clamped = v.clamp(0, PAD_CHOKE_MAX as i64) as u8;
            warnings.push(format!(
                "{ctx}.choke is {v}, outside 0–{PAD_CHOKE_MAX}; clamped to {clamped}"
            ));
            clamped
        }
    };
    let mode = match opt_str(m, "mode", ctx, warnings).as_deref() {
        None | Some("one_shot") => PadMode::OneShot,
        Some("gated") => PadMode::Gated,
        Some(other) => {
            warnings.push(format!(
                "{ctx}.mode is \"{other}\", expected \"one_shot\" or \"gated\"; using \"one_shot\""
            ));
            PadMode::OneShot
        }
    };
    let mute = opt_bool(m, "mute", ctx, warnings).unwrap_or(false);
    let solo = opt_bool(m, "solo", ctx, warnings).unwrap_or(false);
    Some(Pad {
        id,
        key,
        sample,
        gain_db,
        pan,
        pitch,
        start,
        end,
        attack_ms,
        decay_ms,
        sustain,
        release_ms,
        choke,
        mode,
        mute,
        solo,
    })
}

/// Optional float pad field with a range and a default: missing →
/// `default` silently; non-finite → `default` + warning; outside
/// `min`..=`max` → clamped + warning. Never drops the pad.
fn pad_f64(
    m: &LoroMap,
    key: &str,
    ctx: &str,
    min: f64,
    max: f64,
    default: f64,
    warnings: &mut Vec<String>,
) -> f64 {
    match opt_f64(m, key, ctx, warnings) {
        None => default,
        Some(v) if !v.is_finite() => {
            warnings.push(format!("{ctx}.{key} is {v}; using {default}"));
            default
        }
        Some(v) if !(min..=max).contains(&v) => {
            let clamped = v.clamp(min, max);
            warnings.push(format!(
                "{ctx}.{key} is {v}, outside {min}–{max}; clamped to {clamped}"
            ));
            clamped
        }
        Some(v) => v,
    }
}

fn read_clips(
    tm: &LoroMap,
    ctx: &str,
    warnings: &mut Vec<String>,
    is_audio: bool,
    media: &BTreeMap<String, AudioFile>,
) -> Vec<Clip> {
    let Some(list) = opt_list(tm, "clips", ctx, warnings) else {
        return Vec::new();
    };
    let mut clips = Vec::new();
    let mut i = 0usize;
    list.for_each(|el| {
        if let Some(c) = read_clip(&el, &format!("{ctx}.clips[{i}]"), warnings, is_audio, media) {
            clips.push(c);
        }
        i += 1;
    });
    clips
}

/// One clip element → `Clip`; `None` + warning on any structural
/// problem or a clip type that does not match the track kind (pattern
/// clips live on instrument tracks, audio clips on audio tracks —
/// untrusted ops mixing them are dropped, never panicked on).
fn read_clip(
    el: &ValueOrContainer,
    ctx: &str,
    warnings: &mut Vec<String>,
    is_audio: bool,
    media: &BTreeMap<String, AudioFile>,
) -> Option<Clip> {
    let m = element_map(el, ctx, warnings)?;
    match opt_str(m, "type", ctx, warnings).as_deref() {
        Some("pattern_clip") => {
            if is_audio {
                warnings.push(format!(
                    "{ctx}.type is \"pattern_clip\" on an audio track; dropped"
                ));
                return None;
            }
            read_pattern_clip(m, ctx, warnings)
        }
        Some("audio_clip") => {
            if !is_audio {
                warnings.push(format!(
                    "{ctx}.type is \"audio_clip\" on an instrument track; dropped"
                ));
                return None;
            }
            read_audio_clip(m, ctx, warnings, media)
        }
        Some(other) => {
            warnings.push(format!(
                "{ctx}.type is \"{other}\", expected \"pattern_clip\" or \"audio_clip\"; dropped"
            ));
            None
        }
        None => {
            warnings.push(format!(
                "{ctx}.type is missing, expected \"pattern_clip\" or \"audio_clip\"; dropped"
            ));
            None
        }
    }
}

/// `start` shared by both clip kinds: missing → 0, negative → clamped.
fn clip_start_field(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> u64 {
    match opt_i64(m, "start", ctx, warnings) {
        Some(v) if v < 0 => {
            warnings.push(format!("{ctx}.start is {v}, below 0; clamped to 0"));
            0
        }
        Some(v) => v as u64,
        None => 0,
    }
}

/// `len` shared by both clip kinds: must be present and > 0 — `None`
/// means the caller drops the clip.
fn clip_len_field(m: &LoroMap, id: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<u64> {
    match opt_i64(m, "len", ctx, warnings) {
        Some(v) if v > 0 => Some(v as u64),
        Some(v) => {
            warnings.push(format!("clip \"{id}\" len is {v}, must be > 0; dropped"));
            None
        }
        None => {
            warnings.push(format!("clip \"{id}\" len is missing or invalid; dropped"));
            None
        }
    }
}

fn read_pattern_clip(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Option<Clip> {
    let id = req_id(m, ctx, warnings)?;
    let slot = match req_str(m, "slot", ctx, warnings) {
        Some(s) if !s.is_empty() => s,
        _ => return None,
    };
    let start = clip_start_field(m, ctx, warnings);
    let len = clip_len_field(m, &id, ctx, warnings)?;
    let offset = match opt_i64(m, "offset", ctx, warnings) {
        Some(v) if v < 0 => {
            warnings.push(format!(
                "clip \"{id}\" offset is {v}, below 0; clamped to 0"
            ));
            0
        }
        Some(v) => v as u64,
        // Clips written before the field existed default to 0 silently.
        None => 0,
    };
    let muted = opt_bool(m, "muted", ctx, warnings).unwrap_or(false);
    Some(Clip::PatternClip {
        id,
        slot,
        start,
        len,
        offset,
        muted,
    })
}

/// An `audio_clip` map → `Clip::AudioClip`. Takes whose `audio` id is
/// missing from `media` (`Project::audio`, already materialized) are
/// dropped; a clip left with no usable takes is
/// dropped. `active` past the takes range clamps to 0, negative or
/// non-finite `src_offset_sec` clamps to 0, `gain_db` clamps to
/// [`CLIP_GAIN_MIN_DB`]..=[`CLIP_GAIN_MAX_DB`] (non-finite → 0), an
/// unknown `fade_curve` falls back to [`DEFAULT_FADE_CURVE`] —
/// untrusted ops are repaired, never panicked on.
fn read_audio_clip(
    m: &LoroMap,
    ctx: &str,
    warnings: &mut Vec<String>,
    media: &BTreeMap<String, AudioFile>,
) -> Option<Clip> {
    let id = req_id(m, ctx, warnings)?;
    let start = clip_start_field(m, ctx, warnings);
    let len = clip_len_field(m, &id, ctx, warnings)?;

    let mut takes: Vec<Take> = Vec::new();
    if let Some(list) = opt_list(m, "takes", ctx, warnings) {
        let mut i = 0usize;
        list.for_each(|el| {
            let tctx = format!("{ctx}.takes[{i}]");
            if let Some(tm) = element_map(&el, &tctx, warnings) {
                match opt_str(tm, "audio", &tctx, warnings) {
                    Some(a) if a.is_empty() => {
                        warnings.push(format!("{tctx}.audio is empty; take dropped"));
                    }
                    Some(a) if !media.contains_key(a.as_str()) => {
                        warnings.push(format!(
                            "{tctx}.audio is \"{a}\", not in project.audio; take dropped"
                        ));
                    }
                    Some(a) => {
                        let src_offset_sec = match opt_f64(tm, "src_offset_sec", &tctx, warnings) {
                            Some(v) if !(v.is_finite() && v >= 0.0) => {
                                warnings.push(format!(
                                    "{tctx}.src_offset_sec is {v}, must be finite and ≥ 0; clamped to 0"
                                ));
                                0.0
                            }
                            Some(v) => v,
                            None => 0.0,
                        };
                        takes.push(Take {
                            audio: a,
                            src_offset_sec,
                        });
                    }
                    None => {
                        warnings.push(format!(
                            "{tctx}.audio is missing or invalid; take dropped"
                        ));
                    }
                }
            }
            i += 1;
        });
    }
    if takes.is_empty() {
        warnings.push(format!("clip \"{id}\" has no usable takes; dropped"));
        return None;
    }
    let active = match opt_i64(m, "active", ctx, warnings) {
        Some(v) if (0..takes.len() as i64).contains(&v) => v as usize,
        Some(v) => {
            warnings.push(format!(
                "clip \"{id}\" active is {v}, outside 0–{}; using 0",
                takes.len() - 1
            ));
            0
        }
        None => 0,
    };
    let gain_db = match opt_f64(m, "gain_db", ctx, warnings) {
        Some(v) if !v.is_finite() => {
            warnings.push(format!(
                "clip \"{id}\" gain_db is {v}, must be finite; clamped to 0"
            ));
            0.0_f32
        }
        Some(v) if v < CLIP_GAIN_MIN_DB => {
            warnings.push(format!(
                "clip \"{id}\" gain_db is {v}, below {CLIP_GAIN_MIN_DB}; clamped"
            ));
            CLIP_GAIN_MIN_DB as f32
        }
        Some(v) if v > CLIP_GAIN_MAX_DB => {
            warnings.push(format!(
                "clip \"{id}\" gain_db is {v}, above {CLIP_GAIN_MAX_DB}; clamped"
            ));
            CLIP_GAIN_MAX_DB as f32
        }
        Some(v) => v as f32,
        None => 0.0,
    };
    let fade_in = clip_fade_field(m, "fade_in", &id, ctx, warnings);
    let fade_out = clip_fade_field(m, "fade_out", &id, ctx, warnings);
    let fade_curve = match opt_str(m, "fade_curve", ctx, warnings) {
        Some(s) if !s.is_empty() && FADE_CURVES.contains(&s.as_str()) => s,
        Some(s) => {
            if s.is_empty() {
                warnings.push(format!(
                    "clip \"{id}\" fade_curve is empty; using \"{DEFAULT_FADE_CURVE}\""
                ));
            } else {
                warnings.push(format!(
                    "clip \"{id}\" fade_curve is \"{s}\", not one of {}; using \"{DEFAULT_FADE_CURVE}\"",
                    FADE_CURVES.join(", ")
                ));
            }
            DEFAULT_FADE_CURVE.to_string()
        }
        None => DEFAULT_FADE_CURVE.to_string(),
    };
    let muted = opt_bool(m, "muted", ctx, warnings).unwrap_or(false);
    Some(Clip::AudioClip {
        id,
        takes,
        active,
        start,
        len,
        gain_db,
        fade_in,
        fade_out,
        fade_curve,
        muted,
    })
}

/// `fade_in`/`fade_out` on an audio clip: missing → 0, negative →
/// clamped to 0 with a warning.
fn clip_fade_field(m: &LoroMap, key: &str, id: &str, ctx: &str, warnings: &mut Vec<String>) -> u64 {
    match opt_i64(m, key, ctx, warnings) {
        Some(v) if v < 0 => {
            warnings.push(format!("clip \"{id}\" {key} is {v}, below 0; clamped to 0"));
            0
        }
        Some(v) => v as u64,
        None => 0,
    }
}

/// `patterns` root key (a `LoroMap` pattern-id → pattern map).
fn read_patterns(root: &LoroMap, warnings: &mut Vec<String>) -> BTreeMap<String, Pattern> {
    let pm = match root.get(K_PATTERNS) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return BTreeMap::new(),
        Some(ValueOrContainer::Container(Container::Map(pm))) => pm,
        Some(other) => {
            warnings.push(format!(
                "project.{K_PATTERNS} is {}, expected a map; using {{}}",
                describe(&other)
            ));
            return BTreeMap::new();
        }
    };
    let mut patterns = BTreeMap::new();
    let mut pos = 0usize;
    pm.for_each(|key, el| {
        if let Some(p) = read_pattern(key, &el, pos, warnings) {
            patterns.insert(key.to_string(), p);
        }
        pos += 1;
    });
    patterns
}

fn read_pattern(
    key: &str,
    el: &ValueOrContainer,
    pos: usize,
    warnings: &mut Vec<String>,
) -> Option<Pattern> {
    let ctx = format!("pattern \"{key}\"");
    let m = element_map(el, &ctx, warnings)?;
    let name = entity_name(m, &ctx, &format!("Pattern {}", pos + 1), warnings);
    let length_ticks = match opt_i64(m, "length_ticks", &ctx, warnings) {
        None => DEFAULT_PATTERN_LEN,
        Some(v) => normalize_pattern_len(v, &ctx, warnings),
    };
    let swing = match opt_f64(m, "swing", &ctx, warnings) {
        None => 0.0,
        Some(v) if !v.is_finite() => {
            warnings.push(format!("{ctx}.swing is {v}; using 0"));
            0.0
        }
        Some(v) if !(0.0..=1.0).contains(&v) => {
            let clamped = v.clamp(0.0, 1.0);
            warnings.push(format!(
                "{ctx}.swing is {v}, outside 0–1; clamped to {clamped}"
            ));
            clamped
        }
        Some(v) => v,
    };
    let origin = read_pattern_origin(m, &ctx, warnings);
    let row_lengths = read_row_lengths(m, &ctx, length_ticks / STEP_TICKS, warnings);
    let notes = read_notes(m, &ctx, warnings);
    let performance = read_performance(m, &ctx, &notes, warnings);
    Some(Pattern {
        id: key.to_string(),
        name,
        length_ticks,
        swing,
        row_lengths,
        notes,
        origin,
        performance,
    })
}

/// Largest stored gesture JSON per note; bigger entries are dropped.
const PERF_ENTRY_MAX_BYTES: usize = 16 * 1024;

/// The pattern's `perf_on` bool + `perf` map (note id → gesture JSON
/// string) → [`Performance`]. Untrusted: bad JSON or oversize entries are
/// dropped with a warning, out-of-range values are clamped, and ids of
/// notes that no longer exist are dropped silently.
fn read_performance(
    m: &LoroMap,
    ctx: &str,
    notes: &[Note],
    warnings: &mut Vec<String>,
) -> Performance {
    let on = opt_bool(m, "perf_on", ctx, warnings).unwrap_or(true);
    let mut out = Performance {
        on,
        notes: BTreeMap::new(),
    };
    let pm = match m.get("perf") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return out,
        Some(ValueOrContainer::Container(Container::Map(pm))) => pm,
        Some(other) => {
            warnings.push(format!(
                "{ctx}.perf is {}, expected a map; ignored",
                describe(&other)
            ));
            return out;
        }
    };
    let ids: std::collections::HashSet<&str> = notes.iter().map(|n| n.id.as_str()).collect();
    pm.for_each(|id, el| {
        if !ids.contains(id) {
            return;
        }
        let s = match el {
            ValueOrContainer::Value(LoroValue::String(s)) => s,
            _ => {
                warnings.push(format!("{ctx}.perf[\"{id}\"] is not a string; dropped"));
                return;
            }
        };
        if s.len() > PERF_ENTRY_MAX_BYTES {
            warnings.push(format!(
                "{ctx}.perf[\"{id}\"] is {} bytes; dropped",
                s.len()
            ));
            return;
        }
        match serde_json::from_str::<NotePerformance>(&s) {
            Ok(mut p) => {
                if !p.problems().is_empty() {
                    warnings.push(format!("{ctx}.perf[\"{id}\"] out of range; clamped"));
                }
                p.clamp();
                out.notes.insert(id.to_string(), p);
            }
            Err(e) => warnings.push(format!("{ctx}.perf[\"{id}\"] is invalid ({e}); dropped")),
        }
    });
    out
}

/// The pattern's `origin` string → [`PatternOrigin`]: `"manual"` or the
/// serde JSON of a richer origin (`{"type":"dice",…}`). Untrusted: a
/// string that is neither, malformed JSON, or a parsed origin with
/// out-of-range fields falls back to `Manual` with a warning — never a
/// panic.
fn read_pattern_origin(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> PatternOrigin {
    let Some(s) = opt_str(m, "origin", ctx, warnings) else {
        return PatternOrigin::Manual;
    };
    if s == "manual" {
        return PatternOrigin::Manual;
    }
    if s.starts_with('{') {
        if let Ok(o) = serde_json::from_str::<PatternOrigin>(&s) {
            if valid_pattern_origin(&o) {
                return o;
            }
        }
        warnings.push(format!(
            "{ctx}.origin is not a valid pattern origin ({s}); using \"manual\""
        ));
        return PatternOrigin::Manual;
    }
    warnings.push(format!(
        "{ctx}.origin is \"{s}\", expected \"manual\" or a JSON pattern origin; using \"manual\""
    ));
    PatternOrigin::Manual
}

/// Field-level validation for a parsed [`PatternOrigin`] beyond serde's
/// shape checks — an untrusted doc can carry a dice origin with a wild
/// strength or an unknown focus.
fn valid_pattern_origin(o: &PatternOrigin) -> bool {
    match o {
        PatternOrigin::Manual | PatternOrigin::Hum | PatternOrigin::Beatbox => true,
        PatternOrigin::Dice {
            parent,
            strength,
            focus,
            ..
        } => {
            !parent.is_empty()
                && strength.is_finite()
                && (0.0..=1.0).contains(strength)
                && matches!(focus.as_str(), "rhythm" | "pitch" | "velocity" | "all")
        }
    }
}

/// Reads a pattern's `row_lengths` map (`"<midi-key>"` → `i64` steps).
/// Absent or `null` means every row uses the pattern's step count — no
/// warning. Untrusted content is repaired, never panicked on: a
/// non-map container/value, an unparseable or > 127 key, a non-integer
/// or non-positive step count are dropped with a warning; a step count
/// above `pattern_steps` is clamped to it with a warning (the doc keeps
/// the raw value, so growing the pattern restores the row).
fn read_row_lengths(
    pm: &LoroMap,
    ctx: &str,
    pattern_steps: u64,
    warnings: &mut Vec<String>,
) -> BTreeMap<u8, u32> {
    let rl = match pm.get("row_lengths") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return BTreeMap::new(),
        Some(ValueOrContainer::Container(Container::Map(m))) => m,
        Some(other) => {
            warnings.push(format!(
                "{ctx}.row_lengths is {}, expected a map; using {{}}",
                describe(&other)
            ));
            return BTreeMap::new();
        }
    };
    let mut rows = BTreeMap::new();
    rl.for_each(|key, el| {
        let ectx = format!("{ctx}.row_lengths[\"{key}\"]");
        let key_num = match key.parse::<u8>() {
            Ok(k) if k <= 127 => k,
            _ => {
                warnings.push(format!(
                    "{ectx}: row key \"{key}\" is not a MIDI note 0–127; dropped"
                ));
                return;
            }
        };
        let steps = match el {
            ValueOrContainer::Value(LoroValue::I64(v)) => v,
            other => {
                warnings.push(format!(
                    "{ectx} is {}, expected an integer step count; dropped",
                    describe(&other)
                ));
                return;
            }
        };
        if steps <= 0 {
            warnings.push(format!("{ectx} is {steps}, must be ≥ 1; dropped"));
            return;
        }
        let steps = steps as u64;
        if steps > pattern_steps {
            warnings.push(format!(
                "{ectx} is {steps}, above the pattern's {pattern_steps} steps; clamped"
            ));
            rows.insert(key_num, pattern_steps as u32);
        } else {
            rows.insert(key_num, steps as u32);
        }
    });
    rows
}

/// Rounds a raw `length_ticks` to a multiple of [`PATTERN_LEN_STEP`] and
/// clamps to [`PATTERN_LEN_MIN`]..=[`PATTERN_LEN_MAX`]; `<= 0` becomes the
/// default. Every repair warns.
fn normalize_pattern_len(v: i64, ctx: &str, warnings: &mut Vec<String>) -> u64 {
    if v <= 0 {
        warnings.push(format!(
            "{ctx}.length_ticks is {v}, must be positive; using {DEFAULT_PATTERN_LEN}"
        ));
        return DEFAULT_PATTERN_LEN;
    }
    let v = v as u64;
    let rounded = v.div_ceil(PATTERN_LEN_STEP) * PATTERN_LEN_STEP;
    let clamped = rounded.clamp(PATTERN_LEN_MIN, PATTERN_LEN_MAX);
    if clamped != v {
        warnings.push(format!(
            "{ctx}.length_ticks is {v}, expected a multiple of {PATTERN_LEN_STEP} in \
             {PATTERN_LEN_MIN}–{PATTERN_LEN_MAX}; using {clamped}"
        ));
    }
    clamped
}

fn read_notes(pm: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> Vec<Note> {
    let Some(list) = opt_list(pm, "notes", ctx, warnings) else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut i = 0usize;
    list.for_each(|el| {
        if let Some(n) = read_note(&el, &format!("{ctx}.notes[{i}]"), warnings) {
            if ids.insert(n.id.clone()) {
                notes.push(n);
            } else {
                warnings.push(format!(
                    "{ctx}.notes[{i}] has duplicate id \"{}\"; dropped",
                    n.id
                ));
            }
        }
        i += 1;
    });
    notes
}

fn read_note(el: &ValueOrContainer, ctx: &str, warnings: &mut Vec<String>) -> Option<Note> {
    let m = element_map(el, ctx, warnings)?;
    let id = req_id(m, ctx, warnings)?;
    let key = match opt_i64(m, "key", ctx, warnings) {
        Some(v) if (0..=127).contains(&v) => v as u8,
        Some(v) => {
            let clamped = v.clamp(0, 127) as u8;
            warnings.push(format!(
                "{ctx}.key is {v}, outside 0–127; clamped to {clamped}"
            ));
            clamped
        }
        None => {
            warnings.push(format!("{ctx}.key is missing or invalid; dropped"));
            return None;
        }
    };
    let start = match opt_i64(m, "start", ctx, warnings) {
        Some(v) if v < 0 => {
            warnings.push(format!("{ctx}.start is {v}, below 0; clamped to 0"));
            0
        }
        Some(v) => v as u64,
        None => 0,
    };
    let len = match opt_i64(m, "len", ctx, warnings) {
        Some(v) if v > 0 => v as u64,
        Some(v) => {
            warnings.push(format!("note \"{id}\" len is {v}, must be > 0; dropped"));
            return None;
        }
        None => {
            warnings.push(format!("note \"{id}\" len is missing or invalid; dropped"));
            return None;
        }
    };
    let vel = match opt_f64(m, "vel", ctx, warnings) {
        None => DEFAULT_VELOCITY,
        Some(v) if !v.is_finite() => {
            warnings.push(format!("{ctx}.vel is {v}; using {DEFAULT_VELOCITY}"));
            DEFAULT_VELOCITY
        }
        Some(v) if !(0.0..=1.0).contains(&v) => {
            let clamped = v.clamp(0.0, 1.0);
            warnings.push(format!(
                "{ctx}.vel is {v}, outside 0–1; clamped to {clamped}"
            ));
            clamped
        }
        Some(v) => v,
    };
    let detune = match opt_f64(m, "detune", ctx, warnings) {
        None => 0.0,
        Some(v) if !v.is_finite() => {
            warnings.push(format!("{ctx}.detune is {v}; using 0"));
            0.0
        }
        Some(v) => v as f32,
    };
    Some(Note {
        id,
        key,
        start,
        len,
        vel,
        detune,
    })
}

/// `sections` root key (a `LoroMap` section-id → section map) →
/// `Vec<Section>` sorted by `start`. A section with an empty/over-long
/// name is dropped/repaired (names clamp to [`NAME_MAX_CHARS`]); one
/// without `0 <= start < end` is dropped — each with a warning. The
/// map itself is unordered, so sorting happens here, once, at the
/// trust boundary.
fn read_sections(root: &LoroMap, warnings: &mut Vec<String>) -> Vec<Section> {
    let sm = match root.get(K_SECTIONS) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return Vec::new(),
        Some(ValueOrContainer::Container(Container::Map(sm))) => sm,
        Some(other) => {
            warnings.push(format!(
                "project.{K_SECTIONS} is {}, expected a map; using []",
                describe(&other)
            ));
            return Vec::new();
        }
    };
    let mut sections = Vec::new();
    sm.for_each(|key, el| {
        if let Some(s) = read_section(key, &el, warnings) {
            sections.push(s);
        }
    });
    // Ties: earlier end first, then id, so the order is total and
    // deterministic across peers.
    sections.sort_by(|a, b| (a.start, a.end, &a.id).cmp(&(b.start, b.end, &b.id)));
    sections
}

fn read_section(key: &str, el: &ValueOrContainer, warnings: &mut Vec<String>) -> Option<Section> {
    let ctx = format!("section \"{key}\"");
    let m = element_map(el, &ctx, warnings)?;
    let name = match req_str(m, "name", &ctx, warnings) {
        Some(s) if s.trim().is_empty() => {
            warnings.push(format!("{ctx}.name is empty; dropped"));
            return None;
        }
        Some(s) if s.chars().count() > NAME_MAX_CHARS => {
            warnings.push(format!(
                "{ctx}.name is {} characters, above {NAME_MAX_CHARS}; truncated",
                s.chars().count()
            ));
            s.chars().take(NAME_MAX_CHARS).collect()
        }
        Some(s) => s,
        None => return None,
    };
    // `opt_i64` already warned on a wrong-typed field; a missing one
    // falls into the range check below and is dropped there.
    let start = opt_i64(m, "start", &ctx, warnings);
    let end = opt_i64(m, "end", &ctx, warnings);
    match (start, end) {
        (Some(s), Some(e)) if s >= 0 && e > s => Some(Section {
            id: key.to_string(),
            name,
            start: s as u64,
            end: e as u64,
        }),
        (Some(s), Some(e)) => {
            warnings.push(format!(
                "{ctx} needs 0 <= start < end (got start {s}, end {e}); dropped"
            ));
            None
        }
        _ => {
            warnings.push(format!(
                "{ctx} needs \"start\" and \"end\" integers with 0 <= start < end; dropped"
            ));
            None
        }
    }
}

/// `energy` root key (a `LoroMap` tick-as-decimal-string → `f64`) →
/// `Vec<EnergyPoint>` sorted by tick. Untrusted: keys that do not parse
/// as a tick in `0..=i64::MAX` and values that are not finite numbers
/// drop with a warning; finite out-of-range values clamp to 0..=1; past
/// [`ENERGY_POINTS_MAX`] points the lowest ticks win. Never panics.
fn read_energy(root: &LoroMap, warnings: &mut Vec<String>) -> Vec<EnergyPoint> {
    let em = match root.get(K_ENERGY) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return Vec::new(),
        Some(ValueOrContainer::Container(Container::Map(em))) => em,
        Some(other) => {
            warnings.push(format!(
                "project.{K_ENERGY} is {}, expected a map; using []",
                describe(&other)
            ));
            return Vec::new();
        }
    };
    let mut points = Vec::new();
    em.for_each(|key, el| {
        let ctx = format!("energy point \"{key}\"");
        // Ticks are i64 in the doc — a key above i64::MAX can only
        // come from an untrusted remote op (commands bound ticks to
        // i64::MAX), so it drops like a non-decimal key.
        let tick = match key.parse::<u64>() {
            Ok(t) if t <= i64::MAX as u64 => t,
            _ => {
                warnings.push(format!(
                    "{ctx} key is not a decimal tick (0–{}); dropped",
                    i64::MAX
                ));
                return;
            }
        };
        let value = match &el {
            ValueOrContainer::Value(LoroValue::Double(v)) if v.is_finite() => *v,
            ValueOrContainer::Value(LoroValue::I64(v)) => *v as f64,
            ValueOrContainer::Value(LoroValue::Double(v)) => {
                warnings.push(format!("{ctx} is a non-finite number ({v}); dropped"));
                return;
            }
            other => {
                warnings.push(format!(
                    "{ctx} is {}, expected a number 0–1; dropped",
                    describe(other)
                ));
                return;
            }
        };
        let clamped = value.clamp(0.0, 1.0) as f32;
        if clamped as f64 != value {
            warnings.push(format!(
                "{ctx} is {value}, outside 0–1; clamped to {clamped}"
            ));
        }
        points.push(EnergyPoint {
            tick,
            value: clamped,
        });
    });
    points.sort_by_key(|p| p.tick);
    if points.len() > ENERGY_POINTS_MAX {
        warnings.push(format!(
            "project.{K_ENERGY} has {} points, above {ENERGY_POINTS_MAX}; truncated",
            points.len()
        ));
        points.truncate(ENERGY_POINTS_MAX);
    }
    points
}

/// The largest import `order` a remote peer may claim: past JS's
/// exact-integer ceiling (2^53) the value is noise.
const AUDIO_ORDER_MAX: i64 = 1 << 53;

/// `audio` root key (a `LoroMap` audio-id → audio-file map): imported
/// project media metadata. Every entry is validated strictly — the
/// `hash` becomes a file name inside the media dir, so anything that is
/// not a canonical BLAKE3 hex must never reach [`Core::audio_path`].
/// Never panics on remote ops.
fn read_audio(root: &LoroMap, warnings: &mut Vec<String>) -> BTreeMap<String, AudioFile> {
    let am = match root.get(K_AUDIO) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return BTreeMap::new(),
        Some(ValueOrContainer::Container(Container::Map(am))) => am,
        Some(other) => {
            warnings.push(format!(
                "project.{K_AUDIO} is {}, expected a map; using {{}}",
                describe(&other)
            ));
            return BTreeMap::new();
        }
    };
    let mut audio = BTreeMap::new();
    am.for_each(|key, el| {
        if let Some(a) = read_audio_file(key, &el, warnings) {
            audio.insert(key.to_string(), a);
        }
    });
    audio
}

fn read_audio_file(
    key: &str,
    el: &ValueOrContainer,
    warnings: &mut Vec<String>,
) -> Option<AudioFile> {
    let ctx = format!("audio \"{key}\"");
    let m = element_map(el, &ctx, warnings)?;
    let id = key.to_string();
    // The hash names the blob file inside the media dir — a value that
    // is not a canonical 64-char lowercase hex could be a path
    // (`../../x`), so the entry is dropped, never sanitized.
    let hash = match req_str(m, "hash", &ctx, warnings) {
        Some(h) if is_blake3_hex(&h) => h,
        Some(h) => {
            warnings.push(format!(
                "{ctx}.hash \"{h}\" is not a 64-char lowercase blake3 hex; dropped"
            ));
            return None;
        }
        None => return None,
    };
    let name = audio_name(m, &ctx, warnings);
    let sample_rate = match opt_i64(m, "sample_rate", &ctx, warnings) {
        Some(v) if v > 0 && v <= i64::from(u32::MAX) => v as u32,
        Some(v) => {
            warnings.push(format!(
                "audio \"{id}\".sample_rate is {v}, must be positive; dropped"
            ));
            return None;
        }
        None => {
            warnings.push(format!(
                "audio \"{id}\".sample_rate is missing or invalid; dropped"
            ));
            return None;
        }
    };
    let channels = match opt_i64(m, "channels", &ctx, warnings) {
        Some(v) if v > 0 && v <= i64::from(u16::MAX) => v as u16,
        Some(v) => {
            warnings.push(format!(
                "audio \"{id}\".channels is {v}, must be positive; dropped"
            ));
            return None;
        }
        None => {
            warnings.push(format!(
                "audio \"{id}\".channels is missing or invalid; dropped"
            ));
            return None;
        }
    };
    let frames = match opt_i64(m, "frames", &ctx, warnings) {
        Some(v) if v >= 0 => v as u64,
        Some(v) => {
            warnings.push(format!(
                "audio \"{id}\".frames is {v}, must be >= 0; dropped"
            ));
            return None;
        }
        None => {
            warnings.push(format!(
                "audio \"{id}\".frames is missing or invalid; dropped"
            ));
            return None;
        }
    };
    let derived_from = match m.get("derived_from") {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => None,
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => {
            let dctx = format!("audio \"{id}\".derived_from");
            match (
                vmap_str(&mv, "audio", &dctx, warnings),
                vmap_str(&mv, "kind", &dctx, warnings),
            ) {
                (Some(audio), Some(kind)) if !audio.is_empty() && !kind.is_empty() => {
                    Some(AudioDerivation { audio, kind })
                }
                _ => {
                    warnings.push(format!(
                        "{dctx} needs non-empty \"audio\" and \"kind\" strings; ignored"
                    ));
                    None
                }
            }
        }
        Some(other) => {
            warnings.push(format!(
                "audio \"{id}\".derived_from is {}, expected a map {{audio,kind}} or null; ignored",
                describe(&other)
            ));
            None
        }
    };
    // `order` is the import sequence. Missing (older projects), a
    // non-integer (opt_i64 already warned) or an out-of-range value
    // all read as 0 = "unknown" — the entry itself still loads.
    let order = match opt_i64(m, "order", &ctx, warnings) {
        Some(v) if !(0..=AUDIO_ORDER_MAX).contains(&v) => {
            warnings.push(format!(
                "audio \"{id}\".order is {v}, expected 0–{AUDIO_ORDER_MAX}; using 0"
            ));
            0
        }
        Some(v) => v as u64,
        None => 0,
    };
    Some(AudioFile {
        id,
        hash,
        name,
        sample_rate,
        channels,
        frames,
        derived_from,
        order,
    })
}

/// Whether `s` is a canonical BLAKE3 hex: exactly 64 lowercase hex
/// chars. The hash names a file inside the media dir, so the
/// materialize boundary accepts only this form — never a path.
fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The stored display name of an audio file is a basename — a remote
/// peer must never smuggle a directory (`a/b`, `a\b`) or `..` into it.
/// Strips to the last path component; `"."`/`".."`/empty leftovers
/// become `"audio"`.
fn audio_name(m: &LoroMap, ctx: &str, warnings: &mut Vec<String>) -> String {
    let raw = match opt_str(m, "name", ctx, warnings) {
        Some(s) if !s.trim().is_empty() => s,
        Some(_) => {
            warnings.push(format!("{ctx}.name is empty; using \"audio\""));
            return "audio".to_string();
        }
        None => return "audio".to_string(),
    };
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .expect("rsplit yields at least one item")
        .trim();
    let base = match base {
        "" | "." | ".." => {
            warnings.push(format!(
                "{ctx}.name \"{raw}\" leaves no basename; using \"audio\""
            ));
            "audio".to_string()
        }
        b => {
            if b != raw.trim() {
                warnings.push(format!(
                    "{ctx}.name \"{raw}\" is not a basename; stripped to \"{b}\""
                ));
            }
            b.to_string()
        }
    };
    if base.chars().count() > NAME_MAX_CHARS {
        warnings.push(format!(
            "{ctx}.name is {} characters, above {NAME_MAX_CHARS}; truncated",
            base.chars().count()
        ));
        return base.chars().take(NAME_MAX_CHARS).collect();
    }
    base
}

/// `slots` root key (a `LoroMap` slot-id → slot map). Cross-references are
/// checked against the already-materialized tracks and patterns.
fn read_slots(
    root: &LoroMap,
    warnings: &mut Vec<String>,
    track_ids: &HashSet<&str>,
    pattern_ids: &HashSet<&str>,
) -> BTreeMap<String, Slot> {
    let sm = match root.get(K_SLOTS) {
        None | Some(ValueOrContainer::Value(LoroValue::Null)) => return BTreeMap::new(),
        Some(ValueOrContainer::Container(Container::Map(sm))) => sm,
        Some(other) => {
            warnings.push(format!(
                "project.{K_SLOTS} is {}, expected a map; using {{}}",
                describe(&other)
            ));
            return BTreeMap::new();
        }
    };
    let mut slots = BTreeMap::new();
    sm.for_each(|key, el| {
        if let Some(s) = read_slot(key, &el, warnings, track_ids, pattern_ids) {
            slots.insert(key.to_string(), s);
        }
    });
    slots
}

fn read_slot(
    key: &str,
    el: &ValueOrContainer,
    warnings: &mut Vec<String>,
    track_ids: &HashSet<&str>,
    pattern_ids: &HashSet<&str>,
) -> Option<Slot> {
    let ctx = format!("slot \"{key}\"");
    let m = element_map(el, &ctx, warnings)?;
    let track = match req_str(m, "track", &ctx, warnings) {
        Some(t) if !t.is_empty() => t,
        Some(_) => {
            warnings.push(format!("{ctx}.track is empty; dropped"));
            return None;
        }
        None => return None,
    };
    if !track_ids.contains(track.as_str()) {
        warnings.push(format!(
            "{ctx} references missing track \"{track}\"; dropped"
        ));
        return None;
    }
    let raw_variants = match req_list(m, "variants", &ctx, warnings) {
        Some(list) => {
            let mut vs = Vec::new();
            let mut i = 0usize;
            list.for_each(|el| {
                match el {
                    ValueOrContainer::Value(LoroValue::String(s)) => vs.push(s.to_string()),
                    other => warnings.push(format!(
                        "{ctx}.variants[{i}] is {}, expected a pattern id string; skipped",
                        describe(&other)
                    )),
                }
                i += 1;
            });
            vs
        }
        None => return None,
    };
    let mut variants: Vec<String> = Vec::new();
    for v in raw_variants {
        if pattern_ids.contains(v.as_str()) {
            variants.push(v);
        } else {
            warnings.push(format!(
                "{ctx}.variants references missing pattern \"{v}\"; skipped"
            ));
        }
    }
    if variants.is_empty() {
        warnings.push(format!("{ctx} has no valid pattern variants; dropped"));
        return None;
    }
    let active = match opt_i64(m, "active", &ctx, warnings) {
        Some(v) if (0..variants.len() as i64).contains(&v) => v as usize,
        Some(v) => {
            warnings.push(format!(
                "{ctx}.active is {v}, outside 0–{}; using 0",
                variants.len() - 1
            ));
            0
        }
        None => 0,
    };
    let keeper = match opt_i64(m, "keeper", &ctx, warnings) {
        Some(v) if (0..variants.len() as i64).contains(&v) => Some(v as usize),
        Some(v) => {
            warnings.push(format!(
                "{ctx}.keeper is {v}, outside 0–{}; using null",
                variants.len() - 1
            ));
            None
        }
        None => None,
    };
    Some(Slot {
        id: key.to_string(),
        track,
        variants,
        active,
        keeper,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DEFAULT_NAME;

    fn garbage_project_doc() -> (ProjectDoc, Project) {
        let raw = LoroDoc::new();
        raw.get_list(ROOT_PROJECT)
            .insert(0, "not a project")
            .expect("write garbage");
        raw.commit();
        let bytes = raw.export(ExportMode::snapshot()).expect("export");
        (
            ProjectDoc::from_snapshot(&bytes).expect("import"),
            Project::default(),
        )
    }

    #[test]
    fn materialize_survives_bad_resynth_model() {
        let doc = ProjectDoc::new();
        doc.commit(Origin::User("t".to_string()), "bad resynth", |root| {
            let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
            let tm = tracks.insert_container(0, LoroMap::new())?;
            tm.insert("id", "t_bad")?;
            tm.insert("name", "Bad Resynth")?;
            tm.insert("color", 0_i64)?;
            tm.insert("role", "lead")?;
            tm.insert("kind", "instrument")?;
            tm.insert("mute", false)?;
            tm.insert("solo", false)?;
            tm.insert_container("clips", LoroList::new())?;
            let im = tm.insert_container("instrument", LoroMap::new())?;
            im.insert("type", "resynth")?;
            im.insert("f0_hz", f64::NAN)?;
            im.insert("root_key", 999_i64)?;
            im.insert("duration_sec", -5.0_f64)?;
            im.insert("brightness", 99.0_f64)?;
            im.insert("decay_stretch", 0.001_f64)?;
            im.insert("attack_audio", "missing_audio_id")?;
            // 80 partials (> RESYNTH_MAX_PARTIALS = 48)
            let big: Vec<LoroValue> = (0..80)
                .map(|i| {
                    let mut m = HashMap::new();
                    m.insert("freq_ratio".to_string(), LoroValue::Double((i + 1) as f64));
                    m.insert("gain".to_string(), LoroValue::Double(50.0));
                    m.insert(
                        "env".to_string(),
                        LoroValue::List(vec![LoroValue::Double(0.5); 40].into()),
                    );
                    LoroValue::Map(m.into())
                })
                .collect();
            im.insert("partials", LoroValue::List(big.into()))?;
            Ok(())
        })
        .unwrap();

        let m = doc.materialize();
        assert!(!m.warnings.is_empty(), "expected warnings on bad resynth");
        let TrackKind::Instrument {
            instrument: Instrument::Resynth { model },
        } = &m.project.tracks[0].kind
        else {
            panic!("expected Instrument::Resynth");
        };
        assert!(model.f0_hz.is_finite() && model.f0_hz >= 20.0);
        assert_eq!(model.root_key, 127);
        assert!(model.duration_sec >= 0.02);
        assert_eq!(model.brightness, RESYNTH_BRIGHTNESS_MAX as f32);
        assert_eq!(model.decay_stretch, RESYNTH_DECAY_MIN as f32);
        assert!(model.attack_audio.is_none());
        assert_eq!(model.partials.len(), RESYNTH_MAX_PARTIALS);
        assert_eq!(model.partials[0].env.len(), RESYNTH_MAX_ENV_POINTS);
        assert_eq!(model.partials[0].gain, RESYNTH_PARTIAL_GAIN_MAX as f32);
    }

    #[test]
    fn materialize_defaults_on_new() {
        let doc = ProjectDoc::new();
        let m = doc.materialize();
        assert_eq!(m.project, Project::default());
        assert!(
            m.warnings.is_empty(),
            "unexpected warnings: {:?}",
            m.warnings
        );
    }

    #[test]
    fn commit_persists_origin_and_message() {
        let doc = ProjectDoc::new();
        let peer = doc.peer_id();

        doc.commit(
            Origin::Agent("bot-1".to_string()),
            "Set tempo to 99",
            |root| root.insert("tempo_bpm", 99.0_f64),
        )
        .expect("commit");

        let doc = ProjectDoc::from_snapshot(&doc.snapshot().expect("export")).expect("round-trip");
        let history = doc.history();

        assert_eq!(history.len(), 2, "history: {history:?}");
        assert_eq!(history[0].message, "New project");
        assert_eq!(history[0].origin, Some(Origin::User(peer.to_string())));
        assert_eq!(history[0].peer, peer);
        assert_eq!(history[1].message, "Set tempo to 99");
        assert_eq!(history[1].origin, Some(Origin::Agent("bot-1".to_string())));
        assert_eq!(history[1].peer, peer);
        assert!(history[0].timestamp > 0);
    }

    #[test]
    fn materialize_clamps_tempo() {
        for (raw, want) in [
            (10.0, TEMPO_MIN),
            (500.0, TEMPO_MAX),
            (f64::INFINITY, TEMPO_MAX),
            (f64::NEG_INFINITY, TEMPO_MIN),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("tempo_bpm", raw)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.tempo_bpm, want, "raw={raw}");
            assert_eq!(m.warnings.len(), 1, "raw={raw}: {:?}", m.warnings);
        }

        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("tempo_bpm", f64::NAN)
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO);
        assert!(!m.warnings.is_empty());
    }

    #[test]
    fn materialize_survives_wrong_types() {
        // tempo_bpm as string / bool / null / map / list
        for (bad, tag) in [
            (LoroValue::String("fast".into()), "string"),
            (LoroValue::Bool(true), "bool"),
            (LoroValue::Null, "null"),
            (LoroValue::List(vec![1.0_f64.into()].into()), "list"),
            (LoroValue::Map(Default::default()), "map"),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("tempo_bpm", bad)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO, "tag={tag}");
            assert_eq!(m.warnings.len(), 1, "tag={tag}: {:?}", m.warnings);
        }

        // tempo_bpm as a container
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert_container("tempo_bpm", LoroMap::new())
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO);
        assert_eq!(m.warnings.len(), 1);

        // name not a string
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("name", 42_i64)
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.name, DEFAULT_NAME);
        assert_eq!(m.warnings.len(), 1);

        // schema_version not a valid u32
        for bad in [
            LoroValue::String("one".into()),
            LoroValue::I64(-1),
            LoroValue::Bool(true),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("schema_version", bad)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.schema_version, SCHEMA_VERSION);
            assert_eq!(m.warnings.len(), 1);
        }

        // "project" itself is not a map
        let (doc, want) = garbage_project_doc();
        let m = doc.materialize();
        assert_eq!(m.project, want);
        assert!(
            m.warnings.iter().any(|w| w.contains(ROOT_PROJECT)),
            "warnings: {:?}",
            m.warnings
        );

        // audio entries: the hash names a file inside the media dir, so
        // anything that is not a canonical blake3 hex is dropped —
        // never sanitized into a path. Path-y names are stripped to a
        // basename; zero sample_rate/channels drop the entry.
        let doc = ProjectDoc::new();
        let root = doc.raw_doc().get_map(ROOT_PROJECT);
        let audio = root.ensure_mergeable_map(K_AUDIO).expect("audio map");
        for (key, hash) in [
            ("a_path", "../../x"),
            ("a_upper", "ABCDEF"),
            ("a_upper64", &"F".repeat(64)),
            ("a_nonhex", &"g".repeat(64)),
            ("a_short", "abc"),
        ] {
            let am = audio.insert_container(key, LoroMap::new()).expect("audio");
            am.insert("id", key).expect("id");
            am.insert("hash", hash).expect("hash");
            am.insert("name", "x.wav").expect("name");
            am.insert("sample_rate", 48000_i64).expect("sample_rate");
            am.insert("channels", 2_i64).expect("channels");
            am.insert("frames", 100_i64).expect("frames");
        }
        // Valid hash but sample_rate/channels 0 → dropped.
        for (key, sr, ch) in [("a_sr0", 0_i64, 2_i64), ("a_ch0", 48000_i64, 0_i64)] {
            let am = audio.insert_container(key, LoroMap::new()).expect("audio");
            am.insert("id", key).expect("id");
            am.insert("hash", "f".repeat(64)).expect("hash");
            am.insert("name", "x.wav").expect("name");
            am.insert("sample_rate", sr).expect("sample_rate");
            am.insert("channels", ch).expect("channels");
            am.insert("frames", 100_i64).expect("frames");
        }
        // A good entry survives; a path-y name strips to a basename.
        let ok = audio
            .insert_container("a_ok", LoroMap::new())
            .expect("audio");
        ok.insert("id", "a_ok").expect("id");
        ok.insert("hash", "e".repeat(64)).expect("hash");
        ok.insert("name", "../evil/dir/loop.wav").expect("name");
        ok.insert("sample_rate", 44100_i64).expect("sample_rate");
        ok.insert("channels", 1_i64).expect("channels");
        ok.insert("frames", 88200_i64).expect("frames");
        let sneaky = audio
            .insert_container("a_dotdot", LoroMap::new())
            .expect("audio");
        sneaky.insert("id", "a_dotdot").expect("id");
        sneaky.insert("hash", "d".repeat(64)).expect("hash");
        sneaky.insert("name", "..").expect("name");
        sneaky
            .insert("sample_rate", 44100_i64)
            .expect("sample_rate");
        sneaky.insert("channels", 1_i64).expect("channels");
        sneaky.insert("frames", 1_i64).expect("frames");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.audio.len(), 2, "audio: {:?}", m.project.audio);
        assert_eq!(m.project.audio["a_ok"].name, "loop.wav");
        assert_eq!(m.project.audio["a_ok"].hash, "e".repeat(64));
        assert_eq!(m.project.audio["a_dotdot"].name, "audio");

        // random bytes fail to load without panic
        assert!(ProjectDoc::from_snapshot(&[0xde, 0xad, 0xbe, 0xef]).is_err());
        assert!(ProjectDoc::from_snapshot(&[]).is_err());
    }

    #[test]
    fn origin_display_and_parse() {
        for (origin, s) in [
            (Origin::User("p1".to_string()), "user:p1"),
            (Origin::Agent("a b".to_string()), "agent:a b"),
        ] {
            assert_eq!(origin.to_string(), s);
            assert_eq!(s.parse::<Origin>(), Ok(origin));
        }
        for bad in ["user", ":x", "system:x", "userx", "agent"] {
            assert!(bad.parse::<Origin>().is_err(), "bad={bad}");
        }
    }

    #[test]
    fn history_passes_through_foreign_messages() {
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("name", "X")
            .expect("write");
        doc.raw_doc()
            .commit_with(CommitOptions::new().commit_msg("plain label"));
        let last = doc.history().last().expect("entry").clone();
        assert_eq!(last.origin, None);
        assert_eq!(last.message, "plain label");
    }

    /// A clip's pattern `offset` is only meaningful inside the loop:
    /// materialize wraps out-of-range values into the active pattern's
    /// length, clamps negatives to 0, and drops nothing.
    #[test]
    fn clip_offset_wraps_into_the_pattern_loop() {
        let doc = ProjectDoc::new();
        let raw = doc.raw_doc();
        let root = raw.get_map(ROOT_PROJECT);
        let tracks = root
            .ensure_mergeable_movable_list(K_TRACKS)
            .expect("tracks");
        let tm = tracks.push_container(LoroMap::new()).expect("track");
        tm.insert("id", "t1").expect("id");
        tm.insert("name", "Drums").expect("name");
        tm.insert("kind", "instrument").expect("kind");
        let im = tm
            .insert_container("instrument", LoroMap::new())
            .expect("instrument");
        im.insert("type", "sampler").expect("type");
        let mode = im.insert_container("mode", LoroMap::new()).expect("mode");
        mode.insert("type", "kit").expect("mode type");
        mode.insert_container("pads", LoroList::new())
            .expect("pads");
        let clips = tm
            .insert_container("clips", LoroList::new())
            .expect("clips");
        for (id, offset) in [("c1", 5000_i64), ("c2", -3_i64)] {
            let cm = clips.push_container(LoroMap::new()).expect("clip");
            cm.insert("type", "pattern_clip").expect("type");
            cm.insert("id", id).expect("id");
            cm.insert("slot", "s1").expect("slot");
            cm.insert("start", 0_i64).expect("start");
            cm.insert("len", 7680_i64).expect("len");
            cm.insert("offset", offset).expect("offset");
            cm.insert("muted", false).expect("muted");
        }
        let pats = root.ensure_mergeable_map(K_PATTERNS).expect("patterns");
        let pm = pats
            .insert_container("p1", LoroMap::new())
            .expect("pattern");
        pm.insert("id", "p1").expect("id");
        pm.insert("name", "Beat").expect("name");
        pm.insert("length_ticks", 3840_i64).expect("len");
        pm.insert("swing", 0.0_f64).expect("swing");
        pm.insert("origin", "manual").expect("origin");
        let slots = root.ensure_mergeable_map(K_SLOTS).expect("slots");
        let sm = slots.insert_container("s1", LoroMap::new()).expect("slot");
        sm.insert("id", "s1").expect("id");
        sm.insert("track", "t1").expect("track");
        let vs = sm
            .insert_container("variants", LoroList::new())
            .expect("variants");
        vs.push("p1").expect("variant");
        sm.insert("active", 0_i64).expect("active");
        raw.commit();

        let m = doc.materialize();
        let clips = &m.project.tracks[0].clips;
        assert_eq!(clips.len(), 2, "clips: {:?}", m.project.tracks[0].clips);
        let Clip::PatternClip { offset: o1, .. } = &clips[0] else {
            panic!("expected pattern clips")
        };
        let Clip::PatternClip { offset: o2, .. } = &clips[1] else {
            panic!("expected pattern clips")
        };
        assert_eq!(*o1, 5000 % 3840, "offset wraps into the 3840-tick loop");
        assert_eq!(*o2, 0, "negative offset clamps to 0");
        assert_eq!(m.warnings.len(), 2, "warnings: {:?}", m.warnings);
    }
}
