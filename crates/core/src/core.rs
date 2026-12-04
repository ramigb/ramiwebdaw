//! [`Core`]: owns the [`ProjectDoc`] and dispatches [`Command`]/[`Query`].
//!
//! `Core` is the single entry point the UI, the websocket server, and the
//! MCP tools call. It validates every command against the materialized
//! model *before* writing (a failed command writes nothing), tags every
//! commit with an [`Origin`] and a human label, manages Loro undo/redo with
//! `begin_tx`/`end_tx` grouping, and saves/loads projects as a directory
//! containing `project.loro`.
//!
//! Error contract: every [`CoreError`] message tells an LLM what was wrong
//! and the valid options or an example call.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use loro::{
    CommitOptions, Container, ContainerTrait, LoroDoc, LoroError, LoroList, LoroMap,
    LoroMovableList, LoroResult, LoroValue, UndoManager, ValueOrContainer,
};
use serde::Serialize;
use serde_json::{json, Value};

use crate::capture::{self, BeatHit, BeatLabel, HumNote};
use crate::command::{
    AutoSliceMethod, Command, NewNote, NoteGestures, NoteUpdate, PartialGainEdit,
    PreviewParamTarget, Query, SecRange, TickRange,
};
use crate::conflict::{self, Conflict};
use crate::dice;
use crate::doc::{
    insert_forcing_op, key_value, DocError, Materialized, Moment, Origin, ProjectDoc, RemoteEdit,
    CHAT_ORIGIN_PREFIX, K_AUDIO, K_AUTOMATION, K_CHAT, K_ENERGY, K_KEY, K_LOOP_REGION, K_MASTER,
    K_METRONOME, K_PATTERNS, K_RETURNS, K_SECTIONS, K_SLOTS, K_STRIP, K_TRACKS,
    MERGE_ORIGIN_PREFIX, TRANSPORT_ORIGIN_PREFIX,
};
use crate::effects::{
    automation_target_range, default_effect, effect_params, sidechain_edges, sidechain_path,
};
use crate::gm::{
    gm_program_preset_id, gm_program_role, parse_gm_program_preset_id, GM_PERCUSSION,
    GM_PERCUSSION_PRESET_ID, GM_PROGRAM_NAMES,
};
use crate::media;
use crate::model::{
    mean_energy, slicer_max_markers, AudioFile, AutomationLane, AutomationPoint, AutomationTarget,
    ChatRole, Clip, Effect, EffectKind, EnergyPoint, Instrument, Note, Pad, PadMode, Pattern,
    PatternOrigin, Performance, PluginRef, PluginSlot, Project, ResynthModel, ResynthMorphTarget,
    ResynthPartial, ReturnBus, SamplerMode, Slot, Strip, Take, Track, TrackKind, TrackRole,
    AUTOMATION_LANES_MAX, AUTOMATION_POINTS_MAX, BAR_TICKS, CHAT_CHIP_MAX_CHARS, CHAT_MAX_CHIPS,
    CHAT_TEXT_MAX_CHARS, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, DEFAULT_PATTERN_LEN, DEFAULT_VELOCITY,
    ENERGY_POINTS_MAX, FADE_CURVES, MELODIC_ROOT_DEFAULT, NAME_MAX_CHARS, PAD_ATTACK_MAX_MS,
    PAD_CHOKE_MAX, PAD_DECAY_MAX_MS, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB, PAD_PAN_MAX, PAD_PAN_MIN,
    PAD_PITCH_MAX, PAD_PITCH_MIN, PAD_RELEASE_DEFAULT_MS, PAD_RELEASE_MAX_MS, PATTERN_LEN_MAX,
    PATTERN_LEN_MIN, PATTERN_LEN_STEP, PPQ, RESYNTH_ATTACK_MAX_MS, RESYNTH_BRIGHTNESS_MAX,
    RESYNTH_BRIGHTNESS_MIN, RESYNTH_DECAY_MAX, RESYNTH_DECAY_MIN, RESYNTH_PARTIAL_GAIN_MAX,
    SEND_MAX_DB, SEND_MIN_DB, SLICER_EDGE_MS, SLICER_MAX_MARKERS, SLICER_ROOT_DEFAULT, STEP_TICKS,
    STRIP_FX_MAX, STRIP_PAN_MAX, STRIP_PAN_MIN, STRIP_VOLUME_MAX_DB, STRIP_VOLUME_MIN_DB,
    TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};
use crate::params::{synth_param, ParamDesc, ParamKind, SYNTH_PARAMS};
use crate::taste::{self, TasteStore, TASTE_NOTES_MAX, TASTE_NOTE_MAX_CHARS};
use crate::theory;

/// File name of the Loro snapshot inside a project directory.
const PROJECT_FILE: &str = "project.loro";

/// Directory inside a project directory holding one
/// `<branch id>.loro` snapshot per branch (architecture §3.2).
const BRANCHES_DIR: &str = "branches";

/// Branch metadata file inside a project directory:
/// `{"current","branches":[{id,name,base}]}`.
const BRANCHES_FILE: &str = "branches.json";

/// Maximum `create_branch` name length in characters.
const BRANCH_NAME_MAX_CHARS: usize = 64;

/// The id of the initial branch every project starts on.
const MAIN_BRANCH: &str = "main";

/// Maximum entries `list_history` will return in one call.
const HISTORY_MAX_LIMIT: u32 = 1000;
/// Default `list_history` limit.
const HISTORY_DEFAULT_LIMIT: u32 = 50;

/// Maximum labels `undo_history` returns per stack.
const UNDO_HISTORY_MAX_LIMIT: u32 = 200;
/// Default `undo_history` limit.
const UNDO_HISTORY_DEFAULT_LIMIT: u32 = 20;

/// Default `scale_notes` range lower bound (MIDI note).
const SCALE_NOTES_DEFAULT_LOW: u64 = 36;
/// Default `scale_notes` range upper bound (MIDI note).
const SCALE_NOTES_DEFAULT_HIGH: u64 = 84;
/// Maximum `scale_notes` range span in semitones.
const SCALE_NOTES_MAX_SPAN: u64 = 48;

/// Lowest `chord_notes` octave (places the chord root at
/// `12*(octave+1)+pc`; −1 is the lowest MIDI octave).
const CHORD_OCTAVE_MIN: i64 = -1;
/// Highest `chord_notes` octave.
const CHORD_OCTAVE_MAX: i64 = 9;
/// Default `chord_notes` octave.
const CHORD_OCTAVE_DEFAULT: i64 = 3;

/// Maximum messages `get_chat` returns in one call.
const CHAT_HISTORY_MAX_LIMIT: u32 = 1000;
/// Default `get_chat` limit.
const CHAT_HISTORY_DEFAULT_LIMIT: u32 = 200;

/// Serialized-size cap for the default (non-`full`) `get_context` —
/// small enough to inject every agent turn (~2k tokens).
const CONTEXT_MAX_CHARS: usize = 8000;

/// The view names `show` accepts; `"playlist"` is the home view a
/// fresh project opens on.
const VIEW_NAMES: &[&str] = &["playlist", "steps", "piano", "mixer"];

/// Maximum `audio_peaks` buckets — also the size of the cached peak
/// table every blob gets decoded into once (a smaller `buckets`
/// request is derived from it by merging adjacent table entries).
const PEAKS_MAX_BUCKETS: usize = 4096;

/// Every feature name `analyze_audio`/`render_and_analyze` accept — an
/// unknown one errors `invalid_args` citing this whole list.
pub const ANALYZE_FEATURES: &[&str] = &[
    "peak_db", "rms_db", "lufs", "silences", "onsets", "bpm", "bands", "pitch", "key", "duration",
];

/// The feature set an empty/omitted `features` arg runs.
const ANALYZE_DEFAULT_FEATURES: &[&str] = &["peak_db", "rms_db", "lufs", "duration"];

/// The lowest level `get_meters` reports per channel, in dBFS: silence
/// and anything at/below it reads this floor — JSON has no −inf.
pub const METER_FLOOR_DB: f64 = -96.0;

/// Linear peak → the dBFS `get_meters` reports: silence, sub-floor and
/// non-finite all read the floor.
fn meter_peak_db(lin: f32) -> f64 {
    if lin.is_finite() && lin > 0.0 {
        (20.0 * f64::from(lin).log10()).max(METER_FLOOR_DB)
    } else {
        METER_FLOOR_DB
    }
}

/// Max `silences` entries an analyze query returns (`silences_truncated`
/// flags the rest).
const SILENCES_CAP: usize = 200;
/// Max `onsets` entries an analyze query returns (`onsets_truncated`
/// flags the rest).
const ONSETS_CAP: usize = 500;

/// What [`Core::validate_split_stems`] resolved: the source file, the
/// audio id the stems derive from, the model-order stem list, an
/// optional `[start, end)` window in seconds into the file, and the
/// tick where the stem clips start (`None`: the source's first clip
/// start, as for a whole-file split).
#[derive(Debug, Clone, PartialEq)]
pub struct StemSplit {
    pub path: PathBuf,
    pub audio: String,
    pub stems: Vec<String>,
    pub file_range: Option<(f64, f64)>,
    pub at: Option<u64>,
}

/// Resolved audio source + optional time window for single-note resynthesis
/// and synth matching.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioRegion {
    pub path: PathBuf,
    pub audio_id: String,
    pub name: String,
    pub file_range: Option<(f64, f64)>,
    pub at: Option<u64>,
}

/// How [`Core::land_transcription`] lands notes:
/// [`Core::validate_transcribe_audio`] builds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranscribeOpts {
    /// Snap into the project key.
    pub key_snap: bool,
    /// Quantize grid in ticks; 0 = off.
    pub grid: u64,
    /// Inclusive MIDI range kept.
    pub min_key: u8,
    pub max_key: u8,
    /// Where a new pattern clip starts when the track has none.
    pub at: u64,
}

/// Options `analyze_audio`/`render_and_analyze` share — how the
/// silence and onset detectors behave. Defaults match the doc comments
/// on both queries; [`analyze_features`] validates the ranges so both
/// call paths fail identically.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnalyzeOpts {
    /// Silence threshold in dBFS — audio below it counts as silent
    /// (`DB_FLOOR`..=0; default −50).
    pub threshold_db: f64,
    /// Shortest silence reported, in ms (1–600000; default 200).
    pub min_silence_ms: f64,
    /// Onset sensitivity 0..1 — higher catches fainter hits (default
    /// 0.5, like [`rdaw_analysis::onsets`]' own examples).
    pub sensitivity: f64,
}

impl Default for AnalyzeOpts {
    fn default() -> Self {
        Self {
            threshold_db: -50.0,
            min_silence_ms: 200.0,
            sensitivity: 0.5,
        }
    }
}

impl AnalyzeOpts {
    /// The defaults overridden by whichever query args are set — both
    /// `analyze_audio` and `render_and_analyze` resolve their `Option`
    /// args this exact way.
    pub fn resolve(
        threshold_db: Option<f64>,
        min_silence_ms: Option<f64>,
        sensitivity: Option<f64>,
    ) -> Self {
        let mut opts = Self::default();
        if let Some(v) = threshold_db {
            opts.threshold_db = v;
        }
        if let Some(v) = min_silence_ms {
            opts.min_silence_ms = v;
        }
        if let Some(v) = sensitivity {
            opts.sensitivity = v;
        }
        opts
    }
}

/// Default `normalize_clips` target peak in dBFS — the product's
/// "normalize" lands one dB below full scale (product §6.3).
const NORMALIZE_TARGET_DB: f64 = -1.0;
/// Lowest `normalize_clips` target in dBFS.
const NORMALIZE_TARGET_MIN_DB: f64 = -60.0;

/// Default `strip_silence` threshold in dBFS.
const STRIP_THRESHOLD_DB: f64 = -50.0;
/// Default `strip_silence` minimum silence length in ms.
const STRIP_MIN_SILENCE_MS: f64 = 200.0;
/// Default `strip_silence` padding kept around each kept span in ms.
const STRIP_PAD_MS: f64 = 10.0;
/// Default `strip_silence` fade length in ms — also the minimum,
/// because a shorter cut clicks.
const STRIP_FADE_MS: f64 = 5.0;

/// The stems `split_stems` can keep, in HT-Demucs model order — a
/// requested subset is normalized to this order
/// ([`Core::validate_split_stems`]) and each lands as a
/// `derived_from` kind `"stem:<name>"` ([`Core::add_stem_tracks`]).
pub const STEM_NAMES: [&str; 4] = ["drums", "bass", "other", "vocals"];
/// The focused view of a fresh [`ViewState`].
const DEFAULT_VIEW: &str = "playlist";

/// The `hint` `play`/`get_transport` add while [`Core::audible`] is
/// false — the host opened no real audio device (silent output), so an
/// agent calling `play` there hears nothing; the fix is the offline
/// render path.
const NOT_AUDIBLE_HINT: &str = "No audio output device is open (silent output), so nothing is heard here. To hear-check the song, call render_and_analyze (loudness, peaks, per-band energy) or export the mix.";

/// One installed plugin, as `list_plugins` reports it. No path: where
/// a plugin lives is the host's business.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct PluginInfo {
    /// VST3 class id, 32 uppercase hex characters.
    pub uid: String,
    /// Display name.
    pub name: String,
    /// Maker.
    pub vendor: String,
    /// Instrument (plays notes) or effect.
    pub instrument: bool,
}

impl PluginInfo {
    fn plugin_ref(&self) -> PluginRef {
        PluginRef {
            uid: self.uid.clone(),
            name: self.name.clone(),
            state: None,
        }
    }
}

/// The slot `id` names, or an error listing the project's plugin ids.
fn find_plugin<'a>(project: &'a Project, id: &str) -> Result<PluginSlot<'a>, CoreError> {
    let slots = project.plugins();
    slots.iter().find(|s| s.id == id).copied().ok_or_else(|| {
        let ids: Vec<String> = slots
            .iter()
            .map(|s| format!("{} ({})", s.id, s.plugin.name))
            .collect();
        invalid_args(format!(
            "no plugin at \"{id}\". Pass an effect id, or a track id for an instrument. Plugins in this project: {}",
            if ids.is_empty() { "none — add one with add_plugin_effect or set_plugin_instrument".to_string() } else { ids.join(", ") }
        ))
    })
}

fn plugin_host_required(tool: &str) -> CoreError {
    CoreError::new(
        "engine_required",
        format!("{tool} needs the plugin host — run it in the app or rdaw-headless"),
    )
}

/// Successful result of [`Core::dispatch`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DispatchOk {
    /// Command-specific payload, e.g. `{"undone":true}` or `{"path":"..."}`.
    pub value: Value,
    /// Whether the materialized project may differ from before the call
    /// (UI mirror should re-read it). False for reads, save, and tx framing.
    pub changed: bool,
}

/// One stem track [`Core::add_stem_tracks`] landed — the shape a
/// finished `split_stems` job reports under
/// `job_status` → `result.tracks[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StemTrack {
    /// Stem name: `"drums"`, `"bass"`, `"other"` or `"vocals"`.
    pub stem: String,
    /// The new audio track's id (`project.tracks[].id`).
    pub track_id: String,
    /// The stem file's `project.audio` id.
    pub audio_id: String,
    /// The one audio clip on the new track.
    pub clip_id: String,
}

/// Largest `record_bars` `hum_to_notes`/`beatbox_to_pattern` accept.
pub const CAPTURE_RECORD_BARS_MAX: u32 = 16;

/// The source [`Core::validate_hum_to_notes`] /
/// [`Core::validate_beatbox_to_pattern`] resolved: either the imported
/// file to transcribe or how many bars the host records from the
/// input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureSource {
    /// Transcribe this imported audio file — the blob's on-disk path
    /// on this machine.
    Audio(PathBuf),
    /// Record this many bars (1–[`CAPTURE_RECORD_BARS_MAX`]) from the
    /// input at the project tempo.
    RecordBars(u32),
}

/// A dispatch/query failure. `message` always explains what was wrong and
/// the valid options so an LLM can fix the call without guessing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoreError {
    /// Stable machine-readable code, e.g. `"invalid_args"`, `"tx_open"`,
    /// `"no_tx"`, `"no_project_path"`, `"io"`, `"invalid_snapshot"`, `"loro"`.
    pub code: String,
    /// Human/LLM-readable explanation + how to fix the call.
    pub message: String,
}

impl CoreError {
    /// Builds an error with a stable `code` and an LLM-facing `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CoreError {}

impl From<DocError> for CoreError {
    fn from(e: DocError) -> Self {
        CoreError::new("loro", format!("document error: {e}"))
    }
}

fn invalid_args(message: impl Into<String>) -> CoreError {
    CoreError::new("invalid_args", message)
}

/// The `set_key`/`scale_notes` invalid-root error: lists every valid
/// root and shows a correct call.
fn unknown_root_err(got: &str) -> CoreError {
    invalid_args(format!(
        "unknown root \"{got}\". Valid roots: {} (flats like Db, Eb, Gb, Ab, Bb also accepted — stored as sharps). Example: {{\"root\":\"A\",\"scale\":\"minor\"}}",
        theory::ROOT_NAMES.join(", ")
    ))
}

/// The `set_key`/`scale_notes` invalid-scale error: lists every valid
/// scale id and shows a correct call.
fn unknown_scale_err(got: &str) -> CoreError {
    invalid_args(format!(
        "unknown scale \"{got}\". Valid scales: {}. Example: {{\"root\":\"A\",\"scale\":\"minor\"}}",
        theory::scale_names()
    ))
}

/// A running recording, as `start_recording` stores it in
/// [`TransportState`]: the playhead tick it began on and every audio
/// track armed at that moment. The engine recorder and the host's
/// `land_recording` call read it back through `get_transport` →
/// `recording` or [`Core::transport`]; `stop_recording` clears it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordingState {
    /// Playhead tick the recording started at (PPQ 960).
    pub start_tick: u64,
    /// Ids of the audio tracks armed when recording started.
    pub tracks: Vec<String>,
}

/// Runtime transport state: held in [`Core`] only — never written to the
/// Loro doc, so it is not saved, not synced to peers, and not undoable.
/// The audio engine reads it once transport wiring lands (M1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportState {
    /// Whether playback is running.
    pub playing: bool,
    /// Playhead position in ticks (PPQ 960).
    pub playhead_ticks: u64,
    /// Timeline tick a queued quantized alternative switch lands on —
    /// engine-published like `playhead_ticks` (the audio thread posts
    /// it once per rendered block, so it can lag one block), `None`
    /// when no switch is pending. Always `None` without an attached
    /// engine.
    pub pending_switch_ticks: Option<u64>,
    /// The running recording, if any — set by `start_recording`,
    /// cleared by `stop_recording`. Core-owned: the engine never
    /// reports it, so [`Core::set_transport`] leaves it untouched.
    pub recording: Option<RecordingState>,
}

/// Runtime view state — which view is focused, the pattern or track it
/// shows, the visible tick range, and the current selection. Held in
/// [`Core`] only (like [`TransportState`]): never written to the Loro
/// doc, so it is not saved, not synced to peers, and not undoable.
/// `show`/`select` change it; `get_context` reports it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewState {
    /// Focused view: `"playlist"` (default), `"steps"`, `"piano"` or
    /// `"mixer"`.
    pub view: String,
    /// The pattern or track id the view shows, if any.
    pub target: Option<String>,
    /// The visible tick range `{start,end}` (`end` > `start`), if set.
    pub range: Option<TickRange>,
    /// The selected entity ids (set by `select`).
    pub selection: Vec<String>,
}

impl Default for ViewState {
    /// A fresh project opens on the playlist home view, nothing
    /// targeted or selected.
    fn default() -> Self {
        Self {
            view: DEFAULT_VIEW.to_string(),
            target: None,
            range: None,
            selection: Vec::new(),
        }
    }
}

/// An audio output device as reported by the host (cpal/Tauri), injected
/// via [`Core::set_audio_devices`]. `list_audio_devices` returns exactly
/// this list; `set_audio_device` validates ids against it. The same
/// shape describes input devices via [`Core::set_input_devices`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioDeviceInfo {
    /// Stable device id — the value `set_audio_device` accepts.
    pub id: String,
    /// Human-readable device name.
    pub name: String,
    /// Whether this is the host's system default output.
    pub is_default: bool,
}

/// The sample rates `set_audio_config` accepts, in Hz.
pub const VALID_SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 96_000];
/// The buffer sizes `set_audio_config` accepts, in frames.
pub const VALID_BUFFER_SIZES: [u32; 6] = [64, 128, 256, 512, 1024, 2048];
/// Default engine sample rate until `set_audio_config` (or persisted
/// app settings) says otherwise — the preferred device rate
/// (docs/architecture.md §4).
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Default output buffer size in frames until `set_audio_config` (or
/// persisted app settings) says otherwise.
pub const DEFAULT_BUFFER_SIZE: u32 = 256;

/// The character cap `set_display_name` enforces — counted in Unicode
/// scalar values (`chars().count()`), not bytes. The same limit
/// `rdaw_net::MAX_PRESENCE_NAME` sanitizes to on the presence wire.
pub const MAX_DISPLAY_NAME_CHARS: usize = 32;

/// What a validated `preview_sample` target resolves to — the audio
/// the host decodes and queues on the engine's preview voice. Core
/// proves it is safe to touch: kit names are checked against the
/// starter kit and file paths must canonicalize to a `.wav` file
/// under a library folder, so a host never reads an arbitrary path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewSource {
    /// A bundled starter-kit sample: the name after `kit:`.
    Kit(String),
    /// A `.wav` file whose canonical path lives under a library
    /// folder.
    Wav(PathBuf),
}

/// What an `audition_note {track, key}` call resolves to — the
/// payload a host turns into the engine's preview voice after the
/// command validates. See [`Core::audition_target`].
#[derive(Debug, Clone, PartialEq)]
pub enum AuditionTarget {
    /// The kit pad mapped to `key` — the host plays its sample with
    /// the pad's own gain/pan/pitch/trim/ADSR params.
    Pad(Pad),
    /// A non-kit instrument track's instrument — synth, melodic
    /// sampler or slicer — cloned with its current params; the host
    /// renders one note at `key` through the same voice/compile code
    /// playback uses.
    Instrument(Instrument),
}

/// One named branch of the project (architecture §3.2): a forked
/// document plus the fork point. `doc` is `None` for the CURRENT
/// branch — its live document is [`Core::doc`]; `switch_branch` moves
/// the outgoing live doc into its entry and the target's out.
#[derive(Debug)]
struct Branch {
    /// Display name, 1–[`BRANCH_NAME_MAX_CHARS`] chars, unique.
    name: String,
    /// The branch's document, or `None` while it is the live one.
    doc: Option<ProjectDoc>,
    /// `"<counter>@<peer>"` frontier ids (`list_history` style) the
    /// branch forked at — informational; the merge base a future
    /// semantic-conflict pass diffs from.
    base: Vec<String>,
}

/// An open `begin_tx`…`end_tx` group: the `begin_tx` label plus the
/// [`Origin`] that opened it. While set, only the owner may run
/// doc-writing commands (see [`Core::dispatch`]) — anything else is
/// refused with `tx_open` so one turn stays exactly one undo step and
/// a foreign edit is never swallowed into it.
#[derive(Debug)]
struct OpenTx {
    /// The `begin_tx` label — what `get_context` reports as
    /// `open_tx_label` and `end_tx` pushes onto `undo_labels`.
    label: String,
    /// The origin that opened the group. Equality is the whole
    /// `Origin`: `User(p)` and `Agent(p)` are different owners.
    owner: Origin,
}

impl OpenTx {
    /// `"user"` or `"agent"` — `get_context`'s `open_tx_owner` and the
    /// owner kind in `tx_open` messages. Never a peer id.
    fn owner_kind(&self) -> &'static str {
        match self.owner {
            Origin::User(_) => "user",
            Origin::Agent(_) => "agent",
        }
    }

    /// The `tx_open` error for a doc-writing `cmd` from a different
    /// origin: names the label and owner kind (never a peer id) and
    /// says how to proceed — a blocked user gets a human-readable
    /// "the agent is editing", an agent an LLM-readable retry hint.
    fn refused(&self, cmd: &str, caller: &Origin) -> CoreError {
        let message = match (caller, &self.owner) {
            (Origin::User(_), Origin::Agent(_)) => format!(
                "The agent is editing (\"{}\"). Wait for it to finish, or stop it, then try again.",
                self.label
            ),
            _ => format!(
                "\"{}\" (opened by {}) is still open, so {cmd} can't run yet: wait until its end_tx, or retry after it finishes.",
                self.label,
                self.owner_kind()
            ),
        };
        CoreError::new("tx_open", message)
    }
}

/// The command/query processor: one [`ProjectDoc`], one [`UndoManager`]
/// bound to the local peer, the on-disk project directory, the open
/// transaction (if any), and runtime state that lives outside the
/// doc (transport, audio device selection and the host's device list).
#[derive(Debug)]
pub struct Core {
    doc: ProjectDoc,
    undo: UndoManager,
    /// Every branch by id (the current one's `doc` is `None` — it IS
    /// `self.doc`). Always at least `main`.
    branches: BTreeMap<String, Branch>,
    /// The live branch id — a key of [`Core::branches`].
    current_branch: String,
    project_dir: Option<PathBuf>,
    /// Where imported audio blobs live: `<project_dir>/audio` once the
    /// project is saved; a per-doc temp dir until then. Created lazily
    /// on the first `import_audio` / `save_project` copy.
    // shortcut: temp media dirs are never cleaned up; add cleanup on exit if they pile up
    media_dir: PathBuf,
    /// The open `begin_tx`…`end_tx` group (label + owning origin), if
    /// any. See [`OpenTx`].
    open_tx: Option<OpenTx>,
    /// Monotone counter feeding [`Core::next_id`]; combined with the doc's
    /// peer id it makes every generated entity id unique across peers.
    id_counter: u64,
    /// Playing flag + playhead; runtime only, never in the doc.
    transport: TransportState,
    /// Where the last `play`/`start_recording` began; `stop` returns
    /// the playhead here. Runtime only, never in the doc.
    play_start_ticks: u64,
    /// Latest per-strip linear peaks `(L, R)` the host pulled from the
    /// engine's meter tap — positional: index `i` is the strip in mixer
    /// bus order (tracks in project order, then returns, then master).
    /// Runtime only, never in the doc (like [`Self::transport`]).
    meters: Vec<(f32, f32)>,
    /// Focused view + target/range/selection; runtime only, never in
    /// the doc — `show`/`select` mutate it without commits.
    view: ViewState,
    /// Selected audio output device id (`None` = system default);
    /// runtime only, never in the doc.
    audio_device: Option<String>,
    /// Device list injected by the host via [`Core::set_audio_devices`].
    audio_devices: Vec<AudioDeviceInfo>,
    /// Selected input device id (`set_input_device`; `None` = system
    /// default input). Runtime only, never in the doc.
    input_device: Option<String>,
    /// Input device list injected by the host via
    /// [`Core::set_input_devices`]; `set_input_device` validates ids
    /// against it.
    input_devices: Vec<AudioDeviceInfo>,
    /// Configured engine sample rate in Hz (`set_audio_config`;
    /// `VALID_SAMPLE_RATES` member, `DEFAULT_SAMPLE_RATE` at first).
    /// Runtime only, never in the doc.
    audio_sample_rate: u32,
    /// Configured output buffer size in frames (`set_audio_config`;
    /// `VALID_BUFFER_SIZES` member, `DEFAULT_BUFFER_SIZE` at first).
    /// Runtime only, never in the doc.
    audio_buffer_size: u32,
    /// The audio host's name — "WASAPI", "ALSA", … — injected by the
    /// host via [`Core::set_audio_host`]; "none" until then (headless /
    /// no live audio). Runtime only, never in the doc.
    audio_host: String,
    /// Whether the host's current output is a real audio device —
    /// injected via [`Core::set_audible`] (default false = silent
    /// output, nothing heard). Runtime only, never in the doc;
    /// `play`/`get_transport` report it as `audible`.
    audible: bool,
    /// Input-latency compensation in ms (`set_latency_offset` /
    /// `run_latency_calibration`); runtime only, never in the doc.
    /// The host skips this much captured audio when a take lands.
    latency_offset_ms: f64,
    /// The user's display name (`set_display_name`); runtime only,
    /// never in the doc — the host puts it on the presence it
    /// broadcasts so peers can label this node's edits "Sam" /
    /// "Sam's agent".
    display_name: Option<String>,
    /// Local sample library folders (canonical paths); runtime only,
    /// never in the doc.
    library_folders: Vec<String>,
    /// Plugins installed on this machine — host-injected, never in the doc.
    plugins: Vec<PluginInfo>,
    /// Labels mirroring the `UndoManager`'s undo stack, newest last —
    /// what `undo_history` reports. Pushed by [`Core::commit`] (the
    /// command's history message) or by `end_tx` (the `begin_tx` label),
    /// moved to `redo_labels` by `undo` and back by `redo`.
    undo_labels: Vec<String>,
    /// Same for the redo stack: labels of steps `undo` consumed. Any
    /// new recorded commit clears it, like the `UndoManager`'s redo
    /// stack.
    redo_labels: Vec<String>,
    /// `UndoManager` undo-item count at `begin_tx`: `end_tx` pushes the
    /// tx label once per item the tx actually recorded (0 for an
    /// empty/failed tx, 1 normally — more only if a remote import split
    /// the group).
    tx_undo_start: usize,
    /// `audio_peaks` cache: `AudioFile::hash` → the blob's fixed
    /// [`PEAKS_MAX_BUCKETS`]-bucket `[min,max]` table, decoded once per
    /// file. Memory only (decoded waveforms are cheap to rebuild) and
    /// never in the doc — `RefCell` because `query` takes `&self`.
    peaks_cache: RefCell<HashMap<String, Vec<(f32, f32)>>>,
    /// The most recent `set_active_alternative` request as
    /// `(slot_id, quantize)` — runtime only, never in the doc: the doc
    /// already carries the new `active` index; this is the intent the
    /// engine bridge reads to schedule the quantized switch (C-126).
    last_switch: Option<(String, String)>,
    /// Active history preview: `(moment_id, project materialized at
    /// that moment)`. Runtime only — never in the doc, never synced.
    /// Set by `preview_moment`, cleared by `preview_moment(null)`,
    /// `restore_moment`, and any command that lands ops on the live
    /// doc (the UI is read-only while previewing). The engine bridge
    /// compiles this project instead of the live one while it is set.
    preview: Option<(String, Project)>,
    /// The moment id whose snapshot the attached engine was last sent
    /// (`Some(id)` = that moment, `Some(None)` = the live project) —
    /// synced in by the host via [`Core::set_engine_previewing`] like
    /// [`Self::transport`]. Outer `None` = no engine has reported, so
    /// `get_transport` falls back to [`Self::preview`]'s id. Runtime
    /// only, never in the doc.
    engine_previewing: Option<Option<String>>,
    /// Warnings collected while loading (`open_project` skipping a
    /// corrupt branch file, …) — runtime only, surfaced through
    /// `get_context`'s `warnings` alongside materialize's.
    load_warnings: Vec<String>,
    /// Open semantic conflicts the last `merge_branch` reported —
    /// runtime only, NEVER in the doc: not saved, not synced, not
    /// undoable state. `resolve_conflict` consumes them; any real
    /// branch switch, `new_project` and `open_project` clears them
    /// (the last two via [`Core::wrap`]).
    conflicts: Vec<Conflict>,
    /// Monotone counter feeding the `"cf<n>"` conflict ids.
    conflict_seq: u64,
    /// The taste memory (learned preference profiles; architecture
    /// §3.5 "Taste profile"). App data, NOT project data: it survives
    /// `new_project`/`open_project` (both restore it after the
    /// `*self = …` reset) and lives in the app data dir once the host
    /// points [`Core::set_taste_dir`] at it. In-memory until then.
    taste: TasteStore,
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// A fresh `Core` holding the product's default project: Untitled at
    /// 90 BPM, one "Drums" instrument track with the starter kit's 8 core
    /// pads (8 step-sequencer rows), one empty 16-step (1-bar) pattern
    /// and a pattern clip at bar 1 — the user can click steps and press
    /// Space right away.
    pub fn new() -> Self {
        let mut core = Self::wrap(ProjectDoc::new(), None);
        core.seed_default_project();
        core
    }

    /// A fresh `Core` on a bare project (Untitled, 90 BPM, no tracks,
    /// patterns or clips). For tests and tools that need an empty
    /// canvas — the app entry points use [`Core::new`], which builds
    /// the product's default project.
    pub fn new_empty() -> Self {
        Self::wrap(ProjectDoc::new(), None)
    }

    /// Replaces the whole document + undo manager (new/open project).
    /// Runtime state (transport, audio device) resets too: it is never
    /// part of the doc, so a fresh project always starts stopped at 0.
    fn wrap(doc: ProjectDoc, project_dir: Option<PathBuf>) -> Self {
        let undo = Self::undo_manager(doc.raw_doc());
        let media_dir = match &project_dir {
            Some(dir) => dir.join("audio"),
            // An unsaved project gets a per-doc temp dir, created
            // lazily on the first `import_audio`.
            None => std::env::temp_dir().join(format!("rdaw-media-{}", base36(doc.peer_id()))),
        };
        Core {
            doc,
            undo,
            branches: BTreeMap::from([(
                MAIN_BRANCH.to_string(),
                Branch {
                    name: MAIN_BRANCH.to_string(),
                    doc: None,
                    base: Vec::new(),
                },
            )]),
            current_branch: MAIN_BRANCH.to_string(),
            project_dir,
            media_dir,
            open_tx: None,
            id_counter: 0,
            transport: TransportState::default(),
            play_start_ticks: 0,
            meters: Vec::new(),
            view: ViewState::default(),
            audio_device: None,
            audio_devices: Vec::new(),
            input_device: None,
            input_devices: Vec::new(),
            audio_sample_rate: DEFAULT_SAMPLE_RATE,
            audio_buffer_size: DEFAULT_BUFFER_SIZE,
            audio_host: "none".to_string(),
            audible: false,
            latency_offset_ms: 0.0,
            display_name: None,
            library_folders: Vec::new(),
            plugins: Vec::new(),
            undo_labels: Vec::new(),
            redo_labels: Vec::new(),
            tx_undo_start: 0,
            peaks_cache: RefCell::new(HashMap::new()),
            last_switch: None,
            preview: None,
            engine_previewing: None,
            load_warnings: Vec::new(),
            conflicts: Vec::new(),
            conflict_seq: 0,
            // Fresh cores start in-memory; `new_project`/`open_project`
            // carry the caller's store over the `*self =` reset.
            taste: TasteStore::in_memory(),
        }
    }

    /// The [`UndoManager`] every `Core` binds: one command = one undo
    /// step (grouping happens only via `begin_tx`), and transport
    /// commands (`set_loop`/`set_metronome`), `add_chat_message` and
    /// `merge_branch`'s record commit never enter the stack — they
    /// commit under `TRANSPORT_ORIGIN_PREFIX`/`CHAT_ORIGIN_PREFIX`/
    /// `MERGE_ORIGIN_PREFIX`.
    fn undo_manager(doc: &LoroDoc) -> UndoManager {
        let mut undo = UndoManager::new(doc);
        undo.set_merge_interval(0);
        undo.add_exclude_origin_prefix(TRANSPORT_ORIGIN_PREFIX);
        undo.add_exclude_origin_prefix(CHAT_ORIGIN_PREFIX);
        undo.add_exclude_origin_prefix(MERGE_ORIGIN_PREFIX);
        undo
    }

    /// Writes the product's default project through the same internal
    /// fns the commands use (no separate doc-writing path): a "Drums"
    /// kit track on [`DEFAULT_PADS`], a one-bar pattern with its slot,
    /// a pattern clip at tick 0 — and, inside the track commit, the
    /// stock "Reverb"/"Delay" returns and the master strip with its
    /// −0.3 dBFS limiter (docs/product.md §6.6). Then a fresh undo
    /// manager binds —
    /// Loro only records changes a bound manager observes, so the
    /// defaults are the project's first, non-undoable state and Ctrl+Z
    /// right after launch is a no-op.
    fn seed_default_project(&mut self) {
        let origin = Origin::User(self.doc.peer_id().to_string());
        // A fresh doc + valid args: these calls cannot fail in practice;
        // a failure would be a bug in the command internals, not bad input.
        let track = self
            .add_track_with_pads(
                "instrument",
                Some("starter_kit"),
                Some("Drums"),
                None,
                DEFAULT_PADS,
                &origin,
            )
            .expect("seed add_track")
            .value["track_id"]
            .as_str()
            .expect("add_track returns track_id")
            .to_string();
        let slot = self
            .create_pattern(&track, None, None, &origin)
            .expect("seed create_pattern")
            .value["slot_id"]
            .as_str()
            .expect("create_pattern returns slot_id")
            .to_string();
        self.add_pattern_clip(&track, Some(&slot), None, 0, None, &origin)
            .expect("seed add_pattern_clip");
        self.undo = Self::undo_manager(self.doc.raw_doc());
        // The seeded commits pushed labels via Core::commit — drop them
        // with the rebound, empty undo stack they mirrored.
        self.undo_labels.clear();
        self.redo_labels.clear();
    }

    /// A short unique entity id: base36(peer)-base36(counter). Unique
    /// across peers because the peer id is in it; unique within this doc
    /// because the counter is monotone.
    fn next_id(&mut self) -> String {
        self.id_counter += 1;
        format!("{}-{}", base36(self.doc.peer_id()), base36(self.id_counter))
    }

    /// The materialized typed project (always valid; clamps/warns inside).
    pub fn project(&self) -> Project {
        self.doc.materialize().project
    }

    /// The materialized project of the history moment being previewed,
    /// or `None` when no `preview_moment` is active. The host compiles
    /// this — never [`Core::project`] — while it is set, so the engine
    /// plays the snapshot without touching the live doc.
    pub fn preview_project(&self) -> Option<&Project> {
        self.preview.as_ref().map(|(_, project)| project)
    }

    /// The id of the history moment being previewed — the
    /// [`Core::preview_project`] half the host records as "what the
    /// engine was last sent" on each project swap.
    pub fn preview_id(&self) -> Option<&str> {
        self.preview.as_ref().map(|(id, _)| id.as_str())
    }

    /// The project a read query answers from: the previewed moment's
    /// snapshot while `preview_moment` is active, else the just-
    /// materialized live `live`. Commands never use this — writes
    /// always target the live doc.
    fn view_project<'a>(&'a self, live: &'a Project) -> &'a Project {
        self.preview.as_ref().map_or(live, |(_, p)| p)
    }

    /// Read access to the underlying [`ProjectDoc`] — history
    /// traversal (`history`, `moment`, `fork_at`) for hosts and tests.
    /// Mutations still go through `dispatch`; the doc is `&`.
    pub fn doc(&self) -> &ProjectDoc {
        &self.doc
    }

    /// The materialized [`Project`] behind `render_and_analyze`'s
    /// `moment`/`branch` args — the project a host should render
    /// instead of the live one. `moment` resolves exactly like
    /// `preview_moment` (live-branch, non-hidden `list_history` ids;
    /// the same error listing the newest valid ids) and materializes
    /// through [`ProjectDoc::fork_at`]; `branch` resolves like
    /// `switch_branch` (id or unique name; the same error listing
    /// valid branches) and materializes that branch's stored doc —
    /// the live doc when it names the current branch. Passing both is
    /// an `invalid_args` telling the caller to drop one; passing
    /// neither returns `None` — the host falls back to what it
    /// renders today (the live project or the active preview).
    /// Read-only: the live doc, preview, undo stacks and branch set
    /// are never touched.
    pub fn project_at(
        &self,
        moment: Option<&str>,
        branch: Option<&str>,
    ) -> Result<Option<Project>, CoreError> {
        match (moment, branch) {
            (Some(_), Some(_)) => Err(invalid_args(
                "pass either \"moment\" or \"branch\", not both — drop one: \"moment\" is a live-branch history id from list_history, \"branch\" a branch id or name from list_branches".to_string(),
            )),
            (Some(id), None) => {
                let m = self.resolve_moment(id)?;
                let project = self
                    .doc
                    .fork_at(&m.frontiers)
                    .map_err(|e| {
                        CoreError::new("loro", format!("cannot materialize moment \"{id}\": {e}"))
                    })?
                    .materialize()
                    .project;
                Ok(Some(project))
            }
            (None, Some(branch)) => {
                let id = self.resolve_branch(branch)?;
                let doc = self.branch_doc(&id).ok_or_else(|| {
                    CoreError::new(
                        "loro",
                        format!("branch \"{branch}\" has no document to materialize"),
                    )
                })?;
                Ok(Some(doc.materialize().project))
            }
            (None, None) => Ok(None),
        }
    }

    /// The directory this project was last saved to / opened from.
    pub fn project_dir(&self) -> Option<&Path> {
        self.project_dir.as_deref()
    }

    /// The project media dir imported audio files are copied into
    /// (`<project_dir>/audio` once the project is saved; a per-doc temp
    /// dir until then). Created lazily on the first `import_audio`.
    pub fn media_dir(&self) -> &Path {
        &self.media_dir
    }

    /// The on-disk path of an imported audio file
    /// (`<media_dir>/<blake3 hex>`, no extension — decoders sniff
    /// content); for the engine. `None` for an unknown audio id or a
    /// blob that is not on this machine yet — a synced doc can
    /// reference audio whose blob sync has not fetched.
    pub fn audio_path(&self, audio_id: &str) -> Option<PathBuf> {
        let hash = self
            .doc
            .materialize()
            .project
            .audio
            .get(audio_id)?
            .hash
            .clone();
        let path = self.media_dir.join(&hash);
        path.is_file().then_some(path)
    }

    /// This document's Loro peer ID (each fork/peer has its own).
    pub fn peer_id(&self) -> u64 {
        self.doc.peer_id()
    }

    /// The number of steps on this peer's undo stack — the exact depth
    /// `undo` would consume and `undo_history` reports as labels.
    pub fn undo_count(&self) -> usize {
        self.undo.undo_count()
    }

    /// The runtime transport state (playing flag, playhead and the
    /// running recording) — lives in this `Core` only, never in the doc.
    pub fn transport(&self) -> TransportState {
        self.transport.clone()
    }

    /// Takes the most recent `set_active_alternative` intent as
    /// `(slot_id, quantize)`, clearing it — runtime state for the
    /// engine bridge (C-126), never in the doc. `None` until the
    /// first switch request; not cleared by undo.
    pub fn take_last_switch(&mut self) -> Option<(String, String)> {
        self.last_switch.take()
    }

    /// The runtime view state (focused view, target, range, selection)
    /// — lives in this `Core` only, never in the doc.
    pub fn view(&self) -> &ViewState {
        &self.view
    }

    /// Whether an agent-origin `begin_tx`…`end_tx` group is open right
    /// now — the `agent_busy` flag the host's presence broadcast
    /// carries. Runtime state, like [`Core::view`]: never in the doc.
    pub fn agent_busy(&self) -> bool {
        self.open_tx
            .as_ref()
            .is_some_and(|tx| matches!(tx.owner, Origin::Agent(_)))
    }

    /// Injects the host's audio output device list. Called by the host
    /// (headless/Tauri) after enumerating devices; `list_audio_devices`
    /// returns exactly this list and `set_audio_device` validates
    /// against it (a non-null id is rejected while it is empty).
    pub fn set_audio_devices(&mut self, devices: Vec<AudioDeviceInfo>) {
        self.audio_devices = devices;
    }

    /// Injects the host's audio input device list — the input twin of
    /// [`Core::set_audio_devices`]: `list_audio_devices` → `inputs`
    /// returns exactly this list and `set_input_device` validates
    /// against it (a non-null id is rejected while it is empty).
    pub fn set_input_devices(&mut self, devices: Vec<AudioDeviceInfo>) {
        self.input_devices = devices;
    }

    /// Restores the persisted device selections at host startup. The
    /// host applies saved settings BEFORE it can enumerate and inject
    /// the device lists, so the `set_audio_device`/`set_input_device`
    /// commands would reject a saved id against an empty list — this
    /// stores the ids verbatim instead (blank strings are ignored).
    /// The later open already falls back to the system default when
    /// the saved device is gone. Host-only runtime state: never in the
    /// doc, never synced — like [`Core::set_audio_devices`], not a
    /// `Command`.
    pub fn restore_device_selection(&mut self, output: Option<String>, input: Option<String>) {
        if let Some(id) = output.filter(|id| !id.trim().is_empty()) {
            self.audio_device = Some(id);
        }
        if let Some(id) = input.filter(|id| !id.trim().is_empty()) {
            self.input_device = Some(id);
        }
    }

    /// Injects the audio host's name — "WASAPI", "ALSA", … — which
    /// `list_audio_devices` reports as `host`. Host-only runtime
    /// state: never in the doc, never synced — like
    /// [`Core::set_audio_devices`], not a `Command`. Defaults to
    /// "none" (headless / no live audio).
    pub fn set_audio_host(&mut self, host: &str) {
        self.audio_host = host.to_string();
    }

    /// The selected output device id (`None` = system default) — the
    /// `set_audio_device` setting, also `list_audio_devices` →
    /// `current`.
    pub fn audio_device_id(&self) -> Option<&str> {
        self.audio_device.as_deref()
    }

    /// The selected input device id (`None` = system default input) —
    /// the `set_input_device` setting, also `list_audio_devices` →
    /// `current_input`.
    pub fn input_device_id(&self) -> Option<&str> {
        self.input_device.as_deref()
    }

    /// The configured engine sample rate in Hz — the `set_audio_config`
    /// setting (`DEFAULT_SAMPLE_RATE` until set).
    pub fn audio_sample_rate(&self) -> u32 {
        self.audio_sample_rate
    }

    /// The configured output buffer size in frames — the
    /// `set_audio_config` setting (`DEFAULT_BUFFER_SIZE` until set).
    pub fn audio_buffer_size(&self) -> u32 {
        self.audio_buffer_size
    }

    /// Injects whether the host's current output is a real audio
    /// device (`true`) or the silent output (`false`, the default —
    /// nothing is heard here). Called by the host (headless/Tauri)
    /// whenever the running output changes; `play` and `get_transport`
    /// report it as `audible` and add a hint pointing at
    /// `render_and_analyze` when false. Host-only runtime state:
    /// never in the doc, never synced — like
    /// [`Core::set_audio_devices`], not a `Command`.
    pub fn set_audible(&mut self, audible: bool) {
        self.audible = audible;
    }

    /// The local sample library folders (canonical paths) — runtime
    /// state in this `Core` only, never in the doc, never synced.
    // shortcut: not persisted across restarts yet; a later card stores
    // them in the app data dir and the host re-injects them at startup.
    pub fn library_folders(&self) -> &[String] {
        &self.library_folders
    }

    /// Replaces the library folder list. Host-only (the app injects its
    /// persisted list at startup): writes no ops and never enters the
    /// doc — like [`Core::set_audio_devices`], not a `Command`.
    pub fn set_library_folders(&mut self, folders: Vec<String>) {
        self.library_folders = folders;
    }

    /// Points the taste memory at a directory: replaces the store with
    /// [`TasteStore::open`] on `dir` (created if missing, corrupt files
    /// skipped). Host-only (the app/headless injects its app-data dir
    /// at startup): writes no ops and never enters the doc — like
    /// [`Core::set_library_folders`], not a `Command`. Until called,
    /// the store is in-memory only.
    pub fn set_taste_dir(&mut self, dir: PathBuf) -> Result<(), CoreError> {
        self.taste = TasteStore::open(dir)?;
        Ok(())
    }

    /// The taste memory — read access for `get_taste` and for the
    /// dice/fill-from-curve readers.
    pub fn taste(&self) -> &TasteStore {
        &self.taste
    }

    /// The taste memory, mutably — for the record-on-keep/mix signals.
    /// Call [`TasteStore::save_active`] after mutating when the store
    /// is file-backed.
    pub fn taste_mut(&mut self) -> &mut TasteStore {
        &mut self.taste
    }

    /// Syncs the engine's real transport into this core. Called by the
    /// host (headless/Tauri) around dispatches so `get_transport` reports
    /// the live playhead the audio thread publishes. Host-only: not a
    /// `Command` — it writes no ops and never enters the doc.
    /// `recording` is core-owned (`start_recording`/`stop_recording`),
    /// not something the engine reports — a sync must not clear it, so
    /// only the engine-owned fields are taken from `t`.
    pub fn set_transport(&mut self, t: TransportState) {
        self.transport.playing = t.playing;
        self.transport.playhead_ticks = t.playhead_ticks;
        self.transport.pending_switch_ticks = t.pending_switch_ticks;
    }

    /// Syncs which project snapshot the attached engine was last SENT
    /// into this core: `Some(id)` while the engine plays a previewed
    /// moment, `None` when it plays the live project (or no send has
    /// landed yet). Called by the host (headless/Tauri) before
    /// answering `get_transport` — the engine's truth can differ from
    /// [`Core::preview`] while a project send is still queued.
    /// Host-only: not a `Command` — it writes no ops and never enters
    /// the doc.
    pub fn set_engine_previewing(&mut self, id: Option<String>) {
        self.engine_previewing = Some(id);
    }

    /// Syncs the engine's latest per-strip peak readings into this
    /// core: one `(L, R)` linear peak per mixer bus in the compiled
    /// mixer's bus order — tracks in project order, then returns, then
    /// master — exactly the strip order `get_meters` reports. Called by
    /// the host (headless/Tauri) before answering `get_meters` —
    /// host-only, not a `Command`: it writes no ops and never enters
    /// the doc.
    pub fn set_meters(&mut self, peaks: Vec<(f32, f32)>) {
        self.meters = peaks;
    }

    /// The oplog version vector as opaque sync bytes — "what this core
    /// already knows". Peers pass this to [`Core::export_updates`] to fetch
    /// exactly the ops they are missing.
    pub fn version(&self) -> Vec<u8> {
        self.doc.version()
    }

    /// Exports the ops `since` does not cover. `since` is a peer's encoded
    /// version vector from [`Core::version`]; an empty slice exports the
    /// whole history. `Err` tells the caller to pass bytes from
    /// `version()`, nothing is partially produced.
    pub fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, CoreError> {
        self.doc
            .export_updates(since)
            .map_err(|e| CoreError::new("invalid_version", format!("cannot export updates: {e}")))
    }

    /// Merges remote ops into this project. `bytes` must come from a peer's
    /// [`Core::export_updates`] (or be a `project.loro` snapshot).
    ///
    /// Returns `true` when the document gained new ops. Garbage bytes return
    /// `Err` and change nothing — Loro validates the whole blob before
    /// applying and rolls back on failure. The *content* stays untrusted:
    /// [`Core::project`] always materializes a clamped, valid project and
    /// `get_context` reports any schema violations as `warnings`.
    pub fn import_remote(&mut self, bytes: &[u8]) -> Result<bool, CoreError> {
        let before = self.doc.version();
        self.doc.import_updates(bytes).map_err(|e| {
            CoreError::new("invalid_updates", format!("cannot merge remote ops: {e}"))
        })?;
        let changed = self.doc.version() != before;
        if changed {
            // Remote ops moved the live doc — a preview snapshot built
            // from the old version is stale.
            self.preview = None;
        }
        Ok(changed)
    }

    /// The remote-authored changes merged since `before` — one entry
    /// per authoring doc peer + agent flag with the entity ids the
    /// ops touched (the host serves it as `list_peers` →
    /// `recent_edits` so the UI can flash what a remote peer — or its
    /// agent — just edited). `before` is a [`Core::version`] snapshot
    /// taken before [`Core::import_remote`] merged; an empty slice
    /// means all known history. Cosmetic metadata only: never fails
    /// and never panics on untrusted ops — a bad `before` yields an
    /// empty list.
    pub fn remote_edits(&self, before: &[u8]) -> Vec<RemoteEdit> {
        self.doc.remote_edits(before)
    }

    /// Branches this project: identical content and history under a NEW Loro
    /// peer id, a fresh undo stack, and no remembered save path. Merge the
    /// fork back later with [`Core::export_updates`] + [`Core::import_remote`].
    pub fn fork(&self) -> Core {
        let mut core = Core::wrap(self.doc.fork(), None);
        // Blobs are content-addressed and never modified: a branch
        // shares the source's media dir — new imports only add
        // hash-named files.
        core.media_dir = self.media_dir.clone();
        core
    }

    /// Runs a read-only [`Query`]. Never mutates the document.
    pub fn query(&self, q: Query) -> Result<Value, CoreError> {
        match q {
            Query::GetContext { full } => Ok(self.context(full.unwrap_or(false))),
            Query::GetTrack { track } => {
                let live = self.doc.materialize().project;
                let project = self.view_project(&live);
                let t = project
                    .tracks
                    .iter()
                    .find(|t| t.id == track)
                    .ok_or_else(|| unknown_track_err(project, &track))?;
                let slots: Vec<&Slot> = project
                    .slots
                    .values()
                    .filter(|s| s.track == track)
                    .collect();
                Ok(json!({ "track": t, "slots": slots }))
            }
            Query::GetPattern { pattern } => {
                let live = self.doc.materialize().project;
                let project = self.view_project(&live);
                let p = project
                    .patterns
                    .get(&pattern)
                    .ok_or_else(|| unknown_pattern_err(project, &pattern))?;
                Ok(json!({ "pattern": p }))
            }
            Query::GetSlot { slot, clip } => self.get_slot(slot.as_deref(), clip.as_deref()),
            Query::GetTransport {} => {
                let live = self.doc.materialize().project;
                let project = self.view_project(&live);
                let mut value = json!({
                    "playing": self.transport.playing,
                    "playhead_ticks": self.transport.playhead_ticks,
                    "loop_region": project.loop_region,
                    "metronome": project.metronome,
                    "audio_device": self.audio_device,
                    "audible": self.audible,
                    "recording": self.transport.recording.clone(),
                    // What the ENGINE was last sent — the host syncs
                    // `engine_previewing` before this answers; without
                    // an engine report fall back to the core's own
                    // preview id.
                    "previewing": match &self.engine_previewing {
                        Some(id) => json!(id),
                        None => json!(self.preview_id()),
                    },
                    "pending_switch_ticks": self.transport.pending_switch_ticks,
                });
                if !self.audible {
                    value["hint"] = json!(NOT_AUDIBLE_HINT);
                }
                Ok(value)
            }
            Query::GetMeters {} => {
                let live = self.doc.materialize().project;
                let project = self.view_project(&live);
                Ok(self.meters_reply(project))
            }
            Query::ListAudioDevices {} => Ok(json!({
                "devices": self.audio_devices,
                "current": self.audio_device,
                "inputs": self.input_devices,
                "current_input": self.input_device,
                "sample_rate": self.audio_sample_rate,
                "buffer_size": self.audio_buffer_size,
                "latency_offset_ms": self.latency_offset_ms,
                "host": self.audio_host,
            })),
            Query::ListLibraryFolders {} => Ok(json!({
                "folders": self.library_folders,
            })),
            Query::ListLibraryDir { path } => self.list_library_dir(&path),
            Query::ReadMidiFile { path, part } => self.read_midi_file(&path, part),
            Query::ListSoundfontPresets { track, path } => {
                self.list_soundfont_presets(track.as_deref(), path.as_deref())
            }
            Query::GetTaste {} => Ok(self.get_taste()),
            Query::SearchSamples {
                query,
                mode,
                kind,
                limit,
            } => self.search_samples(&query, mode.as_deref(), kind.as_deref(), limit),
            Query::ScaleNotes {
                root,
                scale,
                low,
                high,
            } => self.scale_notes(root.as_deref(), scale.as_deref(), low, high),
            Query::ChordNotes {
                chord,
                degree,
                seventh,
                octave,
            } => self.chord_notes(chord.as_deref(), degree, seventh, octave),
            Query::UndoHistory { limit } => self.undo_history(limit),
            Query::GetChat { limit } => self.get_chat(limit),
            Query::ListInstrumentsAndPresets {} => Ok(self.list_instruments_and_presets()),
            Query::ListParamDescriptors { track, pad } => {
                self.list_param_descriptors(&track, pad.as_deref())
            }
            Query::ListEffectKinds {} => Ok(list_effect_kinds()),
            Query::CompilePandora { source } => Ok(compile_pandora_query(&source)),
            Query::GetPandoraStatus { track, effect } => self.get_pandora_status(&track, &effect),
            Query::ListPandoraPrograms {} => Err(CoreError::new(
                "host_required",
                "list_pandora_programs is served by the host (app or rdaw-headless)",
            )),
            Query::ListPlugins {} => Ok(json!({ "plugins": self.plugins })),
            Query::GetPlugin { .. } => Err(plugin_host_required("get_plugin")),
            Query::AudioPeaks { audio, buckets } => self.audio_peaks(&audio, buckets),
            Query::AnalyzeAudio {
                source,
                range,
                features,
                threshold_db,
                min_silence_ms,
                sensitivity,
            } => self.analyze_audio(
                &source,
                range,
                features.as_deref().unwrap_or(&[]),
                AnalyzeOpts::resolve(threshold_db, min_silence_ms, sensitivity),
            ),
            // Rendering is the engine's job and core has no engine dep:
            // the host (app, rdaw-headless) intercepts this query before
            // it ever reaches here — see its dispatch. The error tells
            // the caller where the tool really runs.
            Query::RenderAndAnalyze { .. } => Err(CoreError::new(
                "engine_required",
                "render_and_analyze needs the engine's offline renderer — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Query::Hear { .. } => Err(CoreError::new(
                "engine_required",
                "hear needs the engine's offline renderer — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Query::Listen { .. } => Err(CoreError::new(
                "engine_required",
                "listen needs the engine's offline renderer — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Query::ViewSpectrogram {
                source,
                range,
                sec_range,
                width,
                height,
            } => self.view_spectrogram(source.as_deref(), range, sec_range, width, height),
            // Model/index status is host state (download progress,
            // index jobs) — the document core does not track it. The
            // host intercepts this query before it reaches here, like
            // `render_and_analyze`; the error says where it runs.
            Query::MlStatus {} => Err(CoreError::new(
                "engine_required",
                "ml_status needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // Background-job state (worker progress, results) is host
            // state too — the document core has no job table. The host
            // intercepts this query before it reaches here, like
            // `ml_status`; the error says where it runs.
            Query::JobStatus { .. } => Err(CoreError::new(
                "engine_required",
                "job_status needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // The peer list is host session state — the document core
            // has no network session. The host (app, rdaw-headless)
            // intercepts this query before it reaches here, like
            // `job_status`; the error says where it runs.
            Query::ListPeers {} => Err(CoreError::new(
                "engine_required",
                "list_peers needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // The MCP server's url/token are host state (a bound
            // socket) — the document core has neither. The host
            // intercepts this query before it reaches here, like
            // `list_peers`; the error says where it runs.
            Query::GetMcpServer { .. } => Err(CoreError::new(
                "engine_required",
                "get_mcp_server needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Query::DescribeTool { .. } => Err(CoreError::new(
                "engine_required",
                "describe_tool is served by the host's tool surface (the app or rdaw-headless), not the bare core",
            )),
        }
    }

    /// Validates and applies a [`Command`] with the given `origin`.
    ///
    /// A failed command writes nothing to the document.
    pub fn dispatch(&mut self, cmd: Command, origin: Origin) -> Result<DispatchOk, CoreError> {
        // A `changed` result from a doc-free command keeps an active
        // history preview; every other command that lands ops drops it
        // — the live doc moved on.
        let keeps_preview = Self::writes_no_doc(&cmd);
        // A transaction is owned by the origin that opened it: while it
        // is open, a doc-writing command from a different origin is
        // refused so the turn stays exactly one undo step and nothing
        // foreign is swallowed into it. Doc-free commands still run
        // for anyone, and begin_tx/end_tx enforce their own owner
        // rules below (a user's end_tx may force-close a dead owner's
        // tx).
        if let Some(tx) = &self.open_tx {
            if tx.owner != origin
                && !keeps_preview
                && !matches!(cmd, Command::BeginTx { .. } | Command::EndTx {})
            {
                return Err(tx.refused(cmd.name(), &origin));
            }
        }
        let result = match cmd {
            Command::SetTempo { bpm } => self.set_tempo(bpm, &origin),
            Command::SetKey { root, scale } => self.set_key(&root, &scale, &origin),
            Command::RenameProject { name } => self.rename_project(&name, &origin),
            Command::Undo {} => self.undo_step(&origin, UndoOrRedo::Undo),
            Command::Redo {} => self.undo_step(&origin, UndoOrRedo::Redo),
            Command::BeginTx { label } => self.begin_tx(&label, &origin),
            Command::EndTx {} => self.end_tx(&origin),
            Command::NewProject {} => self.new_project(),
            Command::SaveProject { path } => self.save_project(path.as_deref()),
            Command::OpenProject { path } => self.open_project(&path),
            Command::ListHistory { limit } => self.list_history(limit),
            Command::PreviewMoment { moment } => self.preview_moment(moment.as_deref()),
            Command::RestoreMoment { moment } => self.restore_moment(&moment, &origin),
            Command::CreateBranch { name, from_moment } => {
                self.create_branch(&name, from_moment.as_deref())
            }
            Command::SwitchBranch { branch } => self.switch_branch(&branch),
            Command::ListBranches {} => self.list_branches(),
            Command::MergeBranch { from, into } => {
                self.merge_branch(&from, into.as_deref(), &origin)
            }
            Command::ResolveConflict { conflict_id, pick } => {
                self.resolve_conflict(&conflict_id, &pick, &origin)
            }
            Command::AddTrack {
                kind,
                instrument_preset,
                name,
                index,
            } => self.add_track(
                &kind,
                instrument_preset.as_deref(),
                name.as_deref(),
                index,
                &origin,
            ),
            Command::RemoveTrack { track } => self.remove_track(&track, &origin),
            Command::RenameTrack { track, name } => self.rename_track(&track, &name, &origin),
            Command::SetTrackColor { track, color } => self.set_track_color(&track, color, &origin),
            Command::SetTrackRole { track, role } => self.set_track_role(&track, &role, &origin),
            Command::MoveTrack { track, index } => self.move_track(&track, index, &origin),
            Command::SetTrackMute { track, mute } => self.set_track_mute(&track, mute, &origin),
            Command::SetTrackSolo { track, solo } => self.set_track_solo(&track, solo, &origin),
            Command::SetTrackArm { track, arm } => self.set_track_arm(&track, arm, &origin),
            Command::SetTrackMonitor { track, monitor } => {
                self.set_track_monitor(&track, monitor, &origin)
            }
            Command::CreatePattern {
                track,
                name,
                length_ticks,
            } => self.create_pattern(&track, name.as_deref(), length_ticks, &origin),
            Command::AddNotes { pattern, notes } => self.add_notes(&pattern, &notes, &origin),
            Command::RemoveNotes { pattern, note_ids } => {
                self.remove_notes(&pattern, &note_ids, &origin)
            }
            Command::UpdateNotes { pattern, updates } => {
                self.update_notes(&pattern, &updates, &origin)
            }
            Command::SetPerformance {
                pattern,
                notes,
                on,
                phrase,
            } => {
                self.set_performance(&pattern, &notes, on, phrase.as_ref(), &origin)
            }
            Command::SetSwing { pattern, amount } => self.set_swing(&pattern, amount, &origin),
            Command::SetPatternLength {
                pattern,
                length_ticks,
                resize_clips,
            } => {
                self.set_pattern_length(&pattern, length_ticks, resize_clips.unwrap_or(false), &origin)
            }
            Command::SetRowLength {
                pattern,
                key,
                steps,
            } => self.set_row_length(&pattern, key, steps, &origin),
            Command::ToggleStep {
                pattern,
                key,
                step,
                vel,
                detune,
            } => self.toggle_step(&pattern, key, step, vel, detune, &origin),
            Command::AddPatternClip {
                track,
                slot,
                pattern,
                start,
                len,
            } => self.add_pattern_clip(
                &track,
                slot.as_deref(),
                pattern.as_deref(),
                start,
                len,
                &origin,
            ),
            Command::AddAudioClip {
                track,
                audio,
                start,
                len,
            } => self.add_audio_clip(&track, &audio, start, len, &origin),
            Command::MoveClips { clips, delta, track } => {
                self.move_clips(&clips, delta, track.as_deref(), &origin)
            }
            Command::TrimClip { clip, start, len } => self.trim_clip(&clip, start, len, &origin),
            Command::SplitClip { clip, at } => self.split_clip(&clip, at, &origin),
            Command::DuplicateClips {
                clips,
                delta,
                track,
            } => {
                self.duplicate_clips(&clips, delta, track.as_deref(), &origin)
            }
            Command::DuplicateRange {
                start,
                end,
                to,
                tracks,
            } => self.duplicate_range(start, end, to, tracks.as_deref(), &origin),
            Command::DeleteClips { clips } => self.delete_clips(&clips, &origin),
            Command::SetClipMuted { clips, muted } => self.set_clip_muted(&clips, muted, &origin),
            Command::SetClipGain { clip, gain_db } => self.set_clip_gain(&clip, gain_db, &origin),
            Command::SetClipFades {
                clip,
                fade_in,
                fade_out,
                curve,
            } => self.set_clip_fades(&clip, fade_in, fade_out, curve.as_deref(), &origin),
            Command::NormalizeClips { ids, target_db } => {
                self.normalize_clips(&ids, target_db, &origin)
            }
            Command::StripSilence {
                ids,
                threshold_db,
                min_silence_ms,
                pad_ms,
                fade_ms,
            } => self.strip_silence(&ids, threshold_db, min_silence_ms, pad_ms, fade_ms, &origin),
            Command::DeleteRange { start, end, tracks } => {
                self.delete_range(start, end, tracks.as_deref(), &origin)
            }
            Command::MakeSlotUnique { clip } => self.make_slot_unique(&clip, &origin),
            Command::AddAlternative {
                slot,
                from,
                pattern_id,
            } => self.add_alternative(&slot, from.as_deref(), pattern_id.as_deref(), &origin),
            Command::SetActiveAlternative {
                slot,
                clip,
                index,
                quantize,
            } => self.set_active_alternative(
                slot.as_deref(),
                clip.as_deref(),
                index,
                quantize.as_deref(),
                &origin,
            ),
            Command::Dice {
                slot,
                clip,
                strength,
                seed,
                focus,
                use_taste,
                variation,
            } => self.dice(
                (&slot, clip.as_deref()),
                strength,
                seed,
                (focus.as_deref(), variation.as_deref()),
                use_taste,
                &origin,
            ),
            Command::SetKeeper { slot, index } => self.set_keeper(&slot, index, &origin),
            Command::CleanStack { slot } => self.clean_stack(&slot, &origin),
            Command::RemoveAlternative { slot, index } => {
                self.remove_alternative(&slot, index, &origin)
            }
            Command::SetActiveTake { clip, take } => self.set_active_take(&clip, take, &origin),
            Command::AddSection { name, start, end } => {
                self.add_section(&name, start, end, &origin)
            }
            Command::UpdateSection {
                section,
                name,
                start,
                end,
            } => self.update_section(&section, name.as_deref(), start, end, &origin),
            Command::RemoveSection { section } => self.remove_section(&section, &origin),
            Command::SetEnergyPoints { points } => self.set_energy_points(points, &origin),
            Command::FillFromCurve { seed, name } => {
                self.fill_from_curve(seed, name.as_deref(), &origin)
            }
            Command::AddPad {
                track,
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
            } => self.add_pad(
                &track,
                PadArgs {
                    key: Some(key),
                    sample: Some(sample),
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
                },
                &origin,
            ),
            Command::UpdatePad {
                track,
                pad,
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
            } => self.update_pad(
                &track,
                &pad,
                PadArgs {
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
                },
                &origin,
            ),
            Command::RemovePad { track, pad } => self.remove_pad(&track, &pad, &origin),
            Command::SetInstrument {
                track,
                preset,
                audio,
            } => self.set_instrument(&track, &preset, audio.as_deref(), &origin),
            Command::SetSoundfont {
                track,
                path,
                bank,
                preset,
            } => self.set_soundfont(&track, path.as_deref(), bank, preset, &origin),
            Command::SetInstrumentParam {
                track,
                param,
                value,
            } => self.set_instrument_param(&track, &param, &value, &origin, true),
            Command::SetSliceMarkers {
                track,
                markers_sec,
            } => self.set_slice_markers(&track, &markers_sec, &origin),
            Command::AutoSlice {
                track,
                method,
                sensitivity,
                count,
            } => self.auto_slice(&track, method, sensitivity, count, &origin),
            Command::SlicerToKit { track } => self.slicer_to_kit(&track, &origin),
            Command::SetTrackVolume { track, volume_db } => {
                self.set_track_volume(&track, volume_db, &origin, true)
            }
            Command::SetTrackPan { track, pan } => self.set_track_pan(&track, pan, &origin, true),
            Command::SetSend {
                track,
                return_id,
                level_db,
            } => self.set_send(&track, &return_id, level_db, &origin, true),
            Command::AddReturn { name } => self.add_return(&name, &origin),
            Command::RemoveReturn { return_id } => self.remove_return(&return_id, &origin),
            Command::AddEffect {
                track,
                kind,
                index,
            } => self.add_effect(&track, &kind, index, &origin),
            Command::RemoveEffect { track, effect } => {
                self.remove_effect(&track, &effect, &origin)
            }
            Command::MoveEffect {
                track,
                effect,
                index,
                to_track,
                copy,
            } => self.move_effect(
                &track,
                &effect,
                index,
                to_track.as_deref(),
                copy == Some(true),
                &origin,
            ),
            Command::SetEffectBypass {
                track,
                effect,
                bypass,
            } => self.set_effect_bypass(&track, &effect, bypass, &origin),
            Command::AddPluginEffect {
                track,
                plugin,
                index,
            } => self.add_plugin_effect(&track, &plugin, index, &origin),
            Command::SetPluginInstrument { track, plugin } => {
                self.set_plugin_instrument(&track, &plugin, &origin)
            }
            Command::SetPluginParam { id, param, value } => {
                self.set_plugin_param(&id, &param, value, &origin)
            }
            Command::OpenPlugin { .. } => Err(plugin_host_required("open_plugin")),
            Command::AllowPlugin { .. } => Err(plugin_host_required("allow_plugin")),
            Command::ScanPlugins {} => Err(plugin_host_required("scan_plugins")),
            Command::SetEffectParam {
                track,
                effect,
                param,
                value,
            } => self.set_effect_param(&track, &effect, &param, value, &origin, true),
            Command::PreviewParam { target, value } => self.preview_param(&target, value, &origin),
            Command::SetPandoraCode {
                track,
                effect,
                source,
                name,
            } => self.set_pandora_code_with_preset(
                &track,
                &effect,
                &source,
                name.as_deref(),
                None,
                &origin,
            ),
            Command::SavePandoraProgram { .. }
            | Command::LoadPandoraProgram { .. }
            | Command::DeletePandoraProgram { .. } => Err(CoreError::new(
                "host_required",
                "Pandora library commands are served by the host (app or rdaw-headless)",
            )),
            Command::SetCompressorSidechain {
                track,
                effect,
                source,
            } => self.set_compressor_sidechain(&track, &effect, source.as_deref(), &origin),
            Command::AddAutomationLane { track, target } => {
                self.add_automation_lane(&track, &target, &origin)
            }
            Command::SetAutomationPoints {
                track,
                lane,
                points,
            } => self.set_automation_points(&track, &lane, points, &origin),
            Command::RemoveAutomationLane { track, lane } => {
                self.remove_automation_lane(&track, &lane, &origin)
            }
            Command::Play {} => {
                if !self.transport.playing {
                    self.play_start_ticks = self.transport.playhead_ticks;
                }
                self.transport.playing = true;
                let mut value = json!({ "playing": true, "audible": self.audible });
                if !self.audible {
                    value["hint"] = json!(NOT_AUDIBLE_HINT);
                }
                Ok(DispatchOk {
                    value,
                    changed: false,
                })
            }
            Command::Stop {} => {
                self.transport.playing = false;
                self.transport.playhead_ticks = self.play_start_ticks;
                Ok(DispatchOk {
                    value: json!({ "playing": false, "playhead_ticks": self.play_start_ticks }),
                    changed: false,
                })
            }
            Command::StartRecording {} => self.start_recording(),
            Command::StopRecording {} => self.stop_recording(),
            Command::SetPlayhead { ticks } => {
                self.transport.playhead_ticks = ticks;
                Ok(DispatchOk {
                    value: json!({ "playhead_ticks": ticks }),
                    changed: false,
                })
            }
            Command::SetLoop { start, end, clear } => self.set_loop(start, end, clear, &origin),
            Command::SetMetronome { enabled } => self.set_metronome(enabled, &origin),
            Command::SetAudioDevice { id } => self.set_audio_device(id.as_deref()),
            Command::SetInputDevice { id } => self.set_input_device(id.as_deref()),
            Command::SetAudioConfig {
                sample_rate,
                buffer_size,
            } => self.set_audio_config(sample_rate, buffer_size),
            Command::SetLatencyOffset { ms } => self.set_latency_offset(ms),
            Command::SetDisplayName { name } => self.set_display_name(&name),
            // Loopback calibration drives the engine's recorder — the
            // document core deliberately does not know it, like
            // `render_and_analyze`. The host (app, rdaw-headless)
            // intercepts the call before it reaches here; the error
            // tells the caller where the tool really runs.
            Command::RunLatencyCalibration {} => Err(CoreError::new(
                "engine_required",
                "run_latency_calibration needs the audio engine's recorder — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface, or set the offset directly with set_latency_offset",
            )),
            // The MCP streamable-HTTP server binds a local socket and
            // holds a bearer token — host state the document core
            // deliberately does not know, like `export_mix`. The host
            // (app, rdaw-headless) intercepts the call before it
            // reaches here; the error tells the caller where it runs.
            Command::SetMcpServer { .. } => Err(CoreError::new(
                "engine_required",
                "set_mcp_server needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // Export renders through the engine's offline renderer —
            // the document core deliberately has no engine, like
            // `render_and_analyze`. The host (app, rdaw-headless)
            // intercepts this command before it ever reaches here; the
            // error tells the caller where the tool really runs.
            Command::ExportMix { .. } => Err(CoreError::new(
                "engine_required",
                "export_mix needs the engine's offline renderer — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::ImportAudio { path } => self.import_audio(&path, &origin),
            Command::ReplaceAudio { audio, path } => self.replace_audio(&audio, &path, &origin),
            Command::AddLibraryFolder { path } => self.add_library_folder(&path),
            Command::RemoveLibraryFolder { path } => self.remove_library_folder(&path),
            Command::AddTasteNote { text } => self.add_taste_note(&text),
            Command::EditTasteNote { index, text } => self.edit_taste_note(index, &text),
            Command::RemoveTasteNote { index } => self.remove_taste_note(index),
            Command::SetActiveTaste { profile_id } => self.set_active_taste(&profile_id),
            Command::ExportTaste { path } => self.export_taste(&path),
            Command::ImportTaste { path } => self.import_taste(&path),
            // Model download + background indexing are host jobs — the
            // document core has no network or worker threads of its
            // own (like `render_and_analyze`). The host (app,
            // rdaw-headless) intercepts the call before it reaches
            // here; the error tells the caller where the tool runs.
            Command::DownloadModel { .. } => Err(CoreError::new(
                "engine_required",
                "download_model needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // `split_stems`/`cancel_job` run on the host's job table —
            // the document core has no demucs worker or job state of
            // its own (like `download_model` above). The host (app,
            // rdaw-headless) intercepts the call before it reaches
            // here; the error tells the caller where the tool runs.
            Command::SplitStems { .. } => Err(CoreError::new(
                "engine_required",
                "split_stems needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::ResynthesizeNote { .. } => Err(CoreError::new(
                "engine_required",
                "resynthesize_note needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::ResynthInstrument { .. } => Err(CoreError::new(
                "engine_required",
                "resynth_instrument needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::SetResynthMorphTarget { .. } => Err(CoreError::new(
                "engine_required",
                "set_resynth_morph_target needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::MatchSynth { .. } => Err(CoreError::new(
                "engine_required",
                "match_synth needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::SculptResynth {
                track,
                partial_gains,
                brightness,
                decay_stretch,
                freeze_sec,
                unfreeze,
                morph_amount,
                attack_ms,
            } => self.sculpt_resynth(
                &track,
                partial_gains.as_deref(),
                brightness,
                decay_stretch,
                freeze_sec,
                unfreeze.unwrap_or(false),
                morph_amount,
                attack_ms,
                origin,
            ),
            Command::CancelJob { .. } => Err(CoreError::new(
                "engine_required",
                "cancel_job needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            // `hum_to_notes`/`beatbox_to_pattern` run the host's
            // recorder + ML workers — the document core has neither
            // (like `split_stems` above). The host (app,
            // rdaw-headless) intercepts the call before it reaches
            // here; the error tells the caller where the tool runs.
            Command::HumToNotes { .. } => Err(CoreError::new(
                "engine_required",
                "hum_to_notes needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::TranscribeAudio { .. } => Err(CoreError::new(
                "engine_required",
                "transcribe_audio needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::BeatboxToPattern { .. } => Err(CoreError::new(
                "engine_required",
                "beatbox_to_pattern needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::PreviewSample {
                sample,
                path,
                gain_db,
            } => self.preview_sample(sample.as_deref(), path.as_deref(), gain_db),
            Command::AuditionNote {
                track,
                key,
                velocity,
            } => self.audition_note(&track, key, velocity),
            Command::AddChatMessage { role, text, chips } => {
                self.add_chat_message(&role, &text, chips.as_deref(), &origin)
            }
            Command::ClearChat {} => self.clear_chat(&origin),
            Command::Show {
                view,
                target,
                range,
            } => self.show(&view, target, range),
            Command::Select { entities } => self.select(&entities),
            // Multiplayer runs on the host's network session — the
            // document core has no endpoint, peer registry or sync
            // loop of its own (like `download_model` above). The host
            // (app, rdaw-headless) intercepts these calls before they
            // reach here; the error tells the caller where they run.
            Command::CreateInvite {} => Err(CoreError::new(
                "engine_required",
                "create_invite needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::RevokeInvites {} => Err(CoreError::new(
                "engine_required",
                "revoke_invites needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::Join { .. } => Err(CoreError::new(
                "engine_required",
                "join needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::Leave {} => Err(CoreError::new(
                "engine_required",
                "leave needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
            Command::FollowPeer { .. } => Err(CoreError::new(
                "engine_required",
                "follow_peer needs the app host (headless or desktop), not the bare core — it is served by `rdaw-headless` or the app (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface",
            )),
        };
        if !keeps_preview {
            if let Ok(ok) = &result {
                if ok.changed {
                    self.preview = None;
                }
            }
        }
        result
    }

    /// The one way command fns write undoable state: one
    /// [`ProjectDoc::commit`] plus the `undo_history` label bookkeeping.
    /// A commit that produces no ops records no undo item (Loro emits no
    /// event for an empty change) and pushes no label — the version
    /// check keeps the stacks in exact sync. Inside a `begin_tx` the
    /// label is not pushed: `end_tx` pushes the tx label once per item
    /// the group recorded.
    fn commit<F>(&mut self, origin: Origin, message: &str, write: F) -> Result<(), DocError>
    where
        F: FnOnce(&LoroMap) -> LoroResult<()>,
    {
        let before = self.doc.version();
        self.doc.commit(origin, message, write)?;
        self.note_committed(&before, message);
        Ok(())
    }

    /// The bookkeeping after a commit that may have landed ops:
    /// `before` is `self.doc.version()` from before it. Any recorded
    /// local change clears the redo stack (the `UndoManager`'s own
    /// bookkeeping does the same) and pushes `message` onto
    /// `undo_labels` — unless a `begin_tx` group is open, in which
    /// case `end_tx` pushes the tx label once per recorded item.
    /// Returns whether the doc version actually moved.
    fn note_committed(&mut self, before: &[u8], message: &str) -> bool {
        if self.doc.version() == before {
            return false;
        }
        self.redo_labels.clear();
        if self.open_tx.is_none() {
            self.undo_labels.push(message.to_string());
        }
        true
    }

    fn set_tempo(&mut self, bpm: f64, origin: &Origin) -> Result<DispatchOk, CoreError> {
        if !bpm.is_finite() || !(TEMPO_MIN..=TEMPO_MAX).contains(&bpm) {
            return Err(invalid_args(format!(
                "bpm must be between {TEMPO_MIN} and {TEMPO_MAX} (got {bpm}). Example: {{\"bpm\":120}}"
            )));
        }
        // A same-value set is a no-op: committing it would produce an
        // undo item whose inverse is empty (Loro computes inverses from
        // the net diff), so `undo` would report false and leave no redo
        // step. Report `changed:false` instead.
        if bpm == self.doc.materialize().project.tempo_bpm {
            return Ok(DispatchOk {
                value: json!({ "tempo_bpm": bpm }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Set tempo to {} BPM", fmt_bpm(bpm)),
            |root| insert_forcing_op(root, "tempo_bpm", bpm),
        )?;
        Ok(DispatchOk {
            value: json!({ "tempo_bpm": bpm }),
            changed: true,
        })
    }

    fn set_key(
        &mut self,
        root: &str,
        scale: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let (_, canonical_root) = theory::parse_root(root).ok_or_else(|| unknown_root_err(root))?;
        let (scale_id, _) = theory::parse_scale(scale).ok_or_else(|| unknown_scale_err(scale))?;
        // Same-value no-op, like `set_tempo`: no commit, no undo step.
        let current = self.doc.materialize().project.key;
        if current.root == canonical_root && current.scale == scale_id {
            return Ok(DispatchOk {
                value: json!({ "key": { "root": canonical_root, "scale": scale_id } }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Set key: {canonical_root} {scale_id}"),
            move |root| insert_forcing_op(root, K_KEY, key_value(canonical_root, scale_id)),
        )?;
        Ok(DispatchOk {
            value: json!({ "key": { "root": canonical_root, "scale": scale_id } }),
            changed: true,
        })
    }

    fn rename_project(&mut self, name: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid_args(
                "name must not be empty or whitespace. Example: {\"name\":\"My Song\"}",
            ));
        }
        let len = name.chars().count();
        if len > NAME_MAX_CHARS {
            return Err(invalid_args(format!(
                "name must be at most {NAME_MAX_CHARS} characters (got {len})"
            )));
        }
        // Same-value no-op, like `set_tempo`: no commit, no undo step.
        if name == self.doc.materialize().project.name {
            return Ok(DispatchOk {
                value: json!({ "name": name }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Rename project to \"{name}\""),
            |root| insert_forcing_op(root, "name", name),
        )?;
        Ok(DispatchOk {
            value: json!({ "name": name }),
            changed: true,
        })
    }

    fn undo_step(&mut self, origin: &Origin, kind: UndoOrRedo) -> Result<DispatchOk, CoreError> {
        let cmd = kind.name();
        self.require_no_tx(cmd)?;
        let mut did = false;
        // A transaction whose ops end where they began still records an
        // undo item whose inverse is empty: popping it consumes the item
        // but generates no ops. Keep popping so such a "phantom" step
        // never swallows a Ctrl+Z while a real step remains.
        loop {
            // Undo/redo write new ops (history stays append-only); label
            // the generated commit so the history scrubber shows who did it.
            self.doc
                .raw_doc()
                .set_next_commit_options(self.doc.commit_options(origin, kind.label()));
            // Stack sizes before/after tell exactly what the step
            // consumed: a pop that generates no ops shrinks one stack
            // without growing the other, and a failed pop restores the
            // item (sizes stay).
            let before = (self.undo.undo_count(), self.undo.redo_count());
            let result = match kind {
                UndoOrRedo::Undo => self.undo.undo(),
                UndoOrRedo::Redo => self.undo.redo(),
            };
            // If nothing was consumed (empty stack) the staged options
            // would linger into the next unrelated commit; clear them.
            self.doc
                .raw_doc()
                .set_next_commit_options(CommitOptions::new());
            let after = (self.undo.undo_count(), self.undo.redo_count());
            did |= result.map_err(|e| CoreError::new("loro", format!("{cmd} failed: {e}")))?;
            let consumed = match kind {
                UndoOrRedo::Undo if after.0 < before.0 => {
                    if let Some(label) = self.undo_labels.pop() {
                        if after.1 > before.1 {
                            self.redo_labels.push(label);
                        }
                    }
                    true
                }
                UndoOrRedo::Redo if after.1 < before.1 => {
                    if let Some(label) = self.redo_labels.pop() {
                        if after.0 > before.0 {
                            self.undo_labels.push(label);
                        }
                    }
                    true
                }
                _ => false,
            };
            let remaining = match kind {
                UndoOrRedo::Undo => after.0,
                UndoOrRedo::Redo => after.1,
            };
            if did || !consumed || remaining == 0 {
                break;
            }
        }
        Ok(DispatchOk {
            value: json!({ kind.key(): did }),
            changed: did,
        })
    }

    fn begin_tx(&mut self, label: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        if let Some(open) = &self.open_tx {
            return Err(CoreError::new(
                "tx_open",
                format!(
                    "a transaction is already open: \"{}\". Call end_tx first: {{\"cmd\":\"end_tx\",\"args\":{{}}}}",
                    open.label
                ),
            ));
        }
        let label = label.trim();
        if label.is_empty() {
            return Err(invalid_args(
                "label must not be empty. Example: {\"label\":\"Agent: make a beat\"}",
            ));
        }
        self.undo
            .group_start()
            .map_err(|e| CoreError::new("loro", format!("begin_tx failed: {e}")))?;
        self.tx_undo_start = self.undo.undo_count();
        self.open_tx = Some(OpenTx {
            label: label.to_string(),
            owner: origin.clone(),
        });
        Ok(DispatchOk {
            value: json!({ "tx": label }),
            changed: false,
        })
    }

    /// `end_tx`: closes the open transaction. Only the owning origin may
    /// close it — a different `agent:` origin is refused with `tx_open`
    /// (the group stays open). A `user:` origin may force-close ANY open
    /// transaction: the escape hatch for a dead agent that left its tx
    /// open (whatever was committed inside still groups as one step).
    fn end_tx(&mut self, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let Some(tx) = self.open_tx.take() else {
            return Err(CoreError::new(
                "no_tx",
                "no transaction is open. Call begin_tx first: {\"cmd\":\"begin_tx\",\"args\":{\"label\":\"my edit\"}}",
            ));
        };
        if tx.owner != *origin && !matches!(origin, Origin::User(_)) {
            let refused = tx.refused("end_tx", origin);
            self.open_tx = Some(tx);
            return Err(refused);
        }
        let label = tx.label;
        self.undo.group_end();
        // One undo label per item the tx actually recorded — normally
        // one (the whole group is one undo step), zero for a tx with no
        // undoable commits, and more than one only if a remote import
        // split the group. The label is the begin_tx label for all of
        // them.
        let recorded = self.undo.undo_count().saturating_sub(self.tx_undo_start);
        for _ in 0..recorded {
            self.undo_labels.push(label.clone());
        }
        Ok(DispatchOk {
            value: json!({ "tx": label }),
            changed: false,
        })
    }

    /// Carries app-level (non-project) state across the `*self = …`
    /// reset `new_project`/`open_project`/`reset_for_join` perform:
    /// the taste memory plus every Settings field — the device lists
    /// and selections, the configured rate/buffer, the host name, the
    /// latency offset, the display name, the library folders — live
    /// in the app data dir (settings.json / the taste store), not the
    /// project doc, so a project swap must not lose them. `audible`
    /// is host output state: the output keeps running across the swap.
    fn carry_app_state(&mut self, from: &mut Self) {
        std::mem::swap(&mut self.taste, &mut from.taste);
        self.audible = from.audible;
        self.audio_device = from.audio_device.take();
        self.audio_devices = std::mem::take(&mut from.audio_devices);
        self.input_device = from.input_device.take();
        self.input_devices = std::mem::take(&mut from.input_devices);
        self.audio_sample_rate = from.audio_sample_rate;
        self.audio_buffer_size = from.audio_buffer_size;
        self.audio_host = std::mem::take(&mut from.audio_host);
        self.latency_offset_ms = from.latency_offset_ms;
        self.display_name = from.display_name.take();
        self.library_folders = std::mem::take(&mut from.library_folders);
        self.plugins = std::mem::take(&mut from.plugins);
    }

    fn new_project(&mut self) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("new_project")?;
        let mut core = Core::new();
        // Taste memory + Settings are app data, not project data —
        // carry them over the reset (same for `open_project` below).
        core.carry_app_state(self);
        *self = core;
        Ok(DispatchOk {
            value: json!({ "project": self.project() }),
            changed: true,
        })
    }

    fn save_project(&mut self, path: Option<&str>) -> Result<DispatchOk, CoreError> {
        let dir = match path {
            Some(p) => {
                let p = p.trim();
                if p.is_empty() {
                    return Err(invalid_args(
                        "path must not be empty. Example: {\"path\":\"/home/me/beats/song1\"}",
                    ));
                }
                PathBuf::from(p)
            }
            None => self.project_dir.clone().ok_or_else(|| {
                CoreError::new(
                    "no_project_path",
                    "no project path yet: pass path, e.g. {\"path\":\"/home/me/beats/song1\"}",
                )
            })?,
        };

        fs::create_dir_all(&dir).map_err(|e| {
            CoreError::new(
                "io",
                format!("cannot create project directory \"{}\": {e}", dir.display()),
            )
        })?;
        let bytes = self.doc.snapshot()?;
        // Atomic-ish save: write a temp file in the same dir, then rename.
        let target = dir.join(PROJECT_FILE);
        let tmp = dir.join(format!(".{PROJECT_FILE}.tmp"));
        fs::write(&tmp, &bytes).map_err(|e| {
            CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display()))
        })?;
        fs::rename(&tmp, &target).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot rename \"{}\" to \"{}\": {e}",
                    tmp.display(),
                    target.display()
                ),
            )
        })?;
        // Copy EVERY audio blob in the current media dir into
        // <dir>/audio/ next to the snapshot (files already there are
        // skipped), not just ones the live project references: an
        // undone import's blob must still be there when a redo (or a
        // synced op) brings the entry back. Then the media dir moves
        // with the project.
        let new_media = dir.join("audio");
        if self.media_dir != new_media && self.media_dir.is_dir() {
            let entries = fs::read_dir(&self.media_dir).map_err(|e| {
                CoreError::new(
                    "io",
                    format!(
                        "cannot read media dir \"{}\": {e}",
                        self.media_dir.display()
                    ),
                )
            })?;
            for entry in entries {
                let entry = entry.map_err(|e| {
                    CoreError::new(
                        "io",
                        format!(
                            "cannot read media dir \"{}\": {e}",
                            self.media_dir.display()
                        ),
                    )
                })?;
                // A media-dir blob is a file named by its BLAKE3 hex —
                // exactly 64 lowercase hex chars. Anything else
                // (a ".part" temp, a stray file) is left behind.
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if !is_blob_name(name) {
                    continue;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let dst = new_media.join(name);
                if dst.exists() {
                    continue;
                }
                fs::create_dir_all(&new_media).map_err(|e| {
                    CoreError::new(
                        "io",
                        format!("cannot create \"{}\": {e}", new_media.display()),
                    )
                })?;
                fs::copy(entry.path(), &dst).map_err(|e| {
                    CoreError::new(
                        "io",
                        format!(
                            "cannot copy audio \"{}\" into \"{}\": {e}",
                            entry.path().display(),
                            new_media.display()
                        ),
                    )
                })?;
            }
        }
        // Branches: each branch's doc as `branches/<id>.loro` (the live
        // doc is written under its id too — `project.loro` above is the
        // same content) plus `branches.json` with the metadata needed
        // to reattach them on open.
        self.save_branches(&dir)?;
        self.media_dir = new_media;
        self.project_dir = Some(dir.clone());
        Ok(DispatchOk {
            value: json!({ "path": dir.display().to_string(), "bytes": bytes.len() }),
            changed: false,
        })
    }

    fn open_project(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("open_project")?;
        let path = path.trim();
        if path.is_empty() {
            return Err(invalid_args(
                "path must not be empty. Example: {\"path\":\"/home/me/beats/song1\"}",
            ));
        }
        let dir = PathBuf::from(path);
        let file = dir.join(PROJECT_FILE);
        let bytes = fs::read(&file).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot open project: failed to read \"{}\": {e}",
                    file.display()
                ),
            )
        })?;
        let doc = ProjectDoc::from_snapshot(&bytes).map_err(|e| {
            CoreError::new(
                "invalid_snapshot",
                format!(
                    "\"{}\" is not a valid project snapshot: {e}",
                    file.display()
                ),
            )
        })?;
        let (branches, current_branch, load_warnings) = load_branches(&dir);
        let mut core = Core::wrap(doc, Some(dir.clone()));
        core.carry_app_state(self);
        *self = core;
        self.branches = branches;
        self.current_branch = current_branch;
        self.load_warnings = load_warnings;
        Ok(DispatchOk {
            value: json!({
                "path": dir.display().to_string(),
                "name": self.project().name,
            }),
            changed: true,
        })
    }

    /// `join`'s pre-flight check — the same unsaved-changes rule
    /// `new_project`/`open_project` use: the live project cannot be
    /// replaced while a `begin_tx` group is open. The host calls this
    /// before touching the network so a refused join leaves the
    /// session and the doc exactly as they were.
    pub fn check_joinable(&self) -> Result<(), CoreError> {
        self.require_no_tx("join")
    }

    /// `join`'s doc half: swap the live document for a fresh EMPTY one
    /// — no default-project seed, a new Loro peer id, a fresh undo
    /// stack, no remembered save dir, a fresh per-doc media dir — then
    /// the sync session pulls the host's full history into it. Same
    /// `*self =` swap path `new_project`/`open_project` use: taste
    /// memory and `audible` carry over, every other runtime field
    /// resets. Call [`check_joinable`](Self::check_joinable) first so
    /// a tx_open refusal happens before any network/session teardown.
    pub fn reset_for_join(&mut self) -> Result<(), CoreError> {
        self.require_no_tx("join")?;
        let mut core = Core::new_empty();
        core.carry_app_state(self);
        *self = core;
        Ok(())
    }

    /// `save_project`'s branch layout (architecture §3.2): one
    /// `branches/<id>.loro` snapshot per branch — the live doc under
    /// its own id too — plus `branches.json`
    /// `{"current","branches":[{id,name,base}]}` written
    /// temp-file-then-rename like `project.loro`.
    fn save_branches(&self, dir: &Path) -> Result<(), CoreError> {
        let branches_dir = dir.join(BRANCHES_DIR);
        fs::create_dir_all(&branches_dir).map_err(|e| {
            CoreError::new(
                "io",
                format!("cannot create \"{}\": {e}", branches_dir.display()),
            )
        })?;
        let mut metas = Vec::new();
        for (id, b) in &self.branches {
            let doc = self.branch_doc(id).ok_or_else(|| {
                CoreError::new(
                    "internal",
                    format!(
                        "branch \"{id}\" (\"{}\") has no document to snapshot",
                        b.name
                    ),
                )
            })?;
            let bytes = doc.snapshot()?;
            // `id` comes from `next_id`/validation — a plain file name,
            // never a path.
            let target = branches_dir.join(format!("{id}.loro"));
            let tmp = branches_dir.join(format!(".{id}.loro.tmp"));
            fs::write(&tmp, &bytes).map_err(|e| {
                CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display()))
            })?;
            fs::rename(&tmp, &target).map_err(|e| {
                CoreError::new(
                    "io",
                    format!(
                        "cannot rename \"{}\" to \"{}\": {e}",
                        tmp.display(),
                        target.display()
                    ),
                )
            })?;
            metas.push(json!({ "id": id, "name": b.name, "base": b.base }));
        }
        let meta = json!({ "current": self.current_branch, "branches": metas });
        let target = dir.join(BRANCHES_FILE);
        let tmp = dir.join(format!(".{BRANCHES_FILE}.tmp"));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(&meta).expect("branch meta serializes"),
        )
        .map_err(|e| CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display())))?;
        fs::rename(&tmp, &target).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot rename \"{}\" to \"{}\": {e}",
                    tmp.display(),
                    target.display()
                ),
            )
        })?;
        Ok(())
    }

    fn list_history(&mut self, limit: Option<u32>) -> Result<DispatchOk, CoreError> {
        let limit = limit.unwrap_or(HISTORY_DEFAULT_LIMIT);
        if limit == 0 || limit > HISTORY_MAX_LIMIT {
            return Err(invalid_args(format!(
                "limit must be between 1 and {HISTORY_MAX_LIMIT} (got {limit}). Example: {{\"limit\":50}}"
            )));
        }
        // doc.history() is oldest-first; the command returns newest
        // first. Hidden commits (chat) are in the doc and in
        // doc.history() but are not project-history moments — the
        // scrubber skips them.
        let mut entries: Vec<_> = self
            .doc
            .history()
            .into_iter()
            .filter(|e| !e.hidden)
            .collect();
        entries.reverse();
        entries.truncate(limit as usize);
        let entries: Vec<Value> = entries
            .iter()
            .map(|e| {
                json!({
                    "id": e.id,
                    "origin": e.origin.as_ref().map(ToString::to_string),
                    "message": e.message,
                    "timestamp": e.timestamp,
                    "peer": e.peer,
                })
            })
            .collect();
        Ok(DispatchOk {
            value: json!({ "entries": entries }),
            changed: false,
        })
    }

    /// `preview_moment`: resolves `moment` to a doc version and
    /// materializes it through [`ProjectDoc::fork_at`] — the
    /// materialized [`Project`] becomes the active preview the host
    /// compiles for the engine ([`Core::preview_project`]). A VIEW
    /// command: no doc write, not undoable, no history entry. `None`
    /// (or a missing `moment`) exits the preview.
    fn preview_moment(&mut self, moment: Option<&str>) -> Result<DispatchOk, CoreError> {
        let Some(id) = moment else {
            self.preview = None;
            return Ok(DispatchOk {
                value: json!({ "previewing": null, "message": "Live project" }),
                changed: false,
            });
        };
        let m = self.resolve_moment(id)?;
        let project = self
            .doc
            .fork_at(&m.frontiers)
            .map_err(|e| CoreError::new("loro", format!("cannot preview moment \"{id}\": {e}")))?
            .materialize()
            .project;
        self.preview = Some((id.to_string(), project));
        Ok(DispatchOk {
            value: json!({ "previewing": id, "message": m.message }),
            changed: false,
        })
    }

    /// `restore_moment`: writes the project state at `moment` back as
    /// NEW ops — one commit labeled `"Restore: <label>"`, one undo
    /// step; history stays append-only (nothing is deleted or
    /// rewritten). The applied diff skips `project.chat` so messages
    /// posted after the moment survive ([`ProjectDoc::diff_without_chat`]);
    /// every other root moves to the moment's state. Clears any active
    /// preview.
    fn restore_moment(&mut self, moment: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let m = self.resolve_moment(moment)?;
        let current = self.doc.state_frontiers();
        let diff = self
            .doc
            .diff_without_chat(&current, &m.frontiers)
            .map_err(|e| {
                CoreError::new("loro", format!("cannot restore moment \"{moment}\": {e}"))
            })?;
        let message = format!("Restore: {}", m.message);
        let before = self.doc.version();
        self.doc
            .commit_diff(origin.clone(), &message, diff)
            .map_err(|e| {
                CoreError::new("loro", format!("cannot restore moment \"{moment}\": {e}"))
            })?;
        let changed = self.note_committed(&before, &message);
        // The live doc now holds the restored state: exit any preview.
        self.preview = None;
        Ok(DispatchOk {
            value: json!({ "restored": moment, "label": m.message }),
            changed,
        })
    }

    /// Validates a `preview_moment`/`restore_moment` `moment` arg: the
    /// id must name a change's first op in this doc and be a
    /// non-hidden (project) change — a hidden `chat` commit is "not a
    /// project moment". Both errors list the newest valid ids so an
    /// LLM can fix the call through `list_history`.
    fn resolve_moment(&self, id: &str) -> Result<Moment, CoreError> {
        match self.doc.moment(id) {
            Some(m) if m.hidden => Err(invalid_args(format!(
                "\"{id}\" is not a project moment — it is a hidden commit (chat). Pick one of the non-hidden list_history entries ({{\"cmd\":\"list_history\",\"args\":{{}}}}). Newest valid ids: {}",
                self.recent_moment_ids(5)
            ))),
            Some(m) => Ok(m),
            None => Err(invalid_args(format!(
                "unknown history moment \"{id}\" — call list_history for the valid ids ({{\"cmd\":\"list_history\",\"args\":{{}}}}). Newest: {}",
                self.recent_moment_ids(5)
            ))),
        }
    }

    /// The `n` newest non-hidden history ids with their labels, for
    /// [`Core::resolve_moment`] errors — `"<id> (<label>)"` joined by
    /// `", "`, or `"(none)"`.
    fn recent_moment_ids(&self, n: usize) -> String {
        let mut entries: Vec<_> = self
            .doc
            .history()
            .into_iter()
            .filter(|e| !e.hidden)
            .collect();
        entries.reverse();
        let ids: Vec<String> = entries
            .iter()
            .take(n)
            .map(|e| format!("{} (\"{}\")", e.id, e.message))
            .collect();
        if ids.is_empty() {
            "(none)".to_string()
        } else {
            ids.join(", ")
        }
    }

    /// The `create_branch`/`fill_from_curve` name check: trimmed,
    /// 1–[`BRANCH_NAME_MAX_CHARS`] chars, unique (the error lists the
    /// existing names) and never a path (names name nothing on disk —
    /// `branches/<id>.loro` is keyed by the generated id — but the
    /// product rule is "branch names never contain paths"). Returns
    /// the trimmed name.
    fn check_branch_name(&self, name: &str) -> Result<String, CoreError> {
        let name = name.trim();
        let len = name.chars().count();
        if len == 0 || len > BRANCH_NAME_MAX_CHARS {
            return Err(invalid_args(format!(
                "branch name must be 1–{BRANCH_NAME_MAX_CHARS} characters (got {len}). Example: {{\"name\":\"idea-2\"}}"
            )));
        }
        if name == "."
            || name == ".."
            || name
                .chars()
                .any(|c| c == '/' || c == '\\' || c.is_control())
        {
            return Err(invalid_args(format!(
                "branch name \"{name}\" must not be a path — no \"/\", \"\\\", control characters, \".\" or \"..\". Pick a plain name like \"idea-2\""
            )));
        }
        if self.branches.values().any(|b| b.name == name) {
            return Err(invalid_args(format!(
                "branch name \"{name}\" already exists. Existing names: {}. Pick a different name",
                self.branch_names().join(", ")
            )));
        }
        Ok(name.to_string())
    }

    /// `create_branch`: forks the current branch's doc (or
    /// [`ProjectDoc::fork_at`] the moment's frontiers when
    /// `from_moment` is given) into a new named branch entry — the
    /// live doc is untouched.
    fn create_branch(
        &mut self,
        name: &str,
        from_moment: Option<&str>,
    ) -> Result<DispatchOk, CoreError> {
        let name = self.check_branch_name(name)?;
        let (doc, base) = match from_moment {
            Some(id) => {
                let m = self.resolve_moment(id)?;
                let doc = self.doc.fork_at(&m.frontiers).map_err(|e| {
                    CoreError::new("loro", format!("cannot fork at moment \"{id}\": {e}"))
                })?;
                let base = m.frontiers.iter().map(|i| i.to_string()).collect();
                (doc, base)
            }
            None => {
                let base = self
                    .doc
                    .state_frontiers()
                    .iter()
                    .map(|i| i.to_string())
                    .collect();
                (self.doc.fork(), base)
            }
        };
        let id = self.next_id();
        self.branches.insert(
            id.clone(),
            Branch {
                name: name.clone(),
                doc: Some(doc),
                base,
            },
        );
        Ok(DispatchOk {
            value: json!({ "branch_id": id, "name": name }),
            changed: false,
        })
    }

    /// `switch_branch`: the live doc becomes `branch`'s doc; the
    /// outgoing doc moves back into its own branch entry (no copy —
    /// the documents swap). Switching RESETS undo/redo: a fresh
    /// [`UndoManager`] binds to the new live doc, so `undo` never
    /// reaches into the other branch's edits. Any active preview is
    /// cleared; an open transaction refuses the call first.
    fn switch_branch(&mut self, branch: &str) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("switch_branch")?;
        let id = self.resolve_branch(branch)?;
        if id == self.current_branch {
            let name = self.branches[&id].name.clone();
            return Ok(DispatchOk {
                value: json!({ "current": id, "name": name, "already_current": true }),
                changed: false,
            });
        }
        let target_doc = self
            .branches
            .get_mut(&id)
            .and_then(|b| b.doc.take())
            .expect("a non-current branch entry always holds its doc");
        let outgoing = std::mem::replace(&mut self.current_branch, id.clone());
        let outgoing_doc = std::mem::replace(&mut self.doc, target_doc);
        self.branches
            .get_mut(&outgoing)
            .expect("the current branch entry always exists")
            .doc = Some(outgoing_doc);
        // The new live doc gets a fresh undo stack (documented: switch
        // resets undo/redo), and a preview snapshot from the old doc
        // is stale. Open merge conflicts are dropped too — they were
        // computed against the outgoing branch's docs.
        self.undo = Self::undo_manager(self.doc.raw_doc());
        self.undo_labels.clear();
        self.redo_labels.clear();
        self.preview = None;
        self.conflicts.clear();
        let name = self.branches[&id].name.clone();
        Ok(DispatchOk {
            value: json!({ "current": id, "name": name }),
            changed: true,
        })
    }

    /// `list_branches`: every branch with its fork-point `base` and
    /// current `heads`, both as `"<counter>@<peer>"` frontier ids in
    /// `list_history` style. Read-only.
    fn list_branches(&mut self) -> Result<DispatchOk, CoreError> {
        let branches: Vec<Value> = self
            .branches
            .iter()
            .map(|(id, b)| {
                let heads: Vec<String> = self
                    .branch_doc(id)
                    .map(|d| d.state_frontiers().iter().map(|i| i.to_string()).collect())
                    .unwrap_or_default();
                json!({ "id": id, "name": b.name, "base": b.base, "heads": heads })
            })
            .collect();
        Ok(DispatchOk {
            value: json!({ "current": self.current_branch, "branches": branches }),
            changed: false,
        })
    }

    /// `merge_branch`: imports `from`'s ops into `into`'s doc (Loro
    /// merges automatically — shared history dedupes) and appends ONE
    /// merge record labeled `"Merge <from> into <into>"` on `into`.
    /// [`Core::merge_doc_states`] returns the three materialized states
    /// C-130's semantic-conflict pass needs.
    fn merge_branch(
        &mut self,
        from: &str,
        into: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("merge_branch")?;
        let from_id = self.resolve_branch(from)?;
        let into_id = match into {
            Some(s) => self.resolve_branch(s)?,
            None => self.current_branch.clone(),
        };
        if from_id == into_id {
            return Err(invalid_args(format!(
                "cannot merge branch \"{from_id}\" into itself. Merge a different branch: pick `from` and `into` from list_branches — valid: {}",
                self.branch_list()
            )));
        }
        let (into_before, from_state, merged, base) = self.merge_doc_states(&from_id, &into_id)?;
        let changed_entities = changed_entity_count(&into_before, &merged);
        // The semantic-conflict pass (architecture §3.2): Loro already
        // merged — this re-finds the entities both sides changed
        // differently so the user/agent can pick a side. They replace
        // any still-open conflicts from an earlier merge (their entity
        // snapshots went stale with this merge). Conflicts are runtime
        // state only — never in the doc.
        self.conflicts = base.map_or_else(Vec::new, |b| {
            conflict::detect(
                &b,
                &into_before,
                &from_state,
                &merged,
                &into_id,
                &mut self.conflict_seq,
            )
        });
        let conflicts: Vec<Value> = self.conflicts.iter().map(Conflict::to_json).collect();
        let from_name = self.branches[&from_id].name.clone();
        let into_name = self.branches[&into_id].name.clone();
        let message = format!("Merge {from_name} into {into_name}");
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let record = LoroValue::Map(
            vec![
                (
                    "from".to_string(),
                    LoroValue::String(from_id.clone().into()),
                ),
                ("from_name".to_string(), LoroValue::String(from_name.into())),
                (
                    "into".to_string(),
                    LoroValue::String(into_id.clone().into()),
                ),
                ("into_name".to_string(), LoroValue::String(into_name.into())),
                ("at".to_string(), LoroValue::I64(at)),
            ]
            .into(),
        );
        self.branch_doc(&into_id)
            .expect("every resolved branch has a doc")
            .commit_merge(origin.clone(), &message, record)
            .map_err(|e| {
                CoreError::new("loro", format!("cannot record merge on \"{into_id}\": {e}"))
            })?;
        Ok(DispatchOk {
            value: json!({
                "merged": true,
                "from": from_id,
                "into": into_id,
                "changed_entities": changed_entities,
                "conflicts": conflicts,
            }),
            // Merging into the live branch moved the live doc (the
            // import plus the merge record); merging into a background
            // branch leaves it untouched.
            changed: into_id == self.current_branch,
        })
    }

    /// The merge mechanics for [`Core::merge_branch`] — and the C-130
    /// hook: imports `from`'s updates into `into`'s doc and returns
    /// `(into_before, from_state, merged, base)` — the materialized
    /// projects a semantic-conflict pass diffs to flag the same entity
    /// changed differently on both sides, plus the merge base: the two
    /// docs' common ancestor, computed as the intersection of their
    /// version vectors (the stored branch `base` frontiers are the
    /// fallback when the docs share no ops at all). `None` means no
    /// base could be materialized — detection is skipped then rather
    /// than diffing against a wrong ancestor.
    fn merge_doc_states(
        &self,
        from_id: &str,
        into_id: &str,
    ) -> Result<(Project, Project, Project, Option<Project>), CoreError> {
        let from_doc = self
            .branch_doc(from_id)
            .expect("every resolved branch has a doc");
        let into_doc = self
            .branch_doc(into_id)
            .expect("every resolved branch has a doc");
        let into_before = into_doc.materialize().project;
        let from_state = from_doc.materialize().project;
        // Captured BEFORE the import — afterwards into's vv covers
        // from's ops too and the intersection is the merge base.
        let into_vv = into_doc.raw_doc().oplog_vv();
        let from_vv = from_doc.raw_doc().oplog_vv();
        let bytes = from_doc.export_updates(&[]).map_err(|e| {
            CoreError::new("loro", format!("cannot export branch \"{from_id}\": {e}"))
        })?;
        into_doc.import_updates(&bytes).map_err(|e| {
            CoreError::new("loro", format!("cannot merge branch \"{from_id}\": {e}"))
        })?;
        let merged = into_doc.materialize().project;
        let base = self.merge_base(from_id, into_id, &into_vv, &from_vv);
        Ok((into_before, from_state, merged, base))
    }

    /// The merge base for [`Core::merge_doc_states`]: the project at
    /// the two docs' least common ancestor — `oplog_vv` intersection →
    /// frontiers → `fork_at` → materialize. The intersection covers
    /// every op both docs share, so it is a better base than the
    /// branch's recorded fork point after repeated merges. Falls back
    /// to `from`'s then `into`'s stored `base` frontiers, then `None`.
    /// Never fails: a missing or unparseable base just skips detection.
    fn merge_base(
        &self,
        from_id: &str,
        into_id: &str,
        into_vv: &loro::VersionVector,
        from_vv: &loro::VersionVector,
    ) -> Option<Project> {
        let into_doc = self.branch_doc(into_id)?;
        let lca = into_vv.intersection(from_vv);
        if let Ok(f) = into_doc.raw_doc().try_vv_to_frontiers(&lca) {
            if !f.is_empty() {
                if let Ok(d) = into_doc.fork_at(&f) {
                    return Some(d.materialize().project);
                }
            }
        }
        // Fallback: a branch's recorded fork point — `from` first (the
        // usual case: `from` forked off `into`), then `into`.
        for id in [from_id, into_id] {
            let Some(branch) = self.branches.get(id) else {
                continue;
            };
            let Some(doc) = self.branch_doc(id) else {
                continue;
            };
            let ids: Vec<loro::ID> = branch
                .base
                .iter()
                .filter_map(|s| loro::ID::try_from(s.as_str()).ok())
                .collect();
            if ids.is_empty() {
                continue;
            }
            if let Ok(d) = doc.fork_at(&loro::Frontiers::from(ids)) {
                return Some(d.materialize().project);
            }
        }
        None
    }

    /// `resolve_conflict`: writes the picked side of an open merge
    /// conflict onto the merge-target (`into`) branch's doc — ONE
    /// commit labeled `Resolve conflict: <entity> <entity_id>` through
    /// the normal path, so it is one history entry and one undo step
    /// when `into` is the live branch (a resolve on a background
    /// branch lands ops there the same way `merge_branch` does).
    /// Removes the conflict afterwards; a pick that changes nothing
    /// still consumes it (`changed:false`).
    fn resolve_conflict(
        &mut self,
        conflict_id: &str,
        pick: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("resolve_conflict")?;
        if pick != "ours" && pick != "theirs" {
            return Err(invalid_args(format!(
                "unknown pick \"{pick}\". Valid picks: \"ours\" (the merge-target branch's value) or \"theirs\" (the merged-in branch's value). Example: {{\"conflict_id\":\"{conflict_id}\",\"pick\":\"theirs\"}}"
            )));
        }
        let idx = self.conflicts.iter().position(|c| c.id == conflict_id);
        let Some(idx) = idx else {
            let open = self
                .conflicts
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(if open.is_empty() {
                format!(
                    "unknown conflict \"{conflict_id}\" — there are no open conflicts (merge_branch reports them and switch_branch/new_project/open_project clears them)"
                )
            } else {
                format!(
                    "unknown conflict \"{conflict_id}\". Open conflicts: {open} (see get_context → conflicts or merge_branch's returned \"conflicts\")"
                )
            }));
        };
        let c = &self.conflicts[idx];
        let message = format!("Resolve conflict: {} {}", c.entity, c.entity_id);
        let write = conflict::write_pick(&c.apply, &c.fields, pick);
        let on_live = c.branch == self.current_branch;
        let branch = c.branch.clone();
        let (entity, entity_id) = (c.entity, c.entity_id.clone());
        // Commit on the conflict's `into` doc. The live branch goes
        // through `Core::commit` so the resolve lands as a normal
        // undoable history entry; a background branch commits on its
        // own doc (no UndoManager bound there — same as merge_branch's
        // imported ops).
        let changed = if on_live {
            let before = self.doc.version();
            self.doc.commit(origin.clone(), &message, write)?;
            self.note_committed(&before, &message)
        } else {
            let doc = self.branch_doc(&branch).ok_or_else(|| {
                CoreError::new(
                    "loro",
                    format!("conflict \"{conflict_id}\"'s branch \"{branch}\" no longer exists"),
                )
            })?;
            let before = doc.version();
            doc.commit(origin.clone(), &message, write)?;
            doc.version() != before
        };
        self.conflicts.remove(idx);
        Ok(DispatchOk {
            value: json!({
                "resolved": conflict_id,
                "pick": pick,
                "entity": entity,
                "entity_id": entity_id,
                "open_conflicts": self.conflicts.len(),
            }),
            changed: on_live && changed,
        })
    }

    /// `branch` → branch id, matched by id first then by name
    /// (a user branch may be *named* `"main"` — the id wins). Unknown
    /// values error listing every valid `id ("name")` pair.
    fn resolve_branch(&self, branch: &str) -> Result<String, CoreError> {
        if self.branches.contains_key(branch) {
            return Ok(branch.to_string());
        }
        if let Some((id, _)) = self.branches.iter().find(|(_, b)| b.name == branch) {
            return Ok(id.clone());
        }
        Err(invalid_args(format!(
            "unknown branch \"{branch}\" — pass a branch id or name from list_branches ({{\"cmd\":\"list_branches\",\"args\":{{}}}}). Valid: {}",
            self.branch_list()
        )))
    }

    /// The doc behind a branch id: the live [`Core::doc`] for the
    /// current branch, the stored doc for every other.
    fn branch_doc(&self, id: &str) -> Option<&ProjectDoc> {
        if id == self.current_branch {
            Some(&self.doc)
        } else {
            self.branches.get(id).and_then(|b| b.doc.as_ref())
        }
    }

    /// Every branch as `id ("name")`, for error messages.
    fn branch_list(&self) -> String {
        self.branches
            .iter()
            .map(|(id, b)| format!("{id} (\"{}\")", b.name))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Every branch name, for the duplicate-name error.
    fn branch_names(&self) -> Vec<String> {
        self.branches
            .values()
            .map(|b| format!("\"{}\"", b.name))
            .collect()
    }

    /// `import_audio`: validates the source is a supported audio file
    /// and lands it in the media dir (see [`Core::prepare_audio`]),
    /// then writes its metadata entry in ONE commit. A hash already in
    /// `project.audio` dedups to the existing audio id.
    fn import_audio(&mut self, path: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(invalid_args(
                "path must not be empty. Example: {\"path\":\"/home/me/samples/break.wav\"}",
            ));
        }
        let src = PathBuf::from(path);
        if !src.is_file() {
            return Err(invalid_args(format!(
                "cannot import \"{path}\": not an existing file. Pass the path of a .wav or .mp3 on this machine. Example: {{\"path\":\"/home/me/samples/break.wav\"}}"
            )));
        }
        let prepared = self.prepare_audio(&src, "import")?;
        if let Some(audio_id) = prepared.existing_id {
            return Ok(DispatchOk {
                value: json!({ "audio_id": audio_id }),
                changed: false,
            });
        }
        let audio_id = self.next_id();
        let PreparedAudio {
            hash,
            name,
            info,
            next_order,
            ..
        } = prepared;
        let aid = audio_id.clone();
        self.commit(
            origin.clone(),
            &format!("Import audio \"{name}\""),
            move |root| write_audio_entry(root, &aid, &hash, &name, &info, None, next_order),
        )?;
        Ok(DispatchOk {
            value: json!({ "audio_id": audio_id }),
            changed: true,
        })
    }

    /// `replace_audio`: probes, hashes and copies `path` via
    /// [`Core::prepare_audio`], then updates the existing
    /// `project.audio[<audio>]` entry in place (`hash`, `name`,
    /// `sample_rate`, `channels`, `frames`), keeping its `id` and
    /// `order` so every clip take pointing at it follows automatically.
    fn replace_audio(
        &mut self,
        audio: &str,
        path: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let existing = project
            .audio
            .get(audio)
            .ok_or_else(|| unknown_audio_err(&project, audio))?;
        let cur_hash = existing.hash.clone();
        let cur_name = existing.name.clone();
        let cur_frames = existing.frames;

        let path = path.trim();
        if path.is_empty() {
            return Err(invalid_args(
                "path must not be empty. Example: {\"audio\":\"a3f9k1\",\"path\":\"/home/me/samples/break_v2.wav\"}",
            ));
        }
        let src = PathBuf::from(path);
        if !src.is_file() {
            return Err(invalid_args(format!(
                "cannot replace \"{path}\": not an existing file. Pass the path of a .wav or .mp3 on this machine. Example: {{\"audio\":\"{audio}\",\"path\":\"/home/me/samples/break_v2.wav\"}}"
            )));
        }
        let prepared = self.prepare_audio(&src, "replace")?;
        if prepared.hash == cur_hash {
            return Ok(DispatchOk {
                value: json!({
                    "audio_id": audio,
                    "hash": cur_hash,
                    "frames": cur_frames,
                }),
                changed: false,
            });
        }
        let PreparedAudio {
            hash, name, info, ..
        } = prepared;
        let aid = audio.to_string();
        let new_hash = hash.clone();
        let new_frames = info.frames;
        self.commit(
            origin.clone(),
            &format!("Replace audio \"{cur_name}\" with \"{name}\""),
            move |root| {
                let map = root.ensure_mergeable_map(K_AUDIO)?;
                let Some(ValueOrContainer::Container(Container::Map(am))) = map.get(&aid) else {
                    return Err(LoroError::ArgErr(
                        format!("audio \"{aid}\" is missing").into(),
                    ));
                };
                am.insert("hash", hash.clone())?;
                am.insert("name", name.clone())?;
                am.insert("sample_rate", i64::from(info.sample_rate))?;
                am.insert("channels", i64::from(info.channels))?;
                am.insert("frames", i64::try_from(info.frames).unwrap_or(i64::MAX))?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({
                "audio_id": audio,
                "hash": new_hash,
                "frames": new_frames,
            }),
            changed: true,
        })
    }

    /// The file half `import_audio` and [`Core::land_recording`]
    /// share: probes `src` (WAV or MP3 sniffed by content —
    /// [`crate::media::probe`]), streams it through a BLAKE3 hasher and
    /// copies it into the media dir under `<hash>` (no extension —
    /// decoders sniff content; a hash-named blob already there is
    /// skipped). The source is only ever read, never written or moved.
    /// When the hash is already in `project.audio` the result carries
    /// the existing audio id (dedup) — the blob is still restored when
    /// missing on this machine so `audio_path` resolves.
    fn prepare_audio(&self, src: &Path, verb: &str) -> Result<PreparedAudio, CoreError> {
        // Probe first: WAV via hound, MP3 via symphonia — sniffed by
        // content, never by the file name. Anything else errors with
        // `unsupported_audio` naming the formats that work.
        let info = crate::media::probe(src).map_err(|e| {
            CoreError::new(
                "unsupported_audio",
                format!("cannot {verb} \"{}\": {e}", src.display()),
            )
        })?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "audio".to_string());
        // The source is streamed through the hasher — a file is never
        // read whole into memory.
        let hash = hash_file(src)?;
        let project = self.doc.materialize().project;
        let existing_id = project
            .audio
            .values()
            .find(|a| a.hash == hash)
            .map(|a| a.id.clone());
        // The doc knows the content but the blob may be missing on
        // this machine (a synced doc, or an undone import's file that
        // was since removed): restore it so `audio_path` resolves.
        let dst = self.media_dir.join(&hash);
        if !dst.is_file() {
            self.copy_into_media(src, &dst)?;
        }
        Ok(PreparedAudio {
            existing_id,
            hash,
            name,
            info,
            next_order: next_audio_order(&project),
        })
    }

    /// Host API for the engine recorder (not a `Command`: the recorder
    /// output is a file only the host has): lands a finished recording
    /// `wav_path` on `track` at `start_tick`. The file goes through the
    /// same probe/hash/copy path as `import_audio` (the source is never
    /// moved or modified), its doc entry and the clip/take write happen
    /// in ONE commit — one undo step.
    ///
    /// Clip len is the file duration in ticks at the project tempo,
    /// rounded up (min 1). Take-stack rule: the take is appended to an
    /// existing audio clip only when the recording COVERS the clip's
    /// start (`start_tick <= clip.start < start_tick + len`) — then
    /// `src_offset_sec` is `(clip.start - start_tick)` in seconds, so
    /// file position 0 sounds exactly at `start_tick` and the clip
    /// extends to the recording's end when it runs past. Anything else
    /// lands as a NEW audio clip at `start_tick` — a recording
    /// beginning inside an existing clip could only stack with a
    /// negative source offset, which the take model cannot express,
    /// and silently misaligned audio never lands (overlapping clips
    /// on a track are allowed, like a manual `add_audio_clip`). The
    /// caller subtracts any input-latency compensation from
    /// `start_tick` before calling. Returns
    /// `{"clip":<id>,"take":<index>,"audio":<id>}`.
    pub fn land_recording(
        &mut self,
        track: &str,
        start_tick: u64,
        wav_path: &Path,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if !matches!(tr.kind, TrackKind::Audio { .. }) {
            return Err(not_audio_track_err(
                &project,
                tr,
                "a recording only lands on an audio track",
            ));
        }
        if start_tick > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "start_tick must be between 0 and {} ticks (got {start_tick})",
                i64::MAX
            )));
        }
        if !wav_path.is_file() {
            return Err(invalid_args(format!(
                "cannot land recording: \"{}\" is not an existing file — pass the WAV the recorder just wrote",
                wav_path.display()
            )));
        }
        let prepared = self.prepare_audio(wav_path, "land recording")?;
        // File duration → ticks at the project tempo, rounded up so a
        // recording never loses its tail; a sub-tick file still gets a
        // playable minimum of 1.
        let secs = prepared.info.frames as f64 / f64::from(prepared.info.sample_rate);
        let len = (secs * project.tempo_bpm * f64::from(PPQ) / 60.0)
            .ceil()
            .clamp(1.0, i64::MAX as f64) as u64;
        if start_tick as u128 + len as u128 > i64::MAX as u128 {
            return Err(invalid_args(format!(
                "start_tick {start_tick} plus the file's {len} ticks exceeds the maximum tick {}",
                i64::MAX
            )));
        }
        let rec_end = start_tick + len;
        // The take stack target: the first audio clip whose START the
        // recording covers (`start_tick <= clip.start < rec_end`). A
        // take can only keep the file aligned when the recording
        // begins at or before the clip's start — a mid-clip start
        // would need a negative src_offset, so it lands as a new clip.
        let target = tr.clips.iter().find_map(|c| match c {
            Clip::AudioClip {
                id,
                start,
                len: clen,
                takes,
                ..
            } if start_tick <= *start && *start < rec_end => {
                Some((id.clone(), *start, *clen, takes.len()))
            }
            _ => None,
        });
        let audio_id = prepared
            .existing_id
            .clone()
            .unwrap_or_else(|| self.next_id());
        match target {
            Some((clip_id, clip_start, clip_len, take_count)) => {
                // The guard above guarantees `start_tick <= clip_start`:
                // the file is `clip_start - start_tick` seconds in at
                // the clip's start, so file position 0 sounds exactly
                // at `start_tick` — never misaligned.
                let src_offset = ticks_to_secs(clip_start - start_tick, project.tempo_bpm);
                let new_len = clip_len.max(rec_end - clip_start);
                let take_idx = take_count as i64;
                let PreparedAudio {
                    existing_id,
                    hash,
                    name,
                    info,
                    next_order,
                } = prepared;
                let cid = clip_id.clone();
                let aid = audio_id.clone();
                self.commit(
                    origin.clone(),
                    &format!("Land take {take_idx} on clip \"{cid}\""),
                    move |root| {
                        if existing_id.is_none() {
                            write_audio_entry(root, &aid, &hash, &name, &info, None, next_order)?;
                        }
                        let cm = clip_map(root, &cid)?;
                        let takes = match cm.get("takes") {
                            Some(ValueOrContainer::Container(Container::List(l))) => l,
                            _ => cm.insert_container("takes", LoroList::new())?,
                        };
                        let tm = takes.push_container(LoroMap::new())?;
                        tm.insert("audio", aid)?;
                        tm.insert("src_offset_sec", src_offset)?;
                        cm.insert("active", take_idx)?;
                        if new_len != clip_len {
                            cm.insert("len", new_len as i64)?;
                        }
                        Ok(())
                    },
                )?;
                Ok(DispatchOk {
                    value: json!({ "clip": clip_id, "take": take_idx, "audio": audio_id }),
                    changed: true,
                })
            }
            None => {
                let clip_id = self.next_id();
                let PreparedAudio {
                    existing_id,
                    hash,
                    name,
                    info,
                    next_order,
                } = prepared;
                let cid = clip_id.clone();
                let aid = audio_id.clone();
                let tid = tr.id.clone();
                let tname = tr.name.clone();
                self.commit(
                    origin.clone(),
                    &format!("Land recording on \"{tname}\""),
                    move |root| {
                        if existing_id.is_none() {
                            write_audio_entry(root, &aid, &hash, &name, &info, None, next_order)?;
                        }
                        let clips = clips_container(root, &tid)?;
                        let cm = clips.push_container(LoroMap::new())?;
                        cm.insert("type", "audio_clip")?;
                        cm.insert("id", cid)?;
                        cm.insert("start", start_tick as i64)?;
                        cm.insert("len", len as i64)?;
                        cm.insert("gain_db", 0.0_f64)?;
                        cm.insert("fade_in", 0_i64)?;
                        cm.insert("fade_out", 0_i64)?;
                        cm.insert("fade_curve", "linear")?;
                        cm.insert("muted", false)?;
                        cm.insert("active", 0_i64)?;
                        let takes = cm.insert_container("takes", LoroList::new())?;
                        let tm = takes.push_container(LoroMap::new())?;
                        tm.insert("audio", aid)?;
                        tm.insert("src_offset_sec", 0.0_f64)?;
                        Ok(())
                    },
                )?;
                Ok(DispatchOk {
                    value: json!({ "clip": clip_id, "take": 0, "audio": audio_id }),
                    changed: true,
                })
            }
        }
    }

    /// Copies `src` into the media dir as `dst`, through a temp name +
    /// rename so a crash never leaves a half-written blob under its
    /// hash. The media dir is created lazily on first use. `dst` is
    /// skipped when it already exists (same content — it is named by
    /// hash).
    fn copy_into_media(&self, src: &Path, dst: &Path) -> Result<(), CoreError> {
        fs::create_dir_all(&self.media_dir).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot create media dir \"{}\": {e}",
                    self.media_dir.display()
                ),
            )
        })?;
        let tmp = dst.with_extension("part");
        {
            let mut input = io::BufReader::new(fs::File::open(src).map_err(|e| {
                CoreError::new("io", format!("cannot read \"{}\": {e}", src.display()))
            })?);
            let mut output = io::BufWriter::new(fs::File::create(&tmp).map_err(|e| {
                CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display()))
            })?);
            io::copy(&mut input, &mut output).map_err(|e| {
                CoreError::new(
                    "io",
                    format!("cannot copy \"{}\" into the media dir: {e}", src.display()),
                )
            })?;
            output.flush().map_err(|e| {
                CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display()))
            })?;
        }
        fs::rename(&tmp, dst).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot rename \"{}\" to \"{}\": {e}",
                    tmp.display(),
                    dst.display()
                ),
            )
        })
    }

    /// `split_stems` validation every host shares: resolves `audio` to
    /// the blob's on-disk path and normalizes `stems` to model order
    /// ([`STEM_NAMES`]).
    ///
    /// An unknown audio id lists the valid ids (from `get_context` →
    /// `project.audio`); a doc entry whose blob has not synced to this
    /// machine is `audio_not_synced`; a bad, duplicated or empty stem
    /// list names the four valid stems.
    ///
    /// `audio` may also be an audio clip id: the split covers the
    /// region that clip's active take plays. `range` slices the file
    /// (audio id) or that region (clip id); either makes the split
    /// partial, landing its clips where that audio plays.
    pub fn validate_split_stems(
        &self,
        audio: &str,
        stems: Option<&[String]>,
        range: Option<SecRange>,
    ) -> Result<StemSplit, CoreError> {
        let project = self.doc.materialize().project;
        // A clip id → its take's audio and the seconds window it plays.
        let clip = match find_clip(&project, audio) {
            Some((
                _,
                Clip::AudioClip {
                    takes,
                    active,
                    start,
                    len,
                    ..
                },
            )) => {
                let take = &takes[(*active).min(takes.len() - 1)];
                Some((take.clone(), *start, ticks_to_secs(*len, project.tempo_bpm)))
            }
            _ => None,
        };
        let audio = clip.as_ref().map_or(audio, |(t, _, _)| t.audio.as_str());
        let file = project.audio.get(audio).ok_or_else(|| {
            let known = project
                .audio
                .values()
                .map(|a| format!("{} (\"{}\")", a.id, a.name))
                .collect::<Vec<_>>()
                .join(", ");
            invalid_args(if known.is_empty() {
                format!(
                    "unknown audio \"{audio}\": the project has no audio yet. Import a file with import_audio, then pass its id from get_context → project.audio"
                )
            } else {
                format!(
                    "unknown audio \"{audio}\". Valid audio ids (get_context → project.audio): {known} — or pass an audio clip id to split just its region. {}",
                    audio_clip_groups(&project)
                )
            })
        })?;
        let path = self.audio_path(audio).ok_or_else(|| {
            CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{audio}\" (\"{}\") has not synced to this machine yet — its blob is still being fetched. split_stems needs the file on this machine; retry once sync finishes",
                    file.name
                ),
            )
        })?;
        let picked = match stems {
            None => STEM_NAMES.iter().map(|s| s.to_string()).collect(),
            Some([]) => {
                return Err(invalid_args(format!(
                    "stems must not be empty — pass a subset of [{}] or omit it for all four",
                    STEM_NAMES.join(", ")
                )));
            }
            Some(list) => {
                let mut seen = HashSet::new();
                for s in list {
                    if !STEM_NAMES.contains(&s.as_str()) {
                        return Err(invalid_args(format!(
                            "unknown stem \"{s}\". Valid stems: {} — pass a subset or omit `stems` for all four",
                            STEM_NAMES.join(", ")
                        )));
                    }
                    if !seen.insert(s.as_str()) {
                        return Err(invalid_args(format!(
                            "duplicate stem \"{s}\" — pass each of {} at most once",
                            STEM_NAMES.join(", ")
                        )));
                    }
                }
                // Normalized to model order, not request order.
                STEM_NAMES
                    .iter()
                    .filter(|n| seen.contains(*n))
                    .map(|s| s.to_string())
                    .collect()
            }
        };
        // Window in seconds into the file + where the stem clips land.
        let rate = file.sample_rate.max(1);
        let (file_range, at) = match (&clip, range) {
            (None, None) => (None, None),
            (None, Some(r)) => {
                let (lo, hi) = sec_range_bounds(file.frames as usize, rate, r)?;
                let (s, e) = (lo as f64 / f64::from(rate), hi as f64 / f64::from(rate));
                (Some((s, e)), Some(audio_sec_to_tick(&project, audio, s)))
            }
            (Some((take, start, clip_sec)), r) => {
                let n = (clip_sec * f64::from(rate)).round() as usize;
                let (lo, hi) = match r {
                    Some(r) => sec_range_bounds(n, rate, r)?,
                    None => (0, n),
                };
                let (s, e) = (lo as f64 / f64::from(rate), hi as f64 / f64::from(rate));
                let off = take.src_offset_sec;
                (
                    Some((off + s, off + e)),
                    Some(start + secs_to_ticks(s, project.tempo_bpm)),
                )
            }
        };
        Ok(StemSplit {
            path,
            audio: audio.to_string(),
            stems: picked,
            file_range,
            at,
        })
    }

    /// The host-side landing of a finished `split_stems` job: every
    /// `(stem, wav_path)` pair becomes a `project.audio` entry derived
    /// from `source_audio`, a new audio track named
    /// `"<source name without extension> <stem>"`, and one clip on it
    /// starting at the source's first clip start (tick 0 when the
    /// source has no clip) covering the file's full length — ALL in
    /// ONE commit, one undo step ("Split stems: <source name>"), so a
    /// cancelled or failed job never leaves half-made tracks.
    ///
    /// Each file goes through the same probe/hash/copy path as
    /// `import_audio` ([`Core::prepare_audio`] — the source is only
    /// read). A stem whose hash already lives in `project.audio`
    /// under this exact derivation (`derived_from {audio:source,
    /// kind:"stem:<stem>"}`) reuses that entry — re-landing the same
    /// result stays dedup'd; otherwise a fresh entry is written so
    /// provenance is never lost to an unrelated same-bytes import.
    ///
    /// Everything is validated — the source id exists, `stems` is
    /// non-empty with unique valid names, every path is a readable
    /// sniffable audio file — BEFORE the first doc write, so a bad
    /// input leaves the project untouched. Inside an agent
    /// `begin_tx`/`end_tx` the commit groups with the rest of the tx
    /// like any other write. Returns one [`StemTrack`] per input
    /// stem, in input order.
    pub fn add_stem_tracks(
        &mut self,
        source_audio: &str,
        stems: &[(String, PathBuf)],
        at: Option<u64>,
        origin: &Origin,
    ) -> Result<Vec<StemTrack>, CoreError> {
        let project = self.doc.materialize().project;
        let source = project
            .audio
            .get(source_audio)
            .ok_or_else(|| unknown_audio_err(&project, source_audio))?;
        if stems.is_empty() {
            return Err(invalid_args(
                "stems must not be empty — add_stem_tracks lands one track per (stem, path) pair",
            ));
        }
        // Track name base: the source file's basename minus its
        // extension ("song.wav" → "song drums").
        let base = Path::new(&source.name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "audio".to_string());
        // Validate every stem + probe/hash/copy every file BEFORE the
        // first doc write: a bad input leaves the project untouched.
        let mut seen = HashSet::new();
        let mut prepared = Vec::with_capacity(stems.len());
        for (stem, path) in stems {
            if !STEM_NAMES.contains(&stem.as_str()) {
                return Err(invalid_args(format!(
                    "unknown stem \"{stem}\". Valid stems: {}",
                    STEM_NAMES.join(", ")
                )));
            }
            if !seen.insert(stem.as_str()) {
                return Err(invalid_args(format!(
                    "duplicate stem \"{stem}\" — add_stem_tracks lands one track per stem, pass each of {} at most once",
                    STEM_NAMES.join(", ")
                )));
            }
            if !path.is_file() {
                return Err(invalid_args(format!(
                    "stem \"{stem}\" file \"{}\" is not an existing file — pass the WAVs the split job wrote",
                    path.display()
                )));
            }
            prepared.push((stem, self.prepare_audio(path, "land stem")?));
        }
        // The source's earliest clip start on any track (any take in a
        // clip's stack counts — the source was placed there), else 0.
        // A partial split passes its own `at`.
        let start = at.unwrap_or_else(|| {
            project
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter())
                .filter_map(|c| match c {
                    Clip::AudioClip { start, takes, .. }
                        if takes.iter().any(|t| t.audio == source_audio) =>
                    {
                        Some(*start)
                    }
                    _ => None,
                })
                .min()
                .unwrap_or(0)
        });
        // Ids, names and clip lengths up front — still before any write.
        struct Landing {
            stem: String,
            kind: String,
            name: String,
            audio_id: String,
            write_entry: bool,
            order: u64,
            track_id: String,
            clip_id: String,
            len: u64,
            prepared: PreparedAudio,
        }
        let mut landings = Vec::with_capacity(prepared.len());
        // Every entry written in the one commit still gets its own
        // order: the prepare-time `next_order` plus a per-commit count.
        let mut written = 0u64;
        for (stem, p) in prepared {
            let kind = format!("stem:{stem}");
            // Reuse the entry only when it IS this stem's provenance
            // (a re-landed job); a same-bytes unrelated import keeps
            // its own entry and the stem gets a fresh one.
            let reuse = p
                .existing_id
                .as_ref()
                .and_then(|id| project.audio.get(id))
                .is_some_and(|a| {
                    a.derived_from
                        .as_ref()
                        .is_some_and(|d| d.audio == source_audio && d.kind == kind)
                });
            let audio_id = if reuse {
                p.existing_id.clone().expect("reuse implies existing_id")
            } else {
                self.next_id()
            };
            let write_entry = !reuse;
            let order = if write_entry {
                let o = p.next_order.saturating_add(written);
                written += 1;
                o
            } else {
                0
            };
            let mut name = format!("{base} {stem}");
            if name.chars().count() > NAME_MAX_CHARS {
                // Trim the source part so "<base> <stem>" still fits.
                let keep = NAME_MAX_CHARS.saturating_sub(stem.chars().count() + 1);
                let trimmed = base.chars().take(keep).collect::<String>();
                name = format!("{} {stem}", trimmed.trim_end());
            }
            let len = ((p.info.frames as f64 / f64::from(p.info.sample_rate))
                * project.tempo_bpm
                * f64::from(PPQ)
                / 60.0)
                .round()
                .clamp(1.0, i64::MAX as f64) as u64;
            landings.push(Landing {
                stem: stem.clone(),
                kind,
                name,
                audio_id,
                write_entry,
                order,
                track_id: self.next_id(),
                clip_id: self.next_id(),
                len,
                prepared: p,
            });
        }
        let result: Vec<StemTrack> = landings
            .iter()
            .map(|l| StemTrack {
                stem: l.stem.clone(),
                track_id: l.track_id.clone(),
                audio_id: l.audio_id.clone(),
                clip_id: l.clip_id.clone(),
            })
            .collect();
        let track_count = project.tracks.len();
        let source_id = source_audio.to_string();
        self.commit(
            origin.clone(),
            &format!("Split stems: {base}"),
            move |root| {
                for (i, l) in landings.into_iter().enumerate() {
                    let Landing {
                        kind,
                        name,
                        audio_id,
                        write_entry,
                        order,
                        track_id,
                        clip_id,
                        len,
                        prepared,
                        ..
                    } = l;
                    if write_entry {
                        write_audio_entry(
                            root,
                            &audio_id,
                            &prepared.hash,
                            &prepared.name,
                            &prepared.info,
                            Some((&source_id, &kind)),
                            order,
                        )?;
                    }
                    // Same layout `add_track` kind:"audio" writes, appended
                    // at the end, with the stem clip inside its clips list.
                    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                    let tm = tracks.insert_container(tracks.len(), LoroMap::new())?;
                    tm.insert("id", track_id)?;
                    tm.insert("name", name)?;
                    tm.insert(
                        "color",
                        i64::from(((track_count + i) % TRACK_COLOR_COUNT as usize) as u8),
                    )?;
                    tm.insert("role", "other")?;
                    tm.insert("kind", "audio")?;
                    tm.insert("arm", false)?;
                    tm.insert("monitor", false)?;
                    let clips = tm.insert_container("clips", LoroList::new())?;
                    tm.insert("mute", false)?;
                    tm.insert("solo", false)?;
                    let sm = tm.ensure_mergeable_map(K_STRIP)?;
                    write_strip(&sm, &Strip::default(), false)?;
                    // Same layout `add_audio_clip` writes.
                    let cm = clips.push_container(LoroMap::new())?;
                    cm.insert("type", "audio_clip")?;
                    cm.insert("id", clip_id)?;
                    cm.insert("start", start as i64)?;
                    cm.insert("len", len as i64)?;
                    cm.insert("gain_db", 0.0_f64)?;
                    cm.insert("fade_in", 0_i64)?;
                    cm.insert("fade_out", 0_i64)?;
                    cm.insert("fade_curve", "linear")?;
                    cm.insert("muted", false)?;
                    cm.insert("active", 0_i64)?;
                    let takes = cm.insert_container("takes", LoroList::new())?;
                    let tk = takes.push_container(LoroMap::new())?;
                    tk.insert("audio", audio_id)?;
                    tk.insert("src_offset_sec", 0.0_f64)?;
                }
                Ok(())
            },
        )?;
        Ok(result)
    }

    /// Resolve an audio id or audio clip id + optional `range` into a local
    /// blob path, audio id, display stem name, file window in seconds, and
    /// timeline start tick. Shared by `resynthesize_note`, `resynth_instrument`,
    /// and `match_synth`.
    pub fn validate_audio_region(
        &self,
        audio: &str,
        range: Option<SecRange>,
    ) -> Result<AudioRegion, CoreError> {
        let project = self.doc.materialize().project;
        let clip = match find_clip(&project, audio) {
            Some((
                _,
                Clip::AudioClip {
                    takes,
                    active,
                    start,
                    len,
                    ..
                },
            )) => {
                let take = &takes[(*active).min(takes.len() - 1)];
                Some((take.clone(), *start, ticks_to_secs(*len, project.tempo_bpm)))
            }
            _ => None,
        };
        let audio_id = clip.as_ref().map_or(audio, |(t, _, _)| t.audio.as_str());
        let file = project.audio.get(audio_id).ok_or_else(|| {
            let known = project
                .audio
                .values()
                .map(|a| format!("{} (\"{}\")", a.id, a.name))
                .collect::<Vec<_>>()
                .join(", ");
            invalid_args(if known.is_empty() {
                format!(
                    "unknown audio \"{audio}\": the project has no audio yet. Import a file with import_audio, then pass its id from get_context → project.audio"
                )
            } else {
                format!(
                    "unknown audio \"{audio}\". Valid audio ids (get_context → project.audio): {known} — or pass an audio clip id. {}",
                    audio_clip_groups(&project)
                )
            })
        })?;
        let path = self.audio_path(audio_id).ok_or_else(|| {
            CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{audio_id}\" (\"{}\") has not synced to this machine yet — retry once sync finishes",
                    file.name
                ),
            )
        })?;
        let rate = file.sample_rate.max(1);
        let (file_range, at) = match (&clip, range) {
            (None, None) => (None, None),
            (None, Some(r)) => {
                let (lo, hi) = sec_range_bounds(file.frames as usize, rate, r)?;
                let (s, e) = (lo as f64 / f64::from(rate), hi as f64 / f64::from(rate));
                (Some((s, e)), Some(audio_sec_to_tick(&project, audio_id, s)))
            }
            (Some((take, start, clip_sec)), r) => {
                let n = (clip_sec * f64::from(rate)).round() as usize;
                let (lo, hi) = match r {
                    Some(r) => sec_range_bounds(n, rate, r)?,
                    None => (0, n),
                };
                let (s, e) = (lo as f64 / f64::from(rate), hi as f64 / f64::from(rate));
                let off = take.src_offset_sec;
                (
                    Some((off + s, off + e)),
                    Some(start + secs_to_ticks(s, project.tempo_bpm)),
                )
            }
        };
        let name = Path::new(&file.name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "audio".to_string());
        Ok(AudioRegion {
            path,
            audio_id: audio_id.to_string(),
            name,
            file_range,
            at,
        })
    }

    /// Sibling of [`Core::add_stem_tracks`] for landing a single derived audio
    /// file (such as `resynthesize_note`) as a new audio track + clip in ONE
    /// undo step. Returns `(audio_id, track_id, clip_id)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_derived_audio_track(
        &mut self,
        source_audio: &str,
        kind: &str,
        track_name: &str,
        wav_path: &Path,
        at: Option<u64>,
        commit_label: &str,
        origin: &Origin,
    ) -> Result<(String, String, String), CoreError> {
        let project = self.doc.materialize().project;
        if !project.audio.contains_key(source_audio) {
            return Err(unknown_audio_err(&project, source_audio));
        }
        if !wav_path.is_file() {
            return Err(invalid_args(format!(
                "derived audio file \"{}\" does not exist",
                wav_path.display()
            )));
        }
        let prepared = self.prepare_audio(wav_path, "land derived audio")?;
        let start = at.unwrap_or_else(|| {
            project
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter())
                .filter_map(|c| match c {
                    Clip::AudioClip { start, takes, .. }
                        if takes.iter().any(|t| t.audio == source_audio) =>
                    {
                        Some(*start)
                    }
                    _ => None,
                })
                .min()
                .unwrap_or(0)
        });
        let reuse = prepared
            .existing_id
            .as_ref()
            .and_then(|id| project.audio.get(id))
            .is_some_and(|a| {
                a.derived_from
                    .as_ref()
                    .is_some_and(|d| d.audio == source_audio && d.kind == kind)
            });
        let audio_id = if reuse {
            prepared
                .existing_id
                .clone()
                .expect("reuse implies existing_id")
        } else {
            self.next_id()
        };
        let write_entry = !reuse;
        let order = if write_entry { prepared.next_order } else { 0 };
        let name: String = track_name.chars().take(NAME_MAX_CHARS).collect();
        let len = ((prepared.info.frames as f64 / f64::from(prepared.info.sample_rate))
            * project.tempo_bpm
            * f64::from(PPQ)
            / 60.0)
            .round()
            .clamp(1.0, i64::MAX as f64) as u64;
        let track_id = self.next_id();
        let clip_id = self.next_id();
        let track_count = project.tracks.len();
        let source_id = source_audio.to_string();
        let kind_owned = kind.to_string();
        let audio_id_ret = audio_id.clone();
        let track_id_ret = track_id.clone();
        let clip_id_ret = clip_id.clone();
        self.commit(origin.clone(), commit_label, move |root| {
            if write_entry {
                write_audio_entry(
                    root,
                    &audio_id,
                    &prepared.hash,
                    &prepared.name,
                    &prepared.info,
                    Some((&source_id, &kind_owned)),
                    order,
                )?;
            }
            let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
            let tm = tracks.insert_container(tracks.len(), LoroMap::new())?;
            tm.insert("id", track_id)?;
            tm.insert("name", name)?;
            tm.insert(
                "color",
                i64::from((track_count % TRACK_COLOR_COUNT as usize) as u8),
            )?;
            tm.insert("role", "other")?;
            tm.insert("kind", "audio")?;
            tm.insert("arm", false)?;
            tm.insert("monitor", false)?;
            let clips = tm.insert_container("clips", LoroList::new())?;
            tm.insert("mute", false)?;
            tm.insert("solo", false)?;
            let sm = tm.ensure_mergeable_map(K_STRIP)?;
            write_strip(&sm, &Strip::default(), false)?;
            let cm = clips.push_container(LoroMap::new())?;
            cm.insert("type", "audio_clip")?;
            cm.insert("id", clip_id)?;
            cm.insert("start", start as i64)?;
            cm.insert("len", len as i64)?;
            cm.insert("gain_db", 0.0_f64)?;
            cm.insert("fade_in", 0_i64)?;
            cm.insert("fade_out", 0_i64)?;
            cm.insert("fade_curve", "linear")?;
            cm.insert("muted", false)?;
            cm.insert("active", 0_i64)?;
            let takes = cm.insert_container("takes", LoroList::new())?;
            let tk = takes.push_container(LoroMap::new())?;
            tk.insert("audio", audio_id)?;
            tk.insert("src_offset_sec", 0.0_f64)?;
            Ok(())
        })?;
        Ok((audio_id_ret, track_id_ret, clip_id_ret))
    }

    /// Land a playable [`Instrument::Resynth`] from a host-analyzed note model
    /// plus an optional derived ~30 ms attack WAV blob, all in ONE undo step.
    ///
    /// When `target_track` is `Some(id)`, replaces the instrument on that
    /// existing instrument track. When `None`, appends a new instrument track
    /// with a default pattern, slot, and bar-1 clip so a first-time user can
    /// play it immediately.
    #[allow(clippy::too_many_arguments)]
    pub fn land_resynth_instrument(
        &mut self,
        source_audio: &str,
        mut model: ResynthModel,
        attack_wav: Option<&Path>,
        target_track: Option<&str>,
        track_name: Option<&str>,
        origin: &Origin,
    ) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        if !project.audio.contains_key(source_audio) {
            return Err(unknown_audio_err(&project, source_audio));
        }
        let target_idx = if let Some(tid) = target_track {
            let idx = project
                .tracks
                .iter()
                .position(|t| t.id == tid)
                .ok_or_else(|| unknown_track_err(&project, tid))?;
            if !matches!(project.tracks[idx].kind, TrackKind::Instrument { .. }) {
                return Err(not_instrument_track_err(&project, &project.tracks[idx]));
            }
            Some(idx)
        } else {
            None
        };

        let attack_prep = if let Some(wav_path) = attack_wav {
            if !wav_path.is_file() {
                return Err(invalid_args(format!(
                    "attack splice WAV \"{}\" does not exist",
                    wav_path.display()
                )));
            }
            let p = self.prepare_audio(wav_path, "land resynth attack")?;
            let reuse = p
                .existing_id
                .as_ref()
                .and_then(|id| project.audio.get(id))
                .is_some_and(|a| {
                    a.derived_from
                        .as_ref()
                        .is_some_and(|d| d.audio == source_audio && d.kind == "resynth_attack")
                });
            let audio_id = if reuse {
                p.existing_id.clone().expect("reuse implies existing_id")
            } else {
                self.next_id()
            };
            model.attack_audio = Some(audio_id.clone());
            Some((audio_id, !reuse, p))
        } else {
            None
        };

        let attack_audio_id = model.attack_audio.clone();
        let source_id = source_audio.to_string();
        let label = format!("Resynth instrument: {}", model.source_name);

        if let Some(idx) = target_idx {
            let track_id = project.tracks[idx].id.clone();
            let tid_ret = track_id.clone();
            self.commit(origin.clone(), &label, move |root| {
                if let Some((aid, write_entry, p)) = attack_prep {
                    if write_entry {
                        write_audio_entry(
                            root,
                            &aid,
                            &p.hash,
                            &p.name,
                            &p.info,
                            Some((&source_id, "resynth_attack")),
                            p.next_order,
                        )?;
                    }
                }
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(idx) else {
                    return Ok(());
                };
                let im = tm.insert_container("instrument", LoroMap::new())?;
                write_resynth_instrument(&im, &model)?;
                Ok(())
            })?;
            Ok(json!({
                "track_id": tid_ret,
                "attack_audio_id": attack_audio_id,
                "pattern_id": Value::Null,
                "slot_id": Value::Null,
                "clip_id": Value::Null,
            }))
        } else {
            let track_id = self.next_id();
            let pattern_id = self.next_id();
            let slot_id = self.next_id();
            let clip_id = self.next_id();
            let track_count = project.tracks.len();
            let name: String = track_name
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Resynth: {}", model.source_name))
                .chars()
                .take(NAME_MAX_CHARS)
                .collect();
            let pat_name = format!("Pattern {}", project.patterns.len() + 1);
            let tid_ret = track_id.clone();
            let pid_ret = pattern_id.clone();
            let sid_ret = slot_id.clone();
            let cid_ret = clip_id.clone();

            self.commit(origin.clone(), &label, move |root| {
                if let Some((aid, write_entry, p)) = attack_prep {
                    if write_entry {
                        write_audio_entry(
                            root,
                            &aid,
                            &p.hash,
                            &p.name,
                            &p.info,
                            Some((&source_id, "resynth_attack")),
                            p.next_order,
                        )?;
                    }
                }
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                let pm = patterns.insert_container(&pattern_id, LoroMap::new())?;
                pm.insert("id", pattern_id.as_str())?;
                pm.insert("name", pat_name.as_str())?;
                pm.insert("length_ticks", DEFAULT_PATTERN_LEN as i64)?;
                pm.insert("swing", 0.0_f64)?;
                pm.insert("origin", "manual")?;
                pm.insert_container("notes", LoroList::new())?;
                pm.insert_container("row_lengths", LoroMap::new())?;

                let slots = root.ensure_mergeable_map(K_SLOTS)?;
                let sl = slots.insert_container(&slot_id, LoroMap::new())?;
                sl.insert("id", slot_id.as_str())?;
                sl.insert("active", 0_i64)?;
                let variants = sl.insert_container("variants", LoroList::new())?;
                variants.push(pattern_id.as_str())?;

                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                let tm = tracks.insert_container(tracks.len(), LoroMap::new())?;
                tm.insert("id", track_id.as_str())?;
                tm.insert("name", name.as_str())?;
                tm.insert(
                    "color",
                    i64::from((track_count % TRACK_COLOR_COUNT as usize) as u8),
                )?;
                tm.insert("role", "lead")?;
                tm.insert("kind", "instrument")?;
                let im = tm.insert_container("instrument", LoroMap::new())?;
                write_resynth_instrument(&im, &model)?;
                let clips = tm.insert_container("clips", LoroList::new())?;
                let cm = clips.push_container(LoroMap::new())?;
                cm.insert("type", "pattern_clip")?;
                cm.insert("id", clip_id.as_str())?;
                cm.insert("slot", slot_id.as_str())?;
                cm.insert("start", 0_i64)?;
                cm.insert("len", DEFAULT_PATTERN_LEN as i64)?;
                cm.insert("offset", 0_i64)?;
                cm.insert("muted", false)?;
                tm.insert("mute", false)?;
                tm.insert("solo", false)?;
                let sm = tm.ensure_mergeable_map(K_STRIP)?;
                write_strip(&sm, &Strip::default(), false)?;
                Ok(())
            })?;
            Ok(json!({
                "track_id": tid_ret,
                "attack_audio_id": attack_audio_id,
                "pattern_id": pid_ret,
                "slot_id": sid_ret,
                "clip_id": cid_ret,
            }))
        }
    }

    /// `sculpt_resynth`: validate and apply edits to an `Instrument::Resynth`
    /// track's model in ONE undo step.
    #[allow(clippy::too_many_arguments)]
    fn sculpt_resynth(
        &mut self,
        track: &str,
        partial_gains: Option<&[PartialGainEdit]>,
        brightness: Option<f64>,
        decay_stretch: Option<f64>,
        freeze_sec: Option<f64>,
        unfreeze: bool,
        morph_amount: Option<f64>,
        attack_ms: Option<f64>,
        origin: Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let idx = project
            .tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument {
            instrument: Instrument::Resynth { model },
        } = &project.tracks[idx].kind
        else {
            let resynth_ids: Vec<String> = project
                .tracks
                .iter()
                .filter(|t| {
                    matches!(
                        &t.kind,
                        TrackKind::Instrument {
                            instrument: Instrument::Resynth { .. }
                        }
                    )
                })
                .map(|t| format!("{} (\"{}\")", t.id, t.name))
                .collect();
            return Err(invalid_args(if resynth_ids.is_empty() {
                format!(
                    "track \"{track}\" is not a resynth instrument and the project has no resynth tracks yet — create one with resynth_instrument first"
                )
            } else {
                format!(
                    "track \"{track}\" is not a resynth instrument. Valid resynth tracks: {}",
                    resynth_ids.join(", ")
                )
            }));
        };

        let mut next = model.clone();
        if let Some(edits) = partial_gains {
            let n = next.partials.len();
            for e in edits {
                if e.index >= n {
                    return Err(invalid_args(format!(
                        "partial index {} out of range — this model has {n} partials (valid indices 0..={})",
                        e.index,
                        n.saturating_sub(1)
                    )));
                }
                if !e.gain.is_finite() || e.gain < 0.0 || e.gain > RESYNTH_PARTIAL_GAIN_MAX {
                    return Err(invalid_args(format!(
                        "partial gain {} out of range — must be finite in 0.0..={RESYNTH_PARTIAL_GAIN_MAX}",
                        e.gain
                    )));
                }
                next.partials[e.index].gain = e.gain as f32;
            }
        }
        if let Some(b) = brightness {
            if !b.is_finite() || !(RESYNTH_BRIGHTNESS_MIN..=RESYNTH_BRIGHTNESS_MAX).contains(&b) {
                return Err(invalid_args(format!(
                    "brightness {b} out of range — must be finite in {RESYNTH_BRIGHTNESS_MIN}..={RESYNTH_BRIGHTNESS_MAX} dB/oct"
                )));
            }
            next.brightness = b as f32;
        }
        if let Some(d) = decay_stretch {
            if !d.is_finite() || !(RESYNTH_DECAY_MIN..=RESYNTH_DECAY_MAX).contains(&d) {
                return Err(invalid_args(format!(
                    "decay_stretch {d} out of range — must be finite in {RESYNTH_DECAY_MIN}..={RESYNTH_DECAY_MAX}"
                )));
            }
            next.decay_stretch = d as f32;
        }
        if unfreeze {
            next.freeze_sec = None;
        } else if let Some(ft) = freeze_sec {
            let max_t = f64::from(next.duration_sec);
            if !ft.is_finite() || ft < 0.0 || ft > max_t + 1e-4 {
                return Err(invalid_args(format!(
                    "freeze_sec {ft} out of range — must be finite in 0.0..={max_t:.3} s (or pass unfreeze: true)"
                )));
            }
            next.freeze_sec = Some((ft as f32).clamp(0.0, next.duration_sec));
        }
        if let Some(m) = morph_amount {
            if !m.is_finite() || !(0.0..=1.0).contains(&m) {
                return Err(invalid_args(format!(
                    "morph_amount {m} out of range — must be finite in 0.0..=1.0"
                )));
            }
            next.morph_amount = m as f32;
        }
        if let Some(a) = attack_ms {
            if !a.is_finite() || !(0.0..=RESYNTH_ATTACK_MAX_MS).contains(&a) {
                return Err(invalid_args(format!(
                    "attack_ms {a} out of range — must be finite in 0.0..={RESYNTH_ATTACK_MAX_MS} ms"
                )));
            }
            next.attack_ms = a as f32;
        }

        if next == *model {
            return Ok(DispatchOk {
                value: json!({
                    "track_id": track,
                    "brightness": next.brightness,
                    "decay_stretch": next.decay_stretch,
                    "freeze_sec": next.freeze_sec,
                    "morph_amount": next.morph_amount,
                    "attack_ms": next.attack_ms,
                }),
                changed: false,
            });
        }

        let summary_model = next.clone();
        self.commit(origin, "Sculpt resynth", move |root| {
            let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
            let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(idx) else {
                return Ok(());
            };
            let im = tm.insert_container("instrument", LoroMap::new())?;
            write_resynth_instrument(&im, &next)?;
            Ok(())
        })?;

        Ok(DispatchOk {
            value: json!({
                "track_id": track,
                "brightness": summary_model.brightness,
                "decay_stretch": summary_model.decay_stretch,
                "freeze_sec": summary_model.freeze_sec,
                "morph_amount": summary_model.morph_amount,
                "attack_ms": summary_model.attack_ms,
            }),
            changed: true,
        })
    }

    /// Host-side landing for `set_resynth_morph_target`: attaches a secondary
    /// compact note model to an existing `Instrument::Resynth` track in ONE
    /// undo step.
    pub fn land_resynth_morph_target(
        &mut self,
        track: &str,
        target: ResynthMorphTarget,
        amount: Option<f64>,
        origin: &Origin,
    ) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        let idx = project
            .tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument {
            instrument: Instrument::Resynth { model },
        } = &project.tracks[idx].kind
        else {
            return Err(invalid_args(format!(
                "track \"{track}\" is not a resynth instrument — create one with resynth_instrument first"
            )));
        };
        let mut next = model.clone();
        if let Some(a) = amount {
            if !a.is_finite() || !(0.0..=1.0).contains(&a) {
                return Err(invalid_args(format!(
                    "amount {a} out of range — must be finite in 0.0..=1.0"
                )));
            }
            next.morph_amount = a as f32;
        } else if next.morph_amount <= 0.0 {
            next.morph_amount = 0.5;
        }
        let target_name = target.source_name.clone();
        let target_partials = target.partials.len();
        next.morph_target = Some(Box::new(target));
        let morph_amount = next.morph_amount;

        self.commit(
            origin.clone(),
            &format!("Set morph target: {target_name}"),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(idx) else {
                    return Ok(());
                };
                let im = tm.insert_container("instrument", LoroMap::new())?;
                write_resynth_instrument(&im, &next)?;
                Ok(())
            },
        )?;
        Ok(json!({
            "track_id": track,
            "target_name": target_name,
            "target_partials": target_partials,
            "morph_amount": morph_amount,
        }))
    }

    /// Validate that `track` exists and uses the DVN-1 Osmium voice
    /// (`Instrument::Synth` with `synth_model == 1.0`), returning its current
    /// param map. Errors list valid Osmium tracks or how to load Osmium.
    pub fn validate_osmium_track(&self, track: &str) -> Result<BTreeMap<String, f64>, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if let TrackKind::Instrument {
            instrument: Instrument::Synth { params },
        } = &tr.kind
        {
            if params.get("synth_model").copied().unwrap_or(0.0) >= 0.5 {
                return Ok(params.clone());
            }
        }
        let osmium_tracks: Vec<String> = project
            .tracks
            .iter()
            .filter(|t| {
                matches!(
                    &t.kind,
                    TrackKind::Instrument {
                        instrument: Instrument::Synth { params }
                    } if params.get("synth_model").copied().unwrap_or(0.0) >= 0.5
                )
            })
            .map(|t| format!("{} (\"{}\")", t.id, t.name))
            .collect();
        Err(invalid_args(if osmium_tracks.is_empty() {
            format!(
                "track \"{track}\" (\"{}\") does not use the DVN-1 Osmium voice. Load Osmium first with set_instrument {{\"track\":\"{track}\",\"preset\":\"osmium\"}} (or add_track with instrument_preset \"osmium\")",
                tr.name
            )
        } else {
            format!(
                "track \"{track}\" (\"{}\") does not use the DVN-1 Osmium voice. Valid Osmium tracks: {} — or load Osmium on \"{track}\" with set_instrument {{\"track\":\"{track}\",\"preset\":\"osmium\"}}",
                tr.name,
                osmium_tracks.join(", ")
            )
        }))
    }

    /// Write a batch of validated synth params onto `track` in ONE undo step
    /// (used by `match_synth`).
    pub fn set_synth_params_batch(
        &mut self,
        track: &str,
        updates: &BTreeMap<String, f64>,
        commit_label: &str,
        origin: &Origin,
    ) -> Result<(), CoreError> {
        let project = self.doc.materialize().project;
        let idx = project
            .tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument {
            instrument: Instrument::Synth { .. },
        } = &project.tracks[idx].kind
        else {
            return Err(invalid_args(format!(
                "track \"{track}\" is not a synth track"
            )));
        };
        let mut clamped: Vec<(String, f64)> = Vec::with_capacity(updates.len());
        for (id, &val) in updates {
            let Some(desc) = synth_param(id) else {
                continue;
            };
            if !val.is_finite() {
                continue;
            }
            let v = match desc.kind {
                ParamKind::Int => val.round().clamp(desc.min, desc.max),
                ParamKind::Float => val.clamp(desc.min, desc.max),
            };
            clamped.push((id.clone(), v));
        }
        self.commit(origin.clone(), commit_label, move |root| {
            let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
            let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(idx) else {
                return Ok(());
            };
            let Some(ValueOrContainer::Container(Container::Map(im))) = tm.get("instrument") else {
                return Ok(());
            };
            let pm = match im.get("params") {
                Some(ValueOrContainer::Container(Container::Map(m))) => m,
                _ => im.insert_container("params", LoroMap::new())?,
            };
            for (k, v) in clamped {
                pm.insert(&k, v)?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// `hum_to_notes` validation every host shares: exactly one of
    /// `audio`|`record_bars`, `record_bars` in
    /// 1..=[`CAPTURE_RECORD_BARS_MAX`], `audio` resolving to the
    /// blob's on-disk path, and `track` a melodic instrument track
    /// (synth, melodic sampler or slicer — a kit or audio track
    /// errors and lists the melodic track ids with their kinds).
    /// Returns what the host transcribes or records.
    pub fn validate_hum_to_notes(
        &self,
        track: &str,
        audio: Option<&str>,
        record_bars: Option<u32>,
    ) -> Result<CaptureSource, CoreError> {
        let project = self.doc.materialize().project;
        let source = self.capture_source(&project, "hum_to_notes", audio, record_bars)?;
        melodic_track(&project, track)?;
        Ok(source)
    }

    /// `beatbox_to_pattern` validation every host shares: same source
    /// rules as [`Core::validate_hum_to_notes`]; `track` must be a
    /// kit-sampler track (any other kind errors and lists the kit
    /// track ids).
    pub fn validate_beatbox_to_pattern(
        &self,
        track: &str,
        audio: Option<&str>,
        record_bars: Option<u32>,
    ) -> Result<CaptureSource, CoreError> {
        let project = self.doc.materialize().project;
        let source = self.capture_source(&project, "beatbox_to_pattern", audio, record_bars)?;
        kit_track_for(&project, track)?;
        Ok(source)
    }

    /// The `audio`|`record_bars` source check `hum_to_notes` and
    /// `beatbox_to_pattern` share: exactly one of the two,
    /// `record_bars` in 1..=[`CAPTURE_RECORD_BARS_MAX`], and `audio`
    /// resolving to the blob's on-disk path (`audio_not_synced`
    /// while it fetches).
    fn capture_source(
        &self,
        project: &Project,
        cmd: &str,
        audio: Option<&str>,
        record_bars: Option<u32>,
    ) -> Result<CaptureSource, CoreError> {
        if audio.is_some() == record_bars.is_some() {
            return Err(invalid_args(if audio.is_some() {
                format!(
                    "{cmd} takes exactly one of `audio` or `record_bars`, not both — drop one: `audio` transcribes an imported file, `record_bars` records 1–{CAPTURE_RECORD_BARS_MAX} bars from the input"
                )
            } else {
                format!(
                    "{cmd} needs one of `audio` (an id from get_context → project.audio) or `record_bars` (1–{CAPTURE_RECORD_BARS_MAX} bars to record from the input)"
                )
            }));
        }
        if let Some(bars) = record_bars {
            if !(1..=CAPTURE_RECORD_BARS_MAX).contains(&bars) {
                return Err(invalid_args(format!(
                    "record_bars must be between 1 and {CAPTURE_RECORD_BARS_MAX} (got {bars}). Example: {{\"track\":\"{}\",\"record_bars\":4}}",
                    "TRACK_ID"
                )));
            }
            return Ok(CaptureSource::RecordBars(bars));
        }
        let audio = audio.expect("exactly-one checked above");
        let file = project
            .audio
            .get(audio)
            .ok_or_else(|| unknown_audio_err(project, audio))?;
        let path = self.audio_path(audio).ok_or_else(|| {
            CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{audio}\" (\"{}\") has not synced to this machine yet — its blob is still being fetched. {cmd} needs the file on this machine; retry once sync finishes",
                    file.name
                ),
            )
        })?;
        Ok(CaptureSource::Audio(path))
    }

    /// The host-side landing of `hum_to_notes` (docs/product.md
    /// §6.15): the host's pitch model produced `notes` (seconds from
    /// the take's start) — they quantize to the 16th grid, optionally
    /// snap into the project key (`key_snap`), and land as the NEW
    /// active alternative in the slot of the track's earliest clip
    /// with [`PatternOrigin::Hum`]. A track with no clip gets a slot
    /// plus a pattern clip at tick 0. The pattern runs at least the
    /// slot's current length and covers the notes' end rounded up to
    /// whole bars, capped at 64 bars — a longer take errors (pass a
    /// shorter audio). ALL in ONE commit, one undo step ("Hum to
    /// notes") with the requester's origin; a bad input leaves the
    /// doc untouched. Returns the new pattern's id.
    ///
    /// `track` must be a melodic instrument track — the same check
    /// [`Core::validate_hum_to_notes`] runs. Every note that survives
    /// quantize must not leave the result empty: nothing-to-land
    /// errors rather than writing an empty alternative.
    pub fn land_hum(
        &mut self,
        track: &str,
        notes: &[HumNote],
        key_snap: bool,
        origin: &Origin,
    ) -> Result<String, CoreError> {
        let project = self.doc.materialize().project;
        let tr = melodic_track(&project, track)?;
        // Materialize guarantees the stored key root + scale parse.
        let (root_pc, _) =
            theory::parse_root(&project.key.root).expect("materialized key root is always valid");
        let (_, scale) = theory::parse_scale(&project.key.scale)
            .expect("materialized key scale is always valid");
        let key_pcs: Vec<u8> = scale.iter().map(|i| (root_pc + i) % 12).collect();
        let notes = capture::hum_to_notes(notes, project.tempo_bpm, key_snap, &key_pcs);
        if notes.is_empty() {
            return Err(invalid_args(
                "the take produced no usable notes — nothing survived quantize (empty detection, out-of-range pitches or negative times). Pass a clearer take or a different audio",
            ));
        }
        self.land_capture(&project, tr, notes, CaptureKind::Hum, 0, origin)
    }

    /// `transcribe_audio` validation every host shares, run BEFORE the
    /// model: `track` is melodic, `quantize`/`min_key`/`max_key`
    /// parse, then `source` (audio id or audio clip id) decodes and
    /// `range` slices it. Returns the mono material, its rate and the
    /// landing options for [`Core::land_transcription`].
    #[allow(clippy::too_many_arguments)]
    pub fn validate_transcribe_audio(
        &self,
        track: &str,
        source: &str,
        range: Option<SecRange>,
        quantize: Option<&str>,
        min_key: Option<u8>,
        max_key: Option<u8>,
        key_snap: Option<bool>,
    ) -> Result<(Vec<f32>, u32, TranscribeOpts), CoreError> {
        let project = self.doc.materialize().project;
        melodic_track(&project, track)?;
        let grid = match quantize.unwrap_or("16th") {
            "16th" => STEP_TICKS,
            "16th_triplet" => 160,
            "8th_triplet" => 320,
            "off" => 0,
            other => {
                return Err(invalid_args(format!(
                    "unknown quantize \"{other}\" — pass \"16th\" (default), \"16th_triplet\", \"8th_triplet\" or \"off\""
                )))
            }
        };
        let (min_key, max_key) = (min_key.unwrap_or(0), max_key.unwrap_or(127));
        if max_key > 127 || min_key > max_key {
            return Err(invalid_args(format!(
                "min_key/max_key must satisfy 0 <= min_key <= max_key <= 127 (got {min_key}..{max_key}) — e.g. 28..55 for a bass line"
            )));
        }
        let (mono, rate, tick0) = self.decode_source(&project, source, "transcribe_audio")?;
        let (lo, hi) = match range {
            Some(r) => sec_range_bounds(mono.len(), rate, r)?,
            None => (0, mono.len()),
        };
        // Refuse before the (slow) model: the result must fit one pattern.
        let max_sec = ticks_to_secs(PATTERN_LEN_MAX, project.tempo_bpm);
        let dur = (hi - lo) as f64 / f64::from(rate);
        if dur > max_sec + 1e-6 {
            return Err(invalid_args(format!(
                "the source is {dur:.1} s but one transcription holds at most {} bars = {max_sec:.1} s at {} BPM — pass a range of at most that, e.g. {{\"start_sec\":0,\"end_sec\":{max_sec:.1}}}, then transcribe the rest with later ranges",
                PATTERN_LEN_MAX / BAR_TICKS,
                project.tempo_bpm
            )));
        }
        let at = tick0 + secs_to_ticks(lo as f64 / f64::from(rate), project.tempo_bpm);
        Ok((
            mono[lo..hi].to_vec(),
            rate,
            TranscribeOpts {
                key_snap: key_snap.unwrap_or(false),
                grid,
                min_key,
                max_key,
                at,
            },
        ))
    }

    /// The host-side landing of `transcribe_audio`: keeps the notes in
    /// `min_key..=max_key`, quantizes on `grid` (optionally snapping
    /// into the project key) and lands them like [`Core::land_hum`] —
    /// a new alternative, ONE undo step — except that a track without a
    /// pattern clip gets its new clip at `at`. Returns the pattern id
    /// and the note count.
    pub fn land_transcription(
        &mut self,
        track: &str,
        notes: &[HumNote],
        opts: &TranscribeOpts,
        origin: &Origin,
    ) -> Result<(String, usize), CoreError> {
        let project = self.doc.materialize().project;
        let tr = melodic_track(&project, track)?;
        let (root_pc, _) =
            theory::parse_root(&project.key.root).expect("materialized key root is always valid");
        let (_, scale) = theory::parse_scale(&project.key.scale)
            .expect("materialized key scale is always valid");
        let key_pcs: Vec<u8> = scale.iter().map(|i| (root_pc + i) % 12).collect();
        let kept: Vec<HumNote> = notes
            .iter()
            .filter(|n| (opts.min_key..=opts.max_key).contains(&n.midi))
            .copied()
            .collect();
        let notes =
            capture::notes_on_grid(&kept, project.tempo_bpm, opts.key_snap, &key_pcs, opts.grid);
        if notes.is_empty() {
            return Err(invalid_args(format!(
                "no notes detected in MIDI {}..{} — widen min_key/max_key, pick a louder range, or transcribe a stem (split_stems) instead of the full mix",
                opts.min_key, opts.max_key
            )));
        }
        let count = notes.len();
        let id = self.land_capture(
            &project,
            tr,
            notes,
            CaptureKind::Transcribe,
            opts.at,
            origin,
        )?;
        Ok((id, count))
    }

    /// The host-side landing of `beatbox_to_pattern`: the host's
    /// onset + classifier produced `hits` (seconds + kick/snare/hat
    /// labels) — they map onto the kit's pads by sample name (a
    /// missing pad errors and lists the kit's pads), quantize to
    /// one-step notes on the 16th grid and land as the NEW active
    /// alternative in the slot of the track's earliest clip with
    /// [`PatternOrigin::Beatbox`]. Same slot/length rules as
    /// [`Core::land_hum`]: ONE commit, one undo step ("Beatbox to
    /// pattern"); returns the new pattern's id.
    ///
    /// `track` must be a kit-sampler track — the same check
    /// [`Core::validate_beatbox_to_pattern`] runs.
    pub fn land_beatbox(
        &mut self,
        track: &str,
        hits: &[BeatHit],
        origin: &Origin,
    ) -> Result<String, CoreError> {
        let project = self.doc.materialize().project;
        let (tr, pads) = kit_track_for(&project, track)?;
        // Resolve only the labels the take actually uses — a take
        // without snare hits never needs a snare pad.
        let mut keys = BTreeMap::new();
        for h in hits {
            if let std::collections::btree_map::Entry::Vacant(e) = keys.entry(h.label) {
                e.insert(beatbox_pad(&tr.id, pads, h.label)?);
            }
        }
        let notes = capture::beat_hits_to_notes(hits, project.tempo_bpm, &keys);
        if notes.is_empty() {
            return Err(invalid_args(
                "the take produced no usable hits — nothing survived quantize (empty detection or negative times). Pass a clearer take or a different audio",
            ));
        }
        self.land_capture(&project, tr, notes, CaptureKind::Beatbox, 0, origin)
    }

    /// `land_hum`/`land_beatbox`'s shared write: `notes` (already
    /// quantized, ids blank) become a fresh pattern that lands as the
    /// NEW active alternative in the slot of `tr`'s earliest pattern
    /// clip — or, when the track has no clip, in a fresh slot with a
    /// pattern clip at tick 0. The new pattern's length is the larger
    /// of the slot's current pattern length and the notes' end
    /// rounded up to whole bars — beyond [`PATTERN_LEN_MAX`] (64
    /// bars) the call errors before any write. ONE commit, one undo
    /// step; returns the new pattern's id.
    fn land_capture(
        &mut self,
        project: &Project,
        tr: &Track,
        mut notes: Vec<Note>,
        kind: CaptureKind,
        at: u64,
        origin: &Origin,
    ) -> Result<String, CoreError> {
        // The slot of the track's earliest clip — only a pattern clip
        // whose slot resolves to this track counts.
        let slot = tr
            .clips
            .iter()
            .filter_map(|c| match c {
                Clip::PatternClip { slot, start, .. } => project
                    .slots
                    .get(slot)
                    .filter(|s| s.track == tr.id)
                    .map(|s| (*start, s)),
                _ => None,
            })
            .min_by_key(|(start, _)| *start)
            .map(|(_, s)| s);
        let notes_end = notes.iter().map(|n| n.start + n.len).max().unwrap_or(0);
        let need_len = notes_end.div_ceil(BAR_TICKS) * BAR_TICKS;
        let existing: HashSet<&str> = project.patterns.values().map(|p| p.name.as_str()).collect();
        let name = numbered_name(&existing, kind.name_prefix());
        for n in &mut notes {
            n.id = self.next_id();
        }
        let pat_id = self.next_id();
        let too_long = || {
            invalid_args(format!(
                "the take's notes run to {} bars — past the {}-bar pattern cap. Pass a shorter audio, a `range` (transcribe_audio) or fewer record_bars so the result fits",
                need_len / BAR_TICKS,
                PATTERN_LEN_MAX / BAR_TICKS
            ))
        };
        match slot {
            Some(sl) => {
                // Materialize guarantees a non-empty `variants`, an
                // in-range `active`, and that every variant resolves.
                let active = &project.patterns[&sl.variants[sl.active]];
                let length = active.length_ticks.max(need_len);
                if length > PATTERN_LEN_MAX {
                    return Err(too_long());
                }
                let mut new_pat = active.clone();
                new_pat.id = pat_id.clone();
                new_pat.name = name;
                new_pat.length_ticks = length;
                new_pat.notes = notes;
                new_pat.origin = kind.origin();
                new_pat.performance = Performance::default();
                let index = sl.variants.len();
                let sid = sl.id.clone();
                let pid_in = pat_id.clone();
                self.commit(origin.clone(), kind.commit_label(), move |root| {
                    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                    write_pattern_map(&patterns, &new_pat)?;
                    let sm = slot_map(root, &sid)?;
                    variants_container(&sm)?.push(pid_in)?;
                    sm.insert("active", index as i64)?;
                    Ok(())
                })?;
            }
            None => {
                let length = DEFAULT_PATTERN_LEN.max(need_len);
                if length > PATTERN_LEN_MAX {
                    return Err(too_long());
                }
                let new_pat = Pattern {
                    id: pat_id.clone(),
                    name,
                    length_ticks: length,
                    swing: 0.0,
                    row_lengths: BTreeMap::new(),
                    notes,
                    origin: kind.origin(),
                    performance: Performance::default(),
                };
                let slot_id = self.next_id();
                let clip_id = self.next_id();
                let tid = tr.id.clone();
                let sid = slot_id.clone();
                let pid_in = pat_id.clone();
                self.commit(origin.clone(), kind.commit_label(), move |root| {
                    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                    write_pattern_map(&patterns, &new_pat)?;
                    let slots = root.ensure_mergeable_map(K_SLOTS)?;
                    let sm = slots.insert_container(&sid, LoroMap::new())?;
                    sm.insert("id", sid.clone())?;
                    sm.insert("track", tid.clone())?;
                    let variants = sm.insert_container("variants", LoroList::new())?;
                    variants.push(pid_in)?;
                    sm.insert("active", 0_i64)?;
                    sm.insert("keeper", LoroValue::Null)?;
                    let clips = clips_container(root, &tid)?;
                    let cm = clips.push_container(LoroMap::new())?;
                    cm.insert("type", "pattern_clip")?;
                    cm.insert("id", clip_id)?;
                    cm.insert("slot", sid)?;
                    cm.insert("start", at as i64)?;
                    cm.insert("len", length as i64)?;
                    cm.insert("offset", 0_i64)?;
                    cm.insert("muted", false)?;
                    Ok(())
                })?;
            }
        }
        Ok(pat_id)
    }

    /// `add_track`: the command builds the preset's instrument — the
    /// body comes from [`INSTRUMENT_PRESETS`]
    /// (`list_instruments_and_presets` reports the same table).
    /// [`Core::seed_default_project`] reuses this with [`DEFAULT_PADS`]
    /// for the smaller default-project kit.
    fn add_track(
        &mut self,
        kind: &str,
        instrument_preset: Option<&str>,
        name: Option<&str>,
        index: Option<u32>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if kind == "audio" {
            return self.add_audio_track(instrument_preset, name, index, origin);
        }
        // An unknown preset resolves to the starter kit here but still
        // errors inside `add_track_with_instrument` (the kind check comes
        // first there, keeping the arg-error order unchanged).
        let body = instrument_preset
            .and_then(resolve_preset)
            .map_or(PresetBody::Kit(STARTER_KIT), |p| p.body);
        self.add_track_with_instrument(
            kind,
            instrument_preset,
            name,
            index,
            TrackSpec {
                body,
                seed_mixer: false,
            },
            origin,
        )
    }

    /// `add_track` with `kind:"audio"`: an audio track takes no
    /// `instrument_preset` (an error when given — presets apply to
    /// instrument tracks only) and defaults to the name "Audio" and
    /// role "other". Writes the track map (`arm`/`monitor` false, no
    /// instrument) in ONE commit — one undo step.
    fn add_audio_track(
        &mut self,
        instrument_preset: Option<&str>,
        name: Option<&str>,
        index: Option<u32>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if let Some(p) = instrument_preset {
            return Err(invalid_args(format!(
                "instrument_preset \"{p}\" does not apply to audio tracks — omit it. Valid presets ({}) are for kind \"instrument\". Example: {{\"kind\":\"audio\"}}",
                preset_id_list()
            )));
        }
        let project = self.doc.materialize().project;
        let existing: HashSet<&str> = project.tracks.iter().map(|t| t.name.as_str()).collect();
        let name = match name {
            Some(n) => check_name(n, "name")?,
            None => unique_name(&existing, "Audio"),
        };
        let color = i64::from(project.tracks.len() as u8 % TRACK_COLOR_COUNT);
        let track_id = self.next_id();
        let pos = index.map_or(project.tracks.len(), |i| i as usize);
        let tid = track_id.clone();
        self.commit(
            origin.clone(),
            &format!("Add track \"{name}\""),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                // pos was computed from the materialized model; clamp
                // again in case unmaterializable garbage hides list
                // elements.
                let pos = pos.min(tracks.len());
                let tm = tracks.insert_container(pos, LoroMap::new())?;
                tm.insert("id", tid)?;
                tm.insert("name", name)?;
                tm.insert("color", color)?;
                tm.insert("role", "other")?;
                tm.insert("kind", "audio")?;
                tm.insert("arm", false)?;
                tm.insert("monitor", false)?;
                tm.insert_container("clips", LoroList::new())?;
                tm.insert("mute", false)?;
                tm.insert("solo", false)?;
                let sm = tm.ensure_mergeable_map(K_STRIP)?;
                write_strip(&sm, &Strip::default(), false)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track_id }),
            changed: true,
        })
    }

    /// [`Core::seed_default_project`]'s entry point: the kit path with
    /// an explicit pad table (`DEFAULT_PADS`) — `seed_mixer: true`, so
    /// the stock returns + master land inside the same commit.
    fn add_track_with_pads(
        &mut self,
        kind: &str,
        instrument_preset: Option<&str>,
        name: Option<&str>,
        index: Option<u32>,
        pads_def: &[(u8, &str, u8)],
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        self.add_track_with_instrument(
            kind,
            instrument_preset,
            name,
            index,
            TrackSpec {
                body: PresetBody::Kit(pads_def),
                seed_mixer: true,
            },
            origin,
        )
    }

    /// Validates args and writes the whole track map (instrument +
    /// empty clips list + default strip) in ONE commit so it is one
    /// history entry / one undo step. `spec.body` is what the track's
    /// instrument is built from: a kit layout (`(key, sample name,
    /// choke group)` rows), synth param overrides on top of the
    /// [`SYNTH_PARAMS`] defaults, or a melodic sample + root.
    /// `spec.seed_mixer` (only via [`Core::add_track_with_pads`] from
    /// `seed_default_project`) also writes the stock "Reverb"/"Delay"
    /// returns and the master strip inside the same commit — the
    /// seeded defaults stay ONE non-undoable initial state.
    fn add_track_with_instrument(
        &mut self,
        kind: &str,
        instrument_preset: Option<&str>,
        name: Option<&str>,
        index: Option<u32>,
        spec: TrackSpec<'_>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if kind != "instrument" {
            return Err(invalid_args(format!(
                "kind must be \"instrument\" or \"audio\", got \"{kind}\". Examples: {{\"kind\":\"instrument\"}}, {{\"kind\":\"audio\"}}"
            )));
        }
        let preset = instrument_preset.unwrap_or("starter_kit");
        let Some(preset_row) = resolve_preset(preset) else {
            return Err(invalid_args(format!(
                "unknown instrument_preset \"{preset}\". Valid presets: {}. Example: {{\"kind\":\"instrument\",\"instrument_preset\":\"starter_kit\"}}",
                preset_id_list()
            )));
        };
        if matches!(preset_row.body, PresetBody::Slicer) {
            return Err(invalid_args(format!(
                "instrument_preset \"{preset}\" needs an imported audio file — add_track cannot take one. Add a plain instrument track first: {{\"kind\":\"instrument\"}}, then set_instrument: {{\"track\":\"<track_id>\",\"preset\":\"slicer\",\"audio\":\"<audio_id>\"}} (audio ids come from import_audio / get_context → project.audio)"
            )));
        }
        let project = self.doc.materialize().project;
        let existing: HashSet<&str> = project.tracks.iter().map(|t| t.name.as_str()).collect();
        let name = match name {
            Some(n) => check_name(n, "name")?,
            None => unique_name(&existing, &preset_row.track_name),
        };
        let color = i64::from(project.tracks.len() as u8 % TRACK_COLOR_COUNT);
        let track_id = self.next_id();
        // Pad ids are generated outside the commit so the closure stays
        // non-allocating policy-free (same as before — kit bodies only).
        let TrackSpec { body, seed_mixer } = spec;
        let pads: Vec<(String, u8, String, u8)> = match body {
            PresetBody::Kit(def) => def
                .iter()
                .map(|(key, sample, choke)| (self.next_id(), *key, format!("kit:{sample}"), *choke))
                .collect(),
            _ => Vec::new(),
        };
        let pos = index.map_or(project.tracks.len(), |i| i as usize);
        let tid = track_id.clone();
        let role = preset_row.role;
        // The seeded project also gets its stock mixer inside this
        // commit: "Reverb"/"Delay" returns (fully wet stock effects)
        // and the master limiter at −0.3 dBFS — same initial state as
        // the Drums track, no extra commit.
        let mixer = seed_mixer.then(|| {
            let (r1, f1, r2, f2, f3) = (
                self.next_id(),
                self.next_id(),
                self.next_id(),
                self.next_id(),
                self.next_id(),
            );
            let wet = |kind: EffectKind, id: String| {
                let mut fx = default_effect(kind, id);
                fx.params.insert("mix".to_string(), 1.0);
                fx
            };
            let buses = vec![
                ReturnBus {
                    id: r1,
                    name: "Reverb".to_string(),
                    strip: Strip {
                        fx: vec![wet(EffectKind::Reverb, f1)],
                        ..Strip::default()
                    },
                },
                ReturnBus {
                    id: r2,
                    name: "Delay".to_string(),
                    strip: Strip {
                        fx: vec![wet(EffectKind::Delay, f2)],
                        ..Strip::default()
                    },
                },
            ];
            let master = Strip {
                fx: vec![default_effect(EffectKind::Limiter, f3)],
                ..Strip::default()
            };
            (buses, master)
        });
        self.commit(
            origin.clone(),
            &format!("Add track \"{name}\""),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                // pos was computed from the materialized model; clamp again
                // in case unmaterializable garbage hides list elements.
                let pos = pos.min(tracks.len());
                let tm = tracks.insert_container(pos, LoroMap::new())?;
                tm.insert("id", tid)?;
                tm.insert("name", name)?;
                tm.insert("color", color)?;
                tm.insert("role", role)?;
                tm.insert("kind", "instrument")?;
                let im = tm.insert_container("instrument", LoroMap::new())?;
                write_instrument_body(&im, body, &pads, None)?;
                tm.insert_container("clips", LoroList::new())?;
                tm.insert("mute", false)?;
                tm.insert("solo", false)?;
                let sm = tm.ensure_mergeable_map(K_STRIP)?;
                write_strip(&sm, &Strip::default(), false)?;
                if let Some((buses, master)) = mixer {
                    seed_default_mixer(root, &buses, &master)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track_id }),
            changed: true,
        })
    }

    /// `remove_track`: deletes the track's movable-list element plus
    /// every slot it owns and every pattern only those slots hold, all
    /// inside ONE commit (one undo step restores the lot). Patterns a
    /// surviving slot also references stay — other tracks' data is
    /// never touched.
    fn remove_track(&mut self, track: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        // Slots this track owns and the pattern ids they hold.
        let slot_ids: Vec<String> = project
            .slots
            .values()
            .filter(|s| s.track == track)
            .map(|s| s.id.clone())
            .collect();
        let held: HashSet<&str> = project
            .slots
            .values()
            .filter(|s| s.track == track)
            .flat_map(|s| s.variants.iter().map(String::as_str))
            .collect();
        // A pattern another track's slot also holds is not removed.
        let kept: HashSet<&str> = project
            .slots
            .values()
            .filter(|s| s.track != track)
            .flat_map(|s| s.variants.iter().map(String::as_str))
            .collect();
        let drop_patterns: Vec<String> =
            held.difference(&kept).map(|id| (*id).to_string()).collect();
        let name = tr.name.clone();
        let tid = track.to_string();
        self.commit(
            origin.clone(),
            &format!("Remove track \"{name}\""),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                for i in 0..tracks.len() {
                    let is_track = matches!(
                        tracks.get(i),
                        Some(ValueOrContainer::Container(Container::Map(ref tm)))
                            if matches!(tm.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == tid)
                    );
                    if is_track {
                        tracks.delete(i, 1)?;
                        break;
                    }
                }
                let slots = root.ensure_mergeable_map(K_SLOTS)?;
                for id in &slot_ids {
                    slots.delete(id)?;
                }
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                for id in &drop_patterns {
                    patterns.delete(id)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "removed": true }),
            changed: true,
        })
    }

    /// `rename_track`: validates the id and the 1–100 char name, then
    /// writes `name` on the track map inside ONE commit. Same-name is
    /// a no-op (`changed:false`), like `rename_project`.
    fn rename_track(
        &mut self,
        track: &str,
        name: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let name = check_name(name, "name")?;
        if name == tr.name {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "name": name }),
                changed: false,
            });
        }
        let old = tr.name.clone();
        let tid = track.to_string();
        let new_name = name.clone();
        self.commit(
            origin.clone(),
            &format!("Rename track \"{old}\" to \"{new_name}\""),
            move |root| track_map(root, &tid)?.insert("name", new_name),
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "name": name }),
            changed: true,
        })
    }

    /// `set_track_color`: validates the id and the 0–11 palette range,
    /// then writes `color` on the track map inside ONE commit.
    /// Same-color is a no-op (`changed:false`).
    fn set_track_color(
        &mut self,
        track: &str,
        color: u64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if color >= u64::from(TRACK_COLOR_COUNT) {
            return Err(invalid_args(format!(
                "color must be a palette index 0–{} (got {color}). Example: {{\"track\":\"{track}\",\"color\":3}}",
                TRACK_COLOR_COUNT - 1
            )));
        }
        if u64::from(tr.color) == color {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "color": color }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        self.commit(
            origin.clone(),
            &format!("Set color of \"{name}\" to {color}"),
            move |root| track_map(root, &tid)?.insert("color", color as i64),
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "color": color }),
            changed: true,
        })
    }

    /// `set_track_role`: validates the id and the role string against
    /// [`TrackRole::ALL`], then writes `role` on the track map inside
    /// ONE commit. Same-role is a no-op (`changed:false`).
    fn set_track_role(
        &mut self,
        track: &str,
        role: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let Some(parsed) = TrackRole::parse(role) else {
            let valid = TrackRole::ALL
                .iter()
                .map(TrackRole::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(format!(
                "unknown role \"{role}\". Valid roles: {valid}. Example: {{\"track\":\"{track}\",\"role\":\"bass\"}}"
            )));
        };
        if tr.role == parsed {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "role": role }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        let role_str = parsed.as_str();
        self.commit(
            origin.clone(),
            &format!("Set role of \"{name}\" to {role_str}"),
            move |root| track_map(root, &tid)?.insert("role", role_str),
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "role": role }),
            changed: true,
        })
    }

    /// `move_track`: moves the track's movable-list element to `index`
    /// (clamped to the last position) inside ONE commit. The element is
    /// located by id inside the commit so unmaterializable list garbage
    /// can't shift the target onto the wrong track.
    fn move_track(
        &mut self,
        track: &str,
        index: u64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let from = project
            .tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        // `project.tracks` is non-empty — the track was found in it.
        let to = (index as usize).min(project.tracks.len() - 1);
        if from == to {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "index": to }),
                changed: false,
            });
        }
        let name = project.tracks[from].name.clone();
        let tid = track.to_string();
        self.commit(
            origin.clone(),
            &format!("Move track \"{name}\" to position {to}"),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                for i in 0..tracks.len() {
                    let is_track = matches!(
                        tracks.get(i),
                        Some(ValueOrContainer::Container(Container::Map(ref tm)))
                            if matches!(tm.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == tid)
                    );
                    if is_track {
                        let to = to.min(tracks.len().saturating_sub(1));
                        if i != to {
                            tracks.mov(i, to)?;
                        }
                        break;
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "index": to }),
            changed: true,
        })
    }

    /// `set_track_mute`: validates the id, then writes `mute` on the
    /// track map inside ONE commit. Same-value is a no-op
    /// (`changed:false`).
    fn set_track_mute(
        &mut self,
        track: &str,
        mute: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if tr.mute == mute {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "mute": mute }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        let label = if mute { "Mute" } else { "Unmute" };
        self.commit(
            origin.clone(),
            &format!("{label} track \"{name}\""),
            move |root| track_map(root, &tid)?.insert("mute", mute),
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "mute": mute }),
            changed: true,
        })
    }

    /// `set_track_solo`: validates the id, then writes `solo` on the
    /// track map inside ONE commit. Same-value is a no-op
    /// (`changed:false`).
    fn set_track_solo(
        &mut self,
        track: &str,
        solo: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if tr.solo == solo {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "solo": solo }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        let label = if solo { "Solo" } else { "Unsolo" };
        self.commit(
            origin.clone(),
            &format!("{label} track \"{name}\""),
            move |root| track_map(root, &tid)?.insert("solo", solo),
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "solo": solo }),
            changed: true,
        })
    }

    /// `set_track_arm`/`set_track_monitor`: validates the id, requires
    /// an AUDIO track (an instrument track errors naming the audio
    /// ones), then writes the flag on the track map inside ONE commit.
    /// Same-value is a no-op (`changed:false`).
    fn set_audio_track_flag(
        &mut self,
        track: &str,
        flag: &str,
        value: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Audio { arm, monitor } = tr.kind else {
            return Err(not_audio_track_err(
                &project,
                tr,
                "only audio tracks can be record-armed and monitored",
            ));
        };
        let current = if flag == "arm" { arm } else { monitor };
        let result = || {
            if flag == "arm" {
                json!({ "track_id": track, "arm": value })
            } else {
                json!({ "track_id": track, "monitor": value })
            }
        };
        if current == value {
            return Ok(DispatchOk {
                value: result(),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        let label = match (flag, value) {
            ("arm", true) => "Arm",
            ("arm", false) => "Disarm",
            (_, true) => "Enable monitor on",
            (_, false) => "Disable monitor on",
        };
        self.commit(
            origin.clone(),
            &format!("{label} track \"{name}\""),
            move |root| track_map(root, &tid)?.insert(flag, value),
        )?;
        Ok(DispatchOk {
            value: result(),
            changed: true,
        })
    }

    fn set_track_arm(
        &mut self,
        track: &str,
        arm: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        self.set_audio_track_flag(track, "arm", arm, origin)
    }

    fn set_track_monitor(
        &mut self,
        track: &str,
        monitor: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        self.set_audio_track_flag(track, "monitor", monitor, origin)
    }

    /// `preview_param`: validates a continuous-gesture value against the
    /// exact rules of its committed setter, then stops before the write.
    /// The host owns the runtime-only engine application; the document
    /// never records these intermediate values.
    fn preview_param(
        &mut self,
        target: &PreviewParamTarget,
        value: f64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        match target {
            PreviewParamTarget::TrackVolume { track } => {
                self.set_track_volume(track, value, origin, false)
            }
            PreviewParamTarget::TrackPan { track } => {
                self.set_track_pan(track, value, origin, false)
            }
            PreviewParamTarget::Send { track, return_id } => {
                self.set_send(track, return_id, Some(value), origin, false)
            }
            PreviewParamTarget::EffectParam {
                track,
                effect,
                param,
            } => self.set_effect_param(track, effect, param, value, origin, false),
            PreviewParamTarget::InstrumentParam { track, param } => {
                self.set_instrument_param(track, param, &json!(value), origin, false)
            }
        }
    }

    /// `set_track_volume`: resolves the strip (`"master"`, a track id
    /// or a return-bus id), checks the dB range, then writes
    /// `volume_db` on the strip map inside ONE commit. Same-value is a
    /// no-op (`changed:false`).
    fn set_track_volume(
        &mut self,
        track: &str,
        volume_db: f64,
        origin: &Origin,
        write: bool,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        if !volume_db.is_finite()
            || !(STRIP_VOLUME_MIN_DB..=STRIP_VOLUME_MAX_DB).contains(&volume_db)
        {
            return Err(invalid_args(format!(
                "volume_db must be between {STRIP_VOLUME_MIN_DB} and {STRIP_VOLUME_MAX_DB} dB (got {volume_db}). Example: {{\"track\":\"{track}\",\"volume_db\":-6}}"
            )));
        }
        if strip_of(&project, &target).volume_db == volume_db {
            return Ok(DispatchOk {
                value: json!({ "track": track, "volume_db": volume_db }),
                changed: false,
            });
        }
        if !write {
            return Ok(DispatchOk {
                value: json!({ "track": track, "volume_db": volume_db }),
                changed: false,
            });
        }
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        self.commit(
            origin.clone(),
            &format!("Set volume of {label} to {volume_db} dB"),
            move |root| strip_map(root, &target, &master_seed)?.insert("volume_db", volume_db),
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "volume_db": volume_db }),
            changed: true,
        })
    }

    /// `set_track_pan`: same addressing and shape as
    /// `set_track_volume`; writes `pan` (−1–1) on the strip map inside
    /// ONE commit. Same-value is a no-op (`changed:false`).
    fn set_track_pan(
        &mut self,
        track: &str,
        pan: f64,
        origin: &Origin,
        write: bool,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        if !pan.is_finite() || !(STRIP_PAN_MIN..=STRIP_PAN_MAX).contains(&pan) {
            return Err(invalid_args(format!(
                "pan must be between {STRIP_PAN_MIN} and {STRIP_PAN_MAX} (got {pan}). Example: {{\"track\":\"{track}\",\"pan\":-0.25}}"
            )));
        }
        if strip_of(&project, &target).pan == pan {
            return Ok(DispatchOk {
                value: json!({ "track": track, "pan": pan }),
                changed: false,
            });
        }
        if !write {
            return Ok(DispatchOk {
                value: json!({ "track": track, "pan": pan }),
                changed: false,
            });
        }
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        self.commit(
            origin.clone(),
            &format!("Set pan of {label} to {pan}"),
            move |root| strip_map(root, &target, &master_seed)?.insert("pan", pan),
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "pan": pan }),
            changed: true,
        })
    }

    /// `set_send`: only tracks send — a return id or `"master"` errors
    /// listing the track ids; an unknown track id lists every track, an
    /// unknown `return_id` lists the valid returns. Writes or deletes
    /// `level_db` in the track strip's `sends` map inside ONE commit.
    /// Same-level set and removing an absent send are no-ops
    /// (`changed:false`).
    fn set_send(
        &mut self,
        track: &str,
        return_id: &str,
        level_db: Option<f64>,
        origin: &Origin,
        write: bool,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = match project.tracks.iter().find(|t| t.id == track) {
            Some(tr) => tr,
            None if track == "master" || project.returns.iter().any(|r| r.id == track) => {
                return Err(send_source_err(&project, track));
            }
            None => return Err(unknown_track_err(&project, track)),
        };
        let Some(bus) = project.returns.iter().find(|r| r.id == return_id) else {
            return Err(unknown_return_err(&project, return_id));
        };
        if let Some(db) = level_db {
            if !db.is_finite() || !(SEND_MIN_DB..=SEND_MAX_DB).contains(&db) {
                return Err(invalid_args(format!(
                    "level_db must be between {SEND_MIN_DB} and {SEND_MAX_DB} dB, or null to remove the send (got {db}). Example: {{\"track\":\"{track}\",\"return_id\":\"{return_id}\",\"level_db\":-12}}"
                )));
            }
        }
        if tr.strip.sends.get(return_id).copied() == level_db {
            return Ok(DispatchOk {
                value: json!({ "track": track, "return_id": return_id, "level_db": level_db }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let ret = bus.name.clone();
        let label = match level_db {
            Some(db) => format!("Send track \"{name}\" to \"{ret}\" at {db} dB"),
            None => format!("Remove send from \"{name}\" to \"{ret}\""),
        };
        if !write {
            return Ok(DispatchOk {
                value: json!({ "track": track, "return_id": return_id, "level_db": level_db }),
                changed: false,
            });
        }
        let tid = track.to_string();
        let rid = return_id.to_string();
        self.commit(origin.clone(), &label, move |root| {
            let sm = track_map(root, &tid)?.ensure_mergeable_map(K_STRIP)?;
            match level_db {
                Some(db) => sm.ensure_mergeable_map("sends")?.insert(&rid, db),
                None => match sm.get("sends") {
                    Some(ValueOrContainer::Container(Container::Map(sends))) => sends.delete(&rid),
                    _ => Ok(()),
                },
            }
        })?;
        Ok(DispatchOk {
            value: json!({ "track": track, "return_id": return_id, "level_db": level_db }),
            changed: true,
        })
    }

    /// `add_return`: validates the name, then appends
    /// `{id, name, strip}` — an empty strip — to the `returns` movable
    /// list inside ONE commit.
    fn add_return(&mut self, name: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let name = check_name(name, "name")?;
        let bus = ReturnBus {
            id: self.next_id(),
            name: name.clone(),
            strip: Strip::default(),
        };
        let rid = bus.id.clone();
        self.commit(
            origin.clone(),
            &format!("Add return \"{name}\""),
            move |root| {
                let returns = root.ensure_mergeable_movable_list(K_RETURNS)?;
                write_return_bus(&returns, &bus)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "return_id": rid }),
            changed: true,
        })
    }

    /// `remove_return`: validates the id, then deletes the bus's
    /// movable-list element AND every send pointing at it — from all
    /// tracks, the other returns and the master strip — inside ONE
    /// commit, so one undo step restores the lot.
    fn remove_return(&mut self, return_id: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let bus = project
            .returns
            .iter()
            .find(|r| r.id == return_id)
            .ok_or_else(|| unknown_return_err(&project, return_id))?;
        let name = bus.name.clone();
        let rid = return_id.to_string();
        self.commit(
            origin.clone(),
            &format!("Remove return \"{name}\""),
            move |root| {
                let returns = root.ensure_mergeable_movable_list(K_RETURNS)?;
                for i in 0..returns.len() {
                    let is_return = matches!(
                        returns.get(i),
                        Some(ValueOrContainer::Container(Container::Map(ref rm)))
                            if matches!(rm.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == rid)
                    );
                    if is_return {
                        returns.delete(i, 1)?;
                        break;
                    }
                }
                drop_send_everywhere(root, &rid)?;
                drop_send_lanes_everywhere(root, &rid)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "removed": true }),
            changed: true,
        })
    }

    /// `add_effect`: resolves the strip (same addressing as
    /// `set_track_volume`), validates `kind` against
    /// [`EffectKind::ALL`] and `index` against the chain length, then
    /// inserts a `default_effect` slot — stock params, un-bypassed —
    /// at the position inside ONE commit.
    fn add_effect(
        &mut self,
        track: &str,
        kind: &str,
        index: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let kind = EffectKind::parse(kind)
            .filter(|k| *k != EffectKind::Plugin)
            .ok_or_else(|| unknown_effect_kind_err(kind))?;
        let fx = default_effect(kind, self.next_id());
        self.insert_effect(track, fx, index, origin)
    }

    /// The shared body of `add_effect` and `add_plugin_effect`.
    fn insert_effect(
        &mut self,
        track: &str,
        fx_new: Effect,
        index: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let kind = fx_new.kind;
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        if strip.fx.len() >= STRIP_FX_MAX {
            return Err(invalid_args(format!(
                "strip \"{track}\" already has {STRIP_FX_MAX} effects — the maximum. Remove one first with remove_effect: {{\"track\":\"{track}\",\"effect\":\"<effect_id>\"}}. Its fx chain: {}",
                effect_chain_desc(strip)
            )));
        }
        let len = strip.fx.len();
        let index = index.map_or(len, |i| i as usize);
        if index > len {
            return Err(invalid_args(format!(
                "index must be between 0 and {len} — the chain has {len} effects and index {len} appends at the end (got {index}). Example: {{\"track\":\"{track}\",\"kind\":\"{}\",\"index\":{len}}}",
                kind.as_str()
            )));
        }
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let effect_id = fx_new.id.clone();
        let kname = match &fx_new.plugin {
            Some(p) => p.name.clone(),
            None => kind.as_str().to_string(),
        };
        self.commit(
            origin.clone(),
            &format!("Add {kname} to {label}"),
            move |root| {
                let list = fx_list(root, &target, &master_seed)?;
                // `index` counts materialized effects — the doc list can
                // hold elements materialize drops, so map the rank onto
                // a doc position.
                let pos = materializable_fx_positions(&list)
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| list.len());
                let em = list.insert_container(pos, LoroMap::new())?;
                write_effect(&em, &fx_new)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "effect_id": effect_id, "index": index }),
            changed: true,
        })
    }

    /// The catalog entry for `uid`, or an error listing valid uids of
    /// the wanted kind.
    fn plugin_entry(&self, uid: &str, instrument: bool) -> Result<PluginInfo, CoreError> {
        let hit = self
            .plugins
            .iter()
            .find(|p| p.uid.eq_ignore_ascii_case(uid) && p.instrument == instrument);
        hit.cloned().ok_or_else(|| {
            let kind = if instrument { "instrument" } else { "effect" };
            let valid: Vec<String> = self
                .plugins
                .iter()
                .filter(|p| p.instrument == instrument)
                .take(40)
                .map(|p| format!("{} ({})", p.uid, p.name))
                .collect();
            invalid_args(if valid.is_empty() {
                format!("no {kind} plugins are known on this machine. Run scan_plugins first, then list_plugins")
            } else {
                format!("unknown {kind} plugin \"{uid}\". Valid uids: {}", valid.join(", "))
            })
        })
    }

    /// `add_plugin_effect`: an [`EffectKind::Plugin`] slot by catalog uid.
    fn add_plugin_effect(
        &mut self,
        track: &str,
        uid: &str,
        index: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let info = self.plugin_entry(uid, false)?;
        let mut fx = default_effect(EffectKind::Plugin, self.next_id());
        fx.plugin = Some(info.plugin_ref());
        self.insert_effect(track, fx, index, origin)
    }

    /// `set_plugin_instrument`: swaps the track's instrument map.
    fn set_plugin_instrument(
        &mut self,
        track: &str,
        uid: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let info = self.plugin_entry(uid, true)?;
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if let TrackKind::Audio { .. } = tr.kind {
            return Err(not_instrument_track_err(&project, tr));
        }
        let plugin = info.plugin_ref();
        let tid = track.to_string();
        self.commit(
            origin.clone(),
            &format!("Set instrument on \"{}\" to {}", tr.name, info.name),
            move |root| {
                let tm = track_map(root, &tid)?;
                let im = tm.insert_container("instrument", LoroMap::new())?;
                im.insert("type", "plugin")?;
                write_plugin_ref(&im, &plugin)?;
                im.ensure_mergeable_map("params")?;
                drop_automation_lanes_where(&tm, &|f| {
                    f.get("kind").is_some_and(|k| k == "instrument_param")
                })
                .map(|_| ())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "plugin": info.uid, "name": info.name }),
            changed: true,
        })
    }

    /// `set_plugin_param`. Whether `param` exists is the host's check —
    /// core only knows the slot and the 0–1 range.
    fn set_plugin_param(
        &mut self,
        id: &str,
        param: &str,
        value: f64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let slot = find_plugin(&project, id)?;
        if param.parse::<u32>().is_err() {
            return Err(invalid_args(format!(
                "param must be a numeric plugin param id from get_plugin (got \"{param}\")"
            )));
        }
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(invalid_args(format!(
                "value must be between 0 and 1 — plugin params are normalized (got {value})"
            )));
        }
        let changed = slot.params.get(param) != Some(&value);
        if changed {
            let label = format!("Set a param of {}", slot.plugin.name);
            let target = slot
                .strip
                .map(|s| resolve_strip_target(&project, s))
                .transpose()?;
            let (seed, sid, pid) = (project.master.clone(), id.to_string(), param.to_string());
            self.commit(origin.clone(), &label, move |root| {
                plugin_map(root, &sid, target.as_ref(), &seed)?
                    .ensure_mergeable_map("params")?
                    .insert(&pid, value)
            })?;
        }
        Ok(DispatchOk {
            value: json!({ "id": id, "param": param, "value": value }),
            changed,
        })
    }

    /// Host-only: land the state a plugin's own window produced, one
    /// undo step. The state covers every param, so overrides clear.
    pub fn store_plugin_state(
        &mut self,
        id: &str,
        state: &str,
        origin: &Origin,
    ) -> Result<(), CoreError> {
        let project = self.doc.materialize().project;
        let slot = find_plugin(&project, id)?;
        if state.len() > crate::doc::PLUGIN_STATE_MAX {
            return Err(CoreError::new(
                "too_large",
                format!(
                    "{} saved more state than a project can hold",
                    slot.plugin.name
                ),
            ));
        }
        let label = format!("Edit {}", slot.plugin.name);
        let target = slot
            .strip
            .map(|s| resolve_strip_target(&project, s))
            .transpose()?;
        let (seed, sid, state) = (project.master.clone(), id.to_string(), state.to_string());
        let params: Vec<String> = slot.params.keys().cloned().collect();
        self.commit(origin.clone(), &label, move |root| {
            let m = plugin_map(root, &sid, target.as_ref(), &seed)?;
            m.insert("state", state)?;
            let pm = m.ensure_mergeable_map("params")?;
            for p in params {
                pm.delete(&p)?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Replaces the plugin catalog. Host-only runtime state, like
    /// [`Core::set_library_folders`].
    pub fn set_plugins(&mut self, plugins: Vec<PluginInfo>) {
        self.plugins = plugins;
    }

    /// The plugins installed on this machine.
    pub fn plugin_catalog(&self) -> &[PluginInfo] {
        &self.plugins
    }

    /// `remove_effect`: resolves the strip and the effect id (an
    /// unknown one lists the chain's `id (kind)` pairs), then deletes
    /// the effect's movable-list element inside ONE commit.
    fn remove_effect(
        &mut self,
        track: &str,
        effect: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        let kname = fx.kind.as_str();
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let eid = effect.to_string();
        self.commit(
            origin.clone(),
            &format!("Remove {kname} \"{effect}\" from {label}"),
            move |root| {
                let list = fx_list(root, &target, &master_seed)?;
                match fx_pos_of(&list, &eid) {
                    Some(pos) => list.delete(pos, 1)?,
                    None => {
                        return Err(LoroError::ArgErr(
                            format!("effect \"{eid}\" is missing").into(),
                        ))
                    }
                }
                // Lanes targeting the effect go with it — only tracks
                // carry lanes, and one undo step restores both.
                if let StripTarget::Track(tid) = &target {
                    drop_automation_lanes_where(&track_map(root, tid)?, &|f| {
                        f.get("kind").is_some_and(|k| k == "effect_param")
                            && f.get("effect").is_some_and(|e| e == &eid)
                    })?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "removed": true }),
            changed: true,
        })
    }

    /// `move_effect`: reorders inside one strip, moves between strips,
    /// or copies when `copy` is true. Same-strip reorder keeps the
    /// movable-list element (`mov`); cross-strip moves and copies write
    /// a full clone of the materialized effect into the destination
    /// chain inside the same commit, so params, bypass, Pandora source
    /// and hosted-plugin state travel with it and one undo restores the
    /// whole gesture.
    fn move_effect(
        &mut self,
        track: &str,
        effect: &str,
        index: u64,
        to_track: Option<&str>,
        copy: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let source_target = resolve_strip_target(&project, track)?;
        let dest_track = to_track.unwrap_or(track);
        let dest_target = resolve_strip_target(&project, dest_track)?;
        let source_strip = strip_of(&project, &source_target);
        let from = source_strip
            .fx
            .iter()
            .position(|e| e.id == effect)
            .ok_or_else(|| unknown_effect_err(track, source_strip, effect))?;
        let fx = &source_strip.fx[from];
        let same_strip = source_target == dest_target;
        let dest_strip = strip_of(&project, &dest_target);
        let len = dest_strip.fx.len();
        let max_index = if same_strip && !copy {
            len.saturating_sub(1)
        } else {
            len
        };
        if index as usize > max_index {
            let range_end = if same_strip && !copy {
                format!("{} — the chain has {len} effects", len.saturating_sub(1))
            } else {
                format!("{len} — the destination chain has {len} effects and index {len} appends at the end")
            };
            return Err(invalid_args(format!(
                "index must be between 0 and {range_end} (got {index}). Example: {{\"track\":\"{track}\",\"effect\":\"{effect}\",\"to_track\":\"{dest_track}\",\"index\":{max_index}}}"
            )));
        }
        if (!same_strip || copy) && len >= STRIP_FX_MAX {
            return Err(invalid_args(format!(
                "strip \"{dest_track}\" already has {STRIP_FX_MAX} effects — the maximum. Remove one first with remove_effect: {{\"track\":\"{dest_track}\",\"effect\":\"<effect_id>\"}}. Its fx chain: {}",
                effect_chain_desc(dest_strip)
            )));
        }
        let to = index as usize;
        if same_strip && !copy && from == to {
            return Ok(DispatchOk {
                value: json!({ "track": dest_track, "effect": effect, "index": to }),
                changed: false,
            });
        }

        let mut fx_new = fx.clone();
        let source_effect_id = fx.id.clone();
        if copy {
            fx_new.id = self.next_id();
        }

        // A compressor's sidechain edge follows the slot. Moving or
        // copying it onto a track can close a dependency cycle even
        // though the same edge was legal on the source strip, so check
        // the post-gesture graph before writing anything (returns and
        // the master render after tracks and cannot cycle).
        if fx_new.kind == EffectKind::Compressor {
            if let (Some(src), StripTarget::Track(dest_tid)) =
                (fx_new.sidechain.clone(), &dest_target)
            {
                let mut tracks_after = project.tracks.clone();
                if !copy {
                    if let StripTarget::Track(src_tid) = &source_target {
                        if let Some(t) = tracks_after.iter_mut().find(|t| &t.id == src_tid) {
                            t.strip.fx.retain(|e| e.id != source_effect_id);
                        }
                    }
                }
                if let Some(t) = tracks_after.iter_mut().find(|t| &t.id == dest_tid) {
                    let at = to.min(t.strip.fx.len());
                    t.strip.fx.insert(at, fx_new.clone());
                }
                let edges = sidechain_edges(&tracks_after);
                if let Some(path) = sidechain_path(&edges, &src, dest_tid) {
                    return Err(sidechain_cycle_err(&project, &edges, dest_tid, &path));
                }
            }
        }

        let source_label = strip_label(&project, &source_target);
        let dest_label = strip_label(&project, &dest_target);
        let master_seed = project.master.clone();
        let result_effect_id = fx_new.id.clone();
        let source_effect_for_commit = source_effect_id.clone();
        let action = if copy { "Copy" } else { "Move" };
        let message = if same_strip {
            format!("{action} effect \"{effect}\" on {dest_label} to position {to}")
        } else {
            format!(
                "{action} effect \"{effect}\" from {source_label} to {dest_label} at position {to}"
            )
        };
        let source_target_commit = source_target.clone();
        let dest_target_commit = dest_target.clone();
        self.commit(origin.clone(), &message, move |root| {
            if same_strip && !copy {
                let list = fx_list(root, &source_target_commit, &master_seed)?;
                let Some(from_doc) = fx_pos_of(&list, &source_effect_for_commit) else {
                    return Err(LoroError::ArgErr(
                        format!("effect \"{source_effect_for_commit}\" is missing").into(),
                    ));
                };
                // `to` is a materialized rank; the doc list can hold
                // elements materialize drops. The element now at rank
                // `to` sits at doc position `positions[to]` — landing
                // the moved element there puts it at rank `to` in both
                // move directions (mov removes, then inserts).
                let to_doc = materializable_fx_positions(&list)
                    .get(to)
                    .copied()
                    .unwrap_or_else(|| list.len().saturating_sub(1));
                if from_doc != to_doc {
                    list.mov(from_doc, to_doc)?;
                }
                return Ok(());
            }

            if !copy {
                let source_list = fx_list(root, &source_target_commit, &master_seed)?;
                let Some(from_doc) = fx_pos_of(&source_list, &source_effect_for_commit) else {
                    return Err(LoroError::ArgErr(
                        format!("effect \"{source_effect_for_commit}\" is missing").into(),
                    ));
                };
                source_list.delete(from_doc, 1)?;
                // Lanes targeting the effect cannot follow it onto
                // another strip (lanes live on their own track), so a
                // cross-strip move drops them inside the same undo
                // step — exactly like remove_effect does.
                if let StripTarget::Track(tid) = &source_target_commit {
                    drop_automation_lanes_where(&track_map(root, tid)?, &|f| {
                        f.get("kind").is_some_and(|k| k == "effect_param")
                            && f.get("effect")
                                .is_some_and(|e| e == &source_effect_for_commit)
                    })?;
                }
            }

            let dest_list = fx_list(root, &dest_target_commit, &master_seed)?;
            // `to` counts materialized effects; map the rank onto a doc
            // position just like insert_effect. Index == chain length
            // appends after the last materializable element.
            let pos = materializable_fx_positions(&dest_list)
                .get(to)
                .copied()
                .unwrap_or_else(|| dest_list.len());
            let em = dest_list.insert_container(pos, LoroMap::new())?;
            write_effect(&em, &fx_new)
        })?;

        let value = if copy {
            json!({
                "track": dest_track,
                "effect": result_effect_id,
                "source_effect": source_effect_id,
                "copied": true,
                "index": to,
            })
        } else {
            json!({ "track": dest_track, "effect": result_effect_id, "index": to })
        };
        Ok(DispatchOk {
            value,
            changed: true,
        })
    }

    /// `set_effect_bypass`: writes `bypass` on the effect map inside
    /// ONE commit. Same-state is a no-op (`changed:false`).
    fn set_effect_bypass(
        &mut self,
        track: &str,
        effect: &str,
        bypass: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        if fx.bypass == bypass {
            return Ok(DispatchOk {
                value: json!({ "track": track, "effect": effect, "bypass": bypass }),
                changed: false,
            });
        }
        let kname = fx.kind.as_str();
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let eid = effect.to_string();
        let verb = if bypass { "Bypass" } else { "Un-bypass" };
        self.commit(
            origin.clone(),
            &format!("{verb} {kname} on {label}"),
            move |root| {
                let em = effect_map(&fx_list(root, &target, &master_seed)?, &eid)?;
                em.insert("bypass", bypass)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "effect": effect, "bypass": bypass }),
            changed: true,
        })
    }

    /// `set_effect_param`: validates `param` against the effect kind's
    /// [`effect_params`] table (an unknown id lists the ids with
    /// ranges) and `value` against the descriptor (out-of-range or
    /// non-finite rejected with the range — commands never clamp; an
    /// `int` param must be a whole number), then writes the value into
    /// the effect's params map inside ONE commit. Same-value is a
    /// no-op (`changed:false`).
    fn set_effect_param(
        &mut self,
        track: &str,
        effect: &str,
        param: &str,
        value: f64,
        origin: &Origin,
        write: bool,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        if fx.kind == EffectKind::Plugin {
            return Err(invalid_args(format!(
                "effect \"{effect}\" is a plugin. Use set_plugin_param: {{\"id\":\"{effect}\",\"param\":\"<param id>\",\"value\":0.5}}; get_plugin lists its params"
            )));
        }
        if fx.kind == EffectKind::Pandora {
            let schema = fx
                .pandora
                .as_ref()
                .map(|p| p.params_schema.as_slice())
                .unwrap_or(&[]);
            let Some(d) = schema.iter().find(|d| d.id == param) else {
                let valid = if schema.is_empty() {
                    "(none declared — declare params in Pandora source with `param id \"Label\" = default [min..max];`)".to_string()
                } else {
                    schema
                        .iter()
                        .map(|p| format!("{} ({}..{})", p.id, p.min, p.max))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                return Err(invalid_args(format!(
                    "unknown param \"{param}\" on Pandora effect \"{effect}\". Declared params: {valid}"
                )));
            };
            if !value.is_finite() || !(d.min..=d.max).contains(&value) {
                return Err(invalid_args(format!(
                    "{} must be between {} and {} (got {value}). Example: {{\"track\":\"{track}\",\"effect\":\"{effect}\",\"param\":\"{param}\",\"value\":{}}}",
                    d.id, d.min, d.max, d.default
                )));
            }
            if fx.params.get(param).copied() == Some(value) {
                return Ok(DispatchOk {
                    value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
                    changed: false,
                });
            }
            if !write {
                return Ok(DispatchOk {
                    value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
                    changed: false,
                });
            }
            let label = strip_label(&project, &target);
            let master_seed = project.master.clone();
            let eid = effect.to_string();
            let pid = param.to_string();
            self.commit(
                origin.clone(),
                &format!("Set {param} of pandora on {label} to {value}"),
                move |root| {
                    let em = effect_map(&fx_list(root, &target, &master_seed)?, &eid)?;
                    em.ensure_mergeable_map("params")?.insert(&pid, value)
                },
            )?;
            return Ok(DispatchOk {
                value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
                changed: true,
            });
        }
        let Some(d) = effect_params(fx.kind).iter().find(|d| d.id == param) else {
            return Err(invalid_args(format!(
                "unknown param \"{param}\" on a {}. Its params: {}. Example: {{\"track\":\"{track}\",\"effect\":\"{effect}\",\"param\":\"{}\",\"value\":{}}}",
                fx.kind.as_str(),
                effect_param_list(fx.kind),
                effect_params(fx.kind)[0].id,
                effect_params(fx.kind)[0].default,
            )));
        };
        if !value.is_finite() || !(d.min..=d.max).contains(&value) {
            return Err(invalid_args(format!(
                "{} must be between {} and {} (got {value}). Example: {{\"track\":\"{track}\",\"effect\":\"{effect}\",\"param\":\"{param}\",\"value\":{}}}",
                d.id, d.min, d.max, d.default
            )));
        }
        if d.kind == ParamKind::Int && value.fract() != 0.0 {
            return Err(invalid_args(format!(
                "{} is an int param {}–{} and must be a whole number (got {value})",
                d.id, d.min, d.max
            )));
        }
        if fx.params.get(param).copied() == Some(value) {
            return Ok(DispatchOk {
                value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
                changed: false,
            });
        }
        if !write {
            return Ok(DispatchOk {
                value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
                changed: false,
            });
        }
        let kname = fx.kind.as_str();
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let eid = effect.to_string();
        let pid = param.to_string();
        self.commit(
            origin.clone(),
            &format!("Set {param} of {kname} on {label} to {value}"),
            move |root| {
                let em = effect_map(&fx_list(root, &target, &master_seed)?, &eid)?;
                em.ensure_mergeable_map("params")?.insert(&pid, value)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "effect": effect, "param": param, "value": value }),
            changed: true,
        })
    }

    /// Compile and hot-swap DSP code on a Pandora effect slot (shared by
    /// `set_pandora_code` and host `load_pandora_program`).
    pub fn set_pandora_code_with_preset(
        &mut self,
        track: &str,
        effect: &str,
        source: &str,
        name_override: Option<&str>,
        preset_id: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        if fx.kind != EffectKind::Pandora {
            return Err(invalid_args(format!(
                "effect \"{effect}\" is a {}, not a pandora effect. Add one first with add_effect: {{\"track\":\"{track}\",\"kind\":\"pandora\"}}",
                fx.kind.as_str()
            )));
        }
        let (_, report) = rdaw_pandora::compile(source).map_err(|e| {
            let mut msg = format!(
                "Pandora compile error at line {}:{}: {}",
                e.line, e.col, e.message
            );
            if let Some(hint) = &e.hint {
                msg.push_str(&format!(" (hint: {hint})"));
            }
            msg.push_str(". Previous working DSP program remains active.");
            invalid_args(msg)
        })?;

        let final_name = name_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| report.name.clone());

        let new_params: BTreeMap<String, f64> = report
            .params
            .iter()
            .map(|d| {
                let v = fx
                    .params
                    .get(&d.id)
                    .copied()
                    .filter(|x| x.is_finite())
                    .map(|x| x.clamp(d.min, d.max))
                    .unwrap_or(d.default);
                (d.id.clone(), v)
            })
            .collect();
        let removed_keys: Vec<String> = fx
            .params
            .keys()
            .filter(|k| !new_params.contains_key(*k))
            .cloned()
            .collect();

        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let eid = effect.to_string();
        let src_owned = source.to_string();
        let name_owned = final_name.clone();
        let preset_owned = preset_id.map(ToOwned::to_owned);
        let params_to_write = new_params.clone();

        self.commit(
            origin.clone(),
            &format!("Update Pandora \"{final_name}\" on {label}"),
            move |root| {
                let em = effect_map(&fx_list(root, &target, &master_seed)?, &eid)?;
                em.insert("pandora_source", src_owned)?;
                em.insert("pandora_name", name_owned)?;
                em.insert(
                    "pandora_preset_id",
                    preset_owned.map_or(LoroValue::Null, |s| LoroValue::String(s.into())),
                )?;
                let pm = em.ensure_mergeable_map("params")?;
                for k in &removed_keys {
                    let _ = pm.delete(k);
                }
                for (k, v) in &params_to_write {
                    pm.insert(k, *v)?;
                }
                Ok(())
            },
        )?;

        Ok(DispatchOk {
            value: json!({
                "track": track,
                "effect": effect,
                "name": final_name,
                "hash": report.hash,
                "params": report.params,
                "values": new_params,
                "compile_us": report.compile_us,
                "bytecode_ops": report.bytecode_ops,
                "state_bytes": report.state_bytes,
            }),
            changed: true,
        })
    }

    /// `get_pandora_status`: static Pandora slot info (the host enriches with live telemetry).
    fn get_pandora_status(&self, track: &str, effect: &str) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        if fx.kind != EffectKind::Pandora {
            return Err(invalid_args(format!(
                "effect \"{effect}\" is a {}, not a pandora effect",
                fx.kind.as_str()
            )));
        }
        let pandora = fx
            .pandora
            .clone()
            .unwrap_or_else(crate::effects::default_pandora_effect);
        Ok(json!({
            "track": track,
            "effect": effect,
            "name": pandora.name,
            "source": pandora.source,
            "preset_id": pandora.preset_id,
            "params_schema": pandora.params_schema,
            "params": fx.params,
            "bypass": fx.bypass,
            "telemetry": Value::Null,
        }))
    }

    /// `set_compressor_sidechain`: validates the effect is a
    /// compressor (another kind errors naming it) and `source` is a
    /// track id (`"master"` and return ids are not valid sources) or
    /// null to clear. A source on a track strip that would close a
    /// dependency cycle errors `sidechain_cycle` naming the cycle
    /// path and the cycle-free sources; return/master strips render
    /// after all tracks so their sidechains can't cycle. Writes
    /// `sidechain` on the effect map inside ONE commit. Same-source
    /// is a no-op (`changed:false`).
    fn set_compressor_sidechain(
        &mut self,
        track: &str,
        effect: &str,
        source: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let target = resolve_strip_target(&project, track)?;
        let strip = strip_of(&project, &target);
        let Some(fx) = strip.fx.iter().find(|e| e.id == effect) else {
            return Err(unknown_effect_err(track, strip, effect));
        };
        if fx.kind != EffectKind::Compressor {
            return Err(invalid_args(format!(
                "effect \"{effect}\" is a {} — only a compressor takes a sidechain source. Add one with add_effect: {{\"track\":\"{track}\",\"kind\":\"compressor\"}}",
                fx.kind.as_str()
            )));
        }
        if let Some(src) = source {
            if src == "master" || project.returns.iter().any(|r| r.id == src) {
                return Err(sidechain_source_err(&project, src));
            }
            if !project.tracks.iter().any(|t| t.id == src) {
                return Err(unknown_track_err(&project, src));
            }
            // A cycle needs the sidechained strip to be a track —
            // returns and the master render after all tracks, so a
            // track→return/master dependency edge can never close.
            if let StripTarget::Track(tid) = &target {
                let edges = sidechain_edges(&project.tracks);
                if let Some(path) = sidechain_path(&edges, src, tid) {
                    return Err(sidechain_cycle_err(&project, &edges, tid, &path));
                }
            }
        }
        if fx.sidechain.as_deref() == source {
            return Ok(DispatchOk {
                value: json!({ "track": track, "effect": effect, "source": source }),
                changed: false,
            });
        }
        let label = strip_label(&project, &target);
        let master_seed = project.master.clone();
        let eid = effect.to_string();
        let message = match source {
            Some(src) => {
                let src_name = project
                    .tracks
                    .iter()
                    .find(|t| t.id == src)
                    .map_or(src, |t| t.name.as_str());
                format!("Sidechain {label} compressor to \"{src_name}\"")
            }
            None => format!("Clear sidechain on {label} compressor"),
        };
        let src_owned = source.map(str::to_string);
        self.commit(origin.clone(), &message, move |root| {
            let em = effect_map(&fx_list(root, &target, &master_seed)?, &eid)?;
            em.insert(
                "sidechain",
                src_owned
                    .clone()
                    .map_or(LoroValue::Null, |s| LoroValue::String(s.into())),
            )
        })?;
        Ok(DispatchOk {
            value: json!({ "track": track, "effect": effect, "source": source }),
            changed: true,
        })
    }

    /// `add_automation_lane`: only tracks carry lanes — `"master"` or a
    /// return id errors like `set_send`'s source check; an unknown id
    /// lists the tracks. The target must resolve on THAT track (a send
    /// to an existing return, a param the instrument/effect actually
    /// has — the error lists the valid targets) and a lane may not
    /// duplicate an existing lane's target (the error names the lane).
    /// Appends `{id, target, points:[]}` to the track's `automation`
    /// movable list inside ONE commit.
    fn add_automation_lane(
        &mut self,
        track: &str,
        target: &AutomationTarget,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = match project.tracks.iter().find(|t| t.id == track) {
            Some(tr) => tr,
            None if track == "master" || project.returns.iter().any(|r| r.id == track) => {
                return Err(automation_track_err(&project, track));
            }
            None => return Err(unknown_track_err(&project, track)),
        };
        let return_ids: HashSet<&str> = project.returns.iter().map(|r| r.id.as_str()).collect();
        if automation_target_range(&tr.kind, &tr.strip, &return_ids, target).is_none() {
            return Err(invalid_automation_target_err(&project, tr, target));
        }
        if let Some(existing) = tr.automation.iter().find(|l| l.target == *target) {
            return Err(invalid_args(format!(
                "track \"{track}\" already automates {} — lane \"{}\". Retarget that lane's points with set_automation_points, or remove it with remove_automation_lane: {{\"track\":\"{track}\",\"lane\":\"{}\"}}",
                automation_target_desc(target),
                existing.id,
                existing.id
            )));
        }
        if tr.automation.len() >= AUTOMATION_LANES_MAX {
            return Err(invalid_args(format!(
                "track \"{track}\" already has {AUTOMATION_LANES_MAX} automation lanes — the maximum. Remove one first with remove_automation_lane: {{\"track\":\"{track}\",\"lane\":\"<lane_id>\"}}. Its lanes: {}",
                tr.automation
                    .iter()
                    .map(|l| format!("\"{}\" ({})", l.id, automation_target_desc(&l.target)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let lane = AutomationLane {
            id: self.next_id(),
            target: target.clone(),
            points: Vec::new(),
        };
        let lane_id = lane.id.clone();
        let tid = track.to_string();
        let tname = tr.name.clone();
        self.commit(
            origin.clone(),
            &format!("Add {} lane to \"{tname}\"", automation_target_desc(target)),
            move |root| {
                let tm = track_map(root, &tid)?;
                let lanes = tm.ensure_mergeable_movable_list(K_AUTOMATION)?;
                let lm = lanes.insert_container(lanes.len(), LoroMap::new())?;
                write_automation_lane(&lm, &lane)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "lane_id": lane_id }),
            changed: true,
        })
    }

    /// `set_automation_points`: validates the track (tracks only — a
    /// return/master id errors like `add_automation_lane`), the lane id
    /// (an unknown one lists the track's lanes), then the points: at
    /// most [`AUTOMATION_POINTS_MAX`], sorted by `ticks` here, no
    /// duplicate ticks, finite values inside the lane target's range
    /// (rejected with the range — commands never clamp; materialize
    /// clamps untrusted remote ops). Rewriting the same list is a
    /// no-op (`changed:false`). The whole `points` value map is
    /// replaced inside ONE commit — one gesture, one undo step.
    fn set_automation_points(
        &mut self,
        track: &str,
        lane: &str,
        mut points: Vec<AutomationPoint>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = match project.tracks.iter().find(|t| t.id == track) {
            Some(tr) => tr,
            None if track == "master" || project.returns.iter().any(|r| r.id == track) => {
                return Err(automation_track_err(&project, track));
            }
            None => return Err(unknown_track_err(&project, track)),
        };
        let Some(l) = tr.automation.iter().find(|l| l.id == lane) else {
            return Err(unknown_lane_err(tr, lane));
        };
        if points.len() > AUTOMATION_POINTS_MAX {
            return Err(invalid_args(format!(
                "points has {} entries, above the {AUTOMATION_POINTS_MAX}-point lane cap — split the curve into fewer breakpoints. Example: {{\"track\":\"{track}\",\"lane\":\"{lane}\",\"points\":[{{\"ticks\":0,\"value\":0}},{{\"ticks\":3840,\"value\":-12}}]}}",
                points.len()
            )));
        }
        points.sort_by_key(|p| p.ticks);
        if points.windows(2).any(|w| w[0].ticks == w[1].ticks) {
            let dup = points
                .windows(2)
                .find(|w| w[0].ticks == w[1].ticks)
                .map_or(0, |w| w[0].ticks);
            return Err(invalid_args(format!(
                "points has more than one breakpoint at tick {dup} — each ticks value may appear once (the last value would win in a remote merge, so the command asks for one). Fix the duplicate and retry"
            )));
        }
        let return_ids: HashSet<&str> = project.returns.iter().map(|r| r.id.as_str()).collect();
        let Some((min, max)) = automation_target_range(&tr.kind, &tr.strip, &return_ids, &l.target)
        else {
            // A materialized lane always resolves — its target was
            // validated at materialize — so this is unreachable; fail
            // cleanly instead of trusting that.
            return Err(invalid_args(format!(
                "lane \"{lane}\"'s target no longer exists on track \"{track}\" — remove it with remove_automation_lane and re-add it with add_automation_lane"
            )));
        };
        for p in &points {
            if p.ticks > i64::MAX as u64 {
                return Err(invalid_args(format!(
                    "ticks must be between 0 and {} (got {}) — the doc stores ticks as i64",
                    i64::MAX,
                    p.ticks
                )));
            }
            if !p.value.is_finite() || !(min..=max).contains(&p.value) {
                return Err(invalid_args(format!(
                    "value for {} must be between {min} and {max} (got {} at tick {}). Example: {{\"track\":\"{track}\",\"lane\":\"{lane}\",\"points\":[{{\"ticks\":0,\"value\":{min}}},{{\"ticks\":3840,\"value\":{max}}}]}}",
                    automation_target_desc(&l.target),
                    p.value,
                    p.ticks
                )));
            }
        }
        if l.points == points {
            return Ok(DispatchOk {
                value: json!({ "track": track, "lane": lane, "points": points.len() }),
                changed: false,
            });
        }
        let count = points.len();
        let tid = track.to_string();
        let lid = lane.to_string();
        let tname = tr.name.clone();
        self.commit(
            origin.clone(),
            &format!(
                "Set {} lane points on \"{tname}\" ({count} breakpoints)",
                automation_target_desc(&l.target)
            ),
            move |root| {
                let lm = automation_lane_map(root, &tid, &lid)?;
                lm.insert("points", automation_points_value(&points))
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "lane": lane, "points": count }),
            changed: true,
        })
    }

    /// `remove_automation_lane`: validates the track and lane (unknown
    /// ids list the valid ones), then deletes the lane's movable-list
    /// element inside ONE commit.
    fn remove_automation_lane(
        &mut self,
        track: &str,
        lane: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = match project.tracks.iter().find(|t| t.id == track) {
            Some(tr) => tr,
            None if track == "master" || project.returns.iter().any(|r| r.id == track) => {
                return Err(automation_track_err(&project, track));
            }
            None => return Err(unknown_track_err(&project, track)),
        };
        let Some(l) = tr.automation.iter().find(|l| l.id == lane) else {
            return Err(unknown_lane_err(tr, lane));
        };
        let desc = automation_target_desc(&l.target);
        let tid = track.to_string();
        let lid = lane.to_string();
        let tname = tr.name.clone();
        self.commit(
            origin.clone(),
            &format!("Remove {desc} lane from \"{tname}\""),
            move |root| {
                let lanes = automation_lane_list(root, &tid)?;
                match automation_lane_pos(&lanes, &lid) {
                    Some(pos) => lanes.delete(pos, 1),
                    None => Err(LoroError::ArgErr(
                        format!("automation lane \"{lid}\" is missing").into(),
                    )),
                }
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track": track, "removed": true }),
            changed: true,
        })
    }

    /// `start_recording`: runtime state only, never in the doc — the
    /// armed audio tracks and the current playhead go into
    /// `transport.recording` and playback starts (the headless engine
    /// push sends `play` like the `play` command does). Errors when a
    /// take is already running or no audio track is armed — the latter
    /// lists the audio track ids so the caller can `set_track_arm` one.
    fn start_recording(&mut self) -> Result<DispatchOk, CoreError> {
        if let Some(r) = &self.transport.recording {
            return Err(invalid_args(format!(
                "already recording since tick {} on tracks [{}]. Stop it first with stop_recording",
                r.start_tick,
                r.tracks.join(", ")
            )));
        }
        let project = self.doc.materialize().project;
        let armed: Vec<String> = project
            .tracks
            .iter()
            .filter(|t| matches!(t.kind, TrackKind::Audio { arm: true, .. }))
            .map(|t| t.id.clone())
            .collect();
        if armed.is_empty() {
            let audio_tracks = project
                .tracks
                .iter()
                .filter(|t| matches!(t.kind, TrackKind::Audio { .. }))
                .map(|t| format!("{} (\"{}\")", t.id, t.name))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(if audio_tracks.is_empty() {
                "no audio track is armed and the project has no audio tracks. Create one with add_track: {\"kind\":\"audio\"} then arm it with set_track_arm: {\"track\":\"<id>\",\"arm\":true}".to_string()
            } else {
                format!(
                    "no audio track is armed — arm one first with set_track_arm: {{\"track\":\"<id>\",\"arm\":true}}. Audio tracks: {audio_tracks}"
                )
            }));
        }
        let start_tick = self.transport.playhead_ticks;
        if !self.transport.playing {
            self.play_start_ticks = start_tick;
        }
        self.transport.recording = Some(RecordingState {
            start_tick,
            tracks: armed.clone(),
        });
        self.transport.playing = true;
        Ok(DispatchOk {
            value: json!({
                "recording": true,
                "start_tick": start_tick,
                "tracks": armed,
                "playing": true,
            }),
            changed: false,
        })
    }

    /// `stop_recording`: clears `transport.recording` and returns the
    /// stored `{start_tick, tracks}` so the host knows where to land the
    /// recorded files. Playback state is untouched (`stop` is a
    /// separate transport call).
    fn stop_recording(&mut self) -> Result<DispatchOk, CoreError> {
        let Some(r) = self.transport.recording.take() else {
            return Err(invalid_args(
                "not recording — start one first with start_recording",
            ));
        };
        Ok(DispatchOk {
            value: json!({ "start_tick": r.start_tick, "tracks": r.tracks }),
            changed: false,
        })
    }

    /// `create_pattern`: validates args, then writes the pattern map and
    /// its owning slot map in ONE commit (one undo step).
    fn create_pattern(
        &mut self,
        track: &str,
        name: Option<&str>,
        length_ticks: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if let TrackKind::Audio { .. } = tr.kind {
            return Err(not_instrument_track_err(&project, tr));
        }
        let length = length_ticks.unwrap_or(DEFAULT_PATTERN_LEN);
        if !(PATTERN_LEN_MIN..=PATTERN_LEN_MAX).contains(&length)
            || !length.is_multiple_of(PATTERN_LEN_STEP)
        {
            return Err(invalid_args(format!(
                "length_ticks must be a multiple of {PATTERN_LEN_STEP} between {PATTERN_LEN_MIN} and {PATTERN_LEN_MAX} (got {length}). One bar is 3840, one step is 240. Example: {{\"length_ticks\":7680}}"
            )));
        }
        let existing: HashSet<&str> = project.patterns.values().map(|p| p.name.as_str()).collect();
        let name = match name {
            Some(n) => check_name(n, "name")?,
            None => numbered_name(&existing, "Pattern"),
        };
        let pattern_id = self.next_id();
        let slot_id = self.next_id();
        let pat_id = pattern_id.clone();
        let sl_id = slot_id.clone();
        let track_id = track.to_string();
        self.commit(
            origin.clone(),
            &format!("Create pattern \"{name}\""),
            move |root| {
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                let pm = patterns.insert_container(&pat_id, LoroMap::new())?;
                pm.insert("id", pat_id.clone())?;
                pm.insert("name", name)?;
                pm.insert("length_ticks", length as i64)?;
                pm.insert("swing", 0.0_f64)?;
                pm.insert("origin", "manual")?;
                pm.insert_container("row_lengths", LoroMap::new())?;
                pm.insert_container("notes", LoroList::new())?;
                let slots = root.ensure_mergeable_map(K_SLOTS)?;
                let sm = slots.insert_container(&sl_id, LoroMap::new())?;
                sm.insert("id", sl_id.clone())?;
                sm.insert("track", track_id)?;
                let variants = sm.insert_container("variants", LoroList::new())?;
                variants.push(pat_id.clone())?;
                sm.insert("active", 0_i64)?;
                sm.insert("keeper", LoroValue::Null)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "pattern_id": pattern_id, "slot_id": slot_id }),
            changed: true,
        })
    }

    /// `add_notes`: validates every note against the materialized pattern
    /// first — one bad note rejects the whole call, naming `notes[<i>]`
    /// and the valid range — then appends the note maps in input order
    /// inside ONE commit (one undo step).
    fn add_notes(
        &mut self,
        pattern: &str,
        notes: &[NewNote],
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if notes.is_empty() {
            return Err(invalid_args(
                "notes must contain at least one note. Example: {\"notes\":[{\"key\":36,\"start\":0,\"len\":240}]}",
            ));
        }
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        for (i, n) in notes.iter().enumerate() {
            check_note_fields(
                &format!("notes[{i}]"),
                Some(n.key),
                Some(n.start),
                Some(n.len),
                n.vel,
                n.detune,
                pat.length_ticks,
            )?;
        }
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        let new_notes: Vec<(String, &NewNote)> =
            notes.iter().map(|n| (self.next_id(), n)).collect();
        let note_ids: Vec<String> = new_notes.iter().map(|(id, _)| id.clone()).collect();
        let count = new_notes.len();
        self.commit(
            origin.clone(),
            &format!("Add {count} note(s) to \"{pat_name}\""),
            move |root| {
                let list = notes_container(root, &pat_id)?;
                for (id, n) in &new_notes {
                    let nm = list.push_container(LoroMap::new())?;
                    nm.insert("id", id.clone())?;
                    nm.insert("key", n.key as i64)?;
                    nm.insert("start", n.start as i64)?;
                    nm.insert("len", n.len as i64)?;
                    nm.insert("vel", n.vel.unwrap_or(DEFAULT_VELOCITY))?;
                    nm.insert("detune", f64::from(n.detune.unwrap_or(0.0)))?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "note_ids": note_ids }),
            changed: true,
        })
    }

    /// `remove_notes`: every id must exist in the materialized pattern
    /// (unknown ids error and list valid ones), then the matching list
    /// elements are deleted inside ONE commit.
    fn remove_notes(
        &mut self,
        pattern: &str,
        note_ids: &[String],
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if note_ids.is_empty() {
            return Err(invalid_args(
                "note_ids must contain at least one note id (see get_pattern → notes[].id)",
            ));
        }
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        let existing: HashSet<&str> = pat.notes.iter().map(|n| n.id.as_str()).collect();
        let missing: Vec<&str> = note_ids
            .iter()
            .map(String::as_str)
            .filter(|id| !existing.contains(id))
            .collect();
        if !missing.is_empty() {
            return Err(invalid_args(format!(
                "unknown note ids {missing:?} in pattern \"{pattern}\". Valid note ids: {}",
                valid_note_ids(pat)
            )));
        }
        let wanted: HashSet<String> = note_ids.iter().cloned().collect();
        let removed = wanted.len();
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        self.commit(
            origin.clone(),
            &format!("Remove {removed} note(s) from \"{pat_name}\""),
            move |root| {
                let list = notes_container(root, &pat_id)?;
                let mut drop: Vec<usize> = Vec::new();
                for i in 0..list.len() {
                    if let Some(ValueOrContainer::Container(Container::Map(m))) = list.get(i) {
                        if let Some(ValueOrContainer::Value(LoroValue::String(id))) = m.get("id") {
                            if wanted.contains(id.as_str()) {
                                drop.push(i);
                            }
                        }
                    }
                }
                // Delete back-to-front so earlier indices stay valid.
                for &i in drop.iter().rev() {
                    list.delete(i, 1)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "removed": removed }),
            changed: true,
        })
    }

    /// `update_notes`: validates every update (known id + same ranges as
    /// `add_notes`) before writing, then inserts the provided fields into
    /// the matching note maps inside ONE commit.
    fn update_notes(
        &mut self,
        pattern: &str,
        updates: &[NoteUpdate],
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if updates.is_empty() {
            return Err(invalid_args(
                "updates must contain at least one update. Example: {\"updates\":[{\"id\":\"<note_id>\",\"vel\":0.5}]}",
            ));
        }
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        let existing: HashSet<&str> = pat.notes.iter().map(|n| n.id.as_str()).collect();
        for (i, u) in updates.iter().enumerate() {
            if !existing.contains(u.id.as_str()) {
                return Err(invalid_args(format!(
                    "updates[{i}].id \"{}\" is not a note in pattern \"{pattern}\". Valid note ids: {}",
                    u.id,
                    valid_note_ids(pat)
                )));
            }
            check_note_fields(
                &format!("updates[{i}]"),
                u.key,
                u.start,
                u.len,
                u.vel,
                u.detune,
                pat.length_ticks,
            )?;
        }
        let updates: Vec<NoteUpdate> = updates.to_vec();
        let updated = updates.len();
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        self.commit(
            origin.clone(),
            &format!("Update {updated} note(s) in \"{pat_name}\""),
            move |root| {
                let list = notes_container(root, &pat_id)?;
                let wanted: HashSet<&str> = updates.iter().map(|u| u.id.as_str()).collect();
                let mut targets: Vec<LoroMap> = Vec::new();
                for i in 0..list.len() {
                    if let Some(ValueOrContainer::Container(Container::Map(m))) = list.get(i) {
                        if let Some(ValueOrContainer::Value(LoroValue::String(id))) = m.get("id") {
                            if wanted.contains(id.as_str()) {
                                targets.push(m);
                            }
                        }
                    }
                }
                for u in &updates {
                    for m in &targets {
                        let is_target = matches!(
                            m.get("id"),
                            Some(ValueOrContainer::Value(LoroValue::String(id)))
                                if id.as_str() == u.id
                        );
                        if !is_target {
                            continue;
                        }
                        if let Some(key) = u.key {
                            m.insert("key", key as i64)?;
                        }
                        if let Some(start) = u.start {
                            m.insert("start", start as i64)?;
                        }
                        if let Some(len) = u.len {
                            m.insert("len", len as i64)?;
                        }
                        if let Some(vel) = u.vel {
                            m.insert("vel", vel)?;
                        }
                        if let Some(detune) = u.detune {
                            m.insert("detune", f64::from(detune))?;
                        }
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "updated": updated }),
            changed: true,
        })
    }

    /// `set_performance`: validates the pattern, note ids and gesture
    /// ranges, then writes the note gestures and/or `perf_on` in ONE commit.
    fn set_performance(
        &mut self,
        pattern: &str,
        notes: &[NoteGestures],
        on: Option<bool>,
        phrase: Option<&crate::command::PhraseGestures>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if notes.is_empty() && on.is_none() && phrase.is_none() {
            return Err(invalid_args(
                "set_performance needs `notes` (at least one {id, gestures}), `phrase` and/or `on`",
            ));
        }
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        let existing: HashSet<&str> = pat.notes.iter().map(|n| n.id.as_str()).collect();
        for (i, n) in notes.iter().enumerate() {
            if !existing.contains(n.id.as_str()) {
                return Err(invalid_args(format!(
                    "notes[{i}].id \"{}\" is not a note in pattern \"{pattern}\". Valid note ids: {}",
                    n.id,
                    valid_note_ids(pat)
                )));
            }
            if let Some(g) = &n.gestures {
                let problems = g.problems();
                if !problems.is_empty() {
                    return Err(invalid_args(format!(
                        "notes[{i}].gestures: {}",
                        problems.join("; ")
                    )));
                }
            }
        }
        // `notes` first, then `phrase` on top; only touched ids are written.
        let mut perf = pat.performance.notes.clone();
        let mut touched: BTreeSet<String> = BTreeSet::new();
        for n in notes {
            match &n.gestures {
                Some(g) => {
                    let mut g = g.clone();
                    g.clamp();
                    perf.insert(n.id.clone(), g);
                }
                None => {
                    perf.remove(&n.id);
                }
            }
            touched.insert(n.id.clone());
        }
        let mut phrase_value = None;
        if let Some(ph) = phrase {
            let ms_per_tick = 60_000.0 / (project.tempo_bpm.max(1.0) * f64::from(PPQ));
            let v = crate::phrase::apply(pat, &mut perf, ph, ms_per_tick).map_err(invalid_args)?;
            for ids in v["touched"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
            {
                touched.extend(
                    ids.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(String::from),
                );
            }
            phrase_value = Some(v);
        }
        // Per-note keys, so peers editing different notes both win.
        let changes: Vec<(String, Option<String>)> = touched
            .into_iter()
            .map(|id| {
                let json = perf
                    .get(&id)
                    .map(|g| serde_json::to_string(g).unwrap_or_default());
                (id, json)
            })
            .collect();
        let on_now = on.unwrap_or(pat.performance.on);
        let pat_id = pat.id.clone();
        let label = format!("Set performance of \"{}\"", pat.name);
        let mut value = json!({ "performed": perf.len(), "on": on_now });
        if let Some(v) = phrase_value {
            let silent = ["scoop", "fall", "vibrato", "slur"].iter().any(|k| {
                v["touched"]
                    .get(*k)
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
            });
            if silent && timing_only(&project, &pat_id) {
                value["warning"] = json!("this pattern plays on a sampler: only shift and gate are heard; scoop, fall, vibrato and slur are stored but silent");
            }
            value["phrase"] = v;
        }
        self.commit(origin.clone(), &label, move |root| {
            let pm = pattern_map(root, &pat_id)?;
            if let Some(on) = on {
                pm.insert("perf_on", on)?;
            }
            let m = match pm.get("perf") {
                Some(ValueOrContainer::Container(Container::Map(m))) => m,
                _ => pm.insert_container("perf", LoroMap::new())?,
            };
            for (id, json) in &changes {
                match json {
                    Some(s) => m.insert(id, s.clone())?,
                    None => m.delete(id)?,
                }
            }
            Ok(())
        })?;
        Ok(DispatchOk {
            value,
            changed: true,
        })
    }

    /// `set_swing`: validates the pattern id and the 0–1 range, then
    /// writes `swing` on the pattern map inside ONE commit.
    fn set_swing(
        &mut self,
        pattern: &str,
        amount: f64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        if !amount.is_finite() || !(0.0..=1.0).contains(&amount) {
            return Err(invalid_args(format!(
                "amount must be a finite number between 0 and 1 (got {amount}). 0 = straight, 1 = maximum swing. Example: {{\"pattern\":\"{pattern}\",\"amount\":0.5}}"
            )));
        }
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        self.commit(
            origin.clone(),
            &format!("Set swing of \"{pat_name}\" to {amount}"),
            move |root| {
                pattern_map(root, &pat_id)?.insert("swing", amount)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "swing": amount }),
            changed: true,
        })
    }

    /// `set_pattern_length`: same `length_ticks` rules as
    /// `create_pattern`, then writes it inside ONE commit. Notes are
    /// never touched — notes at or past the new length stay in the doc
    /// (silent: the engine compiler skips `start >= length_ticks`) and
    /// come back when the pattern grows again. A "linked clip" is a
    /// pattern clip whose slot's ACTIVE variant is this pattern — clips
    /// on a slot where the pattern is an inactive alternative are
    /// neither resized nor listed. With `resize_clips`, every linked
    /// clip whose len equals the OLD length gets the new length inside
    /// the same commit; a deliberately trimmed clip keeps its len.
    /// The reply always reports `resized_clips` and `shorter_clips`
    /// (linked clips still shorter than the new length), plus a `hint`
    /// naming them when any remain.
    fn set_pattern_length(
        &mut self,
        pattern: &str,
        length_ticks: u64,
        resize_clips: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        if !(PATTERN_LEN_MIN..=PATTERN_LEN_MAX).contains(&length_ticks)
            || !length_ticks.is_multiple_of(PATTERN_LEN_STEP)
        {
            return Err(invalid_args(format!(
                "length_ticks must be a multiple of {PATTERN_LEN_STEP} between {PATTERN_LEN_MIN} and {PATTERN_LEN_MAX} (got {length_ticks}). One bar is 3840, one step is 240. Example: {{\"length_ticks\":7680}}"
            )));
        }
        // Linked clips: pattern clips whose slot's active variant is
        // this pattern, as `(clip_id, len)` pairs.
        let linked: Vec<(&str, u64)> = project
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .filter_map(|c| match c {
                Clip::PatternClip { id, slot, len, .. } => project
                    .slots
                    .get(slot.as_str())
                    .and_then(|s| s.variants.get(s.active))
                    .filter(|pid| pid.as_str() == pat.id)
                    .map(|_| (id.as_str(), *len)),
                _ => None,
            })
            .collect();
        // Only clips still at the OLD length resize — a clip trimmed
        // to a custom len is left alone and reported as shorter.
        let mut resized: Vec<String> = if resize_clips {
            linked
                .iter()
                .filter(|(_, len)| *len == pat.length_ticks)
                .map(|(id, _)| id.to_string())
                .collect()
        } else {
            Vec::new()
        };
        resized.sort_unstable();
        // Resized clips land exactly on the new length, so only
        // untouched linked clips shorter than it are listed.
        let mut shorter: Vec<String> = linked
            .iter()
            .filter(|(id, len)| *len < length_ticks && !resized.iter().any(|r| r == id))
            .map(|(id, _)| id.to_string())
            .collect();
        shorter.sort_unstable();
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        let clip_lens: Vec<String> = resized.clone();
        self.commit(
            origin.clone(),
            &format!("Set length of \"{pat_name}\" to {length_ticks} ticks"),
            move |root| {
                pattern_map(root, &pat_id)?.insert("length_ticks", length_ticks as i64)?;
                for cid in &clip_lens {
                    clip_map(root, cid)?.insert("len", length_ticks as i64)?;
                }
                Ok(())
            },
        )?;
        let hint = shorter.first().map(|first| {
            let n = shorter.len();
            let (noun, verb, pronoun) = if n == 1 {
                ("clip", "is", "it")
            } else {
                ("clips", "are", "them")
            };
            format!(
                "{n} {noun} that play{} this pattern ({}) {verb} shorter than its new length {length_ticks}, so the end of the pattern is silent there. Grow {pronoun} with trim_clip {{\"clip\":\"{first}\",\"len\":{length_ticks}}}, or call set_pattern_length again with resize_clips:true.",
                if n == 1 { "s" } else { "" },
                shorter.join(", ")
            )
        });
        let mut value = json!({
            "length_ticks": length_ticks,
            "resized_clips": resized,
            "shorter_clips": shorter,
        });
        if let Some(hint) = hint {
            value["hint"] = json!(hint);
        }
        Ok(DispatchOk {
            value,
            changed: true,
        })
    }

    /// `set_row_length`: sets (or with `steps: None`, deletes) the row's
    /// entry in the pattern's `row_lengths` map inside ONE commit. Only
    /// future `toggle_step` calls observe it — existing notes are never
    /// rewritten. Resetting a row that already uses the pattern length is
    /// a no-op (no empty history entry).
    fn set_row_length(
        &mut self,
        pattern: &str,
        key: u64,
        steps: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        if key > 127 {
            return Err(invalid_args(format!(
                "key must be a MIDI note 0–127 (got {key}). Example: {{\"key\":36}}"
            )));
        }
        let pattern_steps = pat.length_ticks / STEP_TICKS;
        let key = key as u8;
        let effective = match steps {
            Some(s) => {
                if !(1..=pattern_steps).contains(&s) {
                    return Err(invalid_args(format!(
                        "steps must be between 1 and {pattern_steps}, the pattern's step count (got {s}). Pass \"steps\":null to reset the row to the pattern length"
                    )));
                }
                s
            }
            None => {
                if !pat.row_lengths.contains_key(&key) {
                    // Already at the pattern length: nothing to write.
                    return Ok(DispatchOk {
                        value: json!({ "key": key, "row_length": pattern_steps }),
                        changed: false,
                    });
                }
                pattern_steps
            }
        };
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        let message = match steps {
            Some(s) => format!("Set row length of key {key} in \"{pat_name}\" to {s}"),
            None => format!("Reset row length of key {key} in \"{pat_name}\""),
        };
        self.commit(origin.clone(), &message, move |root| {
            let rl = row_lengths_container(root, &pat_id)?;
            match steps {
                Some(s) => {
                    rl.insert(&key.to_string(), s as i64)?;
                }
                None => rl.delete(&key.to_string())?,
            }
            Ok(())
        })?;
        Ok(DispatchOk {
            value: json!({ "key": key, "row_length": effective }),
            changed: true,
        })
    }

    /// `toggle_step`: computes the cell's positions — every pattern step
    /// `p ≡ step (mod row_length)` — then either removes every `key` note
    /// starting at a position (when one already starts at `step * 240`)
    /// or adds a `len:240` note at each position lacking one, inside ONE
    /// commit (one undo step).
    fn toggle_step(
        &mut self,
        pattern: &str,
        key: u64,
        step: u64,
        vel: Option<f64>,
        detune: Option<f32>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pat = project
            .patterns
            .get(pattern)
            .ok_or_else(|| unknown_pattern_err(&project, pattern))?;
        if key > 127 {
            return Err(invalid_args(format!(
                "key must be a MIDI note 0–127 (got {key}). Example: {{\"key\":36}}"
            )));
        }
        check_note_fields(
            "toggle_step",
            None,
            None,
            None,
            vel,
            detune,
            pat.length_ticks,
        )?;
        let key = key as u8;
        let pattern_steps = pat.length_ticks / STEP_TICKS;
        let row_len = u64::from(
            pat.row_lengths
                .get(&key)
                .copied()
                .unwrap_or(pattern_steps as u32),
        );
        if step >= row_len {
            return Err(invalid_args(format!(
                "step must be between 0 and {} for row key {key} (row length is {row_len} step{}; got {step}). Row lengths are set with set_row_length; the pattern has {pattern_steps} steps",
                row_len - 1,
                if row_len == 1 { "" } else { "s" }
            )));
        }
        let positions: Vec<u64> = (0..pattern_steps)
            .filter(|p| p % row_len == step)
            .map(|p| p * STEP_TICKS)
            .collect();
        let at_position: HashSet<u64> = positions.iter().copied().collect();
        let on = pat
            .notes
            .iter()
            .any(|n| n.key == key && n.start == step * STEP_TICKS);
        let pat_id = pat.id.clone();
        let pat_name = pat.name.clone();
        let message = format!("Toggle step {step} of key {key} in \"{pat_name}\"");
        if on {
            // Cell is on → remove every `key` note starting at any of the
            // cell's positions (kept in pattern order for a stable result).
            let removed: Vec<String> = pat
                .notes
                .iter()
                .filter(|n| n.key == key && at_position.contains(&n.start))
                .map(|n| n.id.clone())
                .collect();
            let wanted: HashSet<String> = removed.iter().cloned().collect();
            self.commit(origin.clone(), &message, move |root| {
                let list = notes_container(root, &pat_id)?;
                let mut drop: Vec<usize> = Vec::new();
                for i in 0..list.len() {
                    if let Some(ValueOrContainer::Container(Container::Map(m))) = list.get(i) {
                        if let Some(ValueOrContainer::Value(LoroValue::String(id))) = m.get("id") {
                            if wanted.contains(id.as_str()) {
                                drop.push(i);
                            }
                        }
                    }
                }
                // Delete back-to-front so earlier indices stay valid.
                for &i in drop.iter().rev() {
                    list.delete(i, 1)?;
                }
                Ok(())
            })?;
            Ok(DispatchOk {
                value: json!({ "on": false, "note_ids": removed }),
                changed: true,
            })
        } else {
            // Cell is off → add a note at every position without a `key`
            // note starting there (existing notes are kept, not duplicated).
            let taken: HashSet<u64> = pat
                .notes
                .iter()
                .filter(|n| n.key == key)
                .map(|n| n.start)
                .collect();
            let new_notes: Vec<(String, u64)> = positions
                .iter()
                .copied()
                .filter(|p| !taken.contains(p))
                .map(|start| (self.next_id(), start))
                .collect();
            let note_ids: Vec<String> = new_notes.iter().map(|(id, _)| id.clone()).collect();
            self.commit(origin.clone(), &message, move |root| {
                let list = notes_container(root, &pat_id)?;
                for (id, start) in &new_notes {
                    let nm = list.push_container(LoroMap::new())?;
                    nm.insert("id", id.clone())?;
                    nm.insert("key", i64::from(key))?;
                    nm.insert("start", *start as i64)?;
                    nm.insert("len", STEP_TICKS as i64)?;
                    nm.insert("vel", vel.unwrap_or(DEFAULT_VELOCITY))?;
                    nm.insert("detune", f64::from(detune.unwrap_or(0.0)))?;
                }
                Ok(())
            })?;
            Ok(DispatchOk {
                value: json!({ "on": true, "note_ids": note_ids }),
                changed: true,
            })
        }
    }

    /// `add_pattern_clip`: resolves exactly one of `slot`/`pattern` to a
    /// slot belonging to `track`, then pushes a `pattern_clip` map onto
    /// the track's clips list inside ONE commit.
    fn add_pattern_clip(
        &mut self,
        track: &str,
        slot: Option<&str>,
        pattern: Option<&str>,
        start: u64,
        len: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if let TrackKind::Audio { .. } = tr.kind {
            return Err(invalid_args(format!(
                "track \"{}\" (\"{}\") is an audio track — pattern clips only go on instrument tracks. To place audio here use add_audio_clip: {{\"track\":\"{}\",\"audio\":\"<audio_id>\",\"start\":{start}}}",
                tr.id, tr.name, tr.id
            )));
        }
        if slot.is_some() == pattern.is_some() {
            return Err(invalid_args(
                "pass exactly one of slot or pattern. Example: {\"track\":\"<track_id>\",\"slot\":\"<slot_id>\",\"start\":0}",
            ));
        }
        let pattern_id = pattern.map(str::to_string);
        let slot_id = if let Some(s) = slot {
            match project.slots.get(s) {
                Some(sl) if sl.track == track => s.to_string(),
                _ => return Err(wrong_track_slot_err(&project, track, s)),
            }
        } else {
            let pid = pattern_id.as_deref().expect("exactly one checked");
            project
                .patterns
                .get(pid)
                .ok_or_else(|| unknown_pattern_err(&project, pid))?;
            match slots_on_track(&project, track)
                .into_iter()
                .find(|s| s.variants.iter().any(|v| v == pid))
            {
                Some(sl) => sl.id.clone(),
                None => {
                    if project
                        .slots
                        .values()
                        .any(|s| s.variants.iter().any(|v| v == pid))
                    {
                        return Err(wrong_track_slot_err(&project, track, pid));
                    }
                    return Err(invalid_args(format!(
                        "no slot contains pattern \"{pid}\"; pass a slot id instead. {}",
                        track_slot_list(&project, track)
                    )));
                }
            }
        };
        let len = match len {
            Some(l) => l,
            None => default_clip_len(&project, &slot_id, pattern_id.as_deref()),
        };
        if len == 0 || len > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "len must be between 1 and {} ticks (got {len}). One bar is 3840, one step is 240",
                i64::MAX
            )));
        }
        if start > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "start must be between 0 and {} ticks (got {start})",
                i64::MAX
            )));
        }
        let clip_id = self.next_id();
        let cid = clip_id.clone();
        let track_id = tr.id.clone();
        let track_name = tr.name.clone();
        self.commit(
            origin.clone(),
            &format!("Add clip to \"{track_name}\""),
            move |root| {
                let clips = clips_container(root, &track_id)?;
                let cm = clips.push_container(LoroMap::new())?;
                cm.insert("type", "pattern_clip")?;
                cm.insert("id", cid)?;
                cm.insert("slot", slot_id)?;
                cm.insert("start", start as i64)?;
                cm.insert("len", len as i64)?;
                cm.insert("offset", 0_i64)?;
                cm.insert("muted", false)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip_id }),
            changed: true,
        })
    }

    /// `add_audio_clip`: validates `track` is an audio track and `audio`
    /// is an imported file, then pushes an `audio_clip` map — one take
    /// `{audio, src_offset_sec: 0}`, active 0, gain 0 dB, no fades —
    /// onto the track's clips list inside ONE commit.
    fn add_audio_clip(
        &mut self,
        track: &str,
        audio: &str,
        start: u64,
        len: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if !matches!(tr.kind, TrackKind::Audio { .. }) {
            return Err(not_audio_track_err(
                &project,
                tr,
                "audio clips only go on audio tracks",
            ));
        }
        let file = project
            .audio
            .get(audio)
            .ok_or_else(|| unknown_audio_err(&project, audio))?;
        let len = match len {
            Some(l) => l,
            // File length in seconds → ticks at the current tempo
            // (one beat = PPQ ticks); a sub-tick file still gets a
            // playable minimum of 1.
            None => ((file.frames as f64 / f64::from(file.sample_rate))
                * project.tempo_bpm
                * f64::from(PPQ)
                / 60.0)
                .round()
                .clamp(1.0, i64::MAX as f64) as u64,
        };
        if len == 0 || len > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "len must be between 1 and {} ticks (got {len}). One bar is 3840, one step is 240",
                i64::MAX
            )));
        }
        if start > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "start must be between 0 and {} ticks (got {start})",
                i64::MAX
            )));
        }
        let clip_id = self.next_id();
        let cid = clip_id.clone();
        let track_id = tr.id.clone();
        let track_name = tr.name.clone();
        let audio_id = audio.to_string();
        self.commit(
            origin.clone(),
            &format!("Add audio clip to \"{track_name}\""),
            move |root| {
                let clips = clips_container(root, &track_id)?;
                let cm = clips.push_container(LoroMap::new())?;
                cm.insert("type", "audio_clip")?;
                cm.insert("id", cid)?;
                cm.insert("start", start as i64)?;
                cm.insert("len", len as i64)?;
                cm.insert("gain_db", 0.0_f64)?;
                cm.insert("fade_in", 0_i64)?;
                cm.insert("fade_out", 0_i64)?;
                cm.insert("fade_curve", "linear")?;
                cm.insert("muted", false)?;
                cm.insert("active", 0_i64)?;
                let takes = cm.insert_container("takes", LoroList::new())?;
                let tm = takes.push_container(LoroMap::new())?;
                tm.insert("audio", audio_id)?;
                tm.insert("src_offset_sec", 0.0_f64)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip_id }),
            changed: true,
        })
    }

    /// `move_clips`: validates every id against the materialized clips
    /// and bounds the whole shift — a clip landing before tick 0 or
    /// past the maximum errors naming the allowed delta — then writes
    /// each new `start` inside ONE commit (one undo step).
    fn move_clips(
        &mut self,
        clips: &[String],
        delta: i64,
        dest: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let targets = resolve_clips(&project, clips, "clips")?;
        let plan = match dest {
            Some(d) => Some(self.plan_dest(&project, &targets, d, true)?),
            None => None,
        };
        let crossing = |t: &Track| dest.is_some_and(|d| d != t.id);
        if delta == 0 && !targets.iter().any(|(t, _)| crossing(t)) {
            return Ok(DispatchOk {
                value: json!({ "moved": targets.len() }),
                changed: false,
            });
        }
        let min_start = targets
            .iter()
            .map(|(_, c)| clip_start(c))
            .min()
            .unwrap_or(0);
        let max_start = targets
            .iter()
            .map(|(_, c)| clip_start(c))
            .max()
            .unwrap_or(0);
        if delta < 0 && min_start as i128 + (delta as i128) < 0 {
            return Err(invalid_args(format!(
                "delta {delta} would move a clip before tick 0 (earliest clip start is {min_start}); the minimum allowed delta is {}",
                -(min_start as i64)
            )));
        }
        if delta > 0 && max_start as i128 + delta as i128 > i64::MAX as i128 {
            return Err(invalid_args(format!(
                "delta {delta} would move a clip past the maximum tick {} (latest clip start is {max_start}); the maximum allowed delta is {}",
                i64::MAX,
                i64::MAX - max_start as i64
            )));
        }
        // New starts computed before the commit — a repeated id writes
        // the same value twice, it never accumulates the delta.
        // A clip changing track carries its snapshot (re-pushed there).
        let mut seen = HashSet::new();
        let writes: Vec<(String, i64, Option<Clip>)> = targets
            .iter()
            .filter(|(_, c)| seen.insert(clip_id(c)))
            .map(|(t, c)| {
                (
                    clip_id(c).to_string(),
                    (clip_start(c) as i128 + delta as i128) as i64,
                    crossing(t).then(|| (*c).clone()),
                )
            })
            .collect();
        let count = writes.len();
        let label = match dest.and_then(|d| project.tracks.iter().find(|t| t.id == d)) {
            Some(t) => format!("Move {count} clip(s) by {delta} ticks to \"{}\"", t.name),
            None => format!("Move {count} clip(s) by {delta} ticks"),
        };
        let dest = dest.map(str::to_string);
        self.commit(origin.clone(), &label, move |root| {
            if let Some(p) = &plan {
                p.write_slots(root)?;
            }
            for (cid, start, carried) in &writes {
                match (carried, &plan, &dest) {
                    (Some(c), Some(p), Some(d)) => {
                        if let Some((list, i)) = clip_position(root, cid)? {
                            list.delete(i, 1)?;
                        }
                        let c = p.retarget(c);
                        push_clip_to_list(&clips_container(root, d)?, &c, cid, *start as u64)?;
                    }
                    _ => {
                        clip_map(root, cid)?.insert("start", *start)?;
                    }
                }
            }
            Ok(())
        })?;
        Ok(DispatchOk {
            value: json!({ "moved": count }),
            changed: true,
        })
    }

    /// `trim_clip`: computes the new start/len plus the pattern-offset
    /// shift that keeps every remaining note at its absolute tick, then
    /// writes the changed fields inside ONE commit.
    fn trim_clip(
        &mut self,
        clip: &str,
        start: Option<u64>,
        len: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if start.is_none() && len.is_none() {
            return Err(invalid_args(
                "trim_clip needs at least one of \"start\" or \"len\". Example: {\"clip\":\"<clip_id>\",\"start\":480,\"len\":3360}",
            ));
        }
        let project = self.doc.materialize().project;
        let (_, c) = resolve_clip(&project, clip)?;
        let (cur_start, cur_len, cur_offset) = match c {
            Clip::PatternClip {
                start, len, offset, ..
            } => (*start, *len, *offset),
            Clip::AudioClip { start, len, .. } => (*start, *len, 0),
        };
        let cur_end = cur_start + cur_len;
        let new_start = start.unwrap_or(cur_start);
        let new_len = match len {
            Some(l) => l,
            // No len: the end is kept — start must stay before it.
            None if new_start >= cur_end => {
                return Err(invalid_args(format!(
                    "start must be before the clip's end {cur_end} when \"len\" is omitted (got {new_start}); pass an explicit \"len\" to move the clip or extend past the end"
                )));
            }
            None => cur_end - new_start,
        };
        if new_len == 0 || new_len > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "len must be between 1 and {} ticks (got {new_len}). One bar is 3840, one step is 240",
                i64::MAX
            )));
        }
        if new_start > i64::MAX as u64 || new_len > i64::MAX as u64 - new_start {
            return Err(invalid_args(format!(
                "start + len must fit in {} ticks (got start {new_start}, len {new_len})",
                i64::MAX
            )));
        }
        if new_start == cur_start && new_len == cur_len {
            return Ok(DispatchOk {
                value: json!({ "clip_id": clip, "start": new_start, "len": new_len }),
                changed: false,
            });
        }
        // The loop position at the clip start shifts by the start delta;
        // rem_euclid wraps it into the pattern — a left extension rolls
        // the offset back through the loop, revealing earlier passes.
        let shift = new_start as i128 - cur_start as i128;
        let new_offset = matches!(c, Clip::PatternClip { .. })
            .then(|| shifted_pattern_offset(&project, c, cur_offset, shift));
        // An audio clip's takes advance by the trimmed ticks converted
        // to seconds at the current tempo, keeping the remaining audio
        // at its absolute position; a left extension clamps at 0 —
        // nothing exists before the file's start.
        let new_take_offsets: Option<Vec<f64>> = match c {
            Clip::AudioClip { takes, .. } if shift != 0 => Some(
                shifted_audio_takes(takes, shift, project.tempo_bpm)
                    .into_iter()
                    .map(|t| t.src_offset_sec)
                    .collect(),
            ),
            _ => None,
        };
        // An audio clip's fades must fit the new length: fade_in wins,
        // fade_out takes what remains — a clip shorter than its fades
        // would otherwise carry an invalid pair.
        let new_fades: Option<(u64, u64)> = match c {
            Clip::AudioClip {
                fade_in, fade_out, ..
            } if new_len != cur_len => {
                let fi = (*fade_in).min(new_len);
                let fo = (*fade_out).min(new_len - fi);
                (fi != *fade_in || fo != *fade_out).then_some((fi, fo))
            }
            _ => None,
        };
        let cid = clip.to_string();
        self.commit(
            origin.clone(),
            &format!("Trim clip \"{clip}\""),
            move |root| {
                let cm = clip_map(root, &cid)?;
                if new_start != cur_start {
                    cm.insert("start", new_start as i64)?;
                }
                if new_len != cur_len {
                    cm.insert("len", new_len as i64)?;
                }
                if let Some(o) = new_offset {
                    if o != cur_offset {
                        cm.insert("offset", o as i64)?;
                    }
                }
                if let Some(offsets) = &new_take_offsets {
                    if let Some(ValueOrContainer::Container(Container::List(takes))) =
                        cm.get("takes")
                    {
                        for (i, off) in offsets.iter().enumerate() {
                            if let Some(ValueOrContainer::Container(Container::Map(tk))) =
                                takes.get(i)
                            {
                                tk.insert("src_offset_sec", *off)?;
                            }
                        }
                    }
                }
                if let Some((fi, fo)) = new_fades {
                    cm.insert("fade_in", fi as i64)?;
                    cm.insert("fade_out", fo as i64)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip, "start": new_start, "len": new_len }),
            changed: true,
        })
    }

    /// `split_clip`: shrinks the original to the head and appends a new
    /// linked clip for the tail — same slot and muted state, pattern
    /// offset advanced into the loop — inside ONE commit. For an
    /// `audio_clip` the tail keeps the takes, gain and fades with every
    /// take's `src_offset_sec` advanced by the head's length in
    /// seconds at the current tempo.
    fn split_clip(
        &mut self,
        clip: &str,
        at: u64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (_, c) = resolve_clip(&project, clip)?;
        let end = clip_start(c) + clip_len(c);
        if at <= clip_start(c) || at >= end {
            return Err(invalid_args(format!(
                "at must be strictly inside clip \"{clip}\": the valid range is {} < at < {end} (got {at}). One bar is 3840, one step is 240",
                clip_start(c)
            )));
        }
        let head_len = at - clip_start(c);
        let tail_len = end - at;
        enum Tail {
            Pattern {
                slot: String,
                offset: u64,
            },
            Audio {
                takes: Vec<Take>,
                active: usize,
                gain_db: f32,
                /// The head's kept fade-in, clamped to `head_len`; the
                /// tail's fade-in is always 0 — a cut edge has no fade.
                head_fade_in: u64,
                /// The tail's kept fade-out, clamped to `tail_len`;
                /// the head's fade-out is always 0.
                tail_fade_out: u64,
                fade_curve: String,
            },
        }
        let (cid, muted, tail) = match c {
            Clip::PatternClip {
                id,
                slot,
                offset,
                muted,
                ..
            } => {
                // The tail starts `at - start` ticks deeper into the
                // pattern loop — wrapped by materialize's convention too.
                let tail_offset = shifted_pattern_offset(&project, c, *offset, head_len as i128);
                (
                    id.clone(),
                    *muted,
                    Tail::Pattern {
                        slot: slot.clone(),
                        offset: tail_offset,
                    },
                )
            }
            Clip::AudioClip {
                id,
                takes,
                active,
                gain_db,
                fade_in,
                fade_out,
                fade_curve,
                muted,
                ..
            } => {
                // Every take shifts by the head's length in seconds,
                // keeping the tail's audio at its absolute position.
                (
                    id.clone(),
                    *muted,
                    Tail::Audio {
                        takes: shifted_audio_takes(takes, head_len as i128, project.tempo_bpm),
                        active: *active,
                        gain_db: *gain_db,
                        head_fade_in: (*fade_in).min(head_len),
                        tail_fade_out: (*fade_out).min(tail_len),
                        fade_curve: fade_curve.clone(),
                    },
                )
            }
        };
        let tail_id = self.next_id();
        let tid = tail_id.clone();
        self.commit(
            origin.clone(),
            &format!("Split clip \"{clip}\" at {at}"),
            move |root| {
                let (clips, i) = clip_position(root, &cid)?.ok_or_else(|| {
                    LoroError::ArgErr(format!("clip \"{cid}\" is missing").into())
                })?;
                let Some(ValueOrContainer::Container(Container::Map(cm))) = clips.get(i) else {
                    return Err(LoroError::ArgErr(
                        format!("clip \"{cid}\" is missing").into(),
                    ));
                };
                cm.insert("len", head_len as i64)?;
                if let Tail::Audio { head_fade_in, .. } = &tail {
                    // The head keeps its fade-in only — the edge at
                    // `at` is a fresh cut with no fade-out.
                    cm.insert("fade_in", *head_fade_in as i64)?;
                    cm.insert("fade_out", 0_i64)?;
                }
                let tm = clips.push_container(LoroMap::new())?;
                tm.insert("id", tid)?;
                tm.insert("start", at as i64)?;
                tm.insert("len", tail_len as i64)?;
                tm.insert("muted", muted)?;
                match &tail {
                    Tail::Pattern { slot, offset } => {
                        tm.insert("type", "pattern_clip")?;
                        tm.insert("slot", slot.clone())?;
                        tm.insert("offset", *offset as i64)?;
                    }
                    Tail::Audio {
                        takes,
                        active,
                        gain_db,
                        tail_fade_out,
                        fade_curve,
                        ..
                    } => {
                        tm.insert("type", "audio_clip")?;
                        tm.insert("gain_db", *gain_db as f64)?;
                        tm.insert("fade_in", 0_i64)?;
                        tm.insert("fade_out", *tail_fade_out as i64)?;
                        tm.insert("fade_curve", fade_curve.clone())?;
                        tm.insert("active", *active as i64)?;
                        let tl = tm.insert_container("takes", LoroList::new())?;
                        for t in takes {
                            let tkm = tl.push_container(LoroMap::new())?;
                            tkm.insert("audio", t.audio.clone())?;
                            tkm.insert("src_offset_sec", t.src_offset_sec)?;
                        }
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_ids": [clip, tail_id] }),
            changed: true,
        })
    }

    /// `duplicate_clips`: copies keep the originals' slot (linked),
    /// length, offset and muted state at `start + delta` — inside ONE
    /// commit.
    fn duplicate_clips(
        &mut self,
        clips: &[String],
        delta: Option<i64>,
        dest: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let targets = resolve_clips(&project, clips, "clips")?;
        let plan = match dest {
            Some(d) => Some(self.plan_dest(&project, &targets, d, false)?),
            None => None,
        };
        let delta: i64 = match delta {
            Some(d) => d,
            // Default: the copies land right after the selection.
            None => {
                let min_start = targets
                    .iter()
                    .map(|(_, c)| clip_start(c))
                    .min()
                    .unwrap_or(0);
                let max_end = targets.iter().map(|(_, c)| clip_end(c)).max().unwrap_or(0);
                (max_end - min_start).min(i64::MAX as u64) as i64
            }
        };
        for (_, c) in &targets {
            let start = clip_start(c) as i128;
            if start + (delta as i128) < 0 {
                return Err(invalid_args(format!(
                    "delta {delta} would place clip \"{}\" before tick 0 (its start is {start}); the minimum allowed delta for it is {}",
                    clip_id(c),
                    -start
                )));
            }
            if start + delta as i128 > i64::MAX as i128 {
                return Err(invalid_args(format!(
                    "delta {delta} would place clip \"{}\" past the maximum tick {} (its start is {start}); the maximum allowed delta for it is {}",
                    clip_id(c),
                    i64::MAX,
                    i64::MAX as i128 - start
                )));
            }
        }
        // (track id, original snapshot, new clip id) — copies are made
        // of the originals, never of other copies.
        let mut copies: Vec<(String, Clip, String)> = Vec::with_capacity(targets.len());
        for (t, c) in &targets {
            let (tid, c) = match &plan {
                Some(p) => (p.dest.clone(), p.retarget(c)),
                None => (t.id.clone(), (*c).clone()),
            };
            copies.push((tid, c, self.next_id()));
        }
        let new_ids: Vec<String> = copies.iter().map(|(_, _, id)| id.clone()).collect();
        let count = copies.len();
        self.commit(
            origin.clone(),
            &format!("Duplicate {count} clip(s)"),
            move |root| {
                if let Some(p) = &plan {
                    p.write_slots(root)?;
                }
                for (tid, c, nid) in &copies {
                    let list = clips_container(root, tid)?;
                    let start = (clip_start(c) as i128 + delta as i128) as u64;
                    push_clip_to_list(&list, c, nid, start)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_ids": new_ids }),
            changed: true,
        })
    }

    /// `duplicate_range`: copies every clip overlapping `[start, end)`
    /// on the selected tracks (default: all tracks) so content at
    /// `start + d` lands at `to + d`, trimming clips that cross either
    /// edge while preserving pattern loop offset and audio take
    /// `src_offset_sec`. One commit, one undo step.
    fn duplicate_range(
        &mut self,
        start: u64,
        end: u64,
        to: u64,
        tracks: Option<&[String]>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if end <= start {
            return Err(invalid_args(format!(
                "end must be greater than start (got start {start}, end {end}). All positions are in ticks (1 bar = 3840, 1 beat = 960, 1 step = 240)"
            )));
        }
        let project = self.doc.materialize().project;
        let allowed_tracks: Option<HashSet<&str>> = match tracks {
            Some(ids) => {
                let mut set = HashSet::with_capacity(ids.len());
                for id in ids {
                    if !project.tracks.iter().any(|t| t.id == *id) {
                        return Err(unknown_track_err(&project, id));
                    }
                    set.insert(id.as_str());
                }
                Some(set)
            }
            None => None,
        };
        let range_len = end - start;
        let max_tick = i64::MAX as u64;
        if to > max_tick {
            let max_to = max_tick.saturating_sub(range_len);
            return Err(invalid_args(format!(
                "to {to} exceeds the maximum tick {max_tick}; the maximum allowed \"to\" for this range is {max_to}"
            )));
        }
        // (track id, trimmed copy positioned at its target start, new clip id).
        let mut copies: Vec<(String, Clip, String)> = Vec::new();
        for track in &project.tracks {
            if let Some(allowed) = &allowed_tracks {
                if !allowed.contains(track.id.as_str()) {
                    continue;
                }
            }
            for c in &track.clips {
                let c_start = clip_start(c);
                let c_end = clip_end(c);
                if c_start >= end || c_end <= start {
                    continue;
                }
                let sub_start = c_start.max(start);
                let sub_end = c_end.min(end);
                let sub_len = sub_end - sub_start;
                let rel = sub_start - start;
                let needed = rel.saturating_add(sub_len);
                if to > max_tick.saturating_sub(needed) {
                    let max_to = max_tick.saturating_sub(needed);
                    return Err(invalid_args(format!(
                        "to {to} would place a copy of clip \"{}\" past the maximum tick {max_tick}; the maximum allowed \"to\" for this range is {max_to}",
                        clip_id(c)
                    )));
                }
                let new_start = to + rel;
                let head_trim = sub_start - c_start;
                let tail_trimmed = sub_end < c_end;
                let new_id = self.next_id();
                let copy = match c {
                    Clip::PatternClip {
                        slot,
                        offset,
                        muted,
                        ..
                    } => {
                        let new_offset = if head_trim > 0 {
                            shifted_pattern_offset(&project, c, *offset, head_trim as i128)
                        } else {
                            *offset
                        };
                        Clip::PatternClip {
                            id: new_id.clone(),
                            slot: slot.clone(),
                            start: new_start,
                            len: sub_len,
                            offset: new_offset,
                            muted: *muted,
                        }
                    }
                    Clip::AudioClip {
                        takes,
                        active,
                        gain_db,
                        fade_in,
                        fade_out,
                        fade_curve,
                        muted,
                        ..
                    } => {
                        let new_takes = if head_trim > 0 {
                            shifted_audio_takes(takes, head_trim as i128, project.tempo_bpm)
                        } else {
                            takes.clone()
                        };
                        let new_fade_in = if head_trim > 0 {
                            0
                        } else {
                            (*fade_in).min(sub_len)
                        };
                        let new_fade_out = if tail_trimmed {
                            0
                        } else {
                            (*fade_out).min(sub_len - new_fade_in)
                        };
                        Clip::AudioClip {
                            id: new_id.clone(),
                            takes: new_takes,
                            active: *active,
                            start: new_start,
                            len: sub_len,
                            gain_db: *gain_db,
                            fade_in: new_fade_in,
                            fade_out: new_fade_out,
                            fade_curve: fade_curve.clone(),
                            muted: *muted,
                        }
                    }
                };
                copies.push((track.id.clone(), copy, new_id));
            }
        }
        if copies.is_empty() {
            return Ok(DispatchOk {
                value: json!({ "clip_ids": [] }),
                changed: false,
            });
        }
        let new_ids: Vec<String> = copies.iter().map(|(_, _, id)| id.clone()).collect();
        self.commit(
            origin.clone(),
            &format!("Duplicate range {start}..{end} to {to}"),
            move |root| {
                for (tid, c, nid) in &copies {
                    let list = clips_container(root, tid)?;
                    push_clip_to_list(&list, c, nid, clip_start(c))?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_ids": new_ids }),
            changed: true,
        })
    }

    /// `delete_clips`: removes each resolved clip element inside ONE
    /// commit. Slots and patterns are untouched — clips don't own them.
    fn delete_clips(&mut self, clips: &[String], origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let targets = resolve_clips(&project, clips, "clips")?;
        // Dedupe: a repeated id is one clip, one delete, one count.
        let mut seen = HashSet::new();
        let ids: Vec<String> = targets
            .iter()
            .map(|(_, c)| clip_id(c).to_string())
            .filter(|id| seen.insert(id.clone()))
            .collect();
        let count = ids.len();
        self.commit(
            origin.clone(),
            &format!("Delete {count} clip(s)"),
            move |root| {
                for cid in &ids {
                    if let Some((list, i)) = clip_position(root, cid)? {
                        list.delete(i, 1)?;
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "removed": count }),
            changed: true,
        })
    }

    /// `set_clip_muted`: writes `muted` on each resolved clip inside
    /// ONE commit; a call where every clip already has the state is a
    /// no-op (`changed:false`, no undo step).
    fn set_clip_muted(
        &mut self,
        clips: &[String],
        muted: bool,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let targets = resolve_clips(&project, clips, "clips")?;
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        let mut need = 0usize;
        for (_, c) in &targets {
            if seen.insert(clip_id(c).to_string()) {
                ids.push(clip_id(c).to_string());
                if clip_muted(c) != muted {
                    need += 1;
                }
            }
        }
        if need == 0 {
            return Ok(DispatchOk {
                value: json!({ "updated": 0, "muted": muted }),
                changed: false,
            });
        }
        let label = if muted { "Mute" } else { "Unmute" };
        self.commit(
            origin.clone(),
            &format!("{label} {} clip(s)", ids.len()),
            move |root| {
                for cid in &ids {
                    clip_map(root, cid)?.insert("muted", muted)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "updated": need, "muted": muted }),
            changed: true,
        })
    }

    /// `set_clip_gain`: validates the dB range, resolves an AUDIO clip
    /// (a pattern clip or unknown id errors fix-it style) and writes
    /// `gain_db` inside ONE commit. Same value → `changed:false`, no
    /// undo step (like `set_tempo`).
    fn set_clip_gain(
        &mut self,
        clip: &str,
        gain_db: f64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if !gain_db.is_finite() || !(CLIP_GAIN_MIN_DB..=CLIP_GAIN_MAX_DB).contains(&gain_db) {
            return Err(invalid_args(format!(
                "gain_db must be between {CLIP_GAIN_MIN_DB} and {CLIP_GAIN_MAX_DB} dB (got {gain_db}). Example: {{\"clip\":\"{clip}\",\"gain_db\":-6.0}}"
            )));
        }
        let project = self.doc.materialize().project;
        let (_, c) = resolve_audio_clip(&project, clip)?;
        let Clip::AudioClip {
            gain_db: current, ..
        } = c
        else {
            unreachable!("resolve_audio_clip only yields audio clips")
        };
        if *current as f64 == gain_db {
            return Ok(DispatchOk {
                value: json!({ "clip_id": clip, "gain_db": gain_db }),
                changed: false,
            });
        }
        let cid = clip.to_string();
        self.commit(
            origin.clone(),
            &format!("Set clip \"{clip}\" gain to {gain_db} dB"),
            move |root| {
                clip_map(root, &cid)?.insert("gain_db", gain_db)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip, "gain_db": gain_db }),
            changed: true,
        })
    }

    /// `set_clip_fades`: resolves an AUDIO clip, merges the given fields
    /// over the current ones, validates `fade_in + fade_out <= len` and
    /// the curve id against [`FADE_CURVES`], then writes the changed
    /// fields inside ONE commit. Same values → `changed:false`.
    fn set_clip_fades(
        &mut self,
        clip: &str,
        fade_in: Option<u64>,
        fade_out: Option<u64>,
        curve: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if fade_in.is_none() && fade_out.is_none() && curve.is_none() {
            return Err(invalid_args(
                "set_clip_fades needs at least one of \"fade_in\", \"fade_out\" or \"curve\". Example: {\"clip\":\"<clip_id>\",\"fade_in\":48,\"fade_out\":96,\"curve\":\"equal_power\"}",
            ));
        }
        if let Some(c) = curve {
            if !FADE_CURVES.contains(&c) {
                return Err(invalid_args(format!(
                    "unknown fade curve \"{c}\". Valid curves: {}",
                    FADE_CURVES.join(", ")
                )));
            }
        }
        let project = self.doc.materialize().project;
        let (_, c) = resolve_audio_clip(&project, clip)?;
        let Clip::AudioClip {
            len,
            fade_in: cur_in,
            fade_out: cur_out,
            fade_curve: cur_curve,
            ..
        } = c
        else {
            unreachable!("resolve_audio_clip only yields audio clips")
        };
        let new_in = fade_in.unwrap_or(*cur_in);
        let new_out = fade_out.unwrap_or(*cur_out);
        let new_curve = curve.unwrap_or(cur_curve.as_str()).to_string();
        if new_in.saturating_add(new_out) > *len {
            return Err(invalid_args(format!(
                "fade_in + fade_out must be at most the clip's len {len} ticks (got {new_in} + {new_out} = {}); the maximum total fade for clip \"{clip}\" is {len} ticks",
                new_in.saturating_add(new_out)
            )));
        }
        if new_in == *cur_in && new_out == *cur_out && new_curve == *cur_curve {
            return Ok(DispatchOk {
                value: json!({ "clip_id": clip, "fade_in": new_in, "fade_out": new_out, "curve": new_curve }),
                changed: false,
            });
        }
        let cid = clip.to_string();
        let curve_write = new_curve.clone();
        self.commit(
            origin.clone(),
            &format!("Set clip \"{clip}\" fades"),
            move |root| {
                let cm = clip_map(root, &cid)?;
                cm.insert("fade_in", new_in as i64)?;
                cm.insert("fade_out", new_out as i64)?;
                cm.insert("fade_curve", curve_write)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip, "fade_in": new_in, "fade_out": new_out, "curve": new_curve }),
            changed: true,
        })
    }

    /// `set_active_take`: resolves an AUDIO clip, bounds the index to
    /// the take stack (the error names the valid range and the clip's
    /// take count), then writes `active` on the clip map inside ONE
    /// commit. Same index is a no-op (`changed:false`).
    fn set_active_take(
        &mut self,
        clip: &str,
        take: u32,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (_, c) = resolve_audio_clip(&project, clip)?;
        let Clip::AudioClip { takes, active, .. } = c else {
            unreachable!("resolve_audio_clip only yields audio clips")
        };
        let n = takes.len();
        if take as usize >= n {
            return Err(invalid_args(format!(
                "take {take} is out of range for clip \"{clip}\": the clip has {n} take{}, valid take is 0 to {}",
                if n == 1 { "" } else { "s" },
                n - 1
            )));
        }
        if *active == take as usize {
            return Ok(DispatchOk {
                value: json!({ "clip_id": clip, "take": take }),
                changed: false,
            });
        }
        let cid = clip.to_string();
        self.commit(
            origin.clone(),
            &format!("Set clip \"{clip}\" active take to {take}"),
            move |root| {
                clip_map(root, &cid)?.insert("active", i64::from(take))?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "clip_id": clip, "take": take }),
            changed: true,
        })
    }

    /// The mono samples `take` contributes under `clip` —
    /// `src_offset_sec .. src_offset + len` in seconds at the project
    /// tempo, clamped to the decoded file — for `normalize_clips` and
    /// `strip_silence`. Errors mirror `audio_peaks`: `audio_not_synced`
    /// when the blob is not on this machine yet (retry, the caller
    /// cannot fix the id) and `audio_decode` when it fails to decode.
    fn decode_played_region(
        &self,
        project: &Project,
        clip_id: &str,
        take: &Take,
        len_ticks: u64,
    ) -> Result<(Vec<f32>, u32), CoreError> {
        let file = project
            .audio
            .get(take.audio.as_str())
            .ok_or_else(|| unknown_audio_err(project, &take.audio))?;
        let path = self.media_dir.join(&file.hash);
        if !path.is_file() {
            return Err(CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{}\" (\"{}\") played by clip \"{clip_id}\" has not synced to this machine yet — its blob is still being fetched. Retry once sync finishes",
                    take.audio, file.name
                ),
            ));
        }
        let (rate, channels, interleaved) = media::decode(&path).map_err(|e| {
            CoreError::new(
                "audio_decode",
                format!(
                    "cannot decode audio \"{}\" played by clip \"{clip_id}\": {e}",
                    take.audio
                ),
            )
        })?;
        let mono = mixdown_channels(&interleaved, usize::from(channels.max(1)));
        let rate_f = f64::from(rate);
        let lo = ((take.src_offset_sec * rate_f).round() as usize).min(mono.len());
        let hi = (((take.src_offset_sec + ticks_to_secs(len_ticks, project.tempo_bpm)) * rate_f)
            .round() as usize)
            .clamp(lo, mono.len());
        Ok((mono[lo..hi].to_vec(), rate))
    }

    /// `normalize_clips`: resolves every id to an AUDIO clip, decodes
    /// the region each plays and writes
    /// `gain_db = target_db − peak_db(region)` clamped to
    /// [`CLIP_GAIN_MIN_DB`]..=[`CLIP_GAIN_MAX_DB`] for every clip inside
    /// ONE commit. A region peaking at [`rdaw_analysis::DB_FLOOR`] is
    /// silence — the error names the clip. Clips already at their
    /// computed gain write nothing; all-same → `changed:false`, no
    /// undo step.
    fn normalize_clips(
        &mut self,
        ids: &[String],
        target_db: Option<f64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let target = target_db.unwrap_or(NORMALIZE_TARGET_DB);
        if !target.is_finite() || !(NORMALIZE_TARGET_MIN_DB..=0.0).contains(&target) {
            return Err(invalid_args(format!(
                "target_db must be between {NORMALIZE_TARGET_MIN_DB} and 0 dBFS (got {target}). Example: {{\"ids\":[\"<clip_id>\"],\"target_db\":{NORMALIZE_TARGET_DB}}}"
            )));
        }
        let project = self.doc.materialize().project;
        let clips = resolve_audio_clips(&project, ids)?;
        // (clip id, computed gain) — everything is decided before the
        // commit so a bad clip aborts the whole call cleanly.
        let mut gains: Vec<(String, f64)> = Vec::with_capacity(clips.len());
        let mut writes: Vec<(String, f64)> = Vec::new();
        for (_, c) in clips {
            let Clip::AudioClip {
                id,
                takes,
                active,
                len,
                gain_db,
                ..
            } = c
            else {
                unreachable!("resolve_audio_clips only yields audio clips")
            };
            let take = &takes[(*active).min(takes.len() - 1)];
            let (region, _) = self.decode_played_region(&project, id, take, *len)?;
            let peak = rdaw_analysis::peak_db(&region);
            if peak <= rdaw_analysis::DB_FLOOR {
                return Err(invalid_args(format!(
                    "clip \"{id}\"'s played region is silent (peak {} dBFS) — nothing to normalize; trim it onto audio with trim_clip first or pick a different clip",
                    rdaw_analysis::DB_FLOOR
                )));
            }
            let gain = (target - f64::from(peak)).clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
            gains.push((id.clone(), gain));
            if (f64::from(*gain_db) - gain).abs() > 1e-6 {
                writes.push((id.clone(), gain));
            }
        }
        let normalized: Vec<Value> = gains
            .iter()
            .map(|(id, g)| json!({ "clip": id, "gain_db": g }))
            .collect();
        if writes.is_empty() {
            return Ok(DispatchOk {
                value: json!({ "normalized": normalized }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Normalize {} clip(s)", writes.len()),
            move |root| {
                for (cid, g) in &writes {
                    clip_map(root, cid)?.insert("gain_db", *g)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "normalized": normalized }),
            changed: true,
        })
    }

    /// `strip_silence`: decodes each resolved AUDIO clip's played
    /// region, finds the silent spans with [`rdaw_analysis::silences`],
    /// and replaces the clip with one clip per kept (non-silent) span
    /// — widened by `pad`, overlapping spans merged, every take's
    /// `src_offset_sec` advanced so the audio keeps its absolute
    /// position — inside ONE commit. `sils.is_empty()` leaves the clip
    /// untouched; a fully silent clip errors and is never deleted.
    fn strip_silence(
        &mut self,
        ids: &[String],
        threshold_db: Option<f64>,
        min_silence_ms: Option<f64>,
        pad_ms: Option<f64>,
        fade_ms: Option<f64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let threshold = threshold_db.unwrap_or(STRIP_THRESHOLD_DB);
        let min_silence = min_silence_ms.unwrap_or(STRIP_MIN_SILENCE_MS);
        let pad = pad_ms.unwrap_or(STRIP_PAD_MS);
        let fade = fade_ms.unwrap_or(STRIP_FADE_MS);
        if !threshold.is_finite()
            || !(f64::from(rdaw_analysis::DB_FLOOR)..=0.0).contains(&threshold)
        {
            return Err(invalid_args(format!(
                "threshold_db must be between {} and 0 dBFS (got {threshold})",
                rdaw_analysis::DB_FLOOR
            )));
        }
        if !min_silence.is_finite() || !(1.0..=600_000.0).contains(&min_silence) {
            return Err(invalid_args(format!(
                "min_silence_ms must be between 1 and 600000 ms (got {min_silence})"
            )));
        }
        if !pad.is_finite() || !(0.0..=10_000.0).contains(&pad) {
            return Err(invalid_args(format!(
                "pad_ms must be between 0 and 10000 ms (got {pad})"
            )));
        }
        if !fade.is_finite() || !(STRIP_FADE_MS..=5_000.0).contains(&fade) {
            return Err(invalid_args(format!(
                "fade_ms must be between {STRIP_FADE_MS} and 5000 ms (got {fade}) — under {STRIP_FADE_MS} ms a cut clicks"
            )));
        }
        let project = self.doc.materialize().project;
        let clips = resolve_audio_clips(&project, ids)?;
        let ticks_per_sec = project.tempo_bpm * f64::from(PPQ) / 60.0;
        // (source clip id, replacement clips in timeline order).
        let mut plans: Vec<(String, Vec<PlannedClip>)> = Vec::new();
        for (_, c) in clips {
            let Clip::AudioClip {
                id,
                takes,
                active,
                start,
                len,
                gain_db,
                fade_curve,
                muted,
                ..
            } = c
            else {
                unreachable!("resolve_audio_clips only yields audio clips")
            };
            let take = &takes[(*active).min(takes.len() - 1)];
            let (region, rate) = self.decode_played_region(&project, id, take, *len)?;
            let sils = rdaw_analysis::silences(&region, rate, threshold as f32, min_silence);
            if sils.is_empty() {
                // Nothing silent — the clip stays as it is.
                continue;
            }
            let region_secs = region.len() as f64 / f64::from(rate);
            // Kept spans = the silence regions' complement, each
            // widened by `pad` and clamped to the region; a gap narrower
            // than the pads on both sides merges away.
            let pad_sec = pad / 1000.0;
            let mut spans: Vec<(f64, f64)> = Vec::new();
            let mut cursor = 0.0_f64;
            for &(s0, s1) in &sils {
                if s0 > cursor {
                    push_span(
                        &mut spans,
                        (cursor - pad_sec).max(0.0),
                        (s0 + pad_sec).min(region_secs),
                    );
                }
                cursor = cursor.max(s1);
            }
            if cursor < region_secs {
                push_span(&mut spans, (cursor - pad_sec).max(0.0), region_secs);
            }
            if spans.is_empty() {
                return Err(invalid_args(format!(
                    "clip \"{id}\" is silent through its whole played region at threshold {threshold} dBFS — strip_silence refuses to delete it. Lower threshold_db or min_silence_ms, or remove the clip with delete_clips"
                )));
            }
            // Ceil so the fade never lands below fade_ms at any tempo;
            // then clamp so fade_in + fade_out ≤ the new len.
            let fade_ticks = (fade / 1000.0 * ticks_per_sec).ceil() as u64;
            let mut new_clips = Vec::with_capacity(spans.len());
            for (a, b) in spans {
                let start_ticks = *start + (a * ticks_per_sec).floor() as u64;
                let end_ticks = *start + (b * ticks_per_sec).ceil() as u64;
                let len_ticks = (end_ticks - start_ticks).max(1);
                let f = fade_ticks.min(len_ticks / 2);
                let off = ticks_to_secs(start_ticks - *start, project.tempo_bpm);
                new_clips.push(PlannedClip::Audio {
                    id: self.next_id(),
                    start: start_ticks,
                    len: len_ticks,
                    takes: takes
                        .iter()
                        .map(|t| Take {
                            audio: t.audio.clone(),
                            src_offset_sec: t.src_offset_sec + off,
                        })
                        .collect(),
                    active: *active,
                    gain_db: *gain_db,
                    fade_in: f,
                    fade_out: f,
                    fade_curve: fade_curve.clone(),
                    muted: *muted,
                });
            }
            plans.push((id.clone(), new_clips));
        }
        let stripped: Vec<Value> = plans
            .iter()
            .map(|(src, clips)| {
                json!({
                    "clip": src,
                    "clip_ids": clips.iter().map(|c| c.id()).collect::<Vec<_>>(),
                })
            })
            .collect();
        if plans.is_empty() {
            return Ok(DispatchOk {
                value: json!({ "stripped": stripped }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Strip silence on {} clip(s)", plans.len()),
            move |root| {
                for (src, new_clips) in &plans {
                    let Some((list, i)) = clip_position(root, src)? else {
                        return Err(LoroError::ArgErr(
                            format!("clip \"{src}\" is missing").into(),
                        ));
                    };
                    list.delete(i, 1)?;
                    for (k, nc) in new_clips.iter().enumerate() {
                        insert_planned_clip(&list, i + k, nc)?;
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "stripped": stripped }),
            changed: true,
        })
    }

    /// `delete_range`: per selected track, clips fully inside
    /// `[start, end)` are deleted, edge-crossing clips are trimmed to
    /// the edge, and a spanning clip is split into head + tail — the
    /// same writes `trim_clip`/`split_clip` make (offsets, take
    /// positions, fades follow the edges) — all inside ONE commit and
    /// without ripple: nothing later on the timeline moves.
    fn delete_range(
        &mut self,
        start: u64,
        end: u64,
        tracks: Option<&[String]>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if end <= start {
            return Err(invalid_args(format!(
                "end must be > start (got start {start}, end {end}). One bar is 3840, one step is 240. Example: {{\"start\":0,\"end\":3840}}"
            )));
        }
        if end > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "end must be ≤ {} ticks (got {end}). One bar is 3840, one step is 240",
                i64::MAX
            )));
        }
        let project = self.doc.materialize().project;
        let selected: HashSet<&str> = match tracks {
            Some(ts) => {
                for t in ts {
                    if !project.tracks.iter().any(|tr| tr.id == *t) {
                        return Err(unknown_track_err(&project, t));
                    }
                }
                ts.iter().map(String::as_str).collect()
            }
            None => project.tracks.iter().map(|t| t.id.as_str()).collect(),
        };

        enum RangeEdit {
            /// Clip fully inside the range — its element is deleted.
            Delete(String),
            /// In-place rewrite (edge trim, or the head of a spanning
            /// split).
            Update(ClipUpdate),
            /// A new tail clip inserted right after `after`.
            Insert { after: String, clip: PlannedClip },
        }

        let mut edits: Vec<RangeEdit> = Vec::new();
        for track in &project.tracks {
            if !selected.contains(track.id.as_str()) {
                continue;
            }
            for c in &track.clips {
                let (cs, ce) = (clip_start(c), clip_end(c));
                if ce <= start || cs >= end {
                    continue; // disjoint — untouched
                }
                if cs >= start && ce <= end {
                    edits.push(RangeEdit::Delete(clip_id(c).to_string()));
                    continue;
                }
                if cs < start && ce > end {
                    // Spans the whole range: the head keeps [cs, start),
                    // a new tail covers [end, ce) — split_clip's writes.
                    let head_len = start - cs;
                    let tail_len = ce - end;
                    let shift = end - cs;
                    match c {
                        Clip::PatternClip {
                            id, slot, muted, ..
                        } => {
                            edits.push(RangeEdit::Update(ClipUpdate {
                                clip: id.clone(),
                                start: None,
                                len: Some(head_len),
                                offset: None,
                                take_offsets: None,
                                fade_in: None,
                                fade_out: None,
                            }));
                            edits.push(RangeEdit::Insert {
                                after: id.clone(),
                                clip: PlannedClip::Pattern {
                                    id: self.next_id(),
                                    slot: slot.clone(),
                                    start: end,
                                    len: tail_len,
                                    offset: advanced_pattern_offset(&project, c, shift),
                                    muted: *muted,
                                },
                            });
                        }
                        Clip::AudioClip {
                            id,
                            takes,
                            active,
                            gain_db,
                            fade_in,
                            fade_out,
                            fade_curve,
                            muted,
                            ..
                        } => {
                            edits.push(RangeEdit::Update(ClipUpdate {
                                clip: id.clone(),
                                start: None,
                                len: Some(head_len),
                                offset: None,
                                take_offsets: None,
                                fade_in: Some((*fade_in).min(head_len)),
                                fade_out: Some(0),
                            }));
                            edits.push(RangeEdit::Insert {
                                after: id.clone(),
                                clip: PlannedClip::Audio {
                                    id: self.next_id(),
                                    start: end,
                                    len: tail_len,
                                    takes: advanced_takes(takes, shift, project.tempo_bpm),
                                    active: *active,
                                    gain_db: *gain_db,
                                    fade_in: 0,
                                    fade_out: (*fade_out).min(tail_len),
                                    fade_curve: fade_curve.clone(),
                                    muted: *muted,
                                },
                            });
                        }
                    }
                    continue;
                }
                if cs < start {
                    // Crosses the range's left edge → keep [cs, start);
                    // the new right edge is a cut (no fade-out).
                    let new_len = start - cs;
                    let (fi, fo) = match c {
                        Clip::AudioClip { fade_in, .. } => (Some((*fade_in).min(new_len)), Some(0)),
                        _ => (None, None),
                    };
                    edits.push(RangeEdit::Update(ClipUpdate {
                        clip: clip_id(c).to_string(),
                        start: None,
                        len: Some(new_len),
                        offset: None,
                        take_offsets: None,
                        fade_in: fi,
                        fade_out: fo,
                    }));
                    continue;
                }
                // ce > end and cs inside the range → keep [end, ce):
                // the same writes a left-edge trim_clip makes (start,
                // len, content offset), and the new left edge is a cut.
                let new_len = ce - end;
                let shift = end - cs;
                match c {
                    Clip::PatternClip { id, .. } => {
                        edits.push(RangeEdit::Update(ClipUpdate {
                            clip: id.clone(),
                            start: Some(end),
                            len: Some(new_len),
                            offset: Some(advanced_pattern_offset(&project, c, shift)),
                            take_offsets: None,
                            fade_in: None,
                            fade_out: None,
                        }));
                    }
                    Clip::AudioClip {
                        id,
                        takes,
                        fade_out,
                        ..
                    } => {
                        edits.push(RangeEdit::Update(ClipUpdate {
                            clip: id.clone(),
                            start: Some(end),
                            len: Some(new_len),
                            offset: None,
                            take_offsets: Some(advanced_take_offsets(
                                takes,
                                shift,
                                project.tempo_bpm,
                            )),
                            fade_in: Some(0),
                            fade_out: Some((*fade_out).min(new_len)),
                        }));
                    }
                }
            }
        }

        let mut deleted: Vec<String> = Vec::new();
        let mut trimmed: Vec<String> = Vec::new();
        let mut created: Vec<String> = Vec::new();
        for e in &edits {
            match e {
                RangeEdit::Delete(id) => deleted.push(id.clone()),
                RangeEdit::Update(u) => trimmed.push(u.clip.clone()),
                RangeEdit::Insert { clip, .. } => created.push(clip.id().to_string()),
            }
        }
        if edits.is_empty() {
            return Ok(DispatchOk {
                value: json!({ "deleted": deleted, "trimmed": trimmed, "created": created }),
                changed: false,
            });
        }
        self.commit(
            origin.clone(),
            &format!("Delete range {start}–{end}"),
            move |root| {
                for e in &edits {
                    match e {
                        RangeEdit::Delete(cid) => {
                            if let Some((list, i)) = clip_position(root, cid)? {
                                list.delete(i, 1)?;
                            }
                        }
                        RangeEdit::Update(u) => apply_clip_update(root, u)?,
                        RangeEdit::Insert { after, clip } => {
                            let Some((list, i)) = clip_position(root, after)? else {
                                return Err(LoroError::ArgErr(
                                    format!("clip \"{after}\" is missing").into(),
                                ));
                            };
                            insert_planned_clip(&list, i + 1, clip)?;
                        }
                    }
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "deleted": deleted, "trimmed": trimmed, "created": created }),
            changed: true,
        })
    }

    /// `make_slot_unique`: copies every variant of the clip's slot into
    /// a new slot on the same track (fresh pattern and note ids, same
    /// active and keeper index) and repoints only this clip — inside
    /// ONE commit.
    /// Fresh copies of every variant of `slot`: new pattern and note ids,
    /// performance gestures re-keyed to the new note ids.
    fn fork_patterns(&mut self, project: &Project, slot: &Slot) -> Result<Vec<Pattern>, CoreError> {
        let mut copies = Vec::with_capacity(slot.variants.len());
        for v in &slot.variants {
            let Some(pat) = project.patterns.get(v) else {
                return Err(unknown_pattern_err(project, v));
            };
            let mut copy = pat.clone();
            copy.id = self.next_id();
            let mut perf = BTreeMap::new();
            for n in &mut copy.notes {
                let id = self.next_id();
                if let Some(p) = copy.performance.notes.remove(&n.id) {
                    perf.insert(id.clone(), p);
                }
                n.id = id;
            }
            copy.performance.notes = perf;
            copies.push(copy);
        }
        Ok(copies)
    }

    /// Checks that every clip may live on track `dest` and picks the slot
    /// each incoming pattern clip plays there: its own slot re-pointed
    /// when `moving` takes every clip of that slot along, else a fork.
    fn plan_dest(
        &mut self,
        project: &Project,
        targets: &[(&Track, &Clip)],
        dest: &str,
        moving: bool,
    ) -> Result<DestPlan, CoreError> {
        let Some(dt) = project.tracks.iter().find(|t| t.id == dest) else {
            return Err(unknown_track_err(project, dest));
        };
        let dest_audio = matches!(dt.kind, TrackKind::Audio { .. });
        let moved: HashSet<&str> = targets.iter().map(|(_, c)| clip_id(c)).collect();
        let mut plan = DestPlan {
            dest: dest.to_string(),
            repoint: Vec::new(),
            forks: Vec::new(),
            slot_map: HashMap::new(),
        };
        for (t, c) in targets {
            let is_audio = matches!(c, Clip::AudioClip { .. });
            if is_audio != dest_audio {
                let (kind, want) = if is_audio {
                    ("an audio", "audio")
                } else {
                    ("a pattern", "instrument")
                };
                let ok: Vec<String> = project
                    .tracks
                    .iter()
                    .filter(|t| matches!(t.kind, TrackKind::Audio { .. }) == is_audio)
                    .map(|t| format!("{} (\"{}\")", t.id, t.name))
                    .collect();
                return Err(invalid_args(format!(
                    "clip \"{}\" is {kind} clip and track \"{dest}\" (\"{}\") is not an {want} track. {want} tracks: {}",
                    clip_id(c),
                    dt.name,
                    if ok.is_empty() { "none".to_string() } else { ok.join(", ") }
                )));
            }
            let Clip::PatternClip { slot, .. } = c else {
                continue;
            };
            if t.id == dest || plan.slot_map.contains_key(slot) {
                continue;
            }
            let Some(sl) = project.slots.get(slot) else {
                return Err(unknown_slot_err(project, slot));
            };
            let whole = project.tracks.iter().flat_map(|t| &t.clips).all(|o| {
                !matches!(o, Clip::PatternClip { slot: s, .. } if s == slot)
                    || moved.contains(clip_id(o))
            });
            if moving && whole {
                plan.repoint.push(slot.clone());
                plan.slot_map.insert(slot.clone(), slot.clone());
            } else {
                let copies = self.fork_patterns(project, sl)?;
                let id = self.next_id();
                plan.slot_map.insert(slot.clone(), id.clone());
                plan.forks.push((id, sl.active, sl.keeper, copies));
            }
        }
        Ok(plan)
    }

    fn make_slot_unique(&mut self, clip: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (track, c) = resolve_clip(&project, clip)?;
        let Clip::PatternClip { slot, .. } = c else {
            return Err(invalid_args(
                "audio clips are not linked; nothing to make unique — make_slot_unique applies to pattern clips only",
            ));
        };
        let Some(slot) = project.slots.get(slot.as_str()) else {
            // Materialize drops clips with missing slots, so this is
            // unreachable on a sane doc — reported, never panicked.
            return Err(invalid_args(format!(
                "clip \"{clip}\" references slot \"{slot}\", which is not in the project"
            )));
        };
        let copies = self.fork_patterns(&project, slot)?;
        let new_slot_id = self.next_id();
        let new_pids: Vec<String> = copies.iter().map(|p| p.id.clone()).collect();
        let (tid, active, keeper) = (track.id.clone(), slot.active, slot.keeper);
        let (sl, cid) = (new_slot_id.clone(), clip.to_string());
        self.commit(
            origin.clone(),
            &format!("Make clip \"{clip}\" unique"),
            move |root| {
                write_forked_slot(root, &sl, &tid, active, keeper, &copies)?;
                clip_map(root, &cid)?.insert("slot", sl)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "slot_id": new_slot_id, "pattern_ids": new_pids }),
            changed: true,
        })
    }

    /// `add_alternative`: resolves the slot, builds the new variant per
    /// `from` — a fresh copy with a new pattern id and new note ids,
    /// never a shared reference — appends it to `variants` and makes it
    /// active, all inside ONE commit (one undo step).
    fn add_alternative(
        &mut self,
        slot: &str,
        from: Option<&str>,
        pattern_id: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let sl = project
            .slots
            .get(slot)
            .ok_or_else(|| unknown_slot_err(&project, slot))?;
        // Materialize guarantees a non-empty `variants` and an in-range
        // `active`, and that every variant id resolves to a pattern.
        let active_pid = sl.variants[sl.active].clone();
        let active = project
            .patterns
            .get(&active_pid)
            .ok_or_else(|| unknown_pattern_err(&project, &active_pid))?;
        let from = from.unwrap_or("copy_active");
        let mut new_pat = match from {
            "copy_active" | "empty" => {
                if let Some(p) = pattern_id {
                    return Err(invalid_args(format!(
                        "pattern_id \"{p}\" is only used with from \"pattern\" (got from \"{from}\"). Drop it or pass from \"pattern\""
                    )));
                }
                let mut p = active.clone();
                if from == "empty" {
                    p.notes.clear();
                }
                p
            }
            "pattern" => {
                let Some(pid) = pattern_id else {
                    return Err(invalid_args(
                        "from \"pattern\" needs pattern_id — any pattern in the project (a key of get_context → project.patterns). Example: {\"slot\":\"<slot_id>\",\"from\":\"pattern\",\"pattern_id\":\"<pattern_id>\"}",
                    ));
                };
                project
                    .patterns
                    .get(pid)
                    .ok_or_else(|| unknown_pattern_err(&project, pid))?
                    .clone()
            }
            other => {
                return Err(invalid_args(format!(
                    "unknown from \"{other}\". Valid modes: \"copy_active\" (default), \"empty\", \"pattern\". Example: {{\"slot\":\"{slot}\",\"from\":\"copy_active\"}}"
                )));
            }
        };
        new_pat.id = self.next_id();
        for n in &mut new_pat.notes {
            n.id = self.next_id();
        }
        let index = sl.variants.len();
        let sid = slot.to_string();
        let pid = new_pat.id.clone();
        let pid_in = pid.clone();
        self.commit(
            origin.clone(),
            &format!("Add alternative to slot \"{slot}\""),
            move |root| {
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                write_pattern_map(&patterns, &new_pat)?;
                let sm = slot_map(root, &sid)?;
                variants_container(&sm)?.push(pid_in)?;
                sm.insert("active", index as i64)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "pattern_id": pid, "index": index }),
            changed: true,
        })
    }

    /// Roll the slot's active pattern and append one undoable alternative.
    fn dice(
        &mut self,
        (slot, clip): (&str, Option<&str>),
        strength: f64,
        seed: Option<u64>,
        (focus, variation): (Option<&str>, Option<&str>),
        use_taste: Option<bool>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
            return Err(invalid_args(format!(
                "strength must be between 0 and 1 (got {strength}). 0.1 is subtle, 0.9 is wild. Example: {{\"slot\":\"{slot}\",\"strength\":0.5}}"
            )));
        }
        let focus = match focus {
            None => dice::Focus::All,
            Some(f) => {
                dice::Focus::parse(f).ok_or_else(|| {
                    let names = dice::Focus::NAMES
                        .iter()
                        .map(|n| format!("\"{n}\""))
                        .collect::<Vec<_>>()
                        .join(", ");
                    invalid_args(format!(
                        "unknown focus \"{f}\". Valid values: {names} (default \"all\"). Example: {{\"slot\":\"{slot}\",\"strength\":{strength},\"focus\":\"all\"}}"
                    ))
                })?
            }
        };
        let project = self.doc.materialize().project;
        let sl = project
            .slots
            .get(slot)
            .ok_or_else(|| unknown_slot_err(&project, slot))?;
        let clip = if let Some(id) = clip {
            let (_, clip) = resolve_clip(&project, id)?;
            if !matches!(clip, Clip::PatternClip { slot: linked, .. } if linked == slot) {
                let valid = project
                    .tracks
                    .iter()
                    .flat_map(|t| &t.clips)
                    .filter_map(|c| match c {
                        Clip::PatternClip {
                            id, slot: linked, ..
                        } if linked == slot => Some(id.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid_args(format!(
                    "clip \"{id}\" must be a pattern clip linked to slot \"{slot}\". Use one of [{valid}] or omit clip."
                )));
            }
            Some(clip)
        } else {
            None
        };
        // Materialize guarantees a non-empty `variants`, an in-range
        // `active`, and that every variant id resolves to a pattern.
        let active_pid = sl.variants[sl.active].clone();
        let active = project
            .patterns
            .get(&active_pid)
            .ok_or_else(|| unknown_pattern_err(&project, &active_pid))?;
        if active.notes.is_empty() {
            return Err(invalid_args(format!(
                "pattern \"{active_pid}\" (slot \"{slot}\") has no notes — dice needs notes to vary; add notes first (add_notes / toggle_step)"
            )));
        }
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == sl.track)
            .ok_or_else(|| unknown_track_err(&project, &sl.track))?;
        let kind = match &tr.kind {
            TrackKind::Instrument {
                instrument:
                    Instrument::Sampler {
                        mode: SamplerMode::Kit { pads },
                    },
            } => dice::DiceKind::Drums {
                pads: dice_drum_pads(pads),
            },
            TrackKind::Instrument { .. } => {
                // Materialize guarantees the stored key parses.
                let (root_pc, _) = theory::parse_root(&project.key.root)
                    .expect("materialized key root is always valid");
                let (_, scale) = theory::parse_scale(&project.key.scale)
                    .expect("materialized key scale is always valid");
                dice::DiceKind::Melodic {
                    root_pc,
                    scale: scale.to_vec(),
                }
            }
            TrackKind::Audio { .. } => return Err(not_instrument_track_err(&project, tr)),
        };
        // An omitted seed derives from the id counter — deterministic
        // per call, distinct across calls (each dice bumps it further).
        let seed = seed.unwrap_or(self.id_counter);
        // The taste pull: the active profile's learned means. Swing
        // needs swing.n > 0; velocity needs stats under the slot's
        // track role. `use_taste:false` or empty stats → no pull at
        // all (the roll is identical to the no-profile case).
        let pull = if use_taste.unwrap_or(true) {
            let stats = &self.taste.active().stats;
            dice::TastePull {
                swing: (stats.swing.n > 0).then_some(stats.swing.mean),
                vel: stats
                    .velocity
                    .get(tr.role.as_str())
                    .filter(|v| v.n > 0)
                    .map(|v| v.mean / 127.0),
            }
        } else {
            dice::TastePull::default()
        };
        let (out, used_move) = match variation {
            None => (
                match clip {
                    Some(clip) if focus == dice::Focus::All => {
                        dice::vary_clip(active, &kind, strength, seed, pull, &project, clip)
                    }
                    _ => dice::mutate_full(active, &kind, strength, seed, focus, pull),
                },
                None,
            ),
            Some(name) => {
                let (out, mv) = roll_move(active, &kind, name, (strength, seed), pull, slot)?;
                (out, Some(mv))
            }
        };
        let changed = dice::changed_notes(&active.notes, &out.notes);
        let mut notes = out.notes;
        for n in &mut notes {
            n.id = self.next_id();
        }
        let mut new_pat = active.clone();
        new_pat.id = self.next_id();
        new_pat.notes = notes;
        new_pat.swing = out.swing;
        if let Some(mv) = used_move {
            // "Beat · Fill": the stack shows what each roll did.
            let base = active.name.split(" · ").next().unwrap_or(&active.name);
            new_pat.name = format!("{base} · {}", mv.label());
        }
        new_pat.origin = PatternOrigin::Dice {
            parent: active_pid,
            seed,
            strength,
            focus: focus.as_str().to_string(),
        };
        let index = sl.variants.len();
        let sid = slot.to_string();
        let pid = new_pat.id.clone();
        let pid_in = pid.clone();
        self.commit(
            origin.clone(),
            &match used_move {
                Some(mv) => format!(
                    "Dice slot \"{slot}\": {} (seed {seed}, strength {strength})",
                    mv.label()
                ),
                None => format!("Dice slot \"{slot}\" (seed {seed}, strength {strength})"),
            },
            move |root| {
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                write_pattern_map(&patterns, &new_pat)?;
                let sm = slot_map(root, &sid)?;
                variants_container(&sm)?.push(pid_in)?;
                sm.insert("active", index as i64)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({
                "pattern_id": pid,
                "index": index,
                "seed": seed,
                "changed_notes": changed,
                "taste_used": out.taste_used,
                "move": used_move.map(dice::DiceMove::as_str),
            }),
            changed: true,
        })
    }

    /// `set_active_alternative`: resolves the slot (directly or through
    /// a pattern clip), validates the index and the quantize mode, then
    /// writes `active` inside ONE commit. The requested quantize is
    /// remembered in `last_switch` — runtime state the engine bridge
    /// reads for the quantized switch (C-126); it is never in the doc.
    fn set_active_alternative(
        &mut self,
        slot: Option<&str>,
        clip: Option<&str>,
        index: i64,
        quantize: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let sl = resolve_slot(&project, slot, clip)?;
        let slot_id = sl.id.clone();
        let n = sl.variants.len() as i64;
        if !(0..n).contains(&index) {
            return Err(invalid_args(format!(
                "index must be between 0 and {} (slot \"{slot_id}\" has {n} alternatives; got {index}). Read the stack with get_slot: {{\"slot\":\"{slot_id}\"}}",
                n - 1
            )));
        }
        let quantize = match quantize.unwrap_or("bar") {
            q @ ("now" | "beat" | "bar") => q.to_string(),
            other => {
                return Err(invalid_args(format!(
                    "unknown quantize \"{other}\". Valid values: \"now\", \"beat\", \"bar\" (default \"bar\")"
                )));
            }
        };
        // The intent is recorded even when the index is already active:
        // the engine bridge consumes it the same way either way.
        self.last_switch = Some((slot_id.clone(), quantize.clone()));
        if sl.active as i64 == index {
            return Ok(DispatchOk {
                value: json!({ "slot_id": slot_id, "index": index, "quantize": quantize }),
                changed: false,
            });
        }
        let sid = slot_id.clone();
        self.commit(
            origin.clone(),
            &format!("Switch slot \"{slot_id}\" to alternative {index}"),
            move |root| slot_map(root, &sid)?.insert("active", index),
        )?;
        Ok(DispatchOk {
            value: json!({ "slot_id": slot_id, "index": index, "quantize": quantize }),
            changed: true,
        })
    }

    /// `set_keeper`: writes `keeper` (an index or null) on the slot map
    /// inside ONE commit. An absent `index` errors — the caller must
    /// pass an index or an explicit `null` to clear.
    fn set_keeper(
        &mut self,
        slot: &str,
        index: Option<Option<i64>>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let sl = project
            .slots
            .get(slot)
            .ok_or_else(|| unknown_slot_err(&project, slot))?;
        let n = sl.variants.len() as i64;
        let keeper = match index {
            Some(Some(k)) => {
                if !(0..n).contains(&k) {
                    return Err(invalid_args(format!(
                        "index must be between 0 and {} (slot \"{slot}\" has {n} alternatives; got {k}), or null to clear the keeper",
                        n - 1
                    )));
                }
                Some(k)
            }
            Some(None) => None,
            None => {
                return Err(invalid_args(format!(
                    "pass \"index\": the variant to mark (0–{}) or null to clear the keeper. Example: {{\"slot\":\"{slot}\",\"index\":0}}",
                    n - 1
                )));
            }
        };
        if keeper == sl.keeper.map(|k| k as i64) {
            return Ok(DispatchOk {
                value: json!({ "slot_id": slot, "keeper": keeper }),
                changed: false,
            });
        }
        let sid = slot.to_string();
        let label = match keeper {
            Some(k) => format!("Keep alternative {k} on slot \"{slot}\""),
            None => format!("Clear the keeper on slot \"{slot}\""),
        };
        self.commit(origin.clone(), &label, move |root| {
            slot_map(root, &sid)?.insert("keeper", keeper.map_or(LoroValue::Null, LoroValue::I64))
        })?;
        let mut value = json!({ "slot_id": slot, "keeper": keeper });
        if let Some(k) = keeper {
            // Undo does not un-record this — taste is app-data, outside the doc.
            if let Some(warn) = self.record_keep(&project, sl, Some(k as usize), &[]) {
                value["taste_warning"] = json!(warn);
            }
        }
        Ok(DispatchOk {
            value,
            changed: true,
        })
    }

    /// Folds a keep/clean decision into the active taste profile
    /// (M14-3): `kept`, when `Some`, records the kept pattern's swing,
    /// the project tempo, and its note velocities under the slot's
    /// track role, plus a kept dice roll when the pattern has a
    /// [`PatternOrigin::Dice`] origin; every `discarded` variant index
    /// records a discarded dice roll (dice origins only). Undo never
    /// un-records any of this — taste is app-data, outside the doc.
    /// Returns the [`TasteStore::save_active`] error text if the save
    /// fails, so callers report it as `"taste_warning"` without failing
    /// or rolling back the command.
    fn record_keep(
        &mut self,
        project: &Project,
        slot: &Slot,
        kept: Option<usize>,
        discarded: &[usize],
    ) -> Option<String> {
        let stats = &mut self.taste.active_mut().stats;
        if let Some(pat) = kept
            .and_then(|k| slot.variants.get(k))
            .and_then(|pid| project.patterns.get(pid))
        {
            stats.record_swing(pat.swing);
            stats.record_tempo(project.tempo_bpm);
            let vels: Vec<u8> = pat
                .notes
                .iter()
                .map(|n| (n.vel * 127.0).round().clamp(0.0, 127.0) as u8)
                .collect();
            if let Some(track) = project.tracks.iter().find(|t| t.id == slot.track) {
                stats.record_velocities(track.role, &vels);
            }
            if let PatternOrigin::Dice {
                focus, strength, ..
            } = &pat.origin
            {
                stats.record_dice(true, focus, *strength);
            }
        }
        for pat in discarded
            .iter()
            .filter_map(|&i| slot.variants.get(i))
            .filter_map(|pid| project.patterns.get(pid))
        {
            if let PatternOrigin::Dice {
                focus, strength, ..
            } = &pat.origin
            {
                stats.record_dice(false, focus, *strength);
            }
        }
        self.taste.save_active().err().map(|e| e.message)
    }

    /// Call once per finished mix export (the M16 `export_mix`
    /// command calls it). Folds each role's fader offset vs the mix
    /// mean into the active taste profile: for every non-muted track,
    /// the offset is its `strip.volume_db` minus the mean
    /// `volume_db` of all non-muted tracks. Zero eligible tracks
    /// records nothing. Writes no doc ops — taste is app-data,
    /// outside the doc — and undo never un-records it. Returns the
    /// [`TasteStore::save_active`] error text if the save fails, so
    /// callers report it as a warning without failing the export.
    pub fn record_export_signal(&mut self) -> Option<String> {
        let project = self.doc.materialize().project;
        let tracks: Vec<&Track> = project.tracks.iter().filter(|t| !t.mute).collect();
        if !tracks.is_empty() {
            let mean = tracks.iter().map(|t| t.strip.volume_db).sum::<f64>() / tracks.len() as f64;
            let stats = &mut self.taste.active_mut().stats;
            for t in &tracks {
                stats.record_mix_offset(t.role, t.strip.volume_db - mean);
            }
        }
        self.taste.save_active().err().map(|e| e.message)
    }

    /// `clean_stack`: collapses the slot to its keeper — `variants`
    /// becomes `[keeper]`, `active`/`keeper` become 0 — and deletes the
    /// dropped patterns from `K_PATTERNS` (unless another slot still
    /// references them), all inside ONE commit (one undo step).
    fn clean_stack(&mut self, slot: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let sl = project
            .slots
            .get(slot)
            .ok_or_else(|| unknown_slot_err(&project, slot))?;
        let Some(k) = sl.keeper else {
            return Err(invalid_args(format!(
                "slot \"{slot}\" has no keeper set — call set_keeper first with one of the valid indices 0–{}. Example: {{\"slot\":\"{slot}\",\"index\":{}}}",
                sl.variants.len() - 1,
                sl.active
            )));
        };
        let kept_pid = sl.variants[k].clone();
        // Patterns another slot also references are removed from this
        // stack but not deleted from the patterns map.
        let still_used: HashSet<&str> = project
            .slots
            .values()
            .filter(|s| s.id != sl.id)
            .flat_map(|s| s.variants.iter().map(String::as_str))
            .collect();
        let removed: Vec<String> = sl
            .variants
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != k)
            .map(|(_, p)| p.clone())
            .collect();
        let drop_patterns: Vec<String> = removed
            .iter()
            .filter(|p| !still_used.contains(p.as_str()))
            .cloned()
            .collect();
        let sid = slot.to_string();
        self.commit(
            origin.clone(),
            &format!("Clean the stack on slot \"{slot}\""),
            move |root| {
                let sm = slot_map(root, &sid)?;
                let variants = variants_container(&sm)?;
                variants.delete(0, variants.len())?;
                variants.push(kept_pid)?;
                sm.insert("active", 0_i64)?;
                sm.insert("keeper", 0_i64)?;
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                for pid in &drop_patterns {
                    patterns.delete(pid)?;
                }
                Ok(())
            },
        )?;
        // set_keeper already recorded the keeper — here only the
        // discarded dice rolls count (no double count).
        let discarded: Vec<usize> = (0..sl.variants.len()).filter(|&i| i != k).collect();
        let mut value = json!({ "removed_pattern_ids": removed });
        if let Some(warn) = self.record_keep(&project, sl, None, &discarded) {
            value["taste_warning"] = json!(warn);
        }
        Ok(DispatchOk {
            value,
            changed: true,
        })
    }

    /// `remove_alternative`: deletes one variant — refused on the last
    /// one — fixes `active` (same pattern when it survives, else
    /// clamped) and `keeper` (shifted down, or cleared when the keeper
    /// was removed), and drops the pattern from `K_PATTERNS` when no
    /// other slot uses it, inside ONE commit (one undo step).
    fn remove_alternative(
        &mut self,
        slot: &str,
        index: i64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let sl = project
            .slots
            .get(slot)
            .ok_or_else(|| unknown_slot_err(&project, slot))?;
        let n = sl.variants.len() as i64;
        if n == 1 {
            return Err(invalid_args(
                "a slot needs at least one alternative — remove_alternative cannot take the last one; delete the clips instead with delete_clips",
            ));
        }
        if !(0..n).contains(&index) {
            return Err(invalid_args(format!(
                "index must be between 0 and {} (slot \"{slot}\" has {n} alternatives; got {index}). Read the stack with get_slot: {{\"slot\":\"{slot}\"}}",
                n - 1
            )));
        }
        let idx = index as usize;
        let removed_pid = sl.variants[idx].clone();
        let new_len = n - 1;
        let active = sl.active as i64;
        // Stay on the same pattern when it survives the removal (its
        // index shifts down by one when the removed variant was before
        // it), otherwise clamp to the shrunken stack.
        let new_active = if active > index {
            active - 1
        } else if active == index {
            index.min(new_len - 1)
        } else {
            active
        };
        let new_keeper = match sl.keeper.map(|k| k as i64) {
            Some(k) if k == index => None,
            Some(k) if k > index => Some(k - 1),
            other => other,
        };
        // Drop the pattern only when no other slot still references it.
        let still_used = project
            .slots
            .values()
            .filter(|s| s.id != sl.id)
            .any(|s| s.variants.iter().any(|v| v == &removed_pid));
        let sid = slot.to_string();
        let rp = removed_pid.clone();
        self.commit(
            origin.clone(),
            &format!("Remove alternative {index} from slot \"{slot}\""),
            move |root| {
                let sm = slot_map(root, &sid)?;
                variants_container(&sm)?.delete(idx, 1)?;
                sm.insert("active", new_active)?;
                sm.insert("keeper", new_keeper.map_or(LoroValue::Null, LoroValue::I64))?;
                if !still_used {
                    root.ensure_mergeable_map(K_PATTERNS)?.delete(&rp)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({
                "slot_id": slot,
                "active": new_active,
                "keeper": new_keeper,
                "removed_pattern_id": removed_pid,
            }),
            changed: true,
        })
    }

    /// `get_slot`: resolves the slot (directly or through a pattern
    /// clip) and returns its stack plus the ids of every clip playing
    /// it. Read-only — never mutates the document.
    fn get_slot(&self, slot: Option<&str>, clip: Option<&str>) -> Result<Value, CoreError> {
        let live = self.doc.materialize().project;
        let project = self.view_project(&live);
        let sl = resolve_slot(project, slot, clip)?;
        let clips: Vec<&str> = project
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .filter_map(|c| match c {
                Clip::PatternClip { id, slot, .. } if slot == &sl.id => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let variants: Vec<Value> = sl
            .variants
            .iter()
            .enumerate()
            .map(|(i, pid)| match project.patterns.get(pid) {
                Some(p) => json!({
                    "index": i,
                    "pattern_id": pid,
                    "name": p.name,
                    "note_count": p.notes.len(),
                    "length": p.length_ticks,
                    "origin": p.origin,
                }),
                // Materialize already drops dead variant ids; a miss
                // here means a broken doc — reported, never panicked.
                None => json!({
                    "index": i,
                    "pattern_id": pid,
                    "name": null,
                    "note_count": 0,
                    "length": 0,
                    "origin": null,
                }),
            })
            .collect();
        Ok(json!({
            "slot_id": sl.id,
            "track": sl.track,
            "active": sl.active,
            "keeper": sl.keeper,
            "clips": clips,
            "variants": variants,
        }))
    }

    /// `get_meters`: every strip in mixer-bus order (tracks, returns,
    /// master) with its dBFS stereo peak — the values the host last
    /// pushed via [`Core::set_meters`], positional by strip index. A
    /// strip with no reading yet (no engine attached) reads the floor.
    fn meters_reply(&self, project: &Project) -> Value {
        let mut strips = Vec::with_capacity(project.tracks.len() + project.returns.len() + 1);
        let strip = |i: usize, id: &str, kind: &str| {
            let (l, r) = self.meters.get(i).copied().unwrap_or((0.0, 0.0));
            json!({
                "id": id,
                "kind": kind,
                "peak_db": [meter_peak_db(l), meter_peak_db(r)],
            })
        };
        for (i, t) in project.tracks.iter().enumerate() {
            strips.push(strip(i, &t.id, "track"));
        }
        for (i, r) in project.returns.iter().enumerate() {
            strips.push(strip(project.tracks.len() + i, &r.id, "return"));
        }
        strips.push(strip(
            project.tracks.len() + project.returns.len(),
            "master",
            "master",
        ));
        json!({ "floor_db": METER_FLOOR_DB, "strips": strips })
    }

    /// `add_section`: validates the name and the `start < end` range
    /// (sections may overlap — they are ruler labels, not clip-owning
    /// regions), then writes the section map inside `K_SECTIONS` in ONE
    /// commit (one undo step).
    fn add_section(
        &mut self,
        name: &str,
        start: u64,
        end: u64,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let name = check_name(name, "name")?;
        check_section_range(start, end)?;
        let section_id = self.next_id();
        let sid = section_id.clone();
        self.commit(
            origin.clone(),
            &format!("Add section \"{name}\""),
            move |root| {
                let sections = root.ensure_mergeable_map(K_SECTIONS)?;
                let sm = sections.insert_container(&sid, LoroMap::new())?;
                sm.insert("id", sid.clone())?;
                sm.insert("name", name)?;
                sm.insert("start", start as i64)?;
                sm.insert("end", end as i64)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "section_id": section_id }),
            changed: true,
        })
    }

    /// `update_section`: validates against the *effective* values —
    /// fields not passed keep the section's current ones, so the range
    /// rule `end > start` is checked on the result, not the arguments.
    /// A call changing nothing reports `changed:false` (no undo step).
    fn update_section(
        &mut self,
        section: &str,
        name: Option<&str>,
        start: Option<u64>,
        end: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if name.is_none() && start.is_none() && end.is_none() {
            return Err(invalid_args(
                "update_section needs at least one of \"name\", \"start\", \"end\". Example: {\"section\":\"<section_id>\",\"name\":\"Hook\"}",
            ));
        }
        let project = self.doc.materialize().project;
        let cur = project
            .sections
            .iter()
            .find(|s| s.id == section)
            .ok_or_else(|| unknown_section_err(&project, section))?;
        let new_name = match name {
            Some(n) => check_name(n, "name")?,
            None => cur.name.clone(),
        };
        let new_start = start.unwrap_or(cur.start);
        let new_end = end.unwrap_or(cur.end);
        if new_end > i64::MAX as u64 || new_end <= new_start {
            return Err(invalid_args(format!(
                "end must be > start after the update (got effective start {new_start}, end {new_end}; section \"{section}\" is currently {}–{}). One bar is 3840, one step is 240",
                cur.start, cur.end
            )));
        }
        if new_name == cur.name && new_start == cur.start && new_end == cur.end {
            return Ok(DispatchOk {
                value: json!({ "section_id": section }),
                changed: false,
            });
        }
        let sid = section.to_string();
        self.commit(
            origin.clone(),
            &format!("Update section \"{new_name}\""),
            move |root| {
                let sm = section_map(root, &sid)?;
                sm.insert("name", new_name)?;
                sm.insert("start", new_start as i64)?;
                sm.insert("end", new_end as i64)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "section_id": section }),
            changed: true,
        })
    }

    /// `remove_section`: deletes the section's entry from the
    /// `K_SECTIONS` map — clips, the loop region and tracks are
    /// untouched.
    fn remove_section(&mut self, section: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let cur = project
            .sections
            .iter()
            .find(|s| s.id == section)
            .ok_or_else(|| unknown_section_err(&project, section))?;
        let label = format!("Remove section \"{}\"", cur.name);
        let sid = section.to_string();
        self.commit(origin.clone(), &label, move |root| {
            let sections = root.ensure_mergeable_map(K_SECTIONS)?;
            sections.delete(&sid)
        })?;
        Ok(DispatchOk {
            value: json!({ "removed": true }),
            changed: true,
        })
    }

    /// `set_energy_points`: validates the curve — at most
    /// [`ENERGY_POINTS_MAX`] points, finite 0–1 values, no duplicate
    /// ticks — then REPLACES the whole [`K_ENERGY`] map inside ONE
    /// commit (one undo step): keys not in the new set are deleted, the
    /// rest upserted. Rewriting the same curve is a no-op
    /// (`changed:false`). Unsorted input is fine — it is sorted here.
    /// Errors index into the caller's `points` order (checked before
    /// sorting) so an LLM can fix the exact entry it sent.
    fn set_energy_points(
        &mut self,
        mut points: Vec<EnergyPoint>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if points.len() > ENERGY_POINTS_MAX {
            return Err(invalid_args(format!(
                "points has {} entries, above the {ENERGY_POINTS_MAX}-point curve cap — describe the curve with fewer breakpoints. Example: {{\"points\":[{{\"tick\":0,\"value\":0.2}},{{\"tick\":15360,\"value\":0.9}}]}}",
                points.len()
            )));
        }
        for (i, p) in points.iter().enumerate() {
            if p.tick > i64::MAX as u64 {
                return Err(invalid_args(format!(
                    "tick at index {i} must be ≤ {} (got {}). One bar is 3840 ticks, one step is 240",
                    i64::MAX,
                    p.tick
                )));
            }
            if !p.value.is_finite() || !(0.0..=1.0).contains(&p.value) {
                return Err(invalid_args(format!(
                    "value at index {i} must be a finite number 0–1 (got {}). 0 = sparse, 1 = everything playing. Example: {{\"points\":[{{\"tick\":0,\"value\":0.2}},{{\"tick\":3840,\"value\":1.0}}]}}",
                    p.value
                )));
            }
        }
        points.sort_by_key(|p| p.tick);
        if let Some(dup) = points
            .windows(2)
            .find(|w| w[0].tick == w[1].tick)
            .map(|w| w[0].tick)
        {
            return Err(invalid_args(format!(
                "points has more than one breakpoint at tick {dup} — each tick may appear once (the map key is the tick, so a duplicate is ambiguous). Fix the duplicate and retry"
            )));
        }
        if self.doc.materialize().project.energy == points {
            return Ok(DispatchOk {
                value: json!({ "points": points.len() }),
                changed: false,
            });
        }
        let count = points.len();
        self.commit(
            origin.clone(),
            &format!("Set energy curve ({count} points)"),
            move |root| {
                // A foreign occupant at the key — a scalar or a container
                // that is not the mergeable map `set_energy_points` writes —
                // would make `ensure_mergeable_map` fail, so it is deleted
                // first (a wrong-kind mergeable child needs no help: the
                // ensure swaps its marker).
                let foreign = match root.get(K_ENERGY) {
                    None | Some(ValueOrContainer::Value(LoroValue::Null)) => false,
                    Some(ValueOrContainer::Container(c)) => {
                        !(matches!(c, Container::Map(_)) && c.id().is_mergeable())
                    }
                    Some(_) => true,
                };
                if foreign {
                    root.delete(K_ENERGY)?;
                }
                let em = root.ensure_mergeable_map(K_ENERGY)?;
                let want: HashSet<String> = points.iter().map(|p| p.tick.to_string()).collect();
                let stale: Vec<String> = em
                    .keys()
                    .map(|k| k.to_string())
                    .filter(|k| !want.contains(k))
                    .collect();
                for k in stale {
                    em.delete(&k)?;
                }
                for p in &points {
                    em.insert(&p.tick.to_string(), p.value as f64)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "points": count }),
            changed: true,
        })
    }

    /// Cap on the tiled clip copies one `fill_from_curve` may plan,
    /// checked BEFORE the branch fork so a gigantic section errors
    /// fast instead of allocating a `Clip` per tile.
    const FILL_TILES_MAX: u64 = 4096;

    /// `fill_from_curve`: arranges the song into a NEW branch so each
    /// section's active-track count follows the energy curve — the
    /// live doc is untouched (like `create_branch`, `changed:false`).
    ///
    /// Plan (docs/architecture.md §3.5): candidate tracks = tracks
    /// with ≥1 clip, ordered by the [`fill_role_rank`] ladder (ties by
    /// arrange order; `seed` only ROTATES each same-role run, never
    /// the ladder itself). Per section, `mean_energy` over its range
    /// gives `target = clamp(round(mean·n), 1, n)` and the first
    /// `target` candidates are active — so the count is monotone in
    /// the mean. The branch doc gets ONE "Fill from curve" commit:
    /// clips are first split at every section edge they span (the
    /// `split_clip` rules — identical render), then each piece
    /// starting inside a section takes `muted = !active` (a piece
    /// inside overlapping sections takes the LAST section's verdict),
    /// and a section where an active track has no piece starting gets
    /// the track's first clip tiled across it — same slot/takes, the
    /// last copy trimmed to the section end.
    fn fill_from_curve(
        &mut self,
        seed: Option<u64>,
        name: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        if project.sections.is_empty() {
            return Err(invalid_args(
                "fill_from_curve needs at least one section to shape the arrangement around. Add sections first with add_section: {\"cmd\":\"add_section\",\"args\":{\"name\":\"Hook\",\"start\":15360,\"end\":30720}} (1 bar = 3840 ticks)",
            ));
        }
        if project.energy.is_empty() {
            return Err(invalid_args(
                "fill_from_curve needs an energy curve — it reads each section's mean energy to pick how many tracks play. Draw one first with set_energy_points: {\"cmd\":\"set_energy_points\",\"args\":{\"points\":[{\"tick\":0,\"value\":0.2},{\"tick\":15360,\"value\":0.9},{\"tick\":30720,\"value\":0.2}]}}",
            ));
        }
        // `project.tracks` is arrange order; the stable sort groups by
        // ladder rank keeping that order inside each run.
        let mut candidates: Vec<&Track> = project
            .tracks
            .iter()
            .filter(|t| !t.clips.is_empty())
            .collect();
        if candidates.is_empty() {
            return Err(invalid_args(
                "fill_from_curve found no track with clips — there is nothing to arrange. Add clips first with add_pattern_clip or add_audio_clip, e.g. {\"cmd\":\"add_pattern_clip\",\"args\":{\"track\":\"<track_id>\",\"pattern\":\"<pattern_id>\",\"start\":0}}",
            ));
        }
        let name = match name {
            Some(n) => self.check_branch_name(n)?,
            None => {
                let mut i = 1u64;
                loop {
                    let n = format!("fill-{i}");
                    if !self.branches.values().any(|b| b.name == n) {
                        break n;
                    }
                    i += 1;
                }
            }
        };
        candidates.sort_by_key(|t| fill_role_rank(t.role));
        // The seed only rotates each same-role run — a keyed mix of
        // (seed, rank) so every group's rotation is deterministic and
        // independent of the other groups.
        let seed = seed.unwrap_or(0);
        let mut i = 0;
        while i < candidates.len() {
            let rank = fill_role_rank(candidates[i].role);
            let mut j = i + 1;
            while j < candidates.len() && fill_role_rank(candidates[j].role) == rank {
                j += 1;
            }
            let len = j - i;
            if len > 1 {
                let rot = (fill_mix(seed ^ rank as u64) % len as u64) as usize;
                candidates[i..j].rotate_left(rot);
            }
            i = j;
        }
        let n = candidates.len();
        // Planning pass — runs BEFORE the fork: a `Clip` per tile is
        // real allocation, so the tile count is capped here, while
        // rejecting a gigantic section is still cheap.
        // Section edges: in the branch, every clip one of these falls
        // strictly inside is split there (the `split_clip` rules), so
        // each piece lies in one section and the start-in-section
        // verdict below judges the range a listener actually hears —
        // a clip spanning Intro+Hook can't sound through a muted
        // Intro or get a tile copy laid over it in the Hook.
        // Materialized sections always have end > start; the guard
        // keeps an inverted remote one from adding nonsense edges.
        let mut edges: Vec<u64> = Vec::with_capacity(project.sections.len() * 2);
        for s in &project.sections {
            if s.end > s.start {
                edges.push(s.start);
                edges.push(s.end);
            }
        }
        edges.sort_unstable();
        edges.dedup();
        // Per candidate, the pieces its clips break into at `edges` —
        // a clip no edge falls inside stays whole (one `head` piece).
        // `verdict` is filled in by the section loop below; `None`
        // keeps the clip's own muted.
        let mut pieces: Vec<Vec<FillPiece>> = Vec::with_capacity(candidates.len());
        for t in &candidates {
            let mut tp: Vec<FillPiece> = Vec::new();
            for c in &t.clips {
                let (cs, cl) = (clip_start(c), clip_len(c));
                // A 0-len clip can't come from the clip commands, but
                // remote ops are untrusted — skip it rather than emit
                // an empty piece.
                if cl == 0 {
                    continue;
                }
                let cend = cs.saturating_add(cl);
                let mut head = true;
                let mut pos = cs;
                for &e in &edges {
                    if e <= pos {
                        continue;
                    }
                    if e >= cend {
                        break;
                    }
                    tp.push(FillPiece {
                        source: c,
                        head,
                        start: pos,
                        len: e - pos,
                        verdict: None,
                    });
                    head = false;
                    pos = e;
                }
                tp.push(FillPiece {
                    source: c,
                    head,
                    start: pos,
                    len: cend - pos,
                    verdict: None,
                });
            }
            pieces.push(tp);
        }
        // A `Clip` per split tail is real allocation too — tails share
        // the tile cap so a doc with absurdly many section edges
        // errors fast instead of allocating a piece per edge.
        let mut tile_total: u64 = pieces.iter().flatten().filter(|p| !p.head).count() as u64;
        if tile_total > Self::FILL_TILES_MAX {
            return Err(invalid_args(format!(
                "fill_from_curve would split clips into {tile_total} new pieces (limit {}): the sections have too many edges inside clips. Merge or drop sections with update_section/remove_section (1 bar = {BAR_TICKS} ticks)",
                Self::FILL_TILES_MAX,
            )));
        }
        // (candidate, its template clip, span to tile) jobs in
        // section×candidate order — `adds` keeps its old order.
        let mut tilings: Vec<(&Track, &Clip, u64, u64)> = Vec::new();
        // `"<name>" <tiles>` per section processed so far — the cap
        // error prints it as the running total, so a cumulative
        // crossing shows where the budget went.
        let mut tile_run: Vec<String> = Vec::new();
        let mut sections_report: Vec<Value> = Vec::with_capacity(project.sections.len());
        for s in &project.sections {
            let m = mean_energy(&project.energy, s.start, s.end);
            let target = ((f64::from(m) * n as f64).round() as usize).clamp(1, n);
            let active_tracks: Vec<String> =
                candidates[..target].iter().map(|t| t.id.clone()).collect();
            let active_roles: Vec<&str> = candidates[..target]
                .iter()
                .map(|t| t.role.as_str())
                .collect();
            let mut section_tiles = 0_u64;
            for (ti, t) in candidates.iter().enumerate() {
                let is_active = active_tracks.iter().any(|id| id == &t.id);
                let mut starts_in_section = false;
                for p in &mut pieces[ti] {
                    if s.start <= p.start && p.start < s.end {
                        starts_in_section = true;
                        // Overlapping sections settle on the LAST
                        // one's verdict (sections are start-sorted).
                        p.verdict = Some(!is_active);
                    }
                }
                if is_active && !starts_in_section {
                    // Tile the track's FIRST clip across the section —
                    // `expect` is safe: candidates all have ≥1 clip.
                    let template = t
                        .clips
                        .iter()
                        .min_by_key(|c| (clip_start(c), clip_id(c)))
                        .expect("candidate tracks have at least one clip");
                    let tlen = clip_len(template);
                    // A 0-len clip can't come from the clip commands,
                    // but remote ops are untrusted — skip the track
                    // rather than tile copies that could never advance
                    // `pos` (a forever-loop) nor be heard.
                    if tlen == 0 {
                        continue;
                    }
                    // saturating_sub: an inverted remote section tiles
                    // nothing instead of panicking on underflow.
                    let span = s.end.saturating_sub(s.start);
                    // ceil(span / tlen) without an overflowing `+ tlen`.
                    let tiles = span / tlen + u64::from(span % tlen != 0);
                    tile_total = tile_total.saturating_add(tiles);
                    section_tiles = section_tiles.saturating_add(tiles);
                    if tile_total > Self::FILL_TILES_MAX {
                        let bars = span / BAR_TICKS + u64::from(span % BAR_TICKS != 0);
                        let running = tile_run
                            .iter()
                            .cloned()
                            .chain(std::iter::once(format!("\"{}\" {section_tiles}", s.name)))
                            .collect::<Vec<_>>()
                            .join(" + ");
                        // The suggested 16-bar end is a real fix only
                        // when it lands inside the section — a shorter
                        // section can't shrink, so the budget must
                        // then come from the other sections.
                        let short_end = s.start.saturating_add(16 * BAR_TICKS).min(i64::MAX as u64);
                        let fix = if short_end < s.end {
                            format!(
                                "Shorten it with update_section, e.g. {{\"cmd\":\"update_section\",\"args\":{{\"section\":\"{}\",\"start\":{},\"end\":{short_end}}}}} — or shorten/remove other sections, the limit is on the total",
                                s.id, s.start
                            )
                        } else {
                            "Shorten or remove other sections with update_section/remove_section — the limit is on the total".to_string()
                        };
                        return Err(invalid_args(format!(
                            "fill_from_curve would place {tile_total} tile copies, over the {}-tile limit — running total per section: {running}. Section \"{}\" ({}) is {bars} bars long. {fix} (1 bar = {BAR_TICKS} ticks)",
                            Self::FILL_TILES_MAX, s.name, s.id,
                        )));
                    }
                    tilings.push((*t, template, s.start, s.end));
                }
            }
            if section_tiles > 0 {
                tile_run.push(format!("\"{}\" {section_tiles}", s.name));
            }
            sections_report.push(json!({
                "section": s.id,
                "name": s.name,
                "mean_energy": (f64::from(m) * 1000.0).round() / 1000.0,
                "active_tracks": active_tracks,
                "active_roles": active_roles,
            }));
        }
        // The branch: a fork of the live doc (new peer id, shared
        // media dir) whose doc gets the fill commit, then registers
        // exactly like create_branch — the live doc is untouched.
        let mut branch_core = self.fork();
        // (track id, new clip) tiled copies, in section×candidate order.
        let mut adds: Vec<(String, Clip)> = Vec::with_capacity(tile_total as usize);
        for &(t, template, start, end) in &tilings {
            let tlen = clip_len(template);
            let mut pos = start;
            while pos < end {
                let len = tlen.min(end - pos);
                let new_id = branch_core.next_id();
                adds.push((t.id.clone(), clip_tiled(template, new_id, pos, len)));
                pos += len;
            }
        }
        // Piece verdicts → branch writes. Clip id → muted in a
        // BTreeMap for a deterministic write order; a `FillSplit` per
        // clip an edge cut, head patched in place, tails pushed new.
        let mut mutes: BTreeMap<String, bool> = BTreeMap::new();
        let mut splits: Vec<FillSplit> = Vec::new();
        for tp in &pieces {
            // Index into `splits` the running clip's tails attach to —
            // a clip's pieces are contiguous, its head first.
            let mut open: Option<usize> = None;
            for (pi, p) in tp.iter().enumerate() {
                let muted = p.verdict.unwrap_or_else(|| clip_muted(p.source));
                if p.head {
                    if p.len == clip_len(p.source) {
                        // Whole clip — only its mute verdict applies.
                        if p.verdict.is_some() {
                            mutes.insert(clip_id(p.source).to_string(), muted);
                        }
                        open = None;
                    } else {
                        let head_fades = match p.source {
                            // The head keeps its fade-in only — the
                            // edge is a fresh cut with no fade-out.
                            Clip::AudioClip { fade_in, .. } => Some(((*fade_in).min(p.len), 0_u64)),
                            Clip::PatternClip { .. } => None,
                        };
                        splits.push(FillSplit {
                            source: clip_id(p.source).to_string(),
                            head_len: p.len,
                            head_muted: muted,
                            head_fades,
                            tails: Vec::new(),
                        });
                        open = Some(splits.len() - 1);
                    }
                } else if let Some(i) = open {
                    let last = pi + 1 == tp.len() || tp[pi + 1].head;
                    let piece_id = branch_core.next_id();
                    splits[i].tails.push(fill_clip_piece(
                        &project, p.source, piece_id, p.start, p.len, last, muted,
                    ));
                }
            }
        }
        branch_core.commit(origin.clone(), "Fill from curve", move |root| {
            for (cid, muted) in &mutes {
                clip_map(root, cid)?.insert("muted", *muted)?;
            }
            for sp in &splits {
                let (clips, i) = clip_position(root, &sp.source)?.ok_or_else(|| {
                    LoroError::ArgErr(format!("clip \"{}\" is missing", sp.source).into())
                })?;
                let Some(ValueOrContainer::Container(Container::Map(cm))) = clips.get(i) else {
                    return Err(LoroError::ArgErr(
                        format!("clip \"{}\" is missing", sp.source).into(),
                    ));
                };
                cm.insert("len", sp.head_len as i64)?;
                cm.insert("muted", sp.head_muted)?;
                if let Some((fade_in, fade_out)) = sp.head_fades {
                    cm.insert("fade_in", fade_in as i64)?;
                    cm.insert("fade_out", fade_out as i64)?;
                }
                for tail in &sp.tails {
                    let tm = clips.push_container(LoroMap::new())?;
                    write_clip_fields(&tm, tail)?;
                }
            }
            for (tid, c) in &adds {
                let list = clips_container(root, tid)?;
                let cm = list.push_container(LoroMap::new())?;
                write_clip_fields(&cm, c)?;
            }
            Ok(())
        })?;
        let base = self
            .doc
            .state_frontiers()
            .iter()
            .map(|i| i.to_string())
            .collect();
        let id = self.next_id();
        self.branches.insert(
            id.clone(),
            Branch {
                name: name.clone(),
                doc: Some(branch_core.doc),
                base,
            },
        );
        Ok(DispatchOk {
            value: json!({ "branch_id": id, "name": name, "sections": sections_report }),
            changed: false,
        })
    }

    /// `add_pad`: validates the track is a kit sampler, the key is free,
    /// the sample is a valid `kit:<name>` ref, and every provided field
    /// is in range — then pushes the pad map inside ONE commit (one undo
    /// step).
    fn add_pad(
        &mut self,
        track: &str,
        args: PadArgs,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pads = kit_track_pads(&project, track)?;
        check_pad_args(&args, &project.audio)?;
        let Some(key) = args.key else {
            return Err(invalid_args(
                "add_pad requires \"key\" (the MIDI note 0–127 that triggers the pad). Example: {\"track\":\"<track_id>\",\"key\":50,\"sample\":\"kit:rim\"}",
            ));
        };
        let key = key as u8;
        if let Some(e) = duplicate_pad_key_err(track, pads, key, None) {
            return Err(e);
        }
        let Some(sample) = args.sample.clone() else {
            return Err(invalid_args(
                "add_pad requires \"sample\" (a \"kit:<name>\" ref). Example: {\"track\":\"<track_id>\",\"key\":50,\"sample\":\"kit:rim\"}",
            ));
        };
        let start = args.start.unwrap_or(0.0);
        let end = args.end.unwrap_or(1.0);
        if start >= end {
            return Err(invalid_args(format!(
                "start must be < end (got start {start}, end {end}). Pass both, e.g. {{\"start\":0.0,\"end\":0.5}}"
            )));
        }
        let pad_id = self.next_id();
        let pid = pad_id.clone();
        let tid = track.to_string();
        let label = pad_display(&project.audio, &sample);
        self.commit(
            origin.clone(),
            &format!("Add pad \"{label}\" on key {key}"),
            move |root| {
                let list = pads_container(root, &tid)?;
                let pm = list.push_container(LoroMap::new())?;
                pm.insert("id", pid)?;
                pm.insert("key", i64::from(key))?;
                pm.insert("sample", sample)?;
                pm.insert("gain_db", args.gain_db.unwrap_or(0.0))?;
                pm.insert("pan", args.pan.unwrap_or(0.0))?;
                pm.insert("pitch", args.pitch.unwrap_or(0.0))?;
                pm.insert("start", start)?;
                pm.insert("end", end)?;
                pm.insert("attack_ms", args.attack_ms.unwrap_or(0.0))?;
                pm.insert("decay_ms", args.decay_ms.unwrap_or(0.0))?;
                pm.insert("sustain", args.sustain.unwrap_or(1.0))?;
                pm.insert(
                    "release_ms",
                    args.release_ms.unwrap_or(PAD_RELEASE_DEFAULT_MS),
                )?;
                pm.insert("choke", args.choke.unwrap_or(0) as i64)?;
                pm.insert("mode", args.mode.unwrap_or_default().as_str())?;
                pm.insert("mute", args.mute.unwrap_or(false))?;
                pm.insert("solo", args.solo.unwrap_or(false))?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "pad_id": pad_id }),
            changed: true,
        })
    }

    /// `update_pad`: requires at least one field, validates it like
    /// `add_pad` (plus the free-key and `start < end` pair checks
    /// against the pad's current values), then writes only the provided
    /// fields on the pad map inside ONE commit.
    fn update_pad(
        &mut self,
        track: &str,
        pad: &str,
        args: PadArgs,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if !args.any() {
            return Err(invalid_args(
                "update_pad needs at least one field to change: key, sample, gain_db, pan, pitch, start, end, attack_ms, decay_ms, sustain, release_ms, choke, mode, mute, solo. Example: {\"track\":\"<track_id>\",\"pad\":\"<pad_id>\",\"pitch\":-2}",
            ));
        }
        let project = self.doc.materialize().project;
        let pads = kit_track_pads(&project, track)?;
        let current = pads
            .iter()
            .find(|p| p.id == pad)
            .ok_or_else(|| unknown_pad_err(track, pads, pad))?;
        check_pad_args(&args, &project.audio)?;
        if let Some(key) = args.key {
            if let Some(e) = duplicate_pad_key_err(track, pads, key as u8, Some(pad)) {
                return Err(e);
            }
        }
        let eff_start = args.start.unwrap_or(current.start);
        let eff_end = args.end.unwrap_or(current.end);
        if eff_start >= eff_end {
            return Err(invalid_args(format!(
                "start must be < end (effective start {eff_start}, end {eff_end}); the pad's current values are start {}, end {} — pass both when shrinking the window",
                current.start, current.end
            )));
        }
        let pid = pad.to_string();
        let tid = track.to_string();
        let label = pad_display(
            &project.audio,
            args.sample.as_deref().unwrap_or(&current.sample),
        );
        self.commit(
            origin.clone(),
            &format!("Update pad \"{label}\""),
            move |root| {
                let list = pads_container(root, &tid)?;
                let Some(i) = pad_index(&list, &pid) else {
                    return Err(LoroError::ArgErr(
                        format!("pad \"{pid}\" is missing").into(),
                    ));
                };
                let Some(ValueOrContainer::Container(Container::Map(pm))) = list.get(i) else {
                    return Err(LoroError::ArgErr(
                        format!("pad \"{pid}\" is missing").into(),
                    ));
                };
                if let Some(key) = args.key {
                    pm.insert("key", key as i64)?;
                }
                if let Some(sample) = &args.sample {
                    pm.insert("sample", sample.clone())?;
                }
                if let Some(v) = args.gain_db {
                    pm.insert("gain_db", v)?;
                }
                if let Some(v) = args.pan {
                    pm.insert("pan", v)?;
                }
                if let Some(v) = args.pitch {
                    pm.insert("pitch", v)?;
                }
                if let Some(v) = args.start {
                    pm.insert("start", v)?;
                }
                if let Some(v) = args.end {
                    pm.insert("end", v)?;
                }
                if let Some(v) = args.attack_ms {
                    pm.insert("attack_ms", v)?;
                }
                if let Some(v) = args.decay_ms {
                    pm.insert("decay_ms", v)?;
                }
                if let Some(v) = args.sustain {
                    pm.insert("sustain", v)?;
                }
                if let Some(v) = args.release_ms {
                    pm.insert("release_ms", v)?;
                }
                if let Some(c) = args.choke {
                    pm.insert("choke", c as i64)?;
                }
                if let Some(m) = args.mode {
                    pm.insert("mode", m.as_str())?;
                }
                if let Some(v) = args.mute {
                    pm.insert("mute", v)?;
                }
                if let Some(v) = args.solo {
                    pm.insert("solo", v)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "pad_id": pad }),
            changed: true,
        })
    }

    /// `remove_pad`: validates the pad exists on the kit (unknown ids
    /// list the kit's pads), then deletes its list element inside ONE
    /// commit.
    fn remove_pad(
        &mut self,
        track: &str,
        pad: &str,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let pads = kit_track_pads(&project, track)?;
        let current = pads
            .iter()
            .find(|p| p.id == pad)
            .ok_or_else(|| unknown_pad_err(track, pads, pad))?;
        let pid = pad.to_string();
        let tid = track.to_string();
        let label = pad_label(&current.sample).to_string();
        self.commit(
            origin.clone(),
            &format!("Remove pad \"{label}\""),
            move |root| {
                let list = pads_container(root, &tid)?;
                let Some(i) = pad_index(&list, &pid) else {
                    return Err(LoroError::ArgErr(
                        format!("pad \"{pid}\" is missing").into(),
                    ));
                };
                list.delete(i, 1)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "removed": true }),
            changed: true,
        })
    }

    /// `set_instrument`: validates the track and preset id, then swaps
    /// the track's whole `instrument` map for the preset's body — the
    /// same writer `add_track` uses — inside ONE commit (one undo
    /// step). The `"slicer"` preset also needs `audio`, an id from
    /// `project.audio`. The track's name, role, patterns, slots and
    /// clips are untouched; kit bodies get fresh pad ids.
    fn set_instrument(
        &mut self,
        track: &str,
        preset: &str,
        audio: Option<&str>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        if let TrackKind::Audio { .. } = tr.kind {
            return Err(not_instrument_track_err(&project, tr));
        }
        let Some(preset_row) = resolve_preset(preset) else {
            return Err(invalid_args(format!(
                "unknown preset \"{preset}\". Valid presets: {} (see list_instruments_and_presets). Example: {{\"track\":\"{track}\",\"preset\":\"808\"}}",
                preset_id_list()
            )));
        };
        let slicer_audio = match (matches!(preset_row.body, PresetBody::Slicer), audio) {
            (true, Some(a)) => {
                if !project.audio.contains_key(a) {
                    return Err(unknown_audio_err(&project, a));
                }
                Some(a.to_string())
            }
            (true, None) => return Err(slicer_needs_audio_err(&project)),
            (false, Some(_)) => {
                return Err(invalid_args(format!(
                    "\"audio\" only applies to preset \"slicer\" — omit it. Example: {{\"track\":\"{track}\",\"preset\":\"{preset}\"}}"
                )))
            }
            (false, None) => None,
        };
        let name = tr.name.clone();
        let preset_name = preset_row.name;
        let body = preset_row.body;
        // Pad ids are generated outside the commit, like add_track.
        let pads: Vec<(String, u8, String, u8)> = match body {
            PresetBody::Kit(def) => def
                .iter()
                .map(|(key, sample, choke)| (self.next_id(), *key, format!("kit:{sample}"), *choke))
                .collect(),
            _ => Vec::new(),
        };
        let tid = track.to_string();
        // The instrument-param lanes that stay valid on the new body —
        // automation targeting a param the instrument no longer has
        // drops inside the same commit.
        let keep_params: Vec<String> = match body {
            PresetBody::Synth(_) => SYNTH_PARAMS.iter().map(|d| d.id.to_string()).collect(),
            PresetBody::Melodic { .. } => vec!["root".to_string()],
            _ => Vec::new(),
        };
        self.commit(
            origin.clone(),
            &format!("Set instrument on \"{name}\" to {preset_name}"),
            move |root| {
                let tm = track_map(root, &tid)?;
                // Replacing the key with a fresh instrument map keeps
                // the swap atomic; the old container stays in the
                // oplog so one undo step restores it.
                let im = tm.insert_container("instrument", LoroMap::new())?;
                write_instrument_body(&im, body, &pads, slicer_audio.as_deref())?;
                drop_automation_lanes_where(&tm, &|f| {
                    f.get("kind").is_some_and(|k| k == "instrument_param")
                        && !f
                            .get("param")
                            .is_some_and(|p| keep_params.iter().any(|id| id == p))
                })?;
                Ok(())
            },
        )?;
        let project = self.doc.materialize().project;
        let instrument = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .map(|t| match &t.kind {
                TrackKind::Instrument { instrument } => {
                    serde_json::to_value(instrument).unwrap_or(Value::Null)
                }
                TrackKind::Audio { .. } => Value::Null,
            })
            .unwrap_or(Value::Null);
        Ok(DispatchOk {
            value: json!({ "track_id": track, "instrument": instrument }),
            changed: true,
        })
    }

    /// `set_soundfont`: read the font's preset table (never its samples),
    /// copy a new font into the media dir by hash, then write the whole
    /// `Instrument::SoundFont` in ONE commit.
    fn set_soundfont(
        &mut self,
        track: &str,
        path: Option<&str>,
        bank: Option<u16>,
        preset: Option<u8>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument { instrument } = &tr.kind else {
            return Err(not_instrument_track_err(&project, tr));
        };
        let (src, font_name, existing_hash) = match path.map(str::trim) {
            Some(p) if !p.is_empty() => {
                let src = PathBuf::from(p);
                if !src.is_file() {
                    return Err(invalid_args(format!(
                        "cannot load \"{p}\": not an existing file. Pass a .sf2 path — a \"soundfont\" entry from list_library_dir, or a ready SoundFont's path from ml_status. Example: {{\"track\":\"{track}\",\"path\":\"/home/me/sf2/piano.sf2\"}}"
                    )));
                }
                let name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "SoundFont".to_string());
                (src, name, None)
            }
            _ => match instrument {
                Instrument::SoundFont { font, name, .. } => {
                    (self.media_dir.join(font), name.clone(), Some(font.clone()))
                }
                _ => {
                    return Err(invalid_args(format!(
                        "track \"{track}\" does not play a SoundFont yet — pass \"path\" (a .sf2 file) to load one. Example: {{\"track\":\"{track}\",\"path\":\"/home/me/sf2/piano.sf2\"}}"
                    )))
                }
            },
        };
        if existing_hash.is_some() && !src.is_file() {
            return Err(CoreError::new(
                "blob_missing",
                format!("the SoundFont \"{font_name}\" of track \"{track}\" is not on this machine yet (it syncs from a peer). Retry later, or pass \"path\" to load a font from disk"),
            ));
        }
        let presets = crate::soundfont::read_presets(&src)
            .map_err(|e| CoreError::new("unsupported_soundfont", e))?;
        let pick = match (bank, preset) {
            (None, None) => presets
                .iter()
                .find(|p| p.bank == 0 && p.preset == 0)
                .unwrap_or(&presets[0]),
            (b, p) => {
                let (b, p) = (b.unwrap_or(0), p.unwrap_or(0));
                presets.iter().find(|x| x.bank == b && x.preset == p).ok_or_else(|| {
                    let list: Vec<String> = presets
                        .iter()
                        .take(60)
                        .map(|x| format!("{}:{} {}", x.bank, x.preset, x.name))
                        .collect();
                    invalid_args(format!(
                        "\"{font_name}\" has no preset at bank {b} preset {p}. Valid bank:preset pairs ({} total{}): {}",
                        presets.len(),
                        if presets.len() > 60 { ", first 60 shown — list_soundfont_presets has all" } else { "" },
                        list.join(", ")
                    ))
                })?
            }
        };
        let hash = match existing_hash {
            Some(h) => h,
            None => {
                let h = hash_file(&src)?;
                let dst = self.media_dir.join(&h);
                if !dst.is_file() {
                    self.copy_into_media(&src, &dst)?;
                }
                h
            }
        };
        let new = Instrument::SoundFont {
            font: hash,
            name: font_name.chars().take(100).collect(),
            bank: pick.bank,
            preset: pick.preset,
            preset_name: pick.name.chars().take(100).collect(),
        };
        if *instrument == new {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "instrument": new }),
                changed: false,
            });
        }
        let label = format!("Set SoundFont on \"{}\" to {}", tr.name, pick.name);
        let tid = track.to_string();
        let write = new.clone();
        self.commit(origin.clone(), &label, move |root| {
            let tm = track_map(root, &tid)?;
            let im = tm.insert_container("instrument", LoroMap::new())?;
            crate::conflict::write_instrument(&im, &write)?;
            // A SoundFont has no instrument params to automate.
            drop_automation_lanes_where(&tm, &|f| {
                f.get("kind").is_some_and(|k| k == "instrument_param")
            })?;
            Ok(())
        })?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "instrument": new }),
            changed: true,
        })
    }

    /// `list_soundfont_presets`: a track's font from the media dir, or a
    /// `.sf2` path (under a library folder, or anywhere for an absolute
    /// path the host downloaded).
    fn list_soundfont_presets(
        &self,
        track: Option<&str>,
        path: Option<&str>,
    ) -> Result<Value, CoreError> {
        let (src, name) = match (track, path) {
            (Some(t), None) => {
                let project = self.doc.materialize().project;
                let tr = project
                    .tracks
                    .iter()
                    .find(|x| x.id == t)
                    .ok_or_else(|| unknown_track_err(&project, t))?;
                match &tr.kind {
                    TrackKind::Instrument {
                        instrument: Instrument::SoundFont { font, name, .. },
                    } => (self.media_dir.join(font), name.clone()),
                    _ => {
                        return Err(invalid_args(format!(
                            "track \"{t}\" does not play a SoundFont. Pass a .sf2 \"path\" instead, or load one with set_soundfont"
                        )))
                    }
                }
            }
            (None, Some(p)) => {
                let src = PathBuf::from(p.trim());
                let name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (src, name)
            }
            _ => {
                return Err(invalid_args(
                    "give exactly one of \"track\" (a track playing a SoundFont) or \"path\" (a .sf2 file). Example: {\"track\":\"t3f9k1\"}",
                ))
            }
        };
        let presets = crate::soundfont::read_presets(&src)
            .map_err(|e| CoreError::new("unsupported_soundfont", e))?;
        let rows: Vec<Value> = presets
            .iter()
            .map(|p| json!({ "bank": p.bank, "preset": p.preset, "name": p.name, "drums": p.bank == 128 }))
            .collect();
        Ok(json!({ "name": name, "presets": rows }))
    }

    /// `set_instrument_param`: validates `param`/`value` against the
    /// track's instrument kind — synths take a [`SYNTH_PARAMS`] id and
    /// a number inside its descriptor range (`int` params must be
    /// whole; no clamping at this layer), melodic samplers take `root`
    /// (0–127 int) or `sample` (the same `"kit:<name>"` rules as
    /// `update_pad`), kits error pointing at `update_pad` — then writes
    /// inside ONE commit. A same-value set is a no-op with
    /// `changed:false`, like `set_tempo`.
    fn set_instrument_param(
        &mut self,
        track: &str,
        param: &str,
        value: &Value,
        origin: &Origin,
        write: bool,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument { instrument } = &tr.kind else {
            return Err(not_instrument_track_err(&project, tr));
        };
        let name = tr.name.clone();
        let tid = track.to_string();
        match instrument {
            Instrument::Synth { params } => {
                let Some(d) = synth_param(param) else {
                    return Err(invalid_args(format!(
                        "unknown synth param \"{param}\". Valid params (id min–max): {}",
                        synth_param_list()
                    )));
                };
                let v = synth_param_number(track, d, value)?;
                if params.get(d.id) == Some(&v) {
                    return Ok(DispatchOk {
                        value: json!({ "track_id": track, "param": param, "value": v }),
                        changed: false,
                    });
                }
                if !write {
                    return Ok(DispatchOk {
                        value: json!({ "track_id": track, "param": param, "value": v }),
                        changed: false,
                    });
                }
                let id = d.id.to_string();
                self.commit(
                    origin.clone(),
                    &format!("Set {param} on \"{name}\" to {v}"),
                    move |root| synth_params_map(root, &tid)?.insert(&id, v),
                )?;
                Ok(DispatchOk {
                    value: json!({ "track_id": track, "param": param, "value": v }),
                    changed: true,
                })
            }
            Instrument::Sampler {
                mode: SamplerMode::Melodic { sample, root },
            } => match param {
                "root" => {
                    let v = value.as_f64().ok_or_else(|| {
                        invalid_args(format!(
                            "param \"root\" expects a MIDI note 0–127 (got {value}). Example: {{\"track\":\"{track}\",\"param\":\"root\",\"value\":60}}"
                        ))
                    })?;
                    if !v.is_finite() || v.fract() != 0.0 || !(0.0..=127.0).contains(&v) {
                        return Err(invalid_args(format!(
                            "root must be a whole MIDI note number between 0 and 127 (got {v}). Example: {{\"track\":\"{track}\",\"param\":\"root\",\"value\":60}}"
                        )));
                    }
                    if v as u8 == *root {
                        return Ok(DispatchOk {
                            value: json!({ "track_id": track, "param": "root", "value": v }),
                            changed: false,
                        });
                    }
                    if !write {
                        return Ok(DispatchOk {
                            value: json!({ "track_id": track, "param": "root", "value": v }),
                            changed: false,
                        });
                    }
                    self.commit(
                        origin.clone(),
                        &format!("Set root on \"{name}\" to {v}"),
                        move |root_map| melodic_mode_map(root_map, &tid)?.insert("root", v as i64),
                    )?;
                    Ok(DispatchOk {
                        value: json!({ "track_id": track, "param": "root", "value": v }),
                        changed: true,
                    })
                }
                "sample" => {
                    let Some(s) = value.as_str() else {
                        return Err(invalid_args(format!(
                            "param \"sample\" expects a \"kit:<name>\" string (got {value}). Example: {{\"track\":\"{track}\",\"param\":\"sample\",\"value\":\"kit:snare\"}}"
                        )));
                    };
                    check_pad_sample(s)?;
                    if s == sample {
                        return Ok(DispatchOk {
                            value: json!({ "track_id": track, "param": "sample", "value": s }),
                            changed: false,
                        });
                    }
                    if !write {
                        return Ok(DispatchOk {
                            value: json!({ "track_id": track, "param": "sample", "value": s }),
                            changed: false,
                        });
                    }
                    let s = s.to_string();
                    let s2 = s.clone();
                    self.commit(
                        origin.clone(),
                        &format!("Set sample on \"{name}\" to {s}"),
                        move |root_map| {
                            melodic_mode_map(root_map, &tid)?.insert("sample", s2)
                        },
                    )?;
                    Ok(DispatchOk {
                        value: json!({ "track_id": track, "param": "sample", "value": s }),
                        changed: true,
                    })
                }
                _ => Err(invalid_args(format!(
                    "unknown param \"{param}\" on a melodic sampler. Valid params: \"root\" (MIDI note 0–127 the sample plays unpitched at), \"sample\" (a \"kit:<name>\" ref). See list_param_descriptors"
                ))),
            },
            Instrument::Sampler {
                mode: SamplerMode::Kit { .. },
            } => Err(kit_track_param_err(&project, tr)),
            Instrument::Gm { percussion, .. } => Err(invalid_args(if *percussion {
                format!(
                    "track \"{track}\" (\"{name}\") is GM Standard Percussion. Its drum pieces are selected by MIDI key (35–81); change the instrument itself with set_instrument, not set_instrument_param"
                )
            } else {
                format!(
                    "track \"{track}\" (\"{name}\") is a General MIDI instrument. Change its program with set_instrument using a preset id like \"gm_000\" … \"gm_127\"; list_instruments_and_presets names every program"
                )
            })),
            Instrument::SoundFont { .. } => Err(invalid_args(format!(
                "track \"{track}\" (\"{name}\") plays a SoundFont preset. Change the preset with set_soundfont: {{\"track\":\"{track}\",\"bank\":0,\"preset\":0}}; list_soundfont_presets lists them"
            ))),
            Instrument::Plugin { .. } => Err(invalid_args(format!(
                "track \"{track}\" (\"{name}\") plays a plugin. Use set_plugin_param: {{\"id\":\"{track}\",\"param\":\"<param id>\",\"value\":0.5}}; get_plugin lists its params"
            ))),
            Instrument::Slicer { .. } => Err(invalid_args(format!(
                "track \"{track}\" (\"{name}\") is a slicer — it has no set_instrument_param params yet. Its slices are set with set_slice_markers: {{\"track\":\"{track}\",\"markers_sec\":[0.0, 0.5]}}"
            ))),
            Instrument::Resynth { .. } => Err(invalid_args(format!(
                "track \"{track}\" (\"{name}\") is a resynth instrument — use sculpt_resynth to edit its partials, brightness, decay_stretch, freeze_sec, or morph"
            ))),
        }
    }

    /// `set_slice_markers`: validates the track is a slicer and every
    /// marker is finite, ≥ 0, below the audio duration, strictly
    /// increasing as given (the caller sorts — commands never re-order
    /// silently), and within [`slicer_max_markers`], then swaps the
    /// `markers_sec` list inside ONE commit (one undo step). A
    /// same-markers set is a no-op: `changed:false`.
    fn set_slice_markers(
        &mut self,
        track: &str,
        markers_sec: &[f64],
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (tr, audio, current, root_key) = slicer_parts(&project, track)?;
        if markers_sec.is_empty() {
            return Err(invalid_args(format!(
                "markers_sec must hold at least one slice start — an empty list would leave zero slices. Example: {{\"track\":\"{track}\",\"markers_sec\":[0.0]}}"
            )));
        }
        let max = slicer_max_markers(root_key);
        if markers_sec.len() > max {
            return Err(invalid_args(format!(
                "markers_sec holds {} markers but this slicer takes at most {max} (slice i plays at root_key {root_key} + i, which must stay ≤ 127, capped at {SLICER_MAX_MARKERS} slices). Send fewer markers",
                markers_sec.len()
            )));
        }
        let file = slicer_audio_file(&project, track, audio)?;
        let dur = file.frames as f64 / f64::from(file.sample_rate);
        for (i, m) in markers_sec.iter().enumerate() {
            if !m.is_finite() || *m < 0.0 || *m >= dur {
                return Err(invalid_args(format!(
                    "markers_sec[{i}] must be a finite number ≥ 0 and below the audio duration {dur:.3}s (got {m}). Example: {{\"track\":\"{track}\",\"markers_sec\":[0.0]}}"
                )));
            }
        }
        if markers_sec.windows(2).any(|w| w[1] <= w[0]) {
            return Err(invalid_args(format!(
                "markers_sec must be strictly increasing — sort ascending and remove duplicates (got {markers_sec:?})"
            )));
        }
        if markers_sec == current {
            return Ok(DispatchOk {
                value: json!({ "track_id": track, "markers_sec": markers_sec, "slices": markers_sec.len() }),
                changed: false,
            });
        }
        let name = tr.name.clone();
        let tid = track.to_string();
        let markers: Vec<f64> = markers_sec.to_vec();
        let count = markers.len();
        self.commit(
            origin.clone(),
            &format!("Set {count} slice markers on \"{name}\""),
            move |root| {
                let im = instrument_map(root, &tid)?;
                // A fresh container keeps the swap to one op; the old
                // list stays in the oplog so undo restores it.
                let ml = im.insert_container("markers_sec", LoroList::new())?;
                for m in markers {
                    ml.push(m)?;
                }
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track, "markers_sec": markers_sec, "slices": count }),
            changed: true,
        })
    }

    /// `auto_slice`: resolves the track's slicer and its audio (the
    /// same [`slicer_parts`]/[`slicer_audio_file`] errors as
    /// `set_slice_markers`), computes the marker list per `method` —
    /// [`rdaw_analysis::onsets`] over the file's mono mixdown for
    /// `"transients"`, `i × duration / count` for `"grid"` — then
    /// hands it to [`set_slice_markers`](Self::set_slice_markers) so
    /// the write is the same one-commit, one-undo-step swap (with its
    /// `changed:false` no-op). The reply is `set_slice_markers`'s plus
    /// `"method"` and, for `"transients"`, `"truncated"`.
    fn auto_slice(
        &mut self,
        track: &str,
        method: AutoSliceMethod,
        sensitivity: Option<f64>,
        count: Option<u32>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (_tr, audio, _current, root_key) = slicer_parts(&project, track)?;
        let max = slicer_max_markers(root_key);
        let mut truncated = false;
        let markers: Vec<f64> = match method {
            AutoSliceMethod::Transients => {
                if count.is_some() {
                    return Err(invalid_args(format!(
                        "method \"transients\" takes no \"count\" — drop it (\"count\" is for method \"grid\"). Example: {{\"track\":\"{track}\",\"method\":\"transients\"}}"
                    )));
                }
                let sens = sensitivity.unwrap_or(0.5);
                if !sens.is_finite() || !(0.0..=1.0).contains(&sens) {
                    return Err(invalid_args(format!(
                        "sensitivity must be between 0 and 1 (got {sens})"
                    )));
                }
                let file = slicer_audio_file(&project, track, audio)?;
                let dur = file.frames as f64 / f64::from(file.sample_rate);
                let (mono, rate) = self.decode_audio_blob(file, audio)?;
                let mut times = rdaw_analysis::onsets(&mono, rate, sens as f32);
                // An onset is always inside the file, but a remote
                // doc's `frames` can disagree with the decoded length —
                // keep only markers set_slice_markers would accept.
                times.retain(|&t| t >= 0.0 && t < dur);
                times.sort_by(f64::total_cmp);
                times.dedup();
                if times.is_empty() {
                    return Err(invalid_args(format!(
                        "no transients detected in audio \"{audio}\" at sensitivity {sens} — raise it (try 0.8: {{\"track\":\"{track}\",\"method\":\"transients\",\"sensitivity\":0.8}}) or slice an even grid instead: {{\"track\":\"{track}\",\"method\":\"grid\",\"count\":16}}"
                    )));
                }
                truncated = times.len() > max;
                times.truncate(max);
                times
            }
            AutoSliceMethod::Grid => {
                if sensitivity.is_some() {
                    return Err(invalid_args(format!(
                        "method \"grid\" takes no \"sensitivity\" — drop it (\"sensitivity\" is for method \"transients\"). Example: {{\"track\":\"{track}\",\"method\":\"grid\",\"count\":16}}"
                    )));
                }
                let n = count.ok_or_else(|| {
                    invalid_args(format!(
                        "method \"grid\" needs \"count\" — how many equal slices, 1..={max} on this slicer (root_key {root_key} + i must stay ≤ 127). Example: {{\"track\":\"{track}\",\"method\":\"grid\",\"count\":16}}"
                    ))
                })? as usize;
                if n == 0 || n > max {
                    return Err(invalid_args(format!(
                        "count must be between 1 and {max} — this slicer takes at most {max} markers (slice i plays at root_key {root_key} + i, which must stay ≤ 127). Got {n}"
                    )));
                }
                let file = slicer_audio_file(&project, track, audio)?;
                let dur = file.frames as f64 / f64::from(file.sample_rate);
                let step = dur / n as f64;
                let mut markers: Vec<f64> = (0..n).map(|i| round_dec(i as f64 * step, 6)).collect();
                // Rounding to 1e-6 s can only collide or reach `dur` on
                // a degenerate file — keep the list valid for
                // set_slice_markers either way.
                markers.retain(|&m| m < dur);
                markers.dedup();
                markers
            }
        };
        let mut ok = self.set_slice_markers(track, &markers, origin)?;
        ok.value["method"] = json!(method);
        if method == AutoSliceMethod::Transients {
            ok.value["truncated"] = json!(truncated);
        }
        Ok(ok)
    }

    /// `slicer_to_kit`: resolves the track's slicer and its audio (the
    /// same [`slicer_parts`]/[`slicer_audio_file`] errors as
    /// `set_slice_markers`), then replaces the instrument with a kit —
    /// one one-shot pad per slice, slice i on key `root_key + i` with
    /// `sample` = the slicer's audio id and `start`/`end` = the
    /// slice's fraction of the file, and [`SLICER_EDGE_MS`] attack/
    /// release matching the slicer's edge fades so the kit renders
    /// identically. ONE commit, one undo step — undo restores the
    /// slicer exactly. Replies `{"track_id","pads":[{id,key}…],
    /// "instrument":{…}}` like `set_instrument`.
    fn slicer_to_kit(&mut self, track: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let (tr, audio, markers, root_key) = slicer_parts(&project, track)?;
        let file = slicer_audio_file(&project, track, audio)?;
        let dur = file.frames as f64 / f64::from(file.sample_rate);
        let name = tr.name.clone();
        let audio_id = audio.to_string();
        // (pad id, key, start, end) — the ids are generated outside
        // the commit, like set_instrument's pad ids. The fractions
        // are marker_sec/duration — compile maps them through
        // pad_params, the same code the slicer voice now uses, so a
        // converted slicer renders identically.
        let frac = |sec: f64| {
            if dur > 0.0 {
                (sec / dur).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let mut pads: Vec<(String, u8, f64, f64)> = Vec::with_capacity(markers.len());
        for (i, &m) in markers.iter().enumerate() {
            let Ok(key) = u8::try_from(usize::from(root_key) + i) else {
                break;
            };
            let end = if dur > 0.0 {
                markers.get(i + 1).map_or(1.0, |&n| frac(n))
            } else {
                1.0
            };
            pads.push((self.next_id(), key, frac(m), end));
        }
        let count = pads.len();
        let tid = track.to_string();
        let pad_rows: Vec<Value> = pads
            .iter()
            .map(|(id, key, ..)| json!({ "id": id, "key": key }))
            .collect();
        self.commit(
            origin.clone(),
            &format!("Convert slicer on \"{name}\" to a {count}-pad kit"),
            move |root| {
                let tm = track_map(root, &tid)?;
                // A fresh instrument map keeps the swap atomic; the
                // old slicer map stays in the oplog so one undo step
                // restores it — same shape as set_instrument.
                let im = tm.insert_container("instrument", LoroMap::new())?;
                im.insert("type", "sampler")?;
                let mode = im.insert_container("mode", LoroMap::new())?;
                mode.insert("type", "kit")?;
                let pads_list = mode.insert_container("pads", LoroList::new())?;
                for (id, key, start, end) in &pads {
                    let pm = pads_list.push_container(LoroMap::new())?;
                    pm.insert("id", id.clone())?;
                    pm.insert("key", i64::from(*key))?;
                    pm.insert("sample", audio_id.clone())?;
                    pm.insert("gain_db", 0.0_f64)?;
                    pm.insert("pan", 0.0_f64)?;
                    pm.insert("pitch", 0.0_f64)?;
                    pm.insert("start", *start)?;
                    pm.insert("end", *end)?;
                    pm.insert("attack_ms", SLICER_EDGE_MS)?;
                    pm.insert("decay_ms", 0.0_f64)?;
                    pm.insert("sustain", 1.0_f64)?;
                    pm.insert("release_ms", SLICER_EDGE_MS)?;
                    pm.insert("choke", 0_i64)?;
                    pm.insert("mode", PadMode::OneShot.as_str())?;
                }
                Ok(())
            },
        )?;
        let project = self.doc.materialize().project;
        let instrument = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .map(|t| match &t.kind {
                TrackKind::Instrument { instrument } => {
                    serde_json::to_value(instrument).unwrap_or(Value::Null)
                }
                TrackKind::Audio { .. } => Value::Null,
            })
            .unwrap_or(Value::Null);
        Ok(DispatchOk {
            value: json!({ "track_id": track, "pads": pad_rows, "instrument": instrument }),
            changed: true,
        })
    }

    /// `set_loop`: `{start,end}` writes `loop_region`, `{clear:true}`
    /// removes it. Committed under the `transport:` origin prefix so undo
    /// skips it.
    fn set_loop(
        &mut self,
        start: Option<u64>,
        end: Option<u64>,
        clear: Option<bool>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        match (clear == Some(true), start, end) {
            (true, None, None) => {
                self.doc
                    .commit_transport(origin.clone(), "Clear loop", |root| {
                        insert_forcing_op(root, K_LOOP_REGION, LoroValue::Null)
                    })?;
                Ok(DispatchOk {
                    value: json!({ "loop_region": null }),
                    changed: true,
                })
            }
            (false, Some(s), Some(e)) => {
                if e <= s || e > i64::MAX as u64 {
                    return Err(invalid_args(format!(
                        "end must be > start with both ≥ 0 (got start {s}, end {e}). One bar is 3840, one step is 240. Example: {{\"start\":0,\"end\":7680}}"
                    )));
                }
                self.doc.commit_transport(
                    origin.clone(),
                    &format!("Set loop to {s}–{e}"),
                    move |root| {
                        let region = LoroValue::Map(
                            vec![
                                ("start".to_string(), LoroValue::I64(s as i64)),
                                ("end".to_string(), LoroValue::I64(e as i64)),
                            ]
                            .into(),
                        );
                        insert_forcing_op(root, K_LOOP_REGION, region)
                    },
                )?;
                Ok(DispatchOk {
                    value: json!({ "loop_region": { "start": s, "end": e } }),
                    changed: true,
                })
            }
            _ => Err(invalid_args(
                "set_loop needs {\"start\":<ticks>,\"end\":<ticks>} or {\"clear\":true} (not both). Example: {\"start\":0,\"end\":7680}",
            )),
        }
    }

    /// `set_metronome`: writes the `metronome` doc field under the
    /// `transport:` origin prefix so undo skips it.
    fn set_metronome(&mut self, enabled: bool, origin: &Origin) -> Result<DispatchOk, CoreError> {
        self.doc.commit_transport(
            origin.clone(),
            if enabled {
                "Metronome on"
            } else {
                "Metronome off"
            },
            move |root| {
                let metro =
                    LoroValue::Map(vec![("enabled".to_string(), LoroValue::Bool(enabled))].into());
                insert_forcing_op(root, K_METRONOME, metro)
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "metronome": { "enabled": enabled } }),
            changed: true,
        })
    }

    /// `add_chat_message`: appends `{id, role, text, chips, origin,
    /// timestamp}` to the doc's `chat` list under the `chat:` origin
    /// prefix — saved and synced, but undo-excluded and hidden from
    /// `list_history`. Safe inside a `begin_tx` group: the message is
    /// not part of that undo step (the excluded origin is never
    /// recorded), and bypassing `Core::commit` keeps it out of the
    /// undo-label bookkeeping too.
    fn add_chat_message(
        &mut self,
        role: &str,
        text: &str,
        chips: Option<&[String]>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let role = match role {
            "user" => ChatRole::User,
            "assistant" => ChatRole::Assistant,
            other => {
                return Err(invalid_args(format!(
                    "role must be \"user\" or \"assistant\" (got \"{other}\"). Example: {{\"role\":\"user\",\"text\":\"make a beat\"}}"
                )))
            }
        };
        let text_len = text.chars().count();
        if text_len > CHAT_TEXT_MAX_CHARS {
            return Err(invalid_args(format!(
                "text must be at most {CHAT_TEXT_MAX_CHARS} characters (got {text_len})"
            )));
        }
        let chips = chips.unwrap_or(&[]);
        if chips.len() > CHAT_MAX_CHIPS {
            return Err(invalid_args(format!(
                "chips must have at most {CHAT_MAX_CHIPS} labels (got {})",
                chips.len()
            )));
        }
        for (i, chip) in chips.iter().enumerate() {
            let len = chip.chars().count();
            if len > CHAT_CHIP_MAX_CHARS {
                return Err(invalid_args(format!(
                    "chips[{i}] must be at most {CHAT_CHIP_MAX_CHARS} characters (got {len})"
                )));
            }
        }
        let id = self.next_id();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let msg_id = id.clone();
        let role_str = role.as_str();
        let text = text.to_string();
        let chip_values: Vec<LoroValue> = chips
            .iter()
            .map(|c| LoroValue::String(c.clone().into()))
            .collect();
        let origin_str = origin.to_string();
        self.doc
            .commit_chat(origin.clone(), "Chat message", move |root| {
                let chat = root.ensure_mergeable_list(K_CHAT)?;
                let m = chat.insert_container(chat.len(), LoroMap::new())?;
                m.insert("id", msg_id.as_str())?;
                m.insert("role", role_str)?;
                m.insert("text", text.as_str())?;
                m.insert("chips", LoroValue::List(chip_values.into()))?;
                m.insert("origin", origin_str.as_str())?;
                m.insert("timestamp", timestamp)?;
                Ok(())
            })?;
        Ok(DispatchOk {
            value: json!({ "id": id }),
            changed: true,
        })
    }

    /// `clear_chat`: deletes every chat message in one `commit_chat`
    /// (undo-excluded, hidden from `list_history`, like adding one).
    fn clear_chat(&mut self, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let mut removed = 0;
        self.doc.commit_chat(origin.clone(), "Clear chat", |root| {
            let chat = root.ensure_mergeable_list(K_CHAT)?;
            removed = chat.len();
            if removed > 0 {
                chat.delete(0, removed)?;
            }
            Ok(())
        })?;
        Ok(DispatchOk {
            value: json!({ "removed": removed }),
            changed: removed > 0,
        })
    }

    /// `set_audio_device`: stores the selected device id (null = system
    /// default) in runtime state. Validated against the injected device
    /// list; a non-null id while the list is empty is rejected (the
    /// caller has nothing valid to choose from — null still means the
    /// system default).
    fn set_audio_device(&mut self, id: Option<&str>) -> Result<DispatchOk, CoreError> {
        if let Some(id) = id {
            if id.trim().is_empty() {
                return Err(invalid_args(
                    "id must be a device id from list_audio_devices, or null for the system default",
                ));
            }
            if self.audio_devices.is_empty() {
                return Err(invalid_args(
                    "no audio output devices are available (the device list is empty); pass null for the system default",
                ));
            }
            if !self.audio_devices.iter().any(|d| d.id == id) {
                let valid = self
                    .audio_devices
                    .iter()
                    .map(|d| format!("{} (\"{}\")", d.id, d.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid_args(format!(
                    "unknown audio device \"{id}\". Valid devices: {valid}; pass null for the system default"
                )));
            }
        }
        self.audio_device = id.map(str::to_string);
        Ok(DispatchOk {
            value: json!({ "audio_device": id }),
            changed: false,
        })
    }

    /// `set_input_device`: stores the selected input device id (null =
    /// system default input) in runtime state — the input twin of
    /// [`Core::set_audio_device`]. Validated against the injected input
    /// list; a non-null id while the list is empty is rejected (null
    /// still means the system default input).
    fn set_input_device(&mut self, id: Option<&str>) -> Result<DispatchOk, CoreError> {
        if let Some(id) = id {
            if id.trim().is_empty() {
                return Err(invalid_args(
                    "id must be an input device id from list_audio_devices, or null for the system default",
                ));
            }
            if self.input_devices.is_empty() {
                return Err(invalid_args(
                    "no audio input devices are available (the device list is empty); pass null for the system default",
                ));
            }
            if !self.input_devices.iter().any(|d| d.id == id) {
                let valid = self
                    .input_devices
                    .iter()
                    .map(|d| format!("{} (\"{}\")", d.id, d.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid_args(format!(
                    "unknown audio input device \"{id}\". Valid input devices: {valid}; pass null for the system default"
                )));
            }
        }
        self.input_device = id.map(str::to_string);
        Ok(DispatchOk {
            value: json!({ "input_device": id }),
            changed: false,
        })
    }

    /// `set_audio_config`: validates the requested rate/frames against
    /// [`VALID_SAMPLE_RATES`]/[`VALID_BUFFER_SIZES`] (omitted fields
    /// keep their current value) and stores them. The host reopens
    /// the live output with them — the reply's `applied` stays false
    /// until it does (a document-only core, or the silent output, can
    /// only store the setting).
    fn set_audio_config(
        &mut self,
        sample_rate: Option<u32>,
        buffer_size: Option<u32>,
    ) -> Result<DispatchOk, CoreError> {
        if let Some(rate) = sample_rate {
            if !VALID_SAMPLE_RATES.contains(&rate) {
                return Err(invalid_args(format!(
                    "sample_rate must be one of {} (got {rate}) — the engine's output rate in Hz. Example: {{\"sample_rate\":48000}}",
                    VALID_SAMPLE_RATES
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        if let Some(frames) = buffer_size {
            if !VALID_BUFFER_SIZES.contains(&frames) {
                return Err(invalid_args(format!(
                    "buffer_size must be one of {} frames (got {frames}). Example: {{\"buffer_size\":256}}",
                    VALID_BUFFER_SIZES
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        // Both validated before either applies: an error changes nothing.
        if let Some(rate) = sample_rate {
            self.audio_sample_rate = rate;
        }
        if let Some(frames) = buffer_size {
            self.audio_buffer_size = frames;
        }
        Ok(DispatchOk {
            value: json!({
                "sample_rate": self.audio_sample_rate,
                "buffer_size": self.audio_buffer_size,
                "applied": false,
            }),
            changed: false,
        })
    }

    /// `set_latency_offset`: stores the input-latency compensation in
    /// runtime state. The host reads it when arming a recording and
    /// skips that much leading captured audio at write time, so the
    /// take lands on the tick it was played at. Validated 0.0–500.0 ms
    /// — beyond that the round trip is a hardware problem, not a
    /// compensation.
    fn set_latency_offset(&mut self, ms: f64) -> Result<DispatchOk, CoreError> {
        if !ms.is_finite() || !(0.0..=500.0).contains(&ms) {
            return Err(invalid_args(format!(
                "ms must be between 0.0 and 500.0 milliseconds (got {ms}) — the input-latency compensation recordings apply. Example: {{\"ms\":10.0}}"
            )));
        }
        self.latency_offset_ms = ms;
        Ok(DispatchOk {
            value: json!({ "latency_offset_ms": ms }),
            changed: false,
        })
    }

    /// The runtime input-latency compensation in ms — what the host
    /// applies when a recording lands. Read-only: set it through the
    /// `set_latency_offset`/`run_latency_calibration` commands.
    pub fn latency_offset_ms(&self) -> f64 {
        self.latency_offset_ms
    }

    /// `set_display_name`: stores the user's display name in runtime
    /// state — the host broadcasts it on this node's presence so peers
    /// can label edits "Sam" / "Sam's agent". Validated: trimmed,
    /// no control characters, at most [`MAX_DISPLAY_NAME_CHARS`]
    /// Unicode scalar values; an empty name clears the stored one.
    fn set_display_name(&mut self, name: &str) -> Result<DispatchOk, CoreError> {
        let trimmed = name.trim();
        if trimmed.chars().any(char::is_control) {
            return Err(invalid_args(
                "name must not contain control characters (newlines, tabs) — pass a single-line name. Example: {\"name\":\"Sam\"}",
            ));
        }
        let chars = trimmed.chars().count();
        if chars > MAX_DISPLAY_NAME_CHARS {
            return Err(invalid_args(format!(
                "name is {chars} characters; the limit is {MAX_DISPLAY_NAME_CHARS} — pass a shorter name. Example: {{\"name\":\"Sam\"}}"
            )));
        }
        self.display_name = (!trimmed.is_empty()).then(|| trimmed.to_string());
        Ok(DispatchOk {
            value: json!({ "display_name": self.display_name }),
            changed: false,
        })
    }

    /// The stored display name (`None` until `set_display_name` sets
    /// one) — runtime only, never in the doc; the host publishes it on
    /// this node's presence.
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    /// `add_library_folder`: the path must be an existing directory and
    /// is stored canonicalized, so adding the same folder twice is a
    /// no-op. Runtime state only — writes nothing to the doc.
    fn add_library_folder(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        if path.trim().is_empty() {
            return Err(invalid_args(
                "path must be an existing directory, e.g. {\"path\":\"/home/ada/samples\"}",
            ));
        }
        // canonicalize also proves the path exists and resolves ".." /
        // symlinks, so one folder can't be added under two spellings.
        let canon = fs::canonicalize(path).map_err(|_| {
            invalid_args(format!(
                "library folder \"{path}\" does not exist or is not readable. Pass an existing directory."
            ))
        })?;
        if !canon.is_dir() {
            return Err(invalid_args(format!(
                "library folder \"{path}\" is not a directory (resolves to \"{}\"). Pass a directory containing audio files.",
                canon.display()
            )));
        }
        let canon = canon.to_string_lossy().into_owned();
        if !self.library_folders.contains(&canon) {
            self.library_folders.push(canon);
        }
        Ok(DispatchOk {
            value: json!({ "folders": self.library_folders }),
            changed: false,
        })
    }

    /// `remove_library_folder`: matches by canonical path (falling back
    /// to the literal string so a deleted directory can still be
    /// removed); an unknown path errors and lists the current folders.
    /// Runtime state only — writes nothing to the doc.
    fn remove_library_folder(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        let canon = fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string());
        let before = self.library_folders.len();
        self.library_folders
            .retain(|f| *f != canon && f.as_str() != path);
        if self.library_folders.len() == before {
            let known = if self.library_folders.is_empty() {
                "(none)".to_string()
            } else {
                self.library_folders.join(", ")
            };
            return Err(invalid_args(format!(
                "unknown library folder \"{path}\". Current folders: {known}. Pass one of those paths."
            )));
        }
        Ok(DispatchOk {
            value: json!({ "folders": self.library_folders }),
            changed: false,
        })
    }

    /// `get_taste`: the active profile plus `(id, name)` of every
    /// stored profile. `stats.sound_centroids` is summarized to
    /// `{role: {"n": n}}` — the 512-float vectors would blow the
    /// agent's context. App data, not project data: the same answer
    /// regardless of the open project.
    fn get_taste(&self) -> Value {
        let mut active = serde_json::to_value(self.taste.active()).unwrap_or_else(|_| json!({}));
        if let Some(centroids) = active
            .pointer_mut("/stats/sound_centroids")
            .and_then(Value::as_object_mut)
        {
            for c in centroids.values_mut() {
                let n = c.get("n").and_then(Value::as_u64).unwrap_or(0);
                *c = json!({ "n": n });
            }
        }
        let profiles: Vec<Value> = self
            .taste
            .list()
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect();
        json!({ "active": active, "profiles": profiles })
    }

    /// `add_taste_note`: appends a trimmed 1–280 char note to the
    /// active profile (max [`TASTE_NOTES_MAX`] notes) and persists it
    /// via [`TasteStore::save_active`] when the store is file-backed.
    /// App state only — writes nothing to the doc.
    fn add_taste_note(&mut self, text: &str) -> Result<DispatchOk, CoreError> {
        let text = text.trim();
        let chars = text.chars().count();
        if !(1..=TASTE_NOTE_MAX_CHARS).contains(&chars) {
            return Err(invalid_args(format!(
                "text must be 1–{TASTE_NOTE_MAX_CHARS} characters after trimming (got {chars}). Example: {{\"text\":\"hats ~60% velocity\"}}"
            )));
        }
        let notes = &self.taste.active().notes;
        if notes.len() >= TASTE_NOTES_MAX {
            return Err(invalid_args(format!(
                "the active profile already has {TASTE_NOTES_MAX} notes (the max). Remove one first with remove_taste_note — valid indices: 0..{}",
                notes.len() - 1
            )));
        }
        self.taste.active_mut().notes.push(text.to_string());
        self.taste.save_active()?;
        Ok(DispatchOk {
            value: json!({ "index": self.taste.active().notes.len() - 1 }),
            changed: false,
        })
    }

    /// `edit_taste_note`: replaces the note at `index` with `text` in
    /// place — the same 1–280 char trimmed validation as
    /// [`Core::add_taste_note`] and the same out-of-range error as
    /// [`Core::remove_taste_note`], listing the valid indices and the
    /// notes. Persists via [`TasteStore::save_active`] when the store
    /// is file-backed. App state only — writes nothing to the doc.
    fn edit_taste_note(&mut self, index: u64, text: &str) -> Result<DispatchOk, CoreError> {
        let text = text.trim();
        let chars = text.chars().count();
        if !(1..=TASTE_NOTE_MAX_CHARS).contains(&chars) {
            return Err(invalid_args(format!(
                "text must be 1–{TASTE_NOTE_MAX_CHARS} characters after trimming (got {chars}). Example: {{\"index\":{index},\"text\":\"hats ~60% velocity\"}}"
            )));
        }
        let notes = &self.taste.active().notes;
        if index as usize >= notes.len() {
            let list = notes
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{i}: {n:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(format!(
                "note index {index} is out of range — the active profile has {} note(s). Valid indices: {}. Notes: {}",
                notes.len(),
                if notes.is_empty() {
                    "(none)".to_string()
                } else {
                    format!("0..{}", notes.len() - 1)
                },
                if notes.is_empty() { "(none)".to_string() } else { list },
            )));
        }
        self.taste.active_mut().notes[index as usize] = text.to_string();
        self.taste.save_active()?;
        Ok(DispatchOk {
            value: json!({ "index": index, "text": text }),
            changed: false,
        })
    }

    /// `remove_taste_note`: removes the note at `index` from the
    /// active profile; out-of-range errors list the valid indices and
    /// the notes. App state only — writes nothing to the doc.
    fn remove_taste_note(&mut self, index: u64) -> Result<DispatchOk, CoreError> {
        let notes = &self.taste.active().notes;
        if index as usize >= notes.len() {
            let list = notes
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{i}: {n:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(format!(
                "note index {index} is out of range — the active profile has {} note(s). Valid indices: {}. Notes: {}",
                notes.len(),
                if notes.is_empty() {
                    "(none)".to_string()
                } else {
                    format!("0..{}", notes.len() - 1)
                },
                if notes.is_empty() { "(none)".to_string() } else { list },
            )));
        }
        self.taste.active_mut().notes.remove(index as usize);
        self.taste.save_active()?;
        Ok(DispatchOk {
            value: json!({ "index": index, "count": self.taste.active().notes.len() }),
            changed: false,
        })
    }

    /// `set_active_taste`: makes `profile_id` the active profile;
    /// unknown ids error listing the valid ids and names.
    /// [`TasteStore::set_active`] persists `active.txt` for a
    /// file-backed store. App state only — writes nothing to the doc.
    fn set_active_taste(&mut self, profile_id: &str) -> Result<DispatchOk, CoreError> {
        let known = self.taste.list();
        if !known.iter().any(|(id, _)| id == profile_id) {
            let valid = known
                .iter()
                .map(|(id, name)| format!("\"{id}\" ({name})"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(format!(
                "unknown taste profile id \"{profile_id}\". Valid profiles: {valid}. Pass one of those ids — get them from get_taste → profiles[].id."
            )));
        }
        self.taste.set_active(profile_id)?;
        let name = self.taste.active().name.clone();
        Ok(DispatchOk {
            value: json!({ "profile_id": profile_id, "name": name }),
            changed: false,
        })
    }

    /// `export_taste`: writes [`taste::export_json`] of the ACTIVE
    /// profile to `path` (must end in `.taste`). The export carries
    /// only profile fields — paths and file names in the name/notes
    /// are redacted to `[file]`, id runs to `[id]`, and ids are
    /// random, never peer ids. App state only — writes nothing to
    /// the doc.
    fn export_taste(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        if !path.ends_with(".taste") {
            return Err(invalid_args(format!(
                "path must end in .taste (got \"{path}\"). Example: {{\"path\":\"/home/ada/my.taste\"}}"
            )));
        }
        // Words the export must never carry: the stem of every
        // imported audio file (project.audio names) and each library
        // folder's basename — filtered through stem_is_sensitive so
        // plain words like "samples" survive — plus this peer's own
        // Loro id in decimal and hex, verbatim at any length since a
        // short id would slip under the generic 16-char id rule.
        let project = self.doc.materialize().project;
        let mut known: Vec<String> = Vec::new();
        for audio in project.audio.values() {
            if let Some(stem) = Path::new(&audio.name).file_stem() {
                let stem = stem.to_string_lossy();
                if taste::stem_is_sensitive(&stem) {
                    known.push(stem.into_owned());
                }
            }
        }
        // SoundFont file names are file names too.
        for track in &project.tracks {
            if let TrackKind::Instrument {
                instrument: Instrument::SoundFont { name, .. },
            } = &track.kind
            {
                if let Some(stem) = Path::new(name).file_stem() {
                    let stem = stem.to_string_lossy();
                    if taste::stem_is_sensitive(&stem) {
                        known.push(stem.into_owned());
                    }
                }
            }
        }
        for folder in &self.library_folders {
            if let Some(base) = Path::new(folder).file_name() {
                let base = base.to_string_lossy();
                if taste::stem_is_sensitive(&base) {
                    known.push(base.into_owned());
                }
            }
        }
        known.push(self.peer_id().to_string());
        known.push(format!("{:x}", self.peer_id()));
        let active = self.taste.active();
        fs::write(path, taste::export_json(active, &known)).map_err(|e| {
            CoreError::new("io", format!("cannot write taste file \"{path}\": {e}"))
        })?;
        Ok(DispatchOk {
            value: json!({ "path": path, "profile_id": active.id }),
            changed: false,
        })
    }

    /// `import_taste`: reads `path`, [`taste::parse_profile`]
    /// (untrusted — never panics, sanitizes), and inserts the profile
    /// without activating it. App state only — writes nothing to the
    /// doc.
    fn import_taste(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        match fs::metadata(path) {
            Ok(m) if m.len() > taste::TASTE_FILE_MAX_BYTES => {
                return Err(invalid_args(format!(
                    ".taste file \"{path}\" is {} bytes; the limit is {} bytes (1 MiB). Pass a .taste file written by export_taste.",
                    m.len(),
                    taste::TASTE_FILE_MAX_BYTES
                )));
            }
            Ok(_) => {}
            Err(e) => {
                return Err(invalid_args(format!(
                    "cannot read .taste file \"{path}\": {e}. Pass the path of an existing .taste file written by export_taste."
                )));
            }
        }
        let json = fs::read_to_string(path).map_err(|e| {
            invalid_args(format!(
                "cannot read .taste file \"{path}\": {e}. Pass the path of an existing .taste file written by export_taste."
            ))
        })?;
        let profile = taste::parse_profile(&json)?;
        let name = profile.name.clone();
        let profile_id = self.taste.insert(profile)?;
        Ok(DispatchOk {
            value: json!({ "profile_id": profile_id, "name": name }),
            changed: false,
        })
    }

    /// `preview_sample`: validate only — what to play resolves through
    /// [`Core::preview_source`] and the host decodes and queues it on
    /// the engine's preview voice. No doc write, never undoable; a
    /// document-only host (no engine) still returns OK.
    fn preview_sample(
        &mut self,
        sample: Option<&str>,
        path: Option<&str>,
        gain_db: Option<f64>,
    ) -> Result<DispatchOk, CoreError> {
        check_pad_range("gain_db", gain_db, PAD_GAIN_MIN_DB, PAD_GAIN_MAX_DB)?;
        let (_, name) = self.resolve_preview(sample, path)?;
        Ok(DispatchOk {
            value: json!({ "previewing": name }),
            changed: false,
        })
    }

    /// `audition_note`: validate only — the resolved target is handed
    /// to the host via [`Core::audition_target`] and the engine's
    /// preview voice plays it. No doc write, never undoable.
    fn audition_note(
        &mut self,
        track: &str,
        key: u8,
        velocity: Option<f64>,
    ) -> Result<DispatchOk, CoreError> {
        if key > 127 {
            return Err(invalid_args(format!(
                "key must be a MIDI note 0–127 (got {key}). Example: {{\"key\":38}}"
            )));
        }
        check_pad_range("velocity", velocity, 0.0, 1.0)?;
        self.audition_target(track, key)?;
        Ok(DispatchOk {
            value: json!({ "auditioning": key }),
            changed: false,
        })
    }

    /// What a `preview_sample` call's `sample`/`path` resolves to —
    /// the same validation `dispatch` applies. Hosts call this after a
    /// successful `preview_sample` dispatch to learn what to decode
    /// and queue on the engine's preview voice (decoding happens on
    /// their thread, never in core).
    pub fn preview_source(
        &self,
        sample: Option<&str>,
        path: Option<&str>,
    ) -> Result<PreviewSource, CoreError> {
        self.resolve_preview(sample, path).map(|(s, _)| s)
    }

    /// What `audition_note {track, key}` resolves to — the same
    /// validation `dispatch` applies. A kit track yields the pad
    /// mapped to `key`; a synth, melodic-sampler or slicer track
    /// yields its cloned [`Instrument`] for the host to render one
    /// note through. Errors: an unknown id lists the instrument
    /// track ids, an audio track does the same, an unmapped kit key
    /// lists the kit's keys, and a melodic sampler whose `sample`
    /// cannot play today explains how to pick one.
    pub fn audition_target(&self, track: &str, key: u8) -> Result<AuditionTarget, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| audition_track_err(&project, track))?;
        let TrackKind::Instrument { instrument } = &tr.kind else {
            return Err(not_instrument_track_err(&project, tr));
        };
        match instrument {
            Instrument::Sampler {
                mode: SamplerMode::Kit { pads },
            } => pads
                .iter()
                .find(|p| p.key == key)
                .cloned()
                .map(AuditionTarget::Pad)
                .ok_or_else(|| unmapped_key_err(track, pads, key)),
            Instrument::Sampler {
                mode: SamplerMode::Melodic { sample, .. },
            } => {
                // Playback resolves `kit:` refs only today (compile
                // skips anything else), so the audition does too —
                // an AudioId or a stale name is "no sample loaded".
                let playable = sample
                    .strip_prefix("kit:")
                    .is_some_and(|n| STARTER_KIT.iter().any(|(_, k, _)| *k == n));
                if playable {
                    Ok(AuditionTarget::Instrument(instrument.clone()))
                } else {
                    Err(melodic_no_sample_err(tr, sample))
                }
            }
            _ => Ok(AuditionTarget::Instrument(instrument.clone())),
        }
    }

    /// The pad `audition_note {track, key}` resolves to: the kit pad
    /// mapped to `key`, cloned for the host to build the engine's
    /// preview voice with exactly the params playback would use.
    /// Errors match `dispatch`'s: an unknown track lists the kit
    /// track ids, an unmapped key lists the kit's keys.
    pub fn audition_pad(&self, track: &str, key: u8) -> Result<Pad, CoreError> {
        let project = self.doc.materialize().project;
        let pads = kit_track_pads(&project, track)?;
        pads.iter()
            .find(|p| p.key == key)
            .cloned()
            .ok_or_else(|| unmapped_key_err(track, pads, key))
    }

    /// Resolve `preview_sample`'s target to a [`PreviewSource`] plus
    /// the display name `{"previewing":...}` reports. Exactly one of
    /// `sample`/`path` is required; `sample` must be a starter-kit
    /// ref, `path` a `.wav` under a library folder.
    fn resolve_preview(
        &self,
        sample: Option<&str>,
        path: Option<&str>,
    ) -> Result<(PreviewSource, String), CoreError> {
        match (sample, path) {
            (Some(_), Some(_)) => Err(invalid_args(
                "preview_sample takes exactly one of `sample` or `path`, not both. Use `sample` for a \"kit:<name>\" ref or `path` for a file from a search_samples folder hit",
            )),
            (None, None) => Err(invalid_args(
                "preview_sample needs one of `sample` (a \"kit:<name>\" ref like \"kit:snare\") or `path` (an absolute .wav path from a search_samples folder hit)",
            )),
            (Some(sample), None) => {
                check_pad_sample(sample)?;
                let name = sample.strip_prefix("kit:").unwrap_or(sample);
                Ok((PreviewSource::Kit(name.to_string()), name.to_string()))
            }
            (None, Some(path)) => {
                let (canon, name) = self.resolve_preview_path(path)?;
                Ok((PreviewSource::Wav(canon), name))
            }
        }
    }

    /// Canonicalize `path` and require it under a library folder — the
    /// only local paths preview/browse may read. Errors list the folders.
    fn library_path(&self, path: &str, verb: &str) -> Result<PathBuf, CoreError> {
        let folders = if self.library_folders.is_empty() {
            "(none — add one with add_library_folder)".to_string()
        } else {
            self.library_folders.join(", ")
        };
        let canon = fs::canonicalize(path).map_err(|_| {
            invalid_args(format!(
                "cannot {verb} \"{path}\": not an existing path. Paths must be under a library folder: {folders}"
            ))
        })?;
        if !self
            .library_folders
            .iter()
            .any(|f| canon.starts_with(Path::new(f)))
        {
            return Err(invalid_args(format!(
                "cannot {verb} \"{path}\": \"{}\" is not under a library folder — arbitrary paths are never read. Use a path under: {folders} (from list_library_dir or search_samples folder hits)",
                canon.display()
            )));
        }
        Ok(canon)
    }

    /// `list_library_dir`: subfolders then .wav/.mp3 files of one
    /// directory under a library folder, capped at
    /// [`LIBRARY_DIR_MAX`] entries.
    fn list_library_dir(&self, path: &str) -> Result<Value, CoreError> {
        let canon = self.library_path(path, "list")?;
        let rd = fs::read_dir(&canon).map_err(|_| {
            invalid_args(format!(
                "cannot list \"{path}\": not a readable directory. Pass a folder from list_library_folders or a \"dir\" entry's path"
            ))
        })?;
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let p = entry.path().to_string_lossy().into_owned();
            if ft.is_dir() {
                dirs.push((name, p));
            } else if ft.is_file() {
                let ext = Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                match ext.as_deref() {
                    Some("wav" | "mp3") => files.push((name, p, "file")),
                    Some("mid" | "midi") => files.push((name, p, "midi")),
                    Some("sf2") => files.push((name, p, "soundfont")),
                    _ => {}
                }
            }
        }
        dirs.sort_by_key(|d: &(String, String)| d.0.to_lowercase());
        files.sort_by_key(|f: &(String, String, &str)| f.0.to_lowercase());
        let total = dirs.len() + files.len();
        let entries: Vec<Value> = dirs
            .into_iter()
            .map(|(n, p)| (n, p, "dir"))
            .chain(files)
            .take(LIBRARY_DIR_MAX)
            .map(|(name, path, kind)| json!({ "name": name, "path": path, "kind": kind }))
            .collect();
        let mut v = json!({ "path": canon.to_string_lossy(), "entries": entries });
        if total > LIBRARY_DIR_MAX {
            v["truncated"] = json!(true);
        }
        Ok(v)
    }

    /// `read_midi_file`: a .mid/.midi file under a library folder as
    /// notes in project ticks ([`crate::midi_file`]). Read-only.
    fn read_midi_file(&self, path: &str, part: Option<u64>) -> Result<Value, CoreError> {
        let canon = self.library_path(path, "read")?;
        let is_midi = canon
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        let size = fs::metadata(&canon).map(|m| m.len()).unwrap_or(0);
        if !canon.is_file() || !is_midi {
            return Err(invalid_args(format!(
                "cannot read \"{path}\": not a .mid/.midi file. Pass a \"midi\" entry's path from list_library_dir"
            )));
        }
        if size > crate::midi_file::MIDI_FILE_MAX_BYTES {
            return Err(invalid_args(format!(
                "cannot read \"{path}\": {size} bytes is over the 8 MiB MIDI file limit"
            )));
        }
        let bytes =
            fs::read(&canon).map_err(|e| invalid_args(format!("cannot read \"{path}\": {e}")))?;
        let part = part.map(|p| usize::try_from(p).unwrap_or(usize::MAX));
        let mut v = crate::midi_file::read_smf(&bytes, part)
            .map_err(|why| invalid_args(format!("cannot read \"{path}\": {why}")))?;
        v["path"] = json!(canon.to_string_lossy());
        Ok(v)
    }

    /// Resolve `path` to a canonical `.wav` file under a library
    /// folder plus its file stem — the only files a preview may read.
    /// Every failure lists the library folders so the caller can fix
    /// the call without guessing.
    fn resolve_preview_path(&self, path: &str) -> Result<(PathBuf, String), CoreError> {
        let folders = if self.library_folders.is_empty() {
            "(none — add one with add_library_folder)".to_string()
        } else {
            self.library_folders.join(", ")
        };
        let canon = self.library_path(path, "preview")?;
        if !canon.is_file() {
            return Err(invalid_args(format!(
                "cannot preview \"{path}\": \"{}\" is not a file. Pass a file path from a search_samples folder hit under: {folders}",
                canon.display()
            )));
        }
        let is_wav = canon
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        if !is_wav {
            return Err(invalid_args(format!(
                "preview supports .wav until the M7 decoder; use a kit sample or a .wav (got \"{path}\")"
            )));
        }
        let name = canon
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok((canon, name))
    }

    /// `search_samples` in `"name"` mode: scores the starter kit plus
    /// every audio file under the library folders against the query
    /// tokens and returns the best `limit` hits.
    fn search_samples(
        &self,
        query: &str,
        mode: Option<&str>,
        kind: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Value, CoreError> {
        let query_tokens = name_tokens(query);
        if query_tokens.is_empty() {
            return Err(invalid_args(
                "query is empty: pass a word to match against sample names, e.g. {\"query\":\"kick\"}",
            ));
        }
        match mode.unwrap_or("name") {
            "name" => {}
            "vibe" | "both" => {
                return Err(invalid_args(
                    "vibe search is served by the host (the app or rdaw-headless), which holds the CLAP text encoder and the folder indexes — this document core only answers mode \"name\". On a host it needs the local CLAP model: download_model {\"name\":\"clap\"} (watch progress with ml_status), or use mode \"name\"",
                ));
            }
            other => {
                return Err(invalid_args(format!(
                    "unknown mode \"{other}\". Valid modes: \"name\" (default), \"vibe\", \"both\" — vibe/both are served by the host and need the local CLAP model (download_model {{\"name\":\"clap\"}}); use mode \"name\""
                )));
            }
        }
        if let Some(k) = kind {
            if !SAMPLE_KINDS.contains(&k) {
                return Err(invalid_args(format!(
                    "unknown kind \"{k}\". Valid kinds: {} — omit kind to search all",
                    SAMPLE_KINDS.join(", ")
                )));
            }
        }
        let limit = limit.unwrap_or(SEARCH_DEFAULT_LIMIT);
        if !(1..=SEARCH_MAX_LIMIT).contains(&limit) {
            return Err(invalid_args(format!(
                "limit must be 1–{SEARCH_MAX_LIMIT} (got {limit}); omit it for the default {SEARCH_DEFAULT_LIMIT}"
            )));
        }

        let mut hits: Vec<SampleHit> = Vec::new();
        for (_, name, _) in STARTER_KIT {
            let Some(score) = name_score(&query_tokens, name) else {
                continue;
            };
            let k = sample_kind(name);
            if kind.is_some_and(|f| f != k) {
                continue;
            }
            hits.push(SampleHit {
                value: json!({
                    "name": name,
                    "source": "kit",
                    "kind": k,
                    "sample": format!("kit:{name}"),
                }),
                score,
                source_rank: 0,
                name: (*name).to_string(),
            });
        }
        for (stem, path) in self.folder_audio_files() {
            let Some(score) = name_score(&query_tokens, &stem) else {
                continue;
            };
            let k = sample_kind(&stem);
            if kind.is_some_and(|f| f != k) {
                continue;
            }
            hits.push(SampleHit {
                value: json!({
                    "name": stem,
                    "source": "folder",
                    "kind": k,
                    "path": path,
                }),
                score,
                source_rank: 1,
                name: stem.clone(),
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(a.source_rank.cmp(&b.source_rank))
                .then(a.name.len().cmp(&b.name.len()))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let total = hits.len();
        let results: Vec<Value> = hits
            .into_iter()
            .take(limit as usize)
            .map(|h| h.value)
            .collect();
        Ok(json!({ "results": results, "total": total }))
    }

    /// Every audio file (stem, absolute path) under the library
    /// folders, deduplicated by path.
    // shortcut: recursive walk with std::fs only — no walker
    // dependency. Symlinked dirs are never followed and the walk caps
    // at depth 8 / 20 000 files per search so a huge or cyclic folder
    // can't stall a query. Re-walked on every search; fine until
    // folders are big enough to need an index.
    fn folder_audio_files(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut seen = HashSet::new();
        let mut stack: Vec<(PathBuf, usize)> = self
            .library_folders
            .iter()
            .map(|f| (PathBuf::from(f), 0))
            .collect();
        while let Some((dir, depth)) = stack.pop() {
            if out.len() >= SEARCH_MAX_FILES {
                break;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if out.len() >= SEARCH_MAX_FILES {
                    break;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if ft.is_dir() {
                    if depth < SEARCH_MAX_DEPTH {
                        stack.push((path, depth + 1));
                    }
                } else if ft.is_file() && is_audio_file(&path) && seen.insert(path.clone()) {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    out.push((stem, path.to_string_lossy().into_owned()));
                }
            }
        }
        out
    }

    /// `get_context`: the project snapshot every agent turn injects.
    /// Chat is never part of it (`get_chat` serves that); `view` is the
    /// runtime view state `show`/`select` set. `full: false` caps the
    /// serialized size via [`cap_context`].
    fn context(&self, full: bool) -> Value {
        let Materialized { project, warnings } = self.doc.materialize();
        // While a `preview_moment` is active the context's project is
        // the moment's snapshot — the same one the engine compiles —
        // in place of the live one; everything else below (branch,
        // view, can_undo, conflicts, warnings, `previewing`) stays
        // live runtime state.
        let project = self.view_project(&project);
        // Chat can be megabytes — it is served by get_chat, never
        // injected per turn.
        let mut project = serde_json::to_value(project).expect("project serializes");
        if let Value::Object(map) = &mut project {
            let _ = map.remove("chat");
            // Each audio file reports its duration in seconds too —
            // derived at read time, not stored in the doc.
            if let Some(Value::Object(audio)) = map.get_mut("audio") {
                for a in audio.values_mut() {
                    if let (Some(f), Some(sr)) = (a["frames"].as_f64(), a["sample_rate"].as_f64()) {
                        if sr > 0.0 {
                            a["seconds"] = json!(((f / sr) * 1000.0).round() / 1000.0);
                        }
                    }
                }
            }
            // Each audio clip reports its active take's audio id and
            // source offset as flat fields — what playback and callers
            // look up — while the full take list stays on `takes`.
            if let Some(Value::Array(tracks)) = map.get_mut("tracks") {
                for t in tracks {
                    if let Some(Value::Array(clips)) = t.get_mut("clips") {
                        for c in clips {
                            if c["type"].as_str() != Some("audio_clip") {
                                continue;
                            }
                            let (audio, off) = c["active"]
                                .as_u64()
                                .and_then(|i| c["takes"].get(i as usize))
                                .or_else(|| c["takes"].get(0))
                                .map(|t| {
                                    (
                                        t["audio"].as_str().map(str::to_string),
                                        t["src_offset_sec"].as_f64(),
                                    )
                                })
                                .unwrap_or((None, None));
                            if let Some(a) = audio {
                                c["audio"] = json!(a);
                            }
                            if let Some(o) = off {
                                c["src_offset_sec"] = json!(o);
                            }
                        }
                    }
                }
            }
        }
        let mut warnings = warnings;
        warnings.extend(self.load_warnings.iter().cloned());
        let current = &self.current_branch;
        let mut value = json!({
            "project": project,
            "previewing": self.preview.as_ref().map(|(id, _)| id.as_str()),
            "branch": {
                "id": current,
                "name": self.branches.get(current).map(|b| b.name.as_str()),
            },
            "view": self.view,
            "can_undo": self.undo.can_undo(),
            "can_redo": self.undo.can_redo(),
            "project_path": self.project_dir.as_ref().map(|p| p.display().to_string()),
            "open_tx_label": self.open_tx.as_ref().map(|tx| tx.label.as_str()),
            // Kind of the origin that opened the tx ("user"/"agent",
            // never a peer id) — null when no tx is open.
            "open_tx_owner": self.open_tx.as_ref().map(OpenTx::owner_kind),
            // Open merge conflicts — runtime state from the last
            // merge_branch; `[]` when none. `resolve_conflict` consumes them.
            "conflicts": self.conflicts.iter().map(Conflict::to_json).collect::<Vec<_>>(),
            "warnings": warnings,
        });
        if !full {
            cap_context(&mut value);
        }
        value
    }

    /// `show`: sets the focused view (and optionally its target/range)
    /// on [`Core::view`] — runtime state only: no doc write, so it is
    /// never undoable, never in history, and safe inside a `begin_tx`
    /// group. An omitted `target`/`range` keeps the current value; an
    /// explicit `null` clears it.
    fn show(
        &mut self,
        view: &str,
        target: Option<Option<String>>,
        range: Option<Option<TickRange>>,
    ) -> Result<DispatchOk, CoreError> {
        if !VIEW_NAMES.contains(&view) {
            return Err(invalid_args(format!(
                "unknown view \"{view}\". Valid views: {}. Example: {{\"view\":\"steps\",\"target\":\"<pattern_id>\"}}",
                VIEW_NAMES.join(", ")
            )));
        }
        let project = self.doc.materialize().project;
        let target = match target {
            None => self.view.target.clone(),
            Some(None) => None,
            Some(Some(t)) => {
                if project.patterns.contains_key(&t) || project.tracks.iter().any(|x| x.id == t) {
                    Some(t)
                } else {
                    return Err(unknown_view_target_err(&project, &t));
                }
            }
        };
        let range = match range {
            None => self.view.range,
            Some(None) => None,
            Some(Some(r)) => {
                if r.end <= r.start {
                    return Err(invalid_args(format!(
                        "range.end must be > range.start (got start {}, end {}). One bar is 3840, one step is 240. Example: {{\"view\":\"{view}\",\"range\":{{\"start\":0,\"end\":3840}}}}",
                        r.start, r.end
                    )));
                }
                Some(r)
            }
        };
        self.view.view = view.to_string();
        self.view.target = target;
        self.view.range = range;
        Ok(DispatchOk {
            value: json!({ "view": self.view }),
            changed: true,
        })
    }

    /// `select`: replaces the selection on [`Core::view`] — runtime
    /// state only (same guarantees as `show`). Every entity id must
    /// exist as a track, pattern, slot or note; the error names the
    /// unknown ids. `[]` clears.
    fn select(&mut self, entities: &[String]) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        let note_ids: HashSet<&str> = project
            .patterns
            .values()
            .flat_map(|p| p.notes.iter().map(|n| n.id.as_str()))
            .collect();
        let unknown: Vec<&str> = entities
            .iter()
            .map(String::as_str)
            .filter(|id| {
                !project.tracks.iter().any(|t| t.id == *id)
                    && !project.patterns.contains_key(*id)
                    && !project.slots.contains_key(*id)
                    && !note_ids.contains(*id)
            })
            .collect();
        if !unknown.is_empty() {
            return Err(invalid_args(format!(
                "unknown entity ids {unknown:?}. Valid ids: track ids (get_context → project.tracks[].id), pattern ids (keys of project.patterns), slot ids (keys of project.slots) and note ids (get_pattern → notes[].id). Pass an empty entities list to clear the selection"
            )));
        }
        self.view.selection = entities.to_vec();
        Ok(DispatchOk {
            value: json!({ "view": self.view }),
            changed: true,
        })
    }

    /// `list_instruments_and_presets`: the [`INSTRUMENT_PRESETS`] table
    /// grouped by kind — `add_track`'s `instrument_preset` takes a
    /// preset `id` from here. New instrument kinds land as new rows in
    /// the table; the grouping builds itself.
    fn list_instruments_and_presets(&self) -> Value {
        let mut kinds: Vec<&str> = Vec::new();
        let mut presets: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for p in INSTRUMENT_PRESETS {
            if !kinds.contains(&p.kind) {
                kinds.push(p.kind);
            }
            let mut row = json!({
                "id": p.id,
                "name": p.name,
            });
            // Only kit presets have pads.
            if let PresetBody::Kit(rows) = p.body {
                row["pads"] = json!(rows.len());
            }
            presets.entry(p.kind).or_default().push(row);
        }
        kinds.push("gm");
        for program in 0u8..128 {
            presets.entry("gm").or_default().push(json!({
                "id": gm_program_preset_id(program),
                "name": GM_PROGRAM_NAMES[program as usize],
                "program": program,
                "gm": true,
            }));
        }
        kinds.push("gm_percussion");
        presets.entry("gm_percussion").or_default().push(json!({
            "id": GM_PERCUSSION_PRESET_ID,
            "name": "GM Standard Percussion",
            "percussion": true,
            "keys": GM_PERCUSSION.iter().map(|(key, name)| json!({"key": key, "name": name})).collect::<Vec<_>>(),
        }));
        let instruments: Vec<Value> = kinds
            .into_iter()
            .map(|kind| json!({ "kind": kind, "presets": presets[kind] }))
            .collect();
        json!({ "instruments": instruments })
    }

    /// `list_param_descriptors`: kit tracks get one descriptor per
    /// `update_pad` field (built by [`pad_param_descriptors`] from the
    /// same model constants `check_pad_args` validates with), synth
    /// tracks the whole [`SYNTH_PARAMS`] registry, melodic-sampler
    /// tracks `sample` + `root`. An unknown track lists the valid track
    /// ids; a given but unknown pad lists the kit's pads; `pad` on a
    /// non-kit track errors — pads only exist on kits.
    fn list_param_descriptors(&self, track: &str, pad: Option<&str>) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .ok_or_else(|| unknown_track_err(&project, track))?;
        let TrackKind::Instrument { instrument } = &tr.kind else {
            return Err(not_instrument_track_err(&project, tr));
        };
        let params = match instrument {
            Instrument::Sampler {
                mode: SamplerMode::Kit { pads },
            } => {
                if let Some(pad) = pad {
                    if !pads.iter().any(|p| p.id == pad) {
                        return Err(unknown_pad_err(track, pads, pad));
                    }
                }
                pad_param_descriptors()
            }
            Instrument::Synth { params } => {
                reject_pad_arg(tr, instrument, pad)?;
                synth_param_descriptors(params)
            }
            Instrument::Sampler {
                mode: SamplerMode::Melodic { .. },
            } => {
                reject_pad_arg(tr, instrument, pad)?;
                melodic_param_descriptors()
            }
            Instrument::Gm { .. } | Instrument::SoundFont { .. } => {
                reject_pad_arg(tr, instrument, pad)?;
                json!([])
            }
            Instrument::Plugin { .. } => {
                reject_pad_arg(tr, instrument, pad)?;
                // The host knows plugin params: `get_plugin`.
                json!([])
            }
            Instrument::Slicer { .. } => {
                reject_pad_arg(tr, instrument, pad)?;
                // No registered params yet — the model field is a
                // placeholder for gain/envelope params; slices are
                // set with `set_slice_markers`.
                json!([])
            }
            Instrument::Resynth { .. } => {
                reject_pad_arg(tr, instrument, pad)?;
                json!([])
            }
        };
        Ok(json!({ "params": params }))
    }

    /// `audio_peaks`: the whole file's mono-mixdown waveform as
    /// `buckets` `[min, max]` pairs, values clamped to −1..=1 (an MP3
    /// decoder can overshoot) and rounded to 4 decimals. The blob is
    /// decoded once into a fixed [`PEAKS_MAX_BUCKETS`]-bucket table
    /// cached per content hash; smaller `buckets` values merge
    /// adjacent table entries.
    fn audio_peaks(&self, audio: &str, buckets: u32) -> Result<Value, CoreError> {
        if buckets == 0 || buckets as usize > PEAKS_MAX_BUCKETS {
            return Err(invalid_args(format!(
                "buckets must be between 1 and {PEAKS_MAX_BUCKETS} (got {buckets}). Example: {{\"audio\":\"<audio id>\",\"buckets\":512}}"
            )));
        }
        let project = self.doc.materialize().project;
        let file = project
            .audio
            .get(audio)
            .ok_or_else(|| unknown_audio_err(&project, audio))?;
        let path = self.media_dir.join(&file.hash);
        if !path.is_file() {
            // The doc can name audio whose blob sync has not fetched:
            // the caller retries, it cannot fix the id.
            return Err(CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{audio}\" (\"{}\") has not synced to this machine yet — its blob is still being fetched. Retry once sync finishes",
                    file.name
                ),
            ));
        }
        let cached = self.peaks_cache.borrow().get(&file.hash).cloned();
        let table = match cached {
            Some(t) => t,
            None => {
                let (_, channels, interleaved) = media::decode(&path).map_err(|e| {
                    CoreError::new(
                        "audio_decode",
                        format!("cannot decode audio \"{audio}\": {e}"),
                    )
                })?;
                let mono = mixdown_channels(&interleaved, usize::from(channels.max(1)));
                let table = peak_table(&mono);
                self.peaks_cache
                    .borrow_mut()
                    .insert(file.hash.clone(), table.clone());
                table
            }
        };
        let n = buckets as usize;
        let peaks: Vec<Value> = (0..n)
            .map(|i| {
                let lo = i * PEAKS_MAX_BUCKETS / n;
                let hi = (i + 1) * PEAKS_MAX_BUCKETS / n;
                let (mut mn, mut mx) = (f32::INFINITY, f32::NEG_INFINITY);
                for &(a, b) in &table[lo..hi] {
                    mn = mn.min(a);
                    mx = mx.max(b);
                }
                json!([round4(mn), round4(mx)])
            })
            .collect();
        Ok(json!({
            "audio": audio,
            "buckets": buckets,
            "peaks": peaks,
        }))
    }

    /// The whole blob behind `file` decoded and mixed down to mono —
    /// the shared audio-id decode of `analyze_audio` and `auto_slice`
    /// (`"transients"`). `audio_not_synced` while the blob is still
    /// being fetched (retry, the caller cannot fix the id),
    /// `audio_decode` when it cannot be read; `source` names the
    /// audio id in both errors.
    fn decode_audio_blob(
        &self,
        file: &AudioFile,
        source: &str,
    ) -> Result<(Vec<f32>, u32), CoreError> {
        let path = self.media_dir.join(&file.hash);
        if !path.is_file() {
            return Err(CoreError::new(
                "audio_not_synced",
                format!(
                    "audio \"{source}\" (\"{}\") has not synced to this machine yet — its blob is still being fetched. Retry once sync finishes",
                    file.name
                ),
            ));
        }
        let (rate, channels, interleaved) = media::decode(&path).map_err(|e| {
            CoreError::new(
                "audio_decode",
                format!("cannot decode audio \"{source}\": {e}"),
            )
        })?;
        Ok((
            mixdown_channels(&interleaved, usize::from(channels.max(1))),
            rate,
        ))
    }

    /// `analyze_audio`: decode the source — an audio id's whole blob
    /// (same `audio_not_synced`/`audio_decode` contract as
    /// `audio_peaks`) or an audio clip's played region of its active
    /// take via [`decode_played_region`](Self::decode_played_region)
    /// with the clip's `gain_db` applied — then run
    /// [`analyze_features`] over it (or over the `range` slice of it).
    fn analyze_audio(
        &self,
        source: &str,
        range: Option<SecRange>,
        features: &[String],
        opts: AnalyzeOpts,
    ) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        let (mono, rate, _) = self.decode_source(&project, source, "analyze_audio")?;
        let (lo, hi) = match range {
            Some(r) => sec_range_bounds(mono.len(), rate, r)?,
            None => (0, mono.len()),
        };
        let mut out = analyze_features(&mono[lo..hi], rate, features, opts)?;
        out["source"] = json!(source);
        out["sample_rate"] = json!(rate);
        Ok(out)
    }

    /// An `analyze_audio`-style source → mono samples, their rate and
    /// the timeline tick where sample 0 plays: an audio id's decoded
    /// blob (tick: [`audio_sec_to_tick`] of second 0) or an audio
    /// clip's played region of its active take with `gain_db`
    /// applied (tick: the clip's start). `cmd` names the caller in
    /// errors, which list the valid sources.
    fn decode_source(
        &self,
        project: &Project,
        source: &str,
        cmd: &str,
    ) -> Result<(Vec<f32>, u32, u64), CoreError> {
        if let Some(file) = project.audio.get(source) {
            let (mono, rate) = self.decode_audio_blob(file, source)?;
            return Ok((mono, rate, audio_sec_to_tick(project, source, 0.0)));
        }
        match find_clip(project, source) {
            Some((
                _,
                Clip::AudioClip {
                    id,
                    takes,
                    active,
                    start,
                    len,
                    gain_db,
                    ..
                },
            )) => {
                let take = &takes[(*active).min(takes.len() - 1)];
                let (region, rate) = self.decode_played_region(project, id, take, *len)?;
                let gain = 10f64.powf(f64::from(*gain_db) / 20.0) as f32;
                let mono = if (gain - 1.0).abs() > f32::EPSILON {
                    region.iter().map(|s| s * gain).collect()
                } else {
                    region
                };
                Ok((mono, rate, *start))
            }
            Some((_, Clip::PatternClip { .. })) => Err(invalid_args(format!(
                "clip \"{source}\" is a pattern clip — {cmd} needs an audio id or an audio clip id. {}",
                analyze_sources(project)
            ))),
            None => Err(invalid_args(format!(
                "unknown source \"{source}\". {}",
                analyze_sources(project)
            ))),
        }
    }

    /// `view_spectrogram` for the two sources a document core answers
    /// itself — an audio id's decoded blob (x axis in seconds) and an
    /// audio clip's played region of its active take with `gain_db`
    /// applied (x axis in bars anchored at the viewed span's timeline
    /// start). A track id, `"mix"` or no source needs the engine's
    /// offline renderer and answers `engine_required`, exactly like
    /// `render_and_analyze` — the host intercepts those first.
    fn view_spectrogram(
        &self,
        source: Option<&str>,
        range: Option<TickRange>,
        sec_range: Option<SecRange>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Value, CoreError> {
        let engine_required = || {
            CoreError::new(
                "engine_required",
                "view_spectrogram of a track or the mix needs the engine's offline renderer — it is served by a host with an engine: the app or `rdaw-headless` (the websocket and MCP transports already route it). This call reached a document-only core; retry through the running host's tool surface, or pass an audio id or audio clip id for \"source\"",
            )
        };
        let project = self.doc.materialize().project;
        let Some(source) = source else {
            return Err(engine_required());
        };
        if source == "mix" || project.tracks.iter().any(|t| t.id == source) {
            return Err(engine_required());
        }
        if let Some(file) = project.audio.get(source) {
            if range.is_some() {
                return Err(invalid_args(format!(
                    "\"range\" is a tick range for clip/track/mix sources — for audio id \"{source}\" pass \"sec_range\" instead: {{\"sec_range\":{{\"start_sec\":0,\"end_sec\":<seconds>}}}}"
                )));
            }
            let (mono, rate) = self.decode_audio_blob(file, source)?;
            let (lo, hi) = match sec_range {
                Some(r) => sec_range_bounds(mono.len(), rate, r)?,
                None => (0, mono.len()),
            };
            let spec = render_spectrogram(
                &mono[lo..hi],
                rate,
                rdaw_analysis::XAxis::Seconds,
                width,
                height,
            );
            return Ok(spectrogram_json(&spec, "seconds", source));
        }
        match find_clip(&project, source) {
            Some((
                _,
                Clip::AudioClip {
                    id,
                    start,
                    len,
                    takes,
                    active,
                    gain_db,
                    ..
                },
            )) => {
                if sec_range.is_some() {
                    return Err(invalid_args(format!(
                        "\"sec_range\" applies to a raw audio id source only — for clip \"{source}\" pass \"range\" in ticks (PPQ 960; the clip spans {start}..{})",
                        start + len
                    )));
                }
                let clip_end = start + len;
                let (lo_t, hi_t) = match range {
                    Some(TickRange { start: rs, end: re }) => {
                        if re <= rs {
                            return Err(invalid_args(format!(
                                "range.end must be > range.start (got {rs}..{re}). One bar is 3840 ticks, one 16th step is 240"
                            )));
                        }
                        let lo = (*start).max(rs);
                        let hi = clip_end.min(re);
                        if hi <= lo {
                            return Err(invalid_args(format!(
                                "range {rs}..{re} does not overlap clip \"{id}\"'s span {start}..{clip_end} — pass a range inside it or omit \"range\" for the whole clip"
                            )));
                        }
                        (lo, hi)
                    }
                    None => (*start, clip_end),
                };
                let take = &takes[(*active).min(takes.len() - 1)];
                let (region, rate) = self.decode_played_region(&project, id, take, *len)?;
                let gain = 10f64.powf(f64::from(*gain_db) / 20.0) as f32;
                let mono = if (gain - 1.0).abs() > f32::EPSILON {
                    region.iter().map(|s| s * gain).collect()
                } else {
                    region
                };
                let rate_f = f64::from(rate);
                let lo = ((ticks_to_secs(lo_t - start, project.tempo_bpm) * rate_f).round()
                    as usize)
                    .min(mono.len());
                let hi = ((ticks_to_secs(hi_t - start, project.tempo_bpm) * rate_f).round()
                    as usize)
                    .clamp(lo, mono.len());
                let spec = render_spectrogram(
                    &mono[lo..hi],
                    rate,
                    rdaw_analysis::XAxis::Bars {
                        bpm: project.tempo_bpm,
                        start_tick: lo_t,
                        // The project model has no time signature yet —
                        // the bars axis assumes 4/4.
                        beats_per_bar: 4,
                    },
                    width,
                    height,
                );
                Ok(spectrogram_json(&spec, "bars", source))
            }
            Some((_, Clip::PatternClip { .. })) => Err(invalid_args(format!(
                "clip \"{source}\" is a pattern clip — it holds notes, not audio: pass its track id or \"mix\" for \"source\" to hear it rendered. {}",
                spectrogram_sources(&project)
            ))),
            None => Err(invalid_args(format!(
                "unknown source \"{source}\". {}",
                spectrogram_sources(&project)
            ))),
        }
    }

    /// `scale_notes`: validates root/scale (defaulting to the project
    /// key) and spells every in-scale MIDI note inside `low..=high`,
    /// naming tones in the key's accidentals (C minor → Eb, Ab, Bb).
    fn scale_notes(
        &self,
        root: Option<&str>,
        scale: Option<&str>,
        low: Option<u64>,
        high: Option<u64>,
    ) -> Result<Value, CoreError> {
        let project = self.doc.materialize().project;
        let (root_pc, written_flat) = match root {
            // Materialize guarantees the stored key parses.
            None => {
                let (pc, _) = theory::parse_root(&project.key.root)
                    .expect("materialized key root is always valid");
                (pc, None)
            }
            Some(r) => {
                let (pc, spelling) =
                    theory::parse_root_spelling(r).ok_or_else(|| unknown_root_err(r))?;
                // A root literally typed with a flat keeps it; other
                // spellings go through fewest-accidentals below.
                (pc, spelling.is_flat().then_some(spelling))
            }
        };
        let (scale_id, intervals) = match scale {
            None => theory::parse_scale(&project.key.scale)
                .expect("materialized key scale is always valid"),
            Some(s) => theory::parse_scale(s).ok_or_else(|| unknown_scale_err(s))?,
        };
        let low = low.unwrap_or(SCALE_NOTES_DEFAULT_LOW);
        let high = high.unwrap_or(SCALE_NOTES_DEFAULT_HIGH);
        if low > 127 || high > 127 {
            return Err(invalid_args(format!(
                "low and high must be MIDI notes 0–127 (got low {low}, high {high})"
            )));
        }
        if low > high {
            return Err(invalid_args(format!(
                "low must be <= high (got low {low}, high {high}). Example: {{\"low\":36,\"high\":84}}"
            )));
        }
        if high - low > SCALE_NOTES_MAX_SPAN {
            return Err(invalid_args(format!(
                "the range high - low must be at most {SCALE_NOTES_MAX_SPAN} semitones (got {}). Narrow it, e.g. {{\"low\":36,\"high\":84}}",
                high - low
            )));
        }
        // The 7-note scale the spelling is chosen against: the scale
        // itself, or its parent for pentatonic/blues; chromatic has
        // none (sharps unless the root was written flat).
        let reference = if intervals.len() == 7 {
            Some(intervals)
        } else {
            theory::parent_scale(scale_id)
        };
        let spelling = written_flat.unwrap_or_else(|| match reference {
            Some(scale7) => theory::choose_root_spelling(root_pc, scale7),
            None => theory::enharmonics(root_pc)[0],
        });
        // Non-heptatonic scales name tones by pitch class in the
        // parent's accidental type; 7-note scales letter-step each
        // degree from the root instead.
        let flat_names = intervals.len() != 7
            && match reference {
                Some(scale7) => theory::scale_uses_flats(spelling, scale7),
                None => spelling.is_flat(),
            };
        let mut keys = Vec::new();
        let notes: Vec<Value> = (low..=high)
            .filter(|k| intervals.contains(&(((*k + 12 - u64::from(root_pc)) % 12) as u8)))
            .map(|k| {
                keys.push(k);
                let rel = ((k + 12 - u64::from(root_pc)) % 12) as u8;
                let name = if intervals.len() == 7 {
                    let degree = intervals
                        .iter()
                        .position(|&i| i == rel)
                        .expect("membership filtered above");
                    theory::spell_key(spelling, degree, k as u8)
                } else if flat_names {
                    theory::note_name_flat(k as u8)
                } else {
                    theory::note_name(k as u8)
                };
                json!({ "key": k, "name": name })
            })
            .collect();
        Ok(json!({ "root": spelling.name(), "scale": scale_id, "notes": notes, "keys": keys }))
    }

    /// `chord_notes`: spells a chord from a symbol (`"Am7"`) or a
    /// diatonic degree of the project key.
    fn chord_notes(
        &self,
        chord: Option<&str>,
        degree: Option<u64>,
        seventh: Option<bool>,
        octave: Option<i64>,
    ) -> Result<Value, CoreError> {
        if chord.is_some() == degree.is_some() {
            return Err(invalid_args(
                "pass exactly one of \"chord\" or \"degree\". Examples: {\"chord\":\"Am7\",\"octave\":3} or {\"degree\":5,\"seventh\":true}",
            ));
        }
        if degree.is_none() && seventh.is_some() {
            return Err(invalid_args(
                "\"seventh\" only applies to \"degree\" chords — a chord symbol already says which seventh to use (\"Am7\" vs \"Amaj7\"). Drop \"seventh\" or pass {\"degree\":<1-7>}",
            ));
        }
        let octave = octave.unwrap_or(CHORD_OCTAVE_DEFAULT);
        if !(CHORD_OCTAVE_MIN..=CHORD_OCTAVE_MAX).contains(&octave) {
            return Err(invalid_args(format!(
                "octave must be between {CHORD_OCTAVE_MIN} and {CHORD_OCTAVE_MAX} (got {octave}). Example: {{\"octave\":3}}"
            )));
        }
        // (root spelling, root pitch class, intervals, symbol, is dim7)
        let (root_spelling, root_pc, intervals, symbol, dim7) = if let Some(symbol) = chord {
            let c = theory::parse_chord(symbol).ok_or_else(|| {
                invalid_args(format!(
                    "unknown chord \"{symbol}\". Format: a root (A–G, optional # or b) + a quality. Valid qualities: {}. Examples: \"Am7\", \"F#dim\", \"Bb\"",
                    theory::quality_names()
                ))
            })?;
            (
                c.root_spelling,
                c.root_pc,
                c.intervals.to_vec(),
                c.symbol(),
                c.quality == "dim7",
            )
        } else {
            let degree = degree.expect("exactly-one check above");
            if !(1..=7).contains(&degree) {
                return Err(invalid_args(format!(
                    "degree must be 1–7 (got {degree}). Example: {{\"degree\":5}}"
                )));
            }
            let project = self.doc.materialize().project;
            // Materialize guarantees the stored key parses.
            let (key_pc, _) = theory::parse_root(&project.key.root)
                .expect("materialized key root is always valid");
            let (_, scale) = theory::parse_scale(&project.key.scale)
                .expect("materialized key scale is always valid");
            if scale.len() != 7 {
                return Err(invalid_args(format!(
                    "\"degree\" chords need a 7-note scale; the project key is {} {} ({} notes). Pass a chord symbol instead, e.g. {{\"chord\":\"Am7\"}}",
                    project.key.root,
                    project.key.scale,
                    scale.len()
                )));
            }
            let (off, intervals, suffix) =
                theory::diatonic_chord(scale, degree as usize, seventh.unwrap_or(false))
                    .expect("scale length and degree checked above");
            let root_pc = (key_pc + off) % 12;
            // The degree's root inherits the key's accidental:
            // degree 1 of an Eb key is spelled Eb, not D#.
            let key_spelling = theory::choose_root_spelling(key_pc, scale);
            let root_spelling =
                theory::spelling_on_step(key_spelling, degree as usize - 1, root_pc);
            let dim7 = suffix.as_deref() == Some("dim7");
            let suffix = suffix.unwrap_or_else(|| {
                format!(
                    "({})",
                    intervals
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            });
            (
                root_spelling,
                root_pc,
                intervals,
                format!("{}{}", root_spelling.name(), suffix),
                dim7,
            )
        };
        let root_key = 12 * (octave + 1) + i64::from(root_pc);
        let mut keys = Vec::with_capacity(intervals.len());
        let mut notes = Vec::with_capacity(intervals.len());
        for &iv in &intervals {
            let key = root_key + i64::from(iv);
            if !(0..=127).contains(&key) {
                return Err(invalid_args(format!(
                    "{symbol} at octave {octave} exceeds MIDI note 127 — use a lower octave (octave {CHORD_OCTAVE_MIN}–{CHORD_OCTAVE_MAX})"
                )));
            }
            keys.push(key);
            let name = match theory::chord_letter_step(iv, dim7) {
                Some(steps) => theory::spell_key(root_spelling, steps, key as u8),
                None => theory::note_name(key as u8),
            };
            notes.push(json!({ "key": key, "name": name }));
        }
        Ok(json!({
            "chord": symbol,
            "root_key": root_key,
            "notes": notes,
            "keys": keys,
        }))
    }

    /// `undo_history`: the undo/redo stacks as labels, newest first.
    /// `undo_labels`/`redo_labels` mirror the `UndoManager` — kept in
    /// sync by `commit`, `begin_tx`/`end_tx` and `undo`/`redo`.
    fn undo_history(&self, limit: Option<u32>) -> Result<Value, CoreError> {
        let limit = limit.unwrap_or(UNDO_HISTORY_DEFAULT_LIMIT);
        if limit == 0 || limit > UNDO_HISTORY_MAX_LIMIT {
            return Err(invalid_args(format!(
                "limit must be between 1 and {UNDO_HISTORY_MAX_LIMIT} (got {limit}). Example: {{\"limit\":20}}"
            )));
        }
        let labels = |stack: &[String]| -> Vec<Value> {
            stack
                .iter()
                .rev()
                .take(limit as usize)
                .map(|l| json!({ "label": l }))
                .collect()
        };
        Ok(json!({
            "can_undo": self.undo.can_undo(),
            "can_redo": self.undo.can_redo(),
            "undo": labels(&self.undo_labels),
            "redo": labels(&self.redo_labels),
        }))
    }

    /// `get_chat`: the most recent `limit` chat messages, oldest first.
    fn get_chat(&self, limit: Option<u32>) -> Result<Value, CoreError> {
        let limit = limit.unwrap_or(CHAT_HISTORY_DEFAULT_LIMIT);
        if limit == 0 || limit > CHAT_HISTORY_MAX_LIMIT {
            return Err(invalid_args(format!(
                "limit must be between 1 and {CHAT_HISTORY_MAX_LIMIT} (got {limit}). Example: {{\"limit\":200}}"
            )));
        }
        let chat = self.doc.materialize().project.chat;
        let start = chat.len().saturating_sub(limit as usize);
        Ok(json!({ "messages": chat[start..] }))
    }

    /// Commands that would corrupt or split an open transaction are refused
    /// with a pointer to `end_tx`. Applies to the tx's owner too (foreign
    /// origins are already refused earlier in [`Core::dispatch`]).
    fn require_no_tx(&self, cmd: &str) -> Result<(), CoreError> {
        match &self.open_tx {
            Some(tx) => Err(CoreError::new(
                "tx_open",
                format!(
                    "{cmd} cannot run while transaction \"{}\" is open. Call end_tx first: {{\"cmd\":\"end_tx\",\"args\":{{}}}}",
                    tx.label
                ),
            )),
            None => Ok(()),
        }
    }

    /// Commands that never write doc ops — transport, view and host-job
    /// commands. [`Core::dispatch`] uses this set twice: a `changed`
    /// result from one of them keeps an active history preview, and any
    /// origin may run them while another origin's transaction is open.
    fn writes_no_doc(cmd: &Command) -> bool {
        matches!(
            cmd,
            Command::Play {}
                | Command::Stop {}
                | Command::SetPlayhead { .. }
                | Command::SetLoop { .. }
                | Command::SetMetronome { .. }
                | Command::SetAudioDevice { .. }
                | Command::SetLatencyOffset { .. }
                | Command::RunLatencyCalibration {}
                | Command::SetDisplayName { .. }
                | Command::SetMcpServer { .. }
                | Command::ExportMix { .. }
                | Command::DownloadModel { .. }
                | Command::SplitStems { .. }
                | Command::ResynthesizeNote { .. }
                | Command::ResynthInstrument { .. }
                | Command::SetResynthMorphTarget { .. }
                | Command::MatchSynth { .. }
                | Command::CancelJob { .. }
                | Command::HumToNotes { .. }
                | Command::TranscribeAudio { .. }
                | Command::BeatboxToPattern { .. }
                | Command::Show { .. }
                | Command::Select { .. }
                // Host-session commands the document core never serves
                // (`engine_required` here) — doc-free like the ML/host
                // commands above. `join` is deliberately NOT listed: it
                // replaces the whole doc, so the tx-refusal above keeps
                // treating it as a write.
                | Command::CreateInvite {}
                | Command::RevokeInvites {}
                | Command::Leave {}
                | Command::FollowPeer { .. }
                | Command::PreviewParam { .. }
        )
    }
}

/// Internal discriminator shared by the `undo`/`redo` dispatch arms.
#[derive(Debug, Clone, Copy)]
enum UndoOrRedo {
    Undo,
    Redo,
}

impl UndoOrRedo {
    fn name(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "undo",
            UndoOrRedo::Redo => "redo",
        }
    }

    /// Commit label written onto the ops undo/redo generates.
    fn label(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "Undo",
            UndoOrRedo::Redo => "Redo",
        }
    }

    /// Result JSON key: `{"undone":bool}` / `{"redone":bool}`.
    fn key(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "undone",
            UndoOrRedo::Redo => "redone",
        }
    }
}

/// The bundled starter kit: (GM key, kit sample name, choke group) in
/// pad order. The closed and open hat share group 1 so they cut each
/// other; 0 = no choke group. Pads get sample `kit:<name>`;
/// `assets/kit/generate` produces the WAVs.
const STARTER_KIT: &[(u8, &str, u8)] = &[
    (36, "kick", 0),
    (35, "kick_808", 0),
    (38, "snare", 0),
    (39, "clap", 0),
    (37, "rim", 0),
    (42, "hat_closed", 1),
    (46, "hat_open", 1),
    (70, "shaker", 0),
    (45, "tom", 0),
    (60, "perc_1", 0),
    (61, "perc_2", 0),
    (49, "crash", 0),
];

/// The 8 pads the default project's "Drums" track ships with — the
/// step sequencer's 8 rows, in display order (kick, snare, clap,
/// closed/open hat, rim, tom, shaker on their GM keys; the hats share
/// choke group 1). Every entry is a subset of [`STARTER_KIT`], which
/// `add_track` and `add_pad` still accept in full.
const DEFAULT_PADS: &[(u8, &str, u8)] = &[
    (36, "kick", 0),
    (38, "snare", 0),
    (39, "clap", 0),
    (42, "hat_closed", 1),
    (46, "hat_open", 1),
    (37, "rim", 0),
    (45, "tom", 0),
    (70, "shaker", 0),
];

/// One instrument preset `add_track`'s `instrument_preset` accepts —
/// what `list_instruments_and_presets` reports.
struct InstrumentPreset {
    /// Preset id — the `instrument_preset` arg value.
    id: &'static str,
    /// Display name.
    name: &'static str,
    /// Instrument kind, e.g. `"kit"`, `"synth"`, `"sampler_melodic"` —
    /// the grouping key in the query result. New kinds (slicer) land as
    /// new rows.
    kind: &'static str,
    /// Default track name when `add_track`'s `name` arg is omitted
    /// (`"Drums"`, `"Synth"`, `"808"`, `"Sampler"` — then `" 2"`, …).
    track_name: &'static str,
    /// Track role written on creation (a [`TrackRole`] wire string).
    role: &'static str,
    /// What the preset builds on the new track.
    body: PresetBody<'static>,
}

/// What an [`InstrumentPreset`] writes as the track's instrument.
#[derive(Debug, Clone, Copy)]
enum PresetBody<'a> {
    /// A kit layout: `(GM key, kit sample name, choke group)` rows, the
    /// same shape `STARTER_KIT` uses.
    Kit(&'a [(u8, &'a str, u8)]),
    /// Synth param overrides on top of the [`SYNTH_PARAMS`] defaults:
    /// `(param id, value)` rows — only these are stored in the doc.
    Synth(&'a [(&'a str, f64)]),
    /// A portable General MIDI instrument identity: melodic program 0–127,
    /// or the standard percussion key map when `percussion` is true.
    Gm {
        /// GM melodic program number (0-based).
        program: u8,
        /// Standard GM percussion instead of a melodic program.
        percussion: bool,
    },
    /// One sample pitched across the keyboard, rooted at a MIDI note.
    Melodic {
        /// Sample ref (`"kit:<name>"`).
        sample: &'a str,
        /// MIDI key the sample plays unpitched at.
        root: u8,
    },
    /// An imported audio file chopped at slice markers. The audio id
    /// is call-site data (a runtime `AudioId`, not a `&'static` ref), so
    /// [`write_instrument_body`] takes it as `slicer_audio` —
    /// `add_track` never writes this body (it errors on the preset
    /// first); only `set_instrument` does.
    Slicer,
}

/// What `add_track_with_instrument` writes: the instrument `body`
/// plus `seed_mixer` — when true (the default-project seed only) the
/// commit also writes the stock "Reverb"/"Delay" returns and the
/// master strip, keeping the seeded state one commit.
struct TrackSpec<'a> {
    /// The instrument body to write.
    body: PresetBody<'a>,
    /// Also write the stock returns + master in the same commit.
    seed_mixer: bool,
}

/// `synth_basic`'s overrides on [`SYNTH_PARAMS`] defaults: a saw through
/// a slightly-open resonant filter with a little envelope movement.
/// `gain_db` stages the preset to ≈ −19 LUFS on a held chord (C-296) —
/// the raw voices peak past +8 dBFS at default.
const SYNTH_BASIC_PARAMS: &[(&str, f64)] = &[
    ("wave", 1.0),
    ("gain_db", -15.0),
    ("cutoff_hz", 3_000.0),
    ("resonance", 0.2),
    ("filter_env_oct", 2.0),
];

/// `808`'s overrides: a sine with a pitch-envelope thump, mono with an
/// 80 ms glide, a slow-rolling amp envelope and a touch of drive.
/// `gain_db` stages it to ≈ −20 LUFS on a held root note (C-296).
const BASS_808_PARAMS: &[(&str, f64)] = &[
    ("wave", 0.0),
    ("gain_db", -12.0),
    ("mono", 1.0),
    ("glide_ms", 80.0),
    ("pitch_env_semis", 12.0),
    ("pitch_env_decay_ms", 40.0),
    ("amp_attack_ms", 1.0),
    ("amp_decay_ms", 2_500.0),
    ("amp_sustain", 0.5),
    ("amp_release_ms", 150.0),
    ("drive", 0.3),
];

/// DVN-1 "Osmium"'s signature poly patch: two slightly drifting saws
/// with a sub octave, nonlinear drive into the resonant ladder, slow
/// modulation of cutoff and pulse width, and deterministic stereo
/// voice spread. Staged like `synth_basic` because three oscillators
/// sum hot by design.
const OSMIUM_PARAMS: &[(&str, f64)] = &[
    ("synth_model", 1.0),
    ("wave", 1.0),
    ("gain_db", -15.0),
    ("cutoff_hz", 1_800.0),
    ("resonance", 0.28),
    ("filter_env_oct", 2.5),
    ("amp_attack_ms", 4.0),
    ("amp_decay_ms", 420.0),
    ("amp_sustain", 0.75),
    ("amp_release_ms", 240.0),
    ("filt_attack_ms", 5.0),
    ("filt_decay_ms", 350.0),
    ("filt_sustain", 0.25),
    ("filt_release_ms", 250.0),
    ("drive", 0.28),
    ("os_osc1_level", 0.8),
    ("os_osc2_wave", 1.0),
    ("os_osc2_detune", 9.0),
    ("os_osc2_level", 0.45),
    ("os_sub_level", 0.2),
    ("os_noise_level", 0.03),
    ("os_filter_keytrack", 0.45),
    ("os_lfo1_rate_hz", 0.8),
    ("os_lfo1_shape", 1.0),
    ("os_lfo2_rate_hz", 0.22),
    ("os_mod1_src", 1.0),
    ("os_mod1_dst", 4.0),
    ("os_mod1_amt", 0.08),
    ("os_mod2_src", 2.0),
    ("os_mod2_dst", 3.0),
    ("os_mod2_amt", 0.12),
    ("os_spread", 0.35),
];

/// Osmium as a mono bass voice: legato glide, sync'd second oscillator,
/// a strong sub and a closed resonant ladder. Staged conservatively —
/// the ladder and sub carry serious low-frequency energy.
const OSMIUM_BASS_PARAMS: &[(&str, f64)] = &[
    ("synth_model", 1.0),
    ("wave", 1.0),
    ("gain_db", -13.0),
    ("cutoff_hz", 750.0),
    ("resonance", 0.34),
    ("filter_env_oct", 1.8),
    ("amp_attack_ms", 2.0),
    ("amp_decay_ms", 260.0),
    ("amp_sustain", 0.82),
    ("amp_release_ms", 130.0),
    ("filt_attack_ms", 3.0),
    ("filt_decay_ms", 180.0),
    ("filt_sustain", 0.18),
    ("filt_release_ms", 160.0),
    ("drive", 0.42),
    ("mono", 1.0),
    ("glide_ms", 65.0),
    ("os_osc1_octave", -1.0),
    ("os_osc1_level", 0.85),
    ("os_osc2_wave", 2.0),
    ("os_osc2_octave", -1.0),
    ("os_osc2_detune", 5.0),
    ("os_osc2_level", 0.35),
    ("os_osc2_sync", 1.0),
    ("os_sub_level", 0.55),
    ("os_filter_keytrack", 0.3),
    ("os_lfo1_rate_hz", 0.5),
    ("os_mod1_src", 1.0),
    ("os_mod1_dst", 4.0),
    ("os_mod1_amt", 0.04),
    ("os_spread", 0.0),
];

/// A slower Osmium pad: triangle/saw blend, long envelopes, noise air,
/// wide voice spread and independent slow LFOs. Meant to show that the
/// engine is not only a bass synth.
const OSMIUM_PAD_PARAMS: &[(&str, f64)] = &[
    ("synth_model", 1.0),
    ("wave", 3.0),
    ("gain_db", -16.0),
    ("cutoff_hz", 2_600.0),
    ("resonance", 0.18),
    ("filter_env_oct", 1.2),
    ("amp_attack_ms", 450.0),
    ("amp_decay_ms", 1_200.0),
    ("amp_sustain", 0.85),
    ("amp_release_ms", 900.0),
    ("filt_attack_ms", 600.0),
    ("filt_decay_ms", 1_400.0),
    ("filt_sustain", 0.55),
    ("filt_release_ms", 1_000.0),
    ("drive", 0.18),
    ("os_osc1_pw", 0.5),
    ("os_osc1_level", 0.65),
    ("os_osc2_wave", 1.0),
    ("os_osc2_detune", 11.0),
    ("os_osc2_level", 0.42),
    ("os_sub_level", 0.12),
    ("os_noise_level", 0.025),
    ("os_noise_color", 0.65),
    ("os_filter_keytrack", 0.5),
    ("os_lfo1_rate_hz", 0.16),
    ("os_lfo1_shape", 0.0),
    ("os_lfo2_rate_hz", 0.31),
    ("os_lfo2_shape", 1.0),
    ("os_mod1_src", 1.0),
    ("os_mod1_dst", 4.0),
    ("os_mod1_amt", 0.16),
    ("os_mod2_src", 2.0),
    ("os_mod2_dst", 7.0),
    ("os_mod2_amt", 0.35),
    ("os_mod3_src", 3.0),
    ("os_mod3_dst", 5.0),
    ("os_mod3_amt", 0.18),
    ("os_spread", 0.72),
];

/// The preset table `add_track`'s `instrument_preset` chooses from and
/// `list_instruments_and_presets` reports. `"starter_kit"` stays the
/// default (`add_track` with no `instrument_preset`).
const INSTRUMENT_PRESETS: &[InstrumentPreset] = &[
    InstrumentPreset {
        id: "starter_kit",
        name: "Starter Kit",
        kind: "kit",
        track_name: "Drums",
        role: "drums",
        body: PresetBody::Kit(STARTER_KIT),
    },
    InstrumentPreset {
        id: "synth_basic",
        name: "Basic Synth",
        kind: "synth",
        track_name: "Synth",
        role: "lead",
        body: PresetBody::Synth(SYNTH_BASIC_PARAMS),
    },
    InstrumentPreset {
        id: "808",
        name: "808 Bass",
        kind: "synth",
        track_name: "808",
        role: "bass",
        body: PresetBody::Synth(BASS_808_PARAMS),
    },
    InstrumentPreset {
        id: "osmium",
        name: "DVN-1 Osmium",
        kind: "synth",
        track_name: "Osmium",
        role: "lead",
        body: PresetBody::Synth(OSMIUM_PARAMS),
    },
    InstrumentPreset {
        id: "osmium_bass",
        name: "Osmium Bass",
        kind: "synth",
        track_name: "Osmium Bass",
        role: "bass",
        body: PresetBody::Synth(OSMIUM_BASS_PARAMS),
    },
    InstrumentPreset {
        id: "osmium_pad",
        name: "Osmium Pad",
        kind: "synth",
        track_name: "Osmium Pad",
        role: "chords",
        body: PresetBody::Synth(OSMIUM_PAD_PARAMS),
    },
    InstrumentPreset {
        id: "sampler_melodic",
        name: "Melodic Sampler",
        kind: "sampler_melodic",
        track_name: "Sampler",
        role: "other",
        body: PresetBody::Melodic {
            sample: "kit:kick_808",
            root: 35,
        },
    },
    InstrumentPreset {
        id: "slicer",
        name: "Slicer",
        kind: "slicer",
        track_name: "Slicer",
        role: "drums",
        body: PresetBody::Slicer,
    },
];

/// A resolved instrument preset. Static presets reuse their table row;
/// GM presets are generated from the General MIDI tables so all 128
/// programs share one implementation and stay discoverable by name.
struct ResolvedPreset {
    /// Display name.
    name: String,
    /// Default track name.
    track_name: String,
    /// New track role.
    role: &'static str,
    /// Instrument body to write.
    body: PresetBody<'static>,
}

/// Resolve a preset id, including the generated General MIDI vocabulary
/// (`gm_000` … `gm_127` and `gm_percussion_standard`).
fn resolve_preset(id: &str) -> Option<ResolvedPreset> {
    if let Some(program) = parse_gm_program_preset_id(id) {
        let name = GM_PROGRAM_NAMES[program as usize].to_string();
        return Some(ResolvedPreset {
            track_name: name.clone(),
            name,
            role: gm_program_role(program),
            body: PresetBody::Gm {
                program,
                percussion: false,
            },
        });
    }
    if id == GM_PERCUSSION_PRESET_ID {
        return Some(ResolvedPreset {
            name: "GM Standard Percussion".to_string(),
            track_name: "GM Drums".to_string(),
            role: "drums",
            body: PresetBody::Gm {
                program: 0,
                percussion: true,
            },
        });
    }
    INSTRUMENT_PRESETS
        .iter()
        .find(|p| p.id == id)
        .map(|p| ResolvedPreset {
            name: p.name.to_string(),
            track_name: p.track_name.to_string(),
            role: p.role,
            body: p.body,
        })
}

/// The preset ids `add_track` accepts, joined for error messages. The GM
/// range is abbreviated instead of printing all 128 ids; the full names are
/// in `list_instruments_and_presets`.
fn preset_id_list() -> String {
    let mut ids: Vec<String> = INSTRUMENT_PRESETS
        .iter()
        .map(|p| format!("\"{}\"", p.id))
        .collect();
    ids.push("\"gm_000\" … \"gm_127\"".to_string());
    ids.push(format!("\"{GM_PERCUSSION_PRESET_ID}\""));
    ids.join(", ")
}

/// True when `pattern` plays on a sampler or slicer track, which follow
/// performance timing only (shift, gate).
fn timing_only(project: &Project, pattern: &str) -> bool {
    project
        .slots
        .values()
        .filter(|s| s.variants.iter().any(|v| v == pattern))
        .filter_map(|s| project.tracks.iter().find(|t| t.id == s.track))
        .any(|t| {
            matches!(
                t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Sampler { .. } | Instrument::Slicer { .. },
                }
            )
        })
}

/// `get_context` size capping, in stages until it fits
/// [`CONTEXT_MAX_CHARS`]: each pattern's `performance` becomes
/// `{on, performed}` (a gesture count); then its `notes` become
/// `note_count`; then tracks and slots shrink to ids + names. Each stage
/// sets `truncated` and a `hint` (`get_pattern`/`get_track`/`get_slot`
/// read the full entities back).
fn cap_context(value: &mut Value) {
    if context_len(value) <= CONTEXT_MAX_CHARS {
        return;
    }
    for_each_pattern(value, |obj| {
        if let Some(perf) = obj.get_mut("performance") {
            let performed = perf
                .get("notes")
                .and_then(Value::as_object)
                .map_or(0, serde_json::Map::len);
            *perf = json!({ "on": perf["on"], "performed": performed });
        }
    });
    flag_truncated(
        value,
        "performance gestures omitted; read a pattern with get_pattern",
    );
    if context_len(value) <= CONTEXT_MAX_CHARS {
        return;
    }
    for_each_pattern(value, |obj| {
        let count = obj
            .get("notes")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let _ = obj.remove("notes");
        obj.insert("note_count".to_string(), json!(count));
    });
    flag_truncated(
        value,
        "pattern notes and performance gestures omitted; read one with get_pattern",
    );
    if context_len(value) <= CONTEXT_MAX_CHARS {
        return;
    }
    if let Some(tracks) = value
        .pointer_mut("/project/tracks")
        .and_then(Value::as_array_mut)
    {
        for t in tracks.iter_mut() {
            *t = json!({ "id": t["id"], "name": t["name"] });
        }
    }
    if let Some(slots) = value
        .pointer_mut("/project/slots")
        .and_then(Value::as_object_mut)
    {
        for s in slots.values_mut() {
            *s = json!({ "id": s["id"], "track": s["track"] });
        }
    }
}

fn for_each_pattern(value: &mut Value, mut f: impl FnMut(&mut serde_json::Map<String, Value>)) {
    if let Some(patterns) = value
        .pointer_mut("/project/patterns")
        .and_then(Value::as_object_mut)
    {
        patterns
            .values_mut()
            .filter_map(Value::as_object_mut)
            .for_each(&mut f);
    }
}

fn flag_truncated(value: &mut Value, hint: &str) {
    if let Some(obj) = value.as_object_mut() {
        obj.insert("truncated".to_string(), json!(true));
        obj.insert("hint".to_string(), json!(hint));
    }
}

/// Serialized size of a context value in characters.
fn context_len(value: &Value) -> usize {
    serde_json::to_string(value).map_or(0, |s| s.len())
}

/// The `update_pad` field descriptors `list_param_descriptors` returns:
/// name, JSON-value kind, min/max, default and unit/enum values — all
/// sourced from the same [`crate::model`] constants and [`Pad::default`]
/// `check_pad_args` validates with (no duplicated literals).
fn pad_param_descriptors() -> Value {
    let d = Pad::default();
    let kit_refs: Vec<Value> = STARTER_KIT
        .iter()
        .map(|(_, name, _)| json!(format!("kit:{name}")))
        .collect();
    let modes: Vec<Value> = PadMode::ALL.iter().map(|m| json!(m.as_str())).collect();
    json!([
        { "name": "key", "kind": "int", "min": 0, "max": 127, "default": d.key },
        { "name": "sample", "kind": "enum", "values": kit_refs, "default": null },
        { "name": "gain_db", "kind": "float", "min": PAD_GAIN_MIN_DB, "max": PAD_GAIN_MAX_DB, "default": d.gain_db, "unit": "dB" },
        { "name": "pan", "kind": "float", "min": PAD_PAN_MIN, "max": PAD_PAN_MAX, "default": d.pan },
        { "name": "pitch", "kind": "float", "min": PAD_PITCH_MIN, "max": PAD_PITCH_MAX, "default": d.pitch, "unit": "semitones" },
        { "name": "start", "kind": "float", "min": 0.0, "max": 1.0, "default": d.start, "unit": "fraction" },
        { "name": "end", "kind": "float", "min": 0.0, "max": 1.0, "default": d.end, "unit": "fraction" },
        { "name": "attack_ms", "kind": "float", "min": 0.0, "max": PAD_ATTACK_MAX_MS, "default": d.attack_ms, "unit": "ms" },
        { "name": "decay_ms", "kind": "float", "min": 0.0, "max": PAD_DECAY_MAX_MS, "default": d.decay_ms, "unit": "ms" },
        { "name": "sustain", "kind": "float", "min": 0.0, "max": 1.0, "default": d.sustain, "unit": "fraction" },
        { "name": "release_ms", "kind": "float", "min": 0.0, "max": PAD_RELEASE_MAX_MS, "default": d.release_ms, "unit": "ms" },
        { "name": "choke", "kind": "int", "min": 0, "max": PAD_CHOKE_MAX, "default": d.choke },
        { "name": "mode", "kind": "enum", "values": modes, "default": d.mode.as_str() },
        { "name": "mute", "kind": "bool", "default": d.mute },
        { "name": "solo", "kind": "bool", "default": d.solo },
    ])
}

/// One [`ParamDesc`] as a descriptor value — the same `{name, kind,
/// min, max, default, unit?}` shape `pad_param_descriptors` emits.
fn param_desc_json(d: &ParamDesc) -> Value {
    let mut v = json!({
        "name": d.id,
        "kind": d.kind.as_str(),
        "min": d.min,
        "max": d.max,
        "default": d.default,
    });
    if let Some(unit) = d.unit {
        v["unit"] = json!(unit);
    }
    v
}

/// `list_param_descriptors` for a synth track. The Basic model lists
/// its original compact control set; Osmium lists the shared controls
/// plus every `os_*` control. `synth_model` itself is structural — it
/// is chosen by the preset picker, not presented as a slider.
fn synth_param_descriptors(params: &BTreeMap<String, f64>) -> Value {
    let osmium = params.get("synth_model").copied().unwrap_or(0.0) >= 0.5;
    Value::Array(
        SYNTH_PARAMS
            .iter()
            .filter(|d| d.id != "synth_model" && (osmium || !d.id.starts_with("os_")))
            .map(param_desc_json)
            .collect(),
    )
}

/// Dry-run compile Pandora DSP source without mutating the project.
fn compile_pandora_query(source: &str) -> Value {
    match rdaw_pandora::compile(source) {
        Ok((_, report)) => json!({
            "ok": true,
            "name": report.name,
            "hash": report.hash,
            "params": report.params,
            "compile_us": report.compile_us,
            "bytecode_ops": report.bytecode_ops,
            "state_bytes": report.state_bytes,
        }),
        Err(e) => json!({
            "ok": false,
            "error": e,
        }),
    }
}

/// `list_effect_kinds`: one entry per [`EffectKind`] — `kind` (the
/// `add_effect` value), `name` (the display name) and the kind's
/// whole [`effect_params`] table in `param_desc_json` shape.
fn list_effect_kinds() -> Value {
    let kinds: Vec<Value> = EffectKind::ALL
        .iter()
        .map(|k| {
            json!({
                "kind": k.as_str(),
                "name": k.display_name(),
                "params": effect_params(*k).iter().map(param_desc_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "kinds": kinds })
}

/// `list_param_descriptors` for a melodic-sampler track: `sample` (the
/// starter-kit refs it can point at, same as pad samples) and `root`
/// (the MIDI note the sample plays unpitched at).
fn melodic_param_descriptors() -> Value {
    let kit_refs: Vec<Value> = STARTER_KIT
        .iter()
        .map(|(_, name, _)| json!(format!("kit:{name}")))
        .collect();
    json!([
        { "name": "sample", "kind": "enum", "values": kit_refs, "default": null },
        { "name": "root", "kind": "int", "min": 0, "max": 127, "default": MELODIC_ROOT_DEFAULT },
    ])
}

/// `invalid_args` when `list_param_descriptors`'s `pad` arg is passed
/// for a non-kit track — pads only exist on kit samplers.
fn reject_pad_arg(tr: &Track, instrument: &Instrument, pad: Option<&str>) -> Result<(), CoreError> {
    if pad.is_some() {
        return Err(invalid_args(format!(
            "\"pad\" only applies to kit tracks — track \"{}\" (\"{}\") is a {}; omit \"pad\"",
            tr.id,
            tr.name,
            instrument_desc(instrument)
        )));
    }
    Ok(())
}

/// A short instrument description for error messages.
fn instrument_desc(instrument: &Instrument) -> &'static str {
    match instrument {
        Instrument::Sampler {
            mode: SamplerMode::Kit { .. },
        } => "kit sampler",
        Instrument::Sampler {
            mode: SamplerMode::Melodic { .. },
        } => "melodic sampler",
        Instrument::Synth { .. } => "synth",
        Instrument::Gm { percussion, .. } => {
            if *percussion {
                "GM percussion"
            } else {
                "GM instrument"
            }
        }
        Instrument::SoundFont { .. } => "SoundFont",
        Instrument::Slicer { .. } => "slicer",
        Instrument::Plugin { .. } => "plugin",
        Instrument::Resynth { .. } => "resynth",
    }
}

fn resynth_partials_to_loro(partials: &[ResynthPartial]) -> LoroValue {
    let list: Vec<LoroValue> = partials
        .iter()
        .map(|p| {
            let mut m = HashMap::new();
            m.insert(
                "freq_ratio".to_string(),
                LoroValue::Double(f64::from(p.freq_ratio)),
            );
            m.insert("gain".to_string(), LoroValue::Double(f64::from(p.gain)));
            let env: Vec<LoroValue> = p
                .env
                .iter()
                .map(|&v| LoroValue::Double(f64::from(v)))
                .collect();
            m.insert("env".to_string(), LoroValue::List(env.into()));
            LoroValue::Map(m.into())
        })
        .collect();
    LoroValue::List(list.into())
}

fn resynth_noise_to_loro(noise: &[[f32; crate::model::RESYNTH_NOISE_BANDS]]) -> LoroValue {
    let list: Vec<LoroValue> = noise
        .iter()
        .map(|row| {
            let vals: Vec<LoroValue> = row
                .iter()
                .map(|&v| LoroValue::Double(f64::from(v)))
                .collect();
            LoroValue::List(vals.into())
        })
        .collect();
    LoroValue::List(list.into())
}

/// Write a [`ResynthModel`] into an instrument `LoroMap`.
pub(crate) fn write_resynth_instrument(im: &LoroMap, model: &ResynthModel) -> LoroResult<()> {
    im.insert("type", "resynth")?;
    im.insert("source_name", model.source_name.as_str())?;
    im.insert("f0_hz", f64::from(model.f0_hz))?;
    im.insert("root_key", i64::from(model.root_key))?;
    im.insert("duration_sec", f64::from(model.duration_sec))?;
    im.insert("partials", resynth_partials_to_loro(&model.partials))?;
    im.insert("noise_bands", resynth_noise_to_loro(&model.noise_bands))?;
    match &model.attack_audio {
        Some(id) => im.insert("attack_audio", id.as_str())?,
        None => im.insert("attack_audio", LoroValue::Null)?,
    }
    im.insert("attack_ms", f64::from(model.attack_ms))?;
    im.insert("brightness", f64::from(model.brightness))?;
    im.insert("decay_stretch", f64::from(model.decay_stretch))?;
    match model.freeze_sec {
        Some(t) => im.insert("freeze_sec", f64::from(t))?,
        None => im.insert("freeze_sec", LoroValue::Null)?,
    }
    im.insert("morph_amount", f64::from(model.morph_amount))?;
    match &model.morph_target {
        Some(mt) => {
            let mut m = HashMap::new();
            m.insert(
                "source_name".to_string(),
                LoroValue::String(mt.source_name.clone().into()),
            );
            m.insert(
                "partials".to_string(),
                resynth_partials_to_loro(&mt.partials),
            );
            m.insert(
                "noise_bands".to_string(),
                resynth_noise_to_loro(&mt.noise_bands),
            );
            im.insert("morph_target", LoroValue::Map(m.into()))?;
        }
        None => im.insert("morph_target", LoroValue::Null)?,
    }
    Ok(())
}

/// Whether the track's instrument is a kit sampler.
fn is_kit_track(t: &Track) -> bool {
    matches!(
        &t.kind,
        TrackKind::Instrument {
            instrument: Instrument::Sampler {
                mode: SamplerMode::Kit { .. },
            },
        }
    )
}

/// Whether the track is a melodic instrument track — `hum_to_notes`'s
/// target: any instrument track that is not a kit sampler (synth,
/// melodic sampler, slicer).
fn is_melodic_track(t: &Track) -> bool {
    matches!(
        &t.kind,
        TrackKind::Instrument { instrument }
            if !matches!(
                instrument,
                Instrument::Sampler {
                    mode: SamplerMode::Kit { .. },
                }
            )
    )
}

/// `land_hum`/`validate_hum_to_notes`'s track check: the id must
/// resolve to a melodic instrument track — unknown ids list all
/// tracks, audio/kit tracks list the melodic track ids with their
/// kinds.
fn melodic_track<'p>(project: &'p Project, track: &str) -> Result<&'p Track, CoreError> {
    let tr = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .ok_or_else(|| unknown_track_err(project, track))?;
    if is_melodic_track(tr) {
        Ok(tr)
    } else {
        Err(non_melodic_track_err(project, tr))
    }
}

/// `invalid_args` for `hum_to_notes` on a non-melodic track (a kit or
/// an audio track): names what the track is and lists the melodic
/// track ids with their kinds, or explains how to create one.
fn non_melodic_track_err(project: &Project, tr: &Track) -> CoreError {
    let melodic = project
        .tracks
        .iter()
        .filter(|t| is_melodic_track(t))
        .map(|t| {
            let TrackKind::Instrument { instrument } = &t.kind else {
                unreachable!("is_melodic_track is instrument-only")
            };
            format!("{} (\"{}\", {})", t.id, t.name, instrument_desc(instrument))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let what = match &tr.kind {
        TrackKind::Audio { .. } => "an audio track".to_string(),
        TrackKind::Instrument { instrument } => {
            format!("a {} track", instrument_desc(instrument))
        }
    };
    invalid_args(if melodic.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is {what} — hum_to_notes works on melodic instrument tracks (synth, melodic sampler, slicer). The project has none; create one with add_track: {{\"kind\":\"instrument\",\"instrument_preset\":\"synth_basic\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is {what} — hum_to_notes works on melodic instrument tracks (synth, melodic sampler, slicer). Melodic tracks: {melodic}",
            tr.id, tr.name
        )
    })
}

/// `land_beatbox`/`validate_beatbox_to_pattern`'s track check: the id
/// must resolve to a kit-sampler track and returns it with its pads —
/// unknown ids list all tracks, any other kind lists the kit track
/// ids.
fn kit_track_for<'p>(
    project: &'p Project,
    track: &str,
) -> Result<(&'p Track, &'p [Pad]), CoreError> {
    let tr = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .ok_or_else(|| unknown_track_err(project, track))?;
    match &tr.kind {
        TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Kit { pads },
                },
        } => Ok((tr, pads)),
        _ => Err(not_kit_track_err(project, tr)),
    }
}

/// `invalid_args` for `beatbox_to_pattern` on a non-kit track (audio
/// or another instrument): names what the track is and lists the kit
/// track ids, or explains how to create one.
fn not_kit_track_err(project: &Project, tr: &Track) -> CoreError {
    let kits = project
        .tracks
        .iter()
        .filter(|t| is_kit_track(t))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let what = match &tr.kind {
        TrackKind::Audio { .. } => "an audio track".to_string(),
        TrackKind::Instrument { instrument } => {
            format!("a {} track", instrument_desc(instrument))
        }
    };
    invalid_args(if kits.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is {what} — beatbox_to_pattern works on kit tracks. The project has no kit tracks; create one with add_track: {{\"kind\":\"instrument\",\"instrument_preset\":\"starter_kit\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is {what} — beatbox_to_pattern works on kit tracks. Kit tracks: {kits}",
            tr.id, tr.name
        )
    })
}

/// `land_capture`'s two flavors — the [`PatternOrigin`] it stamps,
/// the `numbered_name` prefix, and the commit label.
#[derive(Clone, Copy)]
enum CaptureKind {
    Hum,
    Transcribe,
    Beatbox,
}

impl CaptureKind {
    fn origin(self) -> PatternOrigin {
        match self {
            // shortcut: transcriptions reuse the Hum origin; add a variant if the UI needs to tell them apart.
            CaptureKind::Hum | CaptureKind::Transcribe => PatternOrigin::Hum,
            CaptureKind::Beatbox => PatternOrigin::Beatbox,
        }
    }

    fn name_prefix(self) -> &'static str {
        match self {
            CaptureKind::Hum => "Hum",
            CaptureKind::Transcribe => "Transcribed",
            CaptureKind::Beatbox => "Beatbox",
        }
    }

    fn commit_label(self) -> &'static str {
        match self {
            CaptureKind::Hum => "Hum to notes",
            CaptureKind::Transcribe => "Transcribe audio",
            CaptureKind::Beatbox => "Beatbox to pattern",
        }
    }
}

/// `land_beatbox`'s pad lookup: `label` → the kit pad its sample name
/// maps to — kick → a `kick*` pad, snare → `snare*`, hat → a `hat*`
/// pad, preferring non-open hats (the [`sample_kind`] classification
/// name search uses). An exact stem match wins over a kind-only
/// match, so plain `"kick"` beats `"kick_808"` and `"hat_closed"`
/// beats `"hat_open"`. A label with no matching pad errors and lists
/// the kit's pads so the host can say what to add.
fn beatbox_pad(track: &str, pads: &[Pad], label: BeatLabel) -> Result<u8, CoreError> {
    let kind = |p: &Pad| sample_kind(pad_label(&p.sample));
    let open_hat = |p: &Pad| {
        name_tokens(pad_label(&p.sample))
            .iter()
            .any(|t| t.contains("open"))
    };
    let (want, exact) = match label {
        BeatLabel::Kick => ("kick", "kick"),
        BeatLabel::Snare => ("snare", "snare"),
        BeatLabel::Hat => ("hat", "hat_closed"),
    };
    let key = pads
        .iter()
        .find(|p| pad_label(&p.sample) == exact)
        .or_else(|| {
            pads.iter()
                .find(|p| kind(p) == want && !(want == "hat" && open_hat(p)))
        })
        .or_else(|| pads.iter().find(|p| kind(p) == want))
        .map(|p| p.key);
    let Some(key) = key else {
        let label_name = match label {
            BeatLabel::Kick => "kick",
            BeatLabel::Snare => "snare",
            BeatLabel::Hat => "hat",
        };
        let known = pads
            .iter()
            .map(|p| format!("{} (key {}, \"{}\")", p.id, p.key, p.sample))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(invalid_args(if known.is_empty() {
            format!(
                "the kit on track \"{track}\" has no pads — beatbox_to_pattern maps hits onto pads whose sample names start with kick/snare/hat. Add them with add_pad: {{\"track\":\"{track}\",\"key\":36,\"sample\":\"kit:kick\"}}"
            )
        } else {
            format!(
                "the kit on track \"{track}\" has no pad for beatbox label \"{label_name}\" — pads map by sample name (kick*, snare*, hat*); re-sample a pad with update_pad. Pads on this kit: {known}"
            )
        }));
    };
    Ok(key)
}

/// `invalid_args` for a `show` target that is neither a pattern nor a
/// track: lists both kinds of valid ids so the caller can fix it.
fn unknown_view_target_err(project: &Project, target: &str) -> CoreError {
    let list = |items: Vec<String>| {
        if items.is_empty() {
            "none".to_string()
        } else {
            items.join(", ")
        }
    };
    let patterns = list(
        project
            .patterns
            .values()
            .map(|p| format!("{} (\"{}\")", p.id, p.name))
            .collect(),
    );
    let tracks = list(
        project
            .tracks
            .iter()
            .map(|t| format!("{} (\"{}\")", t.id, t.name))
            .collect(),
    );
    invalid_args(format!(
        "unknown view target \"{target}\". Valid targets are pattern ids ({patterns}) and track ids ({tracks}) — both are in get_context"
    ))
}

/// One ranked `search_samples` hit: the result JSON plus its sort keys.
struct SampleHit {
    /// The `{"name","source","kind",...}` object put in `results`.
    value: Value,
    /// Summed per-query-token score; higher ranks first.
    score: u32,
    /// Tie-break after score: 0 = starter kit, 1 = library folder.
    source_rank: u8,
    /// Display name; shorter then alphabetical wins remaining ties.
    name: String,
}

/// Valid `search_samples` `kind` filter values.
const SAMPLE_KINDS: &[&str] = &[
    "kick", "snare", "clap", "hat", "cymbal", "tom", "perc", "other",
];

/// Default `search_samples` result cap.
const SEARCH_DEFAULT_LIMIT: u64 = 50;
/// Maximum `search_samples` result cap.
const SEARCH_MAX_LIMIT: u64 = 200;
/// Library-folder walk caps: directories deeper than this many levels
/// below a library folder are not entered, and at most this many audio
/// files are collected per search.
const SEARCH_MAX_DEPTH: usize = 8;
const SEARCH_MAX_FILES: usize = 20_000;

/// Splits a name into lowercase alphanumeric runs:
/// `"Kick_808!"` → `["kick","808"]`. Used for both query and file stems.
fn name_tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Total name-match score of a stem against the query: every query
/// token must hit (exact stem token 3, either-is-a-prefix-of-the-other
/// 2, substring of the stem 1). `None` when any query token misses —
/// the item is then excluded from results.
fn name_score(query_tokens: &[String], stem: &str) -> Option<u32> {
    let stem_tokens = name_tokens(stem);
    let stem_lower = stem.to_lowercase();
    let mut total = 0;
    for qt in query_tokens {
        total += if stem_tokens.iter().any(|t| t == qt) {
            3
        } else if stem_tokens
            .iter()
            .any(|t| t.starts_with(qt.as_str()) || qt.starts_with(t.as_str()))
        {
            2
        } else if stem_lower.contains(qt.as_str()) {
            1
        } else {
            return None;
        };
    }
    Some(total)
}

/// Drum kind guessed from the name: kick|snare|clap|hat|cymbal|tom|
/// perc|other (`kick_808` → kick, `hat_open` → hat, `crash` → cymbal,
/// `rim`/`shaker`/`perc_*` → perc, anything unrecognized → other).
/// `pub` for the host's vibe search, which guesses folder hits' kinds
/// the same way name mode does (`rdaw_core::core::sample_kind`).
pub fn sample_kind(stem: &str) -> &'static str {
    let tokens = name_tokens(stem);
    let any = |pred: fn(&str) -> bool| tokens.iter().any(|t| pred(t));
    if any(|t| t.contains("kick")) {
        "kick"
    } else if any(|t| t.contains("snare")) {
        "snare"
    } else if any(|t| t.contains("clap")) {
        "clap"
    } else if any(|t| t.contains("hat")) {
        "hat"
    } else if any(|t| {
        t.contains("cymbal")
            || t.contains("crash")
            || t.contains("ride")
            || t.contains("splash")
            || t.contains("china")
    }) {
        "cymbal"
    } else if any(|t| t.starts_with("tom")) {
        "tom"
    } else if any(|t| {
        t.starts_with("perc")
            || t.starts_with("rim")
            || t.starts_with("shaker")
            || t.contains("conga")
            || t.contains("bongo")
            || t.contains("tamb")
            || t.contains("cowbell")
            || t.contains("clave")
    }) {
        "perc"
    } else {
        "other"
    }
}

/// Classifies a kit's pads for the dice mutators: `sample_kind` on the
/// pad's sample stem, with the hats split open/closed (the name says
/// "open") so hat swaps can pair them.
/// Resolves the dice `move` arg ("surprise" or a move this instrument
/// offers) and rolls it. Tries a couple of seeds, then (for "surprise")
/// the other moves, so a roll always changes something audible.
fn roll_move(
    active: &Pattern,
    kind: &dice::DiceKind,
    name: &str,
    (strength, seed): (f64, u64),
    pull: dice::TastePull,
    slot: &str,
) -> Result<(dice::DiceOut, dice::DiceMove), CoreError> {
    let offered = dice::DiceMove::for_kind(kind);
    let list = offered
        .iter()
        .map(|m| format!("\"{}\"", m.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let what = match kind {
        dice::DiceKind::Drums { .. } => "drum kit",
        dice::DiceKind::Melodic { .. } => "pitched instrument",
    };
    let order: Vec<dice::DiceMove> = if name == "surprise" {
        let mut v = offered.to_vec();
        let turn = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) as usize % v.len();
        v.rotate_left(turn);
        v
    } else {
        match dice::DiceMove::parse(name).filter(|m| offered.contains(m)) {
            Some(m) => vec![m],
            None => {
                return Err(invalid_args(format!(
                    "unknown move \"{name}\" for a {what}. Valid moves: {list}, or \"surprise\". Example: {{\"slot\":\"{slot}\",\"move\":\"{}\",\"strength\":0.5}}",
                    offered[0].as_str()
                )))
            }
        }
    };
    for &mv in &order {
        for k in 0..3u64 {
            if let Some(o) = dice::apply_move(active, kind, mv, strength, seed.wrapping_add(k)) {
                return Ok((taste_pull_move(active, o, mv, pull), mv));
            }
        }
    }
    Err(invalid_args(format!(
        "move \"{name}\" has nothing to change in this pattern ({} notes). Try another move: {list}, or \"surprise\"",
        active.notes.len()
    )))
}

/// The active taste profile steers a move like it steers classic rolls:
/// the notes the move wrote or changed lean 40% toward the profile's
/// velocity for the track's role, and Groove's swing leans 60% toward
/// the profile's mean swing.
fn taste_pull_move(
    active: &Pattern,
    o: dice::MoveOut,
    mv: dice::DiceMove,
    pull: dice::TastePull,
) -> dice::DiceOut {
    let mut notes = o.notes;
    let mut swing = o.swing;
    let mut taste_used = false;
    if let Some(target) = pull.vel.filter(|v| v.is_finite()) {
        let target = target.clamp(0.0, 1.0);
        let before: std::collections::HashSet<_> =
            active.notes.iter().map(dice::fingerprint).collect();
        for n in notes
            .iter_mut()
            .filter(|n| !before.contains(&dice::fingerprint(n)))
        {
            n.vel = (n.vel + (target - n.vel) * 0.4).clamp(0.0, 1.0);
            taste_used = true;
        }
    }
    if mv == dice::DiceMove::Groove {
        if let Some(mean) = pull.swing.filter(|s| s.is_finite()) {
            swing = (swing + (mean - swing) * 0.6).clamp(0.0, 0.75);
            taste_used = true;
        }
    }
    dice::DiceOut {
        notes,
        swing,
        taste_used,
    }
}

fn dice_drum_pads(pads: &[Pad]) -> Vec<dice::DrumPad> {
    pads.iter()
        .map(|p| {
            let stem = pad_label(&p.sample);
            let open = name_tokens(stem).iter().any(|t| t.contains("open"));
            let kind = match sample_kind(stem) {
                "kick" => dice::DrumKind::Kick,
                "snare" => dice::DrumKind::Snare,
                "clap" => dice::DrumKind::Clap,
                "hat" if open => dice::DrumKind::HatOpen,
                "hat" => dice::DrumKind::HatClosed,
                "cymbal" => dice::DrumKind::Cymbal,
                "tom" => dice::DrumKind::Tom,
                "perc" => dice::DrumKind::Perc,
                _ => dice::DrumKind::Other,
            };
            dice::DrumPad { key: p.key, kind }
        })
        .collect()
}

/// Whether the path has an audio extension `search_samples` indexes:
/// `.wav`/`.aif`/`.aiff`/`.flac`/`.mp3`/`.ogg`, case-insensitive.
fn is_audio_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase);
    matches!(
        ext.as_deref(),
        Some("wav" | "aif" | "aiff" | "flac" | "mp3" | "ogg")
    )
}

/// The optional pad fields `add_pad`/`update_pad` share: `None` means
/// "write the default" for `add_pad` and "leave unchanged" for
/// `update_pad`.
#[derive(Debug, Clone, Default)]
struct PadArgs {
    key: Option<u64>,
    sample: Option<String>,
    gain_db: Option<f64>,
    pan: Option<f64>,
    pitch: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
    attack_ms: Option<f64>,
    decay_ms: Option<f64>,
    sustain: Option<f64>,
    release_ms: Option<f64>,
    choke: Option<u64>,
    mode: Option<PadMode>,
    mute: Option<bool>,
    solo: Option<bool>,
}

impl PadArgs {
    /// Whether at least one field is set (`update_pad` requires one).
    fn any(&self) -> bool {
        self.key.is_some()
            || self.sample.is_some()
            || self.gain_db.is_some()
            || self.pan.is_some()
            || self.pitch.is_some()
            || self.start.is_some()
            || self.end.is_some()
            || self.attack_ms.is_some()
            || self.decay_ms.is_some()
            || self.sustain.is_some()
            || self.release_ms.is_some()
            || self.choke.is_some()
            || self.mode.is_some()
            || self.mute.is_some()
            || self.solo.is_some()
    }
}

/// The pads of the kit sampler on track `track` in the materialized
/// project. Unknown track ids error via `unknown_kit_track_err`; a
/// track whose instrument is not a kit sampler errors via
/// `non_kit_track_err` — pad commands only work on kits.
fn kit_track_pads<'p>(project: &'p Project, track: &str) -> Result<&'p [Pad], CoreError> {
    let tr = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .ok_or_else(|| unknown_kit_track_err(project, track))?;
    let TrackKind::Instrument { instrument } = &tr.kind else {
        return Err(not_instrument_track_err(project, tr));
    };
    match instrument {
        Instrument::Sampler {
            mode: SamplerMode::Kit { pads },
        } => Ok(pads),
        _ => Err(non_kit_track_err(project, tr, instrument)),
    }
}

/// Validates every `Some` field of `args` against the pad ranges.
/// Out-of-range args are errors (never clamps) naming the field and
/// its range.
fn check_pad_args(args: &PadArgs, audio: &BTreeMap<String, AudioFile>) -> Result<(), CoreError> {
    if let Some(key) = args.key {
        if key > 127 {
            return Err(invalid_args(format!(
                "key must be a MIDI note 0–127 (got {key}). Example: {{\"key\":36}}"
            )));
        }
    }
    if let Some(sample) = &args.sample {
        if !audio.contains_key(sample) {
            check_pad_sample(sample).map_err(|e| {
                if audio.is_empty() {
                    return e;
                }
                let ids = audio
                    .iter()
                    .map(|(id, f)| format!("\"{id}\" ({})", f.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                invalid_args(format!(
                    "{}. Imported audio ids also work: {ids}",
                    e.message
                ))
            })?;
        }
    }
    check_pad_range("gain_db", args.gain_db, PAD_GAIN_MIN_DB, PAD_GAIN_MAX_DB)?;
    check_pad_range("pan", args.pan, PAD_PAN_MIN, PAD_PAN_MAX)?;
    check_pad_range("pitch", args.pitch, PAD_PITCH_MIN, PAD_PITCH_MAX)?;
    check_pad_range("start", args.start, 0.0, 1.0)?;
    check_pad_range("end", args.end, 0.0, 1.0)?;
    check_pad_range("attack_ms", args.attack_ms, 0.0, PAD_ATTACK_MAX_MS)?;
    check_pad_range("decay_ms", args.decay_ms, 0.0, PAD_DECAY_MAX_MS)?;
    check_pad_range("sustain", args.sustain, 0.0, 1.0)?;
    check_pad_range("release_ms", args.release_ms, 0.0, PAD_RELEASE_MAX_MS)?;
    if let Some(choke) = args.choke {
        if choke > PAD_CHOKE_MAX {
            return Err(invalid_args(format!(
                "choke must be a choke group 0–{PAD_CHOKE_MAX}, where 0 means none (got {choke}). Example: {{\"choke\":1}}"
            )));
        }
    }
    Ok(())
}

/// `invalid_args` when a provided pad field is non-finite or outside
/// `min`..=`max`, naming the field and its range.
fn check_pad_range(field: &str, v: Option<f64>, min: f64, max: f64) -> Result<(), CoreError> {
    if let Some(v) = v {
        if !v.is_finite() || !(min..=max).contains(&v) {
            return Err(invalid_args(format!(
                "{field} must be between {min} and {max} (got {v})"
            )));
        }
    }
    Ok(())
}

/// `sample` must be a `"kit:<name>"` starter-kit ref — imported-audio
/// refs arrive with `import_audio`, and folder paths are never stored
/// in the doc (peers must never receive local paths).
fn check_pad_sample(sample: &str) -> Result<(), CoreError> {
    if let Some(name) = sample.strip_prefix("kit:") {
        if STARTER_KIT.iter().any(|(_, n, _)| *n == name) {
            return Ok(());
        }
    }
    let valid = STARTER_KIT
        .iter()
        .map(|(_, name, _)| format!("kit:{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(invalid_args(format!(
        "unknown sample \"{sample}\". Valid sample refs: {valid}. Imported audio refs arrive with import_audio; file paths are never stored"
    )))
}

/// `Some(error)` when `key` is already used on the kit, listing the
/// used keys and pointing at `update_pad` (the fix when the caller
/// meant to change the existing pad). `exclude` skips the pad being
/// updated so keeping its own key is not a conflict.
fn duplicate_pad_key_err(
    track: &str,
    pads: &[Pad],
    key: u8,
    exclude: Option<&str>,
) -> Option<CoreError> {
    let owner = pads
        .iter()
        .find(|p| p.key == key && Some(p.id.as_str()) != exclude)?;
    let used = pads
        .iter()
        .map(|p| p.key.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Some(invalid_args(format!(
        "key {key} is already used by pad \"{owner}\" on track \"{track}\". Used keys: {used}. To change that pad use update_pad: {{\"track\":\"{track}\",\"pad\":\"{owner}\",\"key\":<new key>}}",
        owner = owner.id
    )))
}

/// `invalid_args` for a pad command on an unknown track: lists the
/// kit-sampler track ids — the only kind `add_pad`/`update_pad`/
/// `remove_pad`/`audition_note` accept.
fn unknown_kit_track_err(project: &Project, track: &str) -> CoreError {
    let kits = project
        .tracks
        .iter()
        .filter(|t| is_kit_track(t))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if project.tracks.is_empty() {
        format!(
            "unknown kit-sampler track \"{track}\": the project has no tracks yet. Create one first with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else if kits.is_empty() {
        format!(
            "unknown kit-sampler track \"{track}\": the project has no kit tracks. Create one with add_track: {{\"kind\":\"instrument\",\"instrument_preset\":\"starter_kit\"}}"
        )
    } else {
        format!("unknown kit-sampler track \"{track}\". Kit tracks: {kits}")
    })
}

/// `invalid_args` for a pad command on a track whose instrument is not
/// a kit sampler: names the track's actual instrument and lists the
/// kit tracks that would work.
fn non_kit_track_err(project: &Project, tr: &Track, instrument: &Instrument) -> CoreError {
    let kits = project
        .tracks
        .iter()
        .filter(|t| is_kit_track(t))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let what = instrument_desc(instrument);
    invalid_args(if kits.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is a {what}, not a kit sampler — this command only works on kit tracks. The project has no kit tracks; create one with add_track: {{\"kind\":\"instrument\",\"instrument_preset\":\"starter_kit\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is a {what}, not a kit sampler — this command only works on kit tracks. Kit tracks: {kits}",
            tr.id, tr.name
        )
    })
}

/// Whether the track's instrument is a slicer.
fn is_slicer_track(t: &Track) -> bool {
    matches!(
        &t.kind,
        TrackKind::Instrument {
            instrument: Instrument::Slicer { .. },
        }
    )
}

/// The slicer fields `set_slice_markers`/`auto_slice` validate and
/// write: `(track, audio id, current markers, root_key)` of the
/// track's `Instrument::Slicer`. Shared error contract: unknown id →
/// [`unknown_track_err`], a non-instrument track →
/// [`not_instrument_track_err`], another instrument →
/// [`non_slicer_track_err`].
fn slicer_parts<'p>(
    project: &'p Project,
    track: &str,
) -> Result<(&'p Track, &'p str, &'p [f64], u8), CoreError> {
    let tr = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .ok_or_else(|| unknown_track_err(project, track))?;
    let TrackKind::Instrument { instrument } = &tr.kind else {
        return Err(not_instrument_track_err(project, tr));
    };
    let Instrument::Slicer {
        audio,
        markers_sec,
        root_key,
        ..
    } = instrument
    else {
        return Err(non_slicer_track_err(project, tr, instrument));
    };
    Ok((tr, audio, markers_sec, *root_key))
}

/// The slicer's audio file in `project.audio` — the shared
/// `set_slice_markers`/`auto_slice` dangling-id error: names the
/// track and the fix (`set_instrument` preset `"slicer"` with a valid
/// audio id; the imported ids are listed).
fn slicer_audio_file<'p>(
    project: &'p Project,
    track: &str,
    audio: &str,
) -> Result<&'p AudioFile, CoreError> {
    project.audio.get(audio).ok_or_else(|| {
        invalid_args(format!(
            "the slicer on track \"{track}\" references audio \"{audio}\", which is not in project.audio — re-set it with set_instrument: {{\"track\":\"{track}\",\"preset\":\"slicer\",\"audio\":\"<audio_id>\"}}. Imported audio: {}",
            audio_id_list(project)
        ))
    })
}

/// `invalid_args` for `set_slice_markers` on a track whose instrument
/// is not a slicer: names the track's actual instrument, says to
/// `set_instrument` preset `"slicer"` first, and lists the slicer
/// tracks that would work.
fn non_slicer_track_err(project: &Project, tr: &Track, instrument: &Instrument) -> CoreError {
    let slicers = project
        .tracks
        .iter()
        .filter(|t| is_slicer_track(t))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let what = instrument_desc(instrument);
    let how = format!(
        "set one first with set_instrument: {{\"track\":\"{}\",\"preset\":\"slicer\",\"audio\":\"<audio_id>\"}}",
        tr.id
    );
    invalid_args(if slicers.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is a {what}, not a slicer — this command only works on slicer tracks; {how}. The project has no slicer tracks yet",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is a {what}, not a slicer — this command only works on slicer tracks; {how}. Slicer tracks: {slicers}",
            tr.id, tr.name
        )
    })
}

/// `invalid_args` for `set_instrument` preset `"slicer"` with no
/// `audio` arg: the slicer needs an imported file to chop, so the
/// error lists the imported audio ids (or how to import one).
fn slicer_needs_audio_err(project: &Project) -> CoreError {
    invalid_args(format!(
        "preset \"slicer\" needs an \"audio\" arg — an audio id from import_audio. Imported audio: {}. Example: {{\"track\":\"<track_id>\",\"preset\":\"slicer\",\"audio\":\"<audio_id>\"}}",
        audio_id_list(project)
    ))
}

/// The imported audio ids for error messages: `id ("name")` pairs, or
/// the import hint when the project has none.
fn audio_id_list(project: &Project) -> String {
    let known = project
        .audio
        .values()
        .map(|a| format!("{} (\"{}\")", a.id, a.name))
        .collect::<Vec<_>>()
        .join(", ");
    if known.is_empty() {
        "none — import a file first with import_audio: {\"path\":\"/abs/file.wav\"}".to_string()
    } else {
        known
    }
}

/// `invalid_args` for a pad id not on this kit: lists the kit's pads
/// with their keys and samples (or how to add the first pad).
fn unknown_pad_err(track: &str, pads: &[Pad], pad: &str) -> CoreError {
    let known = pads
        .iter()
        .map(|p| format!("{} (key {}, \"{}\")", p.id, p.key, p.sample))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown pad \"{pad}\" on track \"{track}\": the kit has no pads. Add one with add_pad: {{\"track\":\"{track}\",\"key\":60,\"sample\":\"kit:kick\"}}"
        )
    } else {
        format!("unknown pad \"{pad}\" on track \"{track}\". Pads on this kit: {known}")
    })
}

/// `invalid_args` for `audition_note`'s `track` arg when no track has
/// the id: lists the instrument track ids it could have meant (an
/// audition works on any instrument track, not just kits).
fn audition_track_err(project: &Project, track: &str) -> CoreError {
    let instruments = project
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Instrument { .. }))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if instruments.is_empty() {
        format!(
            "unknown instrument track \"{track}\": the project has no instrument tracks. Create one with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else {
        format!("unknown instrument track \"{track}\". Instrument tracks: {instruments}")
    })
}

/// `invalid_args` for `audition_note` on a melodic sampler whose
/// `sample` cannot play today (playback resolves `kit:` refs only):
/// names `set_instrument_param`, the command that picks one.
fn melodic_no_sample_err(tr: &Track, sample: &str) -> CoreError {
    let valid = STARTER_KIT
        .iter()
        .map(|(_, name, _)| format!("kit:{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(format!(
        "the melodic sampler on track \"{}\" (\"{}\") has no playable sample (\"{sample}\") — pick a starter-kit sample first with set_instrument_param: {{\"track\":\"{}\",\"param\":\"sample\",\"value\":\"kit:snare\"}}. Valid refs: {valid}",
        tr.id, tr.name, tr.id
    ))
}

/// `invalid_args` for `audition_note` when `key` maps to no pad on the
/// kit: lists the kit's keys (or how to add the first pad).
fn unmapped_key_err(track: &str, pads: &[Pad], key: u8) -> CoreError {
    let keys = pads
        .iter()
        .map(|p| p.key.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if keys.is_empty() {
        format!(
            "key {key} has no pad on track \"{track}\": the kit has no pads. Add one with add_pad: {{\"track\":\"{track}\",\"key\":{key},\"sample\":\"kit:kick\"}}"
        )
    } else {
        format!("key {key} has no pad on track \"{track}\". Keys on this kit: {keys}")
    })
}

/// `list_library_dir` entry cap — enough for any sane sample folder,
/// small enough for an LLM reply.
const LIBRARY_DIR_MAX: usize = 2000;

/// A pad's human name: the imported file's name for an audio-id
/// sample, else [`pad_label`].
fn pad_display(audio: &BTreeMap<String, AudioFile>, sample: &str) -> String {
    audio
        .get(sample)
        .map_or_else(|| pad_label(sample).to_string(), |f| f.name.clone())
}

/// Short pad label for commit messages: the kit sample name without
/// its `kit:` prefix (a non-kit ref is used as-is).
fn pad_label(sample: &str) -> &str {
    sample.strip_prefix("kit:").unwrap_or(sample)
}

/// The map of the track with `track_id` inside a commit — the shared
/// navigation `pads_container`, `synth_params_map`,
/// `melodic_mode_map` and `set_instrument` build on. A missing track
/// errors (`ArgErr`): commands already validated the id.
pub(crate) fn track_map(root: &LoroMap, track_id: &str) -> LoroResult<LoroMap> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    for i in 0..tracks.len() {
        let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) else {
            continue;
        };
        let is_track = matches!(
            tm.get("id"),
            Some(ValueOrContainer::Value(LoroValue::String(id)))
                if id.as_str() == track_id
        );
        if is_track {
            return Ok(tm);
        }
    }
    Err(LoroError::ArgErr(
        format!("track \"{track_id}\" is missing").into(),
    ))
}

/// The track's `instrument` [`LoroMap`] inside a commit; a missing or
/// non-map instrument errors.
fn instrument_map(root: &LoroMap, track_id: &str) -> LoroResult<LoroMap> {
    let tm = track_map(root, track_id)?;
    match tm.get("instrument") {
        Some(ValueOrContainer::Container(Container::Map(im))) => Ok(im),
        _ => Err(LoroError::ArgErr(
            format!("track \"{track_id}\" has no instrument map").into(),
        )),
    }
}

/// Writes a [`Strip`] into a strip map — the layout `doc::read_strip`
/// materializes: `volume_db`/`pan` scalars, a `sends` map and an `fx`
/// `LoroMovableList`. `mute_solo` also writes the `mute`/`solo` keys —
/// return and master strips carry them; a track's strip does not (the
/// track's own fields stay authoritative, so the strip map keeps no
/// second copy). All child containers are created mergeable so
/// concurrent first writes on two peers merge instead of one side
/// winning.
pub(crate) fn write_strip(sm: &LoroMap, strip: &Strip, mute_solo: bool) -> LoroResult<()> {
    sm.insert("volume_db", strip.volume_db)?;
    sm.insert("pan", strip.pan)?;
    if mute_solo {
        sm.insert("mute", strip.mute)?;
        sm.insert("solo", strip.solo)?;
    }
    let sends = sm.ensure_mergeable_map("sends")?;
    for (ret, db) in &strip.sends {
        sends.insert(ret, *db)?;
    }
    let fx = sm.ensure_mergeable_movable_list("fx")?;
    for (i, e) in strip.fx.iter().enumerate() {
        let em = fx.insert_container(i, LoroMap::new())?;
        write_effect(&em, e)?;
    }
    Ok(())
}

/// Writes one [`Effect`] into a fresh map — `write_strip`'s per-slot
/// counterpart (`id`, `kind`, `params` map, `bypass`, `sidechain`).
fn write_effect(em: &LoroMap, fx: &Effect) -> LoroResult<()> {
    em.insert("id", fx.id.clone())?;
    em.insert("kind", fx.kind.as_str())?;
    let pm = em.ensure_mergeable_map("params")?;
    for (k, v) in &fx.params {
        pm.insert(k, *v)?;
    }
    if let Some(p) = &fx.plugin {
        write_plugin_ref(em, p)?;
    }
    if let Some(pan) = &fx.pandora {
        em.insert("pandora_source", pan.source.clone())?;
        em.insert("pandora_name", pan.name.clone())?;
        em.insert(
            "pandora_preset_id",
            pan.preset_id
                .clone()
                .map_or(LoroValue::Null, |s| LoroValue::String(s.into())),
        )?;
    }
    em.insert("bypass", fx.bypass)?;
    em.insert(
        "sidechain",
        fx.sidechain
            .clone()
            .map_or(LoroValue::Null, |s| LoroValue::String(s.into())),
    )
}

/// Writes a [`PluginRef`]'s `uid`/`name`/`state` keys.
pub(crate) fn write_plugin_ref(m: &LoroMap, p: &PluginRef) -> LoroResult<()> {
    m.insert("uid", p.uid.clone())?;
    m.insert("name", p.name.clone())?;
    match &p.state {
        Some(s) => m.insert("state", s.clone()),
        None => Ok(()),
    }
}

/// The doc map of a plugin slot inside a commit: the effect's map, or
/// the track's `instrument` map.
fn plugin_map(
    root: &LoroMap,
    id: &str,
    target: Option<&StripTarget>,
    master_seed: &Strip,
) -> LoroResult<LoroMap> {
    match target {
        Some(t) => effect_map(&fx_list(root, t, master_seed)?, id),
        None => instrument_map(root, id),
    }
}

/// Appends one return-bus map `{id, name, strip}` to the `returns`
/// movable list.
pub(crate) fn write_return_bus(returns: &LoroMovableList, bus: &ReturnBus) -> LoroResult<()> {
    let rm = returns.insert_container(returns.len(), LoroMap::new())?;
    rm.insert("id", bus.id.clone())?;
    rm.insert("name", bus.name.clone())?;
    let sm = rm.ensure_mergeable_map(K_STRIP)?;
    write_strip(&sm, &bus.strip, true)
}

/// Writes one [`AutomationLane`] into a fresh map — the layout
/// `doc::read_automation` materializes: `id` scalar, `target` a plain
/// value map (a lane's target never changes), `points` a plain value
/// list of `{ticks, value}` maps replaced wholesale by
/// `set_automation_points`.
fn write_automation_lane(lm: &LoroMap, lane: &AutomationLane) -> LoroResult<()> {
    lm.insert("id", lane.id.clone())?;
    lm.insert("target", automation_target_value(&lane.target))?;
    lm.insert("points", automation_points_value(&lane.points))
}

/// An [`AutomationTarget`] as the plain `{"kind":…}` value map the doc
/// stores (the same shape `add_automation_lane` takes on the wire).
fn automation_target_value(target: &AutomationTarget) -> LoroValue {
    let s = |v: &str| LoroValue::String(v.into());
    let fields: Vec<(String, LoroValue)> = match target {
        AutomationTarget::Volume => vec![("kind".to_string(), s("volume"))],
        AutomationTarget::Pan => vec![("kind".to_string(), s("pan"))],
        AutomationTarget::Send { return_id } => vec![
            ("kind".to_string(), s("send")),
            ("return_id".to_string(), s(return_id)),
        ],
        AutomationTarget::InstrumentParam { param } => vec![
            ("kind".to_string(), s("instrument_param")),
            ("param".to_string(), s(param)),
        ],
        AutomationTarget::EffectParam { effect, param } => vec![
            ("kind".to_string(), s("effect_param")),
            ("effect".to_string(), s(effect)),
            ("param".to_string(), s(param)),
        ],
    };
    LoroValue::Map(fields.into())
}

/// A lane's breakpoints as the plain `[{ticks, value}]` value list the
/// doc stores — already sorted and validated by `set_automation_points`.
fn automation_points_value(points: &[AutomationPoint]) -> LoroValue {
    LoroValue::List(
        points
            .iter()
            .map(|p| {
                LoroValue::Map(
                    vec![
                        ("ticks".to_string(), LoroValue::I64(p.ticks as i64)),
                        ("value".to_string(), LoroValue::Double(p.value)),
                    ]
                    .into(),
                )
            })
            .collect(),
    )
}

/// `seed_default_project`'s mixer write inside the Drums-track commit:
/// `buses` onto the `returns` movable list and `master` as the root
/// strip map — the doc's first state already carries the stock mixer.
fn seed_default_mixer(root: &LoroMap, buses: &[ReturnBus], master: &Strip) -> LoroResult<()> {
    let returns = root.ensure_mergeable_movable_list(K_RETURNS)?;
    for bus in buses {
        write_return_bus(&returns, bus)?;
    }
    let mm = root.ensure_mergeable_map(K_MASTER)?;
    write_strip(&mm, master, true)
}

/// Which strip `set_track_volume`/`set_track_pan` write: a track's, a
/// return bus's, or the master strip.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StripTarget {
    /// `project.tracks[].strip` — the track's `strip` map.
    Track(String),
    /// `project.returns[].strip` — the bus's `strip` map.
    Return(String),
    /// `project.master` — the root `master` map itself.
    Master,
}

/// Resolves the `track` arg of `set_track_volume`/`set_track_pan`:
/// `"master"` → the master strip, a track id → that track's strip, a
/// return-bus id → that bus's strip. Anything else errors listing the
/// valid ids.
fn resolve_strip_target(project: &Project, target: &str) -> Result<StripTarget, CoreError> {
    if target == "master" {
        return Ok(StripTarget::Master);
    }
    if project.tracks.iter().any(|t| t.id == target) {
        return Ok(StripTarget::Track(target.to_string()));
    }
    if project.returns.iter().any(|r| r.id == target) {
        return Ok(StripTarget::Return(target.to_string()));
    }
    Err(unknown_strip_err(project, target))
}

/// The materialized [`Strip`] a resolved [`StripTarget`] points at —
/// the id was validated by `resolve_strip_target`.
fn strip_of<'p>(project: &'p Project, target: &StripTarget) -> &'p Strip {
    match target {
        StripTarget::Master => &project.master,
        StripTarget::Track(id) => project
            .tracks
            .iter()
            .find(|t| &t.id == id)
            .map(|t| &t.strip)
            .expect("resolve_strip_target validated the track id"),
        StripTarget::Return(id) => project
            .returns
            .iter()
            .find(|r| &r.id == id)
            .map(|r| &r.strip)
            .expect("resolve_strip_target validated the return id"),
    }
}

/// The commit-label name of a strip target: the track's or return's
/// display name in quotes, or `master`.
fn strip_label(project: &Project, target: &StripTarget) -> String {
    match target {
        StripTarget::Master => "master".to_string(),
        StripTarget::Track(id) => project
            .tracks
            .iter()
            .find(|t| &t.id == id)
            .map_or_else(|| format!("track \"{id}\""), |t| format!("\"{}\"", t.name)),
        StripTarget::Return(id) => project.returns.iter().find(|r| &r.id == id).map_or_else(
            || format!("return \"{id}\""),
            |r| format!("return \"{}\"", r.name),
        ),
    }
}

/// The strip [`LoroMap`] a [`StripTarget`] writes inside a commit — a
/// track's or return bus's `strip` child, or the root `master` map.
/// A track/return strip map absent in the doc (pre-M9 or hostile) is
/// created and materializes to the same defaults plus the new key; a
/// master map absent in the doc materializes the STOCK master, so it
/// is seeded whole from `master_seed` first — a lone scalar write
/// would otherwise drop its limiter.
fn strip_map(root: &LoroMap, target: &StripTarget, master_seed: &Strip) -> LoroResult<LoroMap> {
    match target {
        StripTarget::Track(id) => track_map(root, id)?.ensure_mergeable_map(K_STRIP),
        StripTarget::Return(id) => return_map(root, id)?.ensure_mergeable_map(K_STRIP),
        StripTarget::Master => match root.get(K_MASTER) {
            Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
            _ => {
                let m = root.ensure_mergeable_map(K_MASTER)?;
                write_strip(&m, master_seed, true)?;
                Ok(m)
            }
        },
    }
}

/// The map of the return bus with `return_id` inside a commit — the
/// `returns`-list counterpart of `track_map`. A missing bus errors
/// (`ArgErr`): commands already validated the id.
fn return_map(root: &LoroMap, return_id: &str) -> LoroResult<LoroMap> {
    let returns = root.ensure_mergeable_movable_list(K_RETURNS)?;
    for i in 0..returns.len() {
        let Some(ValueOrContainer::Container(Container::Map(rm))) = returns.get(i) else {
            continue;
        };
        let is_return = matches!(
            rm.get("id"),
            Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == return_id
        );
        if is_return {
            return Ok(rm);
        }
    }
    Err(LoroError::ArgErr(
        format!("return \"{return_id}\" is missing").into(),
    ))
}

/// Deletes `return_id`'s key from the `sends` map of every strip —
/// every track, every remaining return bus and the master strip.
/// `remove_return` runs it inside the delete commit so no dangling
/// send survives the bus and one undo restores the lot.
fn drop_send_everywhere(root: &LoroMap, return_id: &str) -> LoroResult<()> {
    let mut strips = Vec::new();
    for key in [K_TRACKS, K_RETURNS] {
        let ml = root.ensure_mergeable_movable_list(key)?;
        for i in 0..ml.len() {
            let Some(ValueOrContainer::Container(Container::Map(m))) = ml.get(i) else {
                continue;
            };
            if let Some(ValueOrContainer::Container(Container::Map(sm))) = m.get(K_STRIP) {
                strips.push(sm);
            }
        }
    }
    if let Some(ValueOrContainer::Container(Container::Map(mm))) = root.get(K_MASTER) {
        strips.push(mm);
    }
    for sm in strips {
        if let Some(ValueOrContainer::Container(Container::Map(sends))) = sm.get("sends") {
            if sends.get(return_id).is_some() {
                sends.delete(return_id)?;
            }
        }
    }
    Ok(())
}

/// The `fx` movable list of the strip `target` resolves to inside a
/// commit — the same container `write_strip` creates.
fn fx_list(
    root: &LoroMap,
    target: &StripTarget,
    master_seed: &Strip,
) -> LoroResult<LoroMovableList> {
    strip_map(root, target, master_seed)?.ensure_mergeable_movable_list("fx")
}

/// Whether an `fx`-list element materializes into [`Strip::fx`] — a
/// map with a non-empty string `id` and a known `kind` (the filter
/// `doc::read_effect` applies). Used to map a materialized chain
/// index onto a doc-list position.
fn fx_element_materializes(el: &ValueOrContainer) -> bool {
    let ValueOrContainer::Container(Container::Map(m)) = el else {
        return false;
    };
    let has_id = matches!(
        m.get("id"),
        Some(ValueOrContainer::Value(LoroValue::String(ref id))) if !id.is_empty()
    );
    let kind_ok = matches!(
        m.get("kind"),
        Some(ValueOrContainer::Value(LoroValue::String(ref k)))
            if EffectKind::parse(k.as_str()).is_some()
    );
    let plugin_ok = match m.get("kind") {
        Some(ValueOrContainer::Value(LoroValue::String(ref k))) if k.as_str() == "plugin" => {
            matches!(
                m.get("uid"),
                Some(ValueOrContainer::Value(LoroValue::String(ref u)))
                    if u.len() == 32 && u.bytes().all(|b| b.is_ascii_hexdigit())
            )
        }
        _ => true,
    };
    has_id && kind_ok && plugin_ok
}

/// The doc positions of an `fx` list's materializable elements, in
/// order — materialized index `i` lives at `positions[i]`; `index ==
/// positions.len()` appends at the doc end.
fn materializable_fx_positions(fx: &LoroMovableList) -> Vec<usize> {
    let mut positions = Vec::new();
    for i in 0..fx.len() {
        if fx.get(i).is_some_and(|el| fx_element_materializes(&el)) {
            positions.push(i);
        }
    }
    positions
}

/// The doc position of effect `id` in the `fx` list (first match) —
/// how effect commands find their slot inside a commit without
/// trusting a materialized index.
fn fx_pos_of(fx: &LoroMovableList, effect_id: &str) -> Option<usize> {
    (0..fx.len()).find(|&i| {
        matches!(
            fx.get(i),
            Some(ValueOrContainer::Container(Container::Map(ref m)))
                if matches!(m.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == effect_id)
        )
    })
}

/// The [`LoroMap`] of effect `id` inside the `fx` list; `ArgErr` when
/// absent (commands already validated the id against the
/// materialized strip).
fn effect_map(fx: &LoroMovableList, effect_id: &str) -> LoroResult<LoroMap> {
    fx_pos_of(fx, effect_id)
        .and_then(|i| fx.get(i))
        .and_then(|el| match el {
            ValueOrContainer::Container(Container::Map(m)) => Some(m),
            _ => None,
        })
        .ok_or_else(|| LoroError::ArgErr(format!("effect \"{effect_id}\" is missing").into()))
}

/// The track's `automation` movable list inside a commit — the same
/// container `add_automation_lane` creates.
fn automation_lane_list(root: &LoroMap, track_id: &str) -> LoroResult<LoroMovableList> {
    track_map(root, track_id)?.ensure_mergeable_movable_list(K_AUTOMATION)
}

/// The doc position of lane `id` in the `automation` list (first
/// match) — how automation commands find their lane inside a commit
/// without trusting a materialized index.
fn automation_lane_pos(lanes: &LoroMovableList, lane_id: &str) -> Option<usize> {
    (0..lanes.len()).find(|&i| {
        matches!(
            lanes.get(i),
            Some(ValueOrContainer::Container(Container::Map(ref m)))
                if matches!(m.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == lane_id)
        )
    })
}

/// The [`LoroMap`] of lane `id` on track `track_id` inside a commit;
/// `ArgErr` when absent (commands already validated both ids against
/// the materialized track).
fn automation_lane_map(root: &LoroMap, track_id: &str, lane_id: &str) -> LoroResult<LoroMap> {
    let lanes = automation_lane_list(root, track_id)?;
    automation_lane_pos(&lanes, lane_id)
        .and_then(|i| lanes.get(i))
        .and_then(|el| match el {
            ValueOrContainer::Container(Container::Map(m)) => Some(m),
            _ => None,
        })
        .ok_or_else(|| {
            LoroError::ArgErr(format!("automation lane \"{lane_id}\" is missing").into())
        })
}

/// A lane map's `target` spec → its string fields — the write side's
/// silent counterpart of `doc::read_target_fields`: reads both the
/// plain value map commands write and a container map a remote peer
/// could have produced. `None` when `target` is absent or not a map.
fn automation_target_fields(lm: &LoroMap) -> Option<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    match lm.get("target") {
        Some(ValueOrContainer::Value(LoroValue::Map(mv))) => {
            for (k, v) in mv.iter() {
                if let LoroValue::String(s) = v {
                    fields.insert(k.clone(), s.to_string());
                }
            }
        }
        Some(ValueOrContainer::Container(Container::Map(cm))) => {
            cm.for_each(|k, voc| {
                if let ValueOrContainer::Value(LoroValue::String(s)) = &voc {
                    fields.insert(k.to_string(), s.to_string());
                }
            });
        }
        _ => return None,
    }
    Some(fields)
}

/// Whether `el` is a lane map whose `target` fields satisfy `drop`.
fn automation_lane_drops(
    el: &Option<ValueOrContainer>,
    drop: &dyn Fn(&BTreeMap<String, String>) -> bool,
) -> bool {
    let Some(ValueOrContainer::Container(Container::Map(lm))) = el else {
        return false;
    };
    automation_target_fields(lm).is_some_and(|f| drop(&f))
}

/// Deletes every automation lane on track map `tm` whose `target`
/// fields satisfy `drop` — `remove_effect` (the deleted effect's
/// effect-param lanes), `remove_return` (send lanes to the deleted
/// return, on every track) and `set_instrument` (instrument-param
/// lanes the new body no longer has) run it inside their commit so a
/// lane never survives a dangling target. Elements are visited
/// back-to-front so `delete` does not shift the positions still to
/// check; both the movable list commands write and a plain list a
/// remote peer could have written are swept.
fn drop_automation_lanes_where(
    tm: &LoroMap,
    drop: &dyn Fn(&BTreeMap<String, String>) -> bool,
) -> LoroResult<()> {
    match tm.get(K_AUTOMATION) {
        Some(ValueOrContainer::Container(Container::MovableList(lanes))) => {
            for i in (0..lanes.len()).rev() {
                if automation_lane_drops(&lanes.get(i), drop) {
                    lanes.delete(i, 1)?;
                }
            }
        }
        Some(ValueOrContainer::Container(Container::List(lanes))) => {
            for i in (0..lanes.len()).rev() {
                if automation_lane_drops(&lanes.get(i), drop) {
                    lanes.delete(i, 1)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// `remove_return`'s lane sweep — the lane counterpart of
/// `drop_send_everywhere`: deletes every `send {return_id}` lane on
/// every track inside the same commit.
fn drop_send_lanes_everywhere(root: &LoroMap, return_id: &str) -> LoroResult<()> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    for i in 0..tracks.len() {
        let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) else {
            continue;
        };
        drop_automation_lanes_where(&tm, &|f| {
            f.get("kind").is_some_and(|k| k == "send")
                && f.get("return_id").is_some_and(|r| r == return_id)
        })?;
    }
    Ok(())
}

/// `"e1 (reverb), e2 (delay)"` — a strip's fx chain for error lists.
fn effect_chain_desc(strip: &Strip) -> String {
    strip
        .fx
        .iter()
        .map(|e| format!("{} ({})", e.id, e.kind.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `invalid_args` for an `effect` arg not on the resolved strip:
/// lists the chain's `id (kind)` pairs, or how to add the first
/// effect.
fn unknown_effect_err(track: &str, strip: &Strip, effect: &str) -> CoreError {
    let chain = effect_chain_desc(strip);
    invalid_args(if chain.is_empty() {
        format!(
            "unknown effect \"{effect}\" on strip \"{track}\" — the chain is empty. Add one with add_effect: {{\"track\":\"{track}\",\"kind\":\"reverb\"}}"
        )
    } else {
        format!("unknown effect \"{effect}\" on strip \"{track}\". Its fx chain: {chain}")
    })
}

/// `invalid_args` for `add_effect`'s `kind` arg when it is not one of
/// [`EffectKind::ALL`].
fn unknown_effect_kind_err(kind: &str) -> CoreError {
    invalid_args(format!(
        "unknown effect kind \"{kind}\". Valid kinds: {} (list_effect_kinds describes their params). Example: {{\"track\":\"<track id>\",\"kind\":\"compressor\"}}",
        EffectKind::ALL
            .iter()
            .map(|k| k.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Every param id of `kind` with its range, joined for
/// `set_effect_param` error messages: `threshold_db -60–0, ratio
/// 1–20, sync 0–1 (int), …`.
fn effect_param_list(kind: EffectKind) -> String {
    effect_params(kind)
        .iter()
        .map(|d| {
            let int = if d.kind == ParamKind::Int {
                " (int)"
            } else {
                ""
            };
            format!("{} {}–{}{}", d.id, d.min, d.max, int)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `invalid_args` for `set_compressor_sidechain`'s `source` when it
/// names `"master"` or a return bus — only tracks can be sidechain
/// sources. Lists the track ids so the caller can fix the call.
fn sidechain_source_err(project: &Project, got: &str) -> CoreError {
    let tracks = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if tracks.is_empty() {
        format!(
            "\"{got}\" is not a track — a compressor sidechain source must be a track id, or null to clear. The project has no tracks; create one with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else {
        format!(
            "\"{got}\" is not a track — a compressor sidechain source must be a track id, or null to clear. Tracks: {tracks}"
        )
    })
}

/// `sidechain_cycle` for `set_compressor_sidechain` when `path`
/// (source → … → the sidechained track, found by [`sidechain_path`])
/// proves the new edge closes a dependency cycle. The message names
/// the full cycle `track → … → track` and lists the sources that
/// stay cycle-free.
fn sidechain_cycle_err(
    project: &Project,
    edges: &BTreeMap<String, Vec<String>>,
    track_id: &str,
    path: &[String],
) -> CoreError {
    let valid = project
        .tracks
        .iter()
        .filter(|t| sidechain_path(edges, &t.id, track_id).is_none())
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let valid = if valid.is_empty() {
        "none — every track would close a cycle".to_string()
    } else {
        valid
    };
    CoreError::new(
        "sidechain_cycle",
        format!(
            "sidechain source \"{}\" on track \"{track_id}\" would close a cycle: {track_id} → {}. Clear one with set_compressor_sidechain source null, or pick another source — valid sources without a cycle: {valid}",
            path.first().map_or("", String::as_str),
            path.join(" → ")
        ),
    )
}

/// The synth's `params` [`LoroMap`] inside a commit, creating it when
/// absent or wrong-typed (a synth written by `add_track`/
/// `set_instrument` always has it; only a broken doc needs the repair).
fn synth_params_map(root: &LoroMap, track_id: &str) -> LoroResult<LoroMap> {
    let im = instrument_map(root, track_id)?;
    match im.get("params") {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => im.insert_container("params", LoroMap::new()),
    }
}

/// The sampler's `mode` [`LoroMap`] inside a commit — where
/// `set_instrument_param` writes `root`/`sample` on a melodic sampler.
/// `add_track`/`set_instrument` always wrote a mode map; a missing one
/// is a broken doc and errors.
fn melodic_mode_map(root: &LoroMap, track_id: &str) -> LoroResult<LoroMap> {
    let im = instrument_map(root, track_id)?;
    match im.get("mode") {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => Err(LoroError::ArgErr(
            format!("track \"{track_id}\" instrument has no mode map").into(),
        )),
    }
}

/// The kit's `pads` [`LoroList`] inside a commit: navigates to the
/// track's `instrument.mode.pads`, repairing a missing or wrong-typed
/// `pads` key with a fresh list. Commands already validated that the
/// track is a kit sampler; a structurally broken instrument errors.
fn pads_container(root: &LoroMap, track_id: &str) -> LoroResult<LoroList> {
    let im = instrument_map(root, track_id)?;
    let Some(ValueOrContainer::Container(Container::Map(mode))) = im.get("mode") else {
        return Err(LoroError::ArgErr(
            format!("track \"{track_id}\" instrument has no mode map").into(),
        ));
    };
    match mode.get("pads") {
        Some(ValueOrContainer::Container(Container::List(l))) => Ok(l),
        _ => mode.insert_container("pads", LoroList::new()),
    }
}

/// Writes a [`PresetBody`] into a fresh `instrument` map — the `type`
/// field plus the `mode`/`params` containers. Shared by
/// `add_track_with_instrument` (a new track's map) and `set_instrument`
/// (replacing the instrument on an existing track). `pads` are the
/// pre-generated `(pad id, key, sample ref, choke)` rows kit bodies
/// need (empty for other bodies). `slicer_audio` is the `AudioId` a
/// [`PresetBody::Slicer`] writes (`set_instrument` already validated
/// it); `None` there is a bug and errors instead of writing garbage.
fn write_instrument_body(
    im: &LoroMap,
    body: PresetBody<'_>,
    pads: &[(String, u8, String, u8)],
    slicer_audio: Option<&str>,
) -> LoroResult<()> {
    match body {
        PresetBody::Kit(_) => {
            im.insert("type", "sampler")?;
            let mode = im.insert_container("mode", LoroMap::new())?;
            mode.insert("type", "kit")?;
            let pads_list = mode.insert_container("pads", LoroList::new())?;
            for (pad_id, key, sample, choke) in pads {
                let pm = pads_list.push_container(LoroMap::new())?;
                pm.insert("id", pad_id.clone())?;
                pm.insert("key", i64::from(*key))?;
                pm.insert("sample", sample.clone())?;
                // 0 dB: the kit's level staging is baked into its WAVs (C-296).
                pm.insert("gain_db", 0.0_f64)?;
                // The remaining pad fields default at materialize.
                pm.insert("choke", i64::from(*choke))?;
            }
        }
        PresetBody::Synth(params) => {
            im.insert("type", "synth")?;
            // Only the preset's overrides are stored — every other
            // param materializes to its SYNTH_PARAMS default.
            let pm = im.insert_container("params", LoroMap::new())?;
            for (id, v) in params {
                pm.insert(id, *v)?;
            }
        }
        PresetBody::Gm {
            program,
            percussion,
        } => {
            im.insert("type", "gm")?;
            im.insert("program", i64::from(program))?;
            im.insert("percussion", percussion)?;
        }
        PresetBody::Melodic { sample, root } => {
            im.insert("type", "sampler")?;
            let mode = im.insert_container("mode", LoroMap::new())?;
            mode.insert("type", "melodic")?;
            mode.insert("sample", sample)?;
            mode.insert("root", i64::from(root))?;
        }
        PresetBody::Slicer => {
            let Some(audio) = slicer_audio else {
                return Err(LoroError::ArgErr(
                    "slicer preset requires an audio id".into(),
                ));
            };
            im.insert("type", "slicer")?;
            im.insert("audio", audio)?;
            let ml = im.insert_container("markers_sec", LoroList::new())?;
            ml.push(0.0_f64)?;
            im.insert("root_key", i64::from(SLICER_ROOT_DEFAULT))?;
            im.insert_container("params", LoroMap::new())?;
        }
    }
    Ok(())
}

/// Every synth param id with its range, joined for
/// `set_instrument_param` error messages:
/// `wave 0–3 (int), gain_db -60–12, …`.
fn synth_param_list() -> String {
    SYNTH_PARAMS
        .iter()
        .map(|d| {
            let kind = if d.kind == ParamKind::Int {
                " (int)"
            } else {
                ""
            };
            format!("{} {}–{}{}", d.id, d.min, d.max, kind)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `value` as a number for synth param `d`: non-numbers, non-finite
/// and out-of-range values error naming the descriptor's range, and
/// `int` params must be whole numbers — commands never clamp (clamping
/// is materialize's job for untrusted remote data only).
fn synth_param_number(track: &str, d: &ParamDesc, value: &Value) -> Result<f64, CoreError> {
    let v = value.as_f64().ok_or_else(|| {
        invalid_args(format!(
            "param \"{}\" ({}) expects a number {}–{} (got {value}). Example: {{\"track\":\"{track}\",\"param\":\"{}\",\"value\":{}}}",
            d.id, d.name, d.min, d.max, d.id, d.default
        ))
    })?;
    if !v.is_finite() || !(d.min..=d.max).contains(&v) {
        return Err(invalid_args(format!(
            "{} must be between {} and {} (got {v}). Example: {{\"track\":\"{track}\",\"param\":\"{}\",\"value\":{}}}",
            d.id, d.min, d.max, d.id, d.default
        )));
    }
    if d.kind == ParamKind::Int && v.fract() != 0.0 {
        return Err(invalid_args(format!(
            "{} is an int param {}–{} and must be a whole number (got {v})",
            d.id, d.min, d.max
        )));
    }
    Ok(v)
}

/// `invalid_args` for `set_instrument_param` on a kit track: kit params
/// are per pad (`update_pad`) — this command only works on
/// synth/melodic-sampler tracks, so the error lists those.
fn kit_track_param_err(project: &Project, tr: &Track) -> CoreError {
    let workable = project
        .tracks
        .iter()
        .filter(|t| {
            matches!(
                &t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Synth { .. }
                        | Instrument::Sampler {
                            mode: SamplerMode::Melodic { .. },
                        },
                }
            )
        })
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let how = format!(
        "kit params are per pad, changed with update_pad: {{\"track\":\"{}\",\"pad\":\"<pad_id>\",\"<field>\":<value>}} (list_param_descriptors with \"pad\" describes them)",
        tr.id
    );
    invalid_args(if workable.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is a kit sampler — {how}. The project has no synth or melodic-sampler tracks; add one with add_track: {{\"kind\":\"instrument\",\"instrument_preset\":\"synth_basic\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is a kit sampler — {how}. Synth/melodic tracks: {workable}",
            tr.id, tr.name
        )
    })
}

/// Index of the pad map with `pad_id` inside a kit's `pads` list.
fn pad_index(pads: &LoroList, pad_id: &str) -> Option<usize> {
    for i in 0..pads.len() {
        if let Some(ValueOrContainer::Container(Container::Map(m))) = pads.get(i) {
            let is_pad = matches!(
                m.get("id"),
                Some(ValueOrContainer::Value(LoroValue::String(id)))
                    if id.as_str() == pad_id
            );
            if is_pad {
                return Some(i);
            }
        }
    }
    None
}

/// Averages interleaved channels down to mono (single-channel input is
/// returned untouched) — `audio_peaks` draws one waveform for any
/// channel count.
fn mixdown_channels(raw: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return raw.to_vec();
    }
    raw.chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Rounds to 4 decimals — plenty of precision for a drawn waveform,
/// keeps the JSON compact.
fn round4(v: f32) -> f32 {
    (v * 10_000.0).round() / 10_000.0
}

/// `merge_branch`'s `changed_entities`: how many project entities
/// differ between the target's pre-merge and merged materializations —
/// each changed scalar (name, tempo, key, loop region, metronome) as
/// one, each added/removed/changed track, section, pattern, slot and
/// audio file as one. Chat is merged too but is not a project entity
/// and does not count.
fn changed_entity_count(before: &Project, after: &Project) -> usize {
    let mut n = 0usize;
    n += usize::from(before.name != after.name);
    n += usize::from(before.tempo_bpm != after.tempo_bpm);
    n += usize::from(before.key != after.key);
    n += usize::from(before.loop_region != after.loop_region);
    n += usize::from(before.metronome != after.metronome);
    n += map_diff(
        &before
            .tracks
            .iter()
            .map(|t| (t.id.clone(), t))
            .collect::<BTreeMap<_, _>>(),
        &after
            .tracks
            .iter()
            .map(|t| (t.id.clone(), t))
            .collect::<BTreeMap<_, _>>(),
    );
    n += map_diff(
        &before
            .sections
            .iter()
            .map(|s| (s.id.clone(), s))
            .collect::<BTreeMap<_, _>>(),
        &after
            .sections
            .iter()
            .map(|s| (s.id.clone(), s))
            .collect::<BTreeMap<_, _>>(),
    );
    n += map_diff(&before.patterns, &after.patterns);
    n += map_diff(&before.slots, &after.slots);
    n += map_diff(&before.audio, &after.audio);
    n
}

/// Entities added, removed or changed between two id-keyed maps —
/// for [`changed_entity_count`].
fn map_diff<T: PartialEq>(before: &BTreeMap<String, T>, after: &BTreeMap<String, T>) -> usize {
    let mut n = 0;
    for (k, v) in after {
        if before.get(k) != Some(v) {
            n += 1;
        }
    }
    n + before.keys().filter(|k| !after.contains_key(*k)).count()
}

/// The fixed peak table one blob decodes into:
/// [`PEAKS_MAX_BUCKETS`] `[min, max]` pairs over equal slices of the
/// mono waveform, values clamped to −1..=1 (lossy decoders can
/// overshoot; a non-finite sample is treated as 0). Buckets past the
/// file end — a file shorter than the table — stay `[0, 0]`.
fn peak_table(mono: &[f32]) -> Vec<(f32, f32)> {
    (0..PEAKS_MAX_BUCKETS)
        .map(|i| {
            let lo = i * mono.len() / PEAKS_MAX_BUCKETS;
            let hi = (i + 1) * mono.len() / PEAKS_MAX_BUCKETS;
            let (mut mn, mut mx) = (0.0f32, 0.0f32);
            for &s in &mono[lo..hi] {
                let s = if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                mn = mn.min(s);
                mx = mx.max(s);
            }
            (mn, mx)
        })
        .collect()
}

/// Rounds to `dec` decimals — keeps agent JSON compact.
fn round_dec(v: f64, dec: u32) -> f64 {
    let p = 10f64.powi(dec as i32);
    (v * p).round() / p
}

/// A dB level as compact JSON: 0.1 precision, `null` at
/// [`rdaw_analysis::DB_FLOOR`] or on any non-finite value — the wire
/// never carries NaN/∞.
fn db_json(db: f32) -> Value {
    if db.is_finite() && db > rdaw_analysis::DB_FLOOR {
        json!(round_dec(f64::from(db), 1))
    } else {
        Value::Null
    }
}

/// The valid `analyze_audio` sources for error messages: the imported
/// audio ids, then the audio clip ids grouped by track (creation
/// guidance whichever side is empty).
fn analyze_sources(project: &Project) -> String {
    let audio = project
        .audio
        .values()
        .map(|a| format!("{} (\"{}\")", a.id, a.name))
        .collect::<Vec<_>>()
        .join(", ");
    let audio = if audio.is_empty() {
        "Audio ids: none — import a file first with import_audio: {\"path\":\"/abs/file.wav\"}"
            .to_string()
    } else {
        format!("Audio ids: {audio}")
    };
    format!("{audio} · {}", audio_clip_groups(project))
}

/// Seconds → ticks at `tempo_bpm`, rounded, never negative.
fn secs_to_ticks(secs: f64, tempo_bpm: f64) -> u64 {
    (secs * tempo_bpm * f64::from(PPQ) / 60.0).round().max(0.0) as u64
}

/// The timeline tick where second `sec` of audio `audio` plays: its
/// earliest clip's start shifted by `sec - src_offset_sec` (clamped at
/// 0), or just `sec` as ticks when no clip plays it.
fn audio_sec_to_tick(project: &Project, audio: &str, sec: f64) -> u64 {
    let first = project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .filter_map(|c| match c {
            Clip::AudioClip { start, takes, .. } => takes
                .iter()
                .find(|t| t.audio == audio)
                .map(|t| (*start, t.src_offset_sec)),
            _ => None,
        })
        .min_by_key(|(start, _)| *start);
    match first {
        Some((start, off)) => {
            let delta = (sec - off) * project.tempo_bpm * f64::from(PPQ) / 60.0;
            (start as f64 + delta).round().max(0.0) as u64
        }
        None => secs_to_ticks(sec, project.tempo_bpm),
    }
}

/// `analyze_audio`'s `range` → a `[lo, hi)` sample window of the
/// decoded material. `end_sec` past the end clamps to it; a
/// `start_sec` at or past the end errors naming the duration so an
/// LLM can fix the call.
fn sec_range_bounds(len: usize, rate: u32, range: SecRange) -> Result<(usize, usize), CoreError> {
    let dur = len as f64 / f64::from(rate);
    if !range.start_sec.is_finite()
        || !range.end_sec.is_finite()
        || range.start_sec < 0.0
        || range.end_sec <= range.start_sec
    {
        return Err(invalid_args(format!(
            "range must satisfy 0 <= start_sec < end_sec (got start_sec {}, end_sec {})",
            range.start_sec, range.end_sec
        )));
    }
    if range.start_sec >= dur {
        return Err(invalid_args(format!(
            "range start_sec {} is at or past the source's {dur:.3} s duration — pass a start_sec inside it (0..{dur:.3})",
            range.start_sec
        )));
    }
    let lo = ((range.start_sec * f64::from(rate)).round() as usize).min(len);
    let hi = ((range.end_sec * f64::from(rate)).round() as usize).min(len);
    Ok((lo, hi))
}

/// The valid `view_spectrogram` sources for error messages: every
/// `analyze_audio` source plus the track ids and `"mix"`.
fn spectrogram_sources(project: &Project) -> String {
    let tracks = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let tracks = if tracks.is_empty() {
        "none — create one with add_track: {\"kind\":\"instrument\"}".to_string()
    } else {
        tracks
    };
    format!(
        "{} · Track ids: {tracks} · or \"mix\"/omit \"source\" for the whole mix",
        analyze_sources(project)
    )
}

/// `view_spectrogram`'s image call: `rdaw_analysis::spectrogram_png`
/// with the query's optional size resolved to the 1024×512 default
/// (out-of-range values clamp inside).
fn render_spectrogram(
    mono: &[f32],
    rate: u32,
    x_axis: rdaw_analysis::XAxis,
    width: Option<u32>,
    height: Option<u32>,
) -> rdaw_analysis::Spectrogram {
    rdaw_analysis::spectrogram_png(
        mono,
        rate,
        &rdaw_analysis::SpectrogramOpts {
            width: width.unwrap_or(1024),
            height: height.unwrap_or(512),
            x_axis,
        },
    )
}

/// The `view_spectrogram` result envelope, shared by core's own
/// audio-id/clip answers and the host's track/mix renders so both
/// speak one JSON shape: `mime` + `png_base64` carry the image (an
/// MCP host lifts them into image content), `x_axis` says whether the
/// bottom labels are `"seconds"` or `"bars"`, `y_ticks_hz` lists the
/// labeled frequency rows and `caption` reads the plot for models
/// that cannot see images.
pub fn spectrogram_json(spec: &rdaw_analysis::Spectrogram, x_axis: &str, source: &str) -> Value {
    json!({
        "mime": "image/png",
        "png_base64": base64_encode(&spec.png),
        "width": spec.width,
        "height": spec.height,
        "x_axis": x_axis,
        "source": source,
        "y_ticks_hz": spec.y_ticks.iter().map(|(hz, _)| hz).collect::<Vec<_>>(),
        "caption": format!("mel spectrogram — x: {x_axis}, y: frequency in Hz (log), bright = loud"),
    })
}

/// Base64 (RFC 4648, standard alphabet, `=` padding) — hand-rolled so
/// `view_spectrogram` needs no extra crate for its PNG payload.
pub fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = c.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - c.len()));
        for (i, shift) in [18u32, 12, 6, 0].iter().enumerate() {
            s.push(if i <= c.len() {
                T[((n >> shift) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

/// Evaluate `features` on mono `mono` at `rate` Hz — the shared heart
/// of `analyze_audio` and `render_and_analyze`, so both queries speak
/// one vocabulary and one JSON shape. `features` naming an unknown
/// measurement errors `invalid_args` listing [`ANALYZE_FEATURES`]; an
/// empty slice runs [`ANALYZE_DEFAULT_FEATURES`]. `opts` out of range
/// errors naming the valid bounds.
///
/// Compact JSON: dB/LUFS to 0.1, seconds to 0.001, bpm to 0.1, pitch
/// `{hz,note,midi,cents,confidence}`, key `{root,scale,confidence}`,
/// bands `{center_hz,db}`. Silence/noise answers are `null`, never
/// NaN/∞.
pub fn analyze_features(
    mono: &[f32],
    rate: u32,
    features: &[String],
    opts: AnalyzeOpts,
) -> Result<Value, CoreError> {
    if !opts.threshold_db.is_finite()
        || !(f64::from(rdaw_analysis::DB_FLOOR)..=0.0).contains(&opts.threshold_db)
    {
        return Err(invalid_args(format!(
            "threshold_db must be between {} and 0 dBFS (got {})",
            rdaw_analysis::DB_FLOOR,
            opts.threshold_db
        )));
    }
    if !opts.min_silence_ms.is_finite() || !(1.0..=600_000.0).contains(&opts.min_silence_ms) {
        return Err(invalid_args(format!(
            "min_silence_ms must be between 1 and 600000 ms (got {})",
            opts.min_silence_ms
        )));
    }
    if !opts.sensitivity.is_finite() || !(0.0..=1.0).contains(&opts.sensitivity) {
        return Err(invalid_args(format!(
            "sensitivity must be between 0 and 1 (got {})",
            opts.sensitivity
        )));
    }
    let names: Vec<&str> = if features.is_empty() {
        ANALYZE_DEFAULT_FEATURES.to_vec()
    } else {
        features.iter().map(String::as_str).collect()
    };
    for &f in &names {
        if !ANALYZE_FEATURES.contains(&f) {
            return Err(invalid_args(format!(
                "unknown feature \"{f}\". Valid features: {}",
                ANALYZE_FEATURES.join(", ")
            )));
        }
    }
    let mut out = serde_json::Map::new();
    for f in names {
        match f {
            "peak_db" => {
                out.insert("peak_db".into(), db_json(rdaw_analysis::peak_db(mono)));
            }
            "rms_db" => {
                out.insert("rms_db".into(), db_json(rdaw_analysis::rms_db(mono)));
            }
            "lufs" => {
                out.insert(
                    "lufs".into(),
                    db_json(rdaw_analysis::lufs_integrated(mono, rate)),
                );
            }
            "duration" => {
                out.insert(
                    "duration".into(),
                    json!(round_dec(rdaw_analysis::duration(mono.len(), rate), 3)),
                );
            }
            "silences" => {
                let sils = rdaw_analysis::silences(
                    mono,
                    rate,
                    opts.threshold_db as f32,
                    opts.min_silence_ms,
                );
                let arr: Vec<Value> = sils
                    .iter()
                    .take(SILENCES_CAP)
                    .map(|&(a, b)| json!([round_dec(a, 3), round_dec(b, 3)]))
                    .collect();
                out.insert("silences".into(), Value::Array(arr));
                if sils.len() > SILENCES_CAP {
                    out.insert("silences_truncated".into(), Value::Bool(true));
                }
            }
            "onsets" => {
                let ons = rdaw_analysis::onsets(mono, rate, opts.sensitivity as f32);
                let arr: Vec<Value> = ons
                    .iter()
                    .take(ONSETS_CAP)
                    .map(|&t| json!(round_dec(t, 3)))
                    .collect();
                out.insert("onsets".into(), Value::Array(arr));
                if ons.len() > ONSETS_CAP {
                    out.insert("onsets_truncated".into(), Value::Bool(true));
                }
            }
            "bpm" => {
                let v = rdaw_analysis::bpm(mono, rate)
                    .map_or(Value::Null, |b| json!(round_dec(f64::from(b), 1)));
                out.insert("bpm".into(), v);
            }
            "bands" => {
                let bands = rdaw_analysis::spectrum_bands(mono, rate);
                out.insert(
                    "bands".into(),
                    json!({
                        "center_hz": rdaw_analysis::BAND_CENTERS,
                        "db": bands.iter().map(|&b| db_json(b)).collect::<Vec<_>>(),
                    }),
                );
            }
            "pitch" => {
                let v = rdaw_analysis::pitch(mono, rate).map_or(Value::Null, |p| {
                    json!({
                        "hz": round_dec(p.hz, 2),
                        "note": theory::note_name(p.note),
                        "midi": round_dec(p.midi, 2),
                        "cents": round_dec(p.cents, 1),
                        "confidence": round_dec(p.confidence, 2),
                    })
                });
                out.insert("pitch".into(), v);
            }
            "key" => {
                let v = rdaw_analysis::key(mono, rate).map_or(Value::Null, |k| {
                    json!({
                        "root": theory::ROOT_NAMES[usize::from(k.root)],
                        "scale": k.scale,
                        "confidence": round_dec(k.confidence, 2),
                    })
                });
                out.insert("key".into(), v);
            }
            _ => unreachable!("feature names validated above"),
        }
    }
    Ok(Value::Object(out))
}

/// `render_and_analyze`'s `compare_to` reply: `rendered` against
/// `reference` (same span, same rate) on onset timing, loudness,
/// octave bands and key. Onsets that rise ≥ 3 dB count as hits, which
/// match greedily, nearest first, within 50 ms. shortcut: no note-level pitch comparison (chroma) — add one
/// when agents need "which notes are wrong", not just the key.
pub fn compare_features(
    rendered: &[f32],
    reference: &[f32],
    rate: u32,
    opts: AnalyzeOpts,
) -> Value {
    const TOL_SEC: f64 = 0.05;
    const LIST_CAP: usize = 20;
    // A decaying drum fires a run of onsets ~30 ms apart: keep only
    // onsets whose next 20 ms is ≥ 3 dB louder than the 20 ms before,
    // so a decay drops out and a new hit (even in a fast roll) stays.
    let hits = |x: &[f32]| {
        let w = (rate as usize / 50).max(1);
        rdaw_analysis::onsets(x, rate, opts.sensitivity as f32)
            .into_iter()
            .filter(|&t| {
                let i = ((t * f64::from(rate)) as usize).min(x.len());
                let before = rdaw_analysis::rms_db(&x[i.saturating_sub(w)..i]);
                let after = rdaw_analysis::rms_db(&x[i..(i + w).min(x.len())]);
                after - before >= 3.0
            })
            .collect::<Vec<f64>>()
    };
    let new_on = hits(rendered);
    let ref_on = hits(reference);
    let mut used = vec![false; new_on.len()];
    let mut offsets = Vec::new();
    let mut missed = Vec::new();
    for &r in &ref_on {
        let best = new_on
            .iter()
            .enumerate()
            .filter(|&(i, &n)| !used[i] && (n - r).abs() <= TOL_SEC)
            .min_by(|a, b| (a.1 - r).abs().total_cmp(&(b.1 - r).abs()));
        match best {
            Some((i, &n)) => {
                used[i] = true;
                offsets.push(n - r);
            }
            None => missed.push(r),
        }
    }
    let extra: Vec<f64> = new_on
        .iter()
        .zip(&used)
        .filter(|(_, &u)| !u)
        .map(|(&n, _)| n)
        .collect();
    let matched = offsets.len();
    let ratio = |n: usize, d: usize| (d > 0).then(|| round_dec(n as f64 / d as f64, 2));
    let mean_ms =
        (matched > 0).then(|| round_dec(offsets.iter().sum::<f64>() / matched as f64 * 1000.0, 1));
    let max_ms = (matched > 0).then(|| {
        round_dec(
            offsets.iter().fold(0.0f64, |m, o| m.max(o.abs())) * 1000.0,
            1,
        )
    });
    let times = |v: &[f64]| {
        v.iter()
            .take(LIST_CAP)
            .map(|&t| round_dec(t, 3))
            .collect::<Vec<_>>()
    };

    let floor = rdaw_analysis::DB_FLOOR;
    let lufs_new = rdaw_analysis::lufs_integrated(rendered, rate);
    let lufs_ref = rdaw_analysis::lufs_integrated(reference, rate);
    let lufs_diff = (lufs_new > floor && lufs_ref > floor)
        .then(|| round_dec(f64::from(lufs_new - lufs_ref), 1));
    let bands_new = rdaw_analysis::spectrum_bands(rendered, rate);
    let bands_ref = rdaw_analysis::spectrum_bands(reference, rate);
    let diff_db: Vec<Option<f64>> = bands_new
        .iter()
        .zip(&bands_ref)
        .map(|(&n, &r)| (n > floor && r > floor).then(|| round_dec(f64::from(n - r), 1)))
        .collect();
    let key_name = |x: &[f32]| {
        rdaw_analysis::key(x, rate)
            .map(|k| format!("{} {}", theory::ROOT_NAMES[usize::from(k.root)], k.scale))
    };

    // One line an agent can act on: hits, loudness, the band most off.
    let mut summary = match ratio(matched, ref_on.len()) {
        Some(_) => format!("matched {matched} of {} reference hits", ref_on.len()),
        None => "the reference has no hits".to_string(),
    };
    if let Some(m) = mean_ms {
        summary += &format!(" (mean offset {m:+} ms)");
    }
    if !extra.is_empty() {
        summary += &format!(", {} extra hits", extra.len());
    }
    if let Some(d) = lufs_diff {
        summary += &format!("; {d:+} dB loudness vs reference");
    }
    if let Some((i, d)) = diff_db
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.map(|d| (i, d)))
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
    {
        summary += &format!(
            "; biggest band gap {d:+} dB at {} Hz",
            rdaw_analysis::BAND_CENTERS[i]
        );
    }
    json!({
        "summary": summary,
        "hits": {
            "reference": ref_on.len(),
            "rendered": new_on.len(),
            "matched": matched,
            "recall": ratio(matched, ref_on.len()),
            "precision": ratio(matched, new_on.len()),
            "mean_offset_ms": mean_ms,
            "max_abs_offset_ms": max_ms,
            "missed_sec": times(&missed),
            "extra_sec": times(&extra),
        },
        "lufs": { "rendered": db_json(lufs_new), "reference": db_json(lufs_ref), "diff": lufs_diff },
        "bands": { "center_hz": rdaw_analysis::BAND_CENTERS, "diff_db": diff_db },
        "key": { "rendered": key_name(rendered), "reference": key_name(reference) },
    })
}

/// `open_project`'s branch half: reads `branches.json` +
/// `branches/<id>.loro` — all UNTRUSTED input. Returns
/// `(branches, current, warnings)`: a missing or invalid file falls
/// back to just `main` (with a warning when the file exists but is
/// unreadable), a branch id that is not a plain file name or a
/// snapshot that does not parse skips that one entry with a warning —
/// never a panic, never a load failure.
fn load_branches(dir: &Path) -> (BTreeMap<String, Branch>, String, Vec<String>) {
    fn main_only() -> BTreeMap<String, Branch> {
        BTreeMap::from([(
            MAIN_BRANCH.to_string(),
            Branch {
                name: MAIN_BRANCH.to_string(),
                doc: None,
                base: Vec::new(),
            },
        )])
    }
    let mut warnings = Vec::new();
    let file = dir.join(BRANCHES_FILE);
    if !file.is_file() {
        // A pre-branches project.
        return (main_only(), MAIN_BRANCH.to_string(), warnings);
    }
    let text = match fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!(
                "cannot read \"{}\": {e}; ignoring saved branches",
                file.display()
            ));
            return (main_only(), MAIN_BRANCH.to_string(), warnings);
        }
    };
    let meta = match serde_json::from_str::<Value>(&text) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!(
                "\"{}\" is not valid JSON ({e}); ignoring saved branches",
                file.display()
            ));
            return (main_only(), MAIN_BRANCH.to_string(), warnings);
        }
    };
    let Some(list) = meta["branches"].as_array() else {
        warnings.push(format!(
            "\"{}\" has no \"branches\" list; ignoring saved branches",
            file.display()
        ));
        return (main_only(), MAIN_BRANCH.to_string(), warnings);
    };
    let current = meta["current"].as_str().map(str::to_string);
    let mut branches = BTreeMap::new();
    for entry in list {
        let Some(id) = entry["id"].as_str() else {
            warnings.push("a branch entry has no id; skipped".to_string());
            continue;
        };
        // The id names the file to read — only a small safe alphabet
        // is a plain file name on every OS. Anything else ('/' and
        // '\\' split paths, ':' opens a drive/ADS path on Windows,
        // '.'/'..' navigate, control chars are unportable) could
        // point outside `branches/` — skip it.
        if id.is_empty()
            || id.len() > 128
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            warnings.push(format!(
                "branch id \"{id}\" is not a valid file name; skipped"
            ));
            continue;
        }
        if branches.contains_key(id) {
            warnings.push(format!("duplicate branch id \"{id}\"; keeping the first"));
            continue;
        }
        let name = entry["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(id)
            .to_string();
        let base: Vec<String> = entry["base"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let doc = if current.as_deref() == Some(id) {
            // The live doc IS the current branch — its file (same
            // content) is not needed.
            None
        } else {
            let path = dir.join(BRANCHES_DIR).join(format!("{id}.loro"));
            match fs::read(&path)
                .ok()
                .and_then(|bytes| ProjectDoc::from_snapshot(&bytes).ok())
            {
                Some(d) => Some(d),
                None => {
                    warnings.push(format!(
                        "branch \"{id}\" (\"{name}\") could not be loaded from \"{}\": missing or invalid snapshot; skipped",
                        path.display()
                    ));
                    continue;
                }
            }
        };
        branches.insert(id.to_string(), Branch { name, doc, base });
    }
    // The live doc must belong to a loaded branch. `current` missing
    // or naming a skipped entry falls back to `main` (created if a
    // crafted file did not list it) with a warning.
    let current = match current {
        Some(c) if branches.contains_key(&c) => c,
        other => {
            match &other {
                Some(c) => warnings.push(format!(
                    "branches.json current \"{c}\" has no loadable branch; attaching the live project to \"main\""
                )),
                None => warnings.push(
                    "branches.json has no \"current\"; attaching the live project to \"main\"".to_string(),
                ),
            }
            let entry = branches
                .entry(MAIN_BRANCH.to_string())
                .or_insert_with(|| Branch {
                    name: MAIN_BRANCH.to_string(),
                    doc: None,
                    base: Vec::new(),
                });
            // The live doc is this branch's doc — any file loaded for
            // it is superseded by `project.loro`.
            entry.doc = None;
            MAIN_BRANCH.to_string()
        }
    };
    (branches, current, warnings)
}

/// A media-dir blob name: exactly 64 lowercase hex chars (a BLAKE3
/// hash). `save_project` copies every file matching this — referenced
/// or not — so an undone import's blob survives for a redo.
fn is_blob_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Streams a file through a BLAKE3 hasher — the content-addressed
/// name every imported blob gets in the media dir (64 lowercase hex
/// chars). Never reads the whole file into memory.
fn hash_file(src: &Path) -> Result<String, CoreError> {
    let mut hasher = blake3::Hasher::new();
    let mut input =
        io::BufReader::new(fs::File::open(src).map_err(|e| {
            CoreError::new("io", format!("cannot read \"{}\": {e}", src.display()))
        })?);
    io::copy(&mut input, &mut hasher)
        .map_err(|e| CoreError::new("io", format!("cannot read \"{}\": {e}", src.display())))?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// base36 (`0-9a-z`) encoding of `v` — used to make short entity ids.
fn base36(mut v: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if v == 0 {
        return "0".to_string();
    }
    let mut buf = Vec::new();
    while v > 0 {
        buf.push(DIGITS[(v % 36) as usize]);
        v /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).expect("base36 is ASCII")
}

/// Validates an entity display name (track/pattern): non-empty after
/// trimming, at most [`NAME_MAX_CHARS`] characters.
fn check_name(name: &str, field: &str) -> Result<String, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid_args(format!(
            "{field} must not be empty or whitespace. Example: {{\"{field}\":\"Drums\"}}"
        )));
    }
    let len = name.chars().count();
    if len > NAME_MAX_CHARS {
        return Err(invalid_args(format!(
            "{field} must be at most {NAME_MAX_CHARS} characters (got {len})"
        )));
    }
    Ok(name.to_string())
}

/// `invalid_args` for a command that only works on instrument tracks
/// but got an audio track: names the track and lists the instrument
/// track ids (or how to add one) so the caller can fix the call.
fn not_instrument_track_err(project: &Project, tr: &Track) -> CoreError {
    let instruments = project
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Instrument { .. }))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if instruments.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is an audio track — this command only works on instrument tracks. The project has no instrument tracks; create one with add_track: {{\"kind\":\"instrument\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is an audio track — this command only works on instrument tracks. Instrument tracks: {instruments}",
            tr.id, tr.name
        )
    })
}

/// `invalid_args` for a track that is not an audio track where one is
/// required (`add_audio_clip`, `set_track_arm`/`set_track_monitor`):
/// `purpose` phrases why ("audio clips only go on audio tracks").
/// Lists the audio track ids, or explains how to create one.
fn not_audio_track_err(project: &Project, tr: &Track, purpose: &str) -> CoreError {
    let audio_tracks = project
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Audio { .. }))
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if audio_tracks.is_empty() {
        format!(
            "track \"{}\" (\"{}\") is an instrument track — {purpose}. The project has no audio tracks; create one with add_track: {{\"kind\":\"audio\"}}",
            tr.id, tr.name
        )
    } else {
        format!(
            "track \"{}\" (\"{}\") is an instrument track — {purpose}. Audio tracks: {audio_tracks}",
            tr.id, tr.name
        )
    })
}

/// `invalid_args` for an audio id that is not a key of
/// `project.audio`: lists the imported file ids, or explains how to
/// import one.
fn unknown_audio_err(project: &Project, audio: &str) -> CoreError {
    let known = project
        .audio
        .values()
        .map(|a| format!("{} (\"{}\")", a.id, a.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown audio \"{audio}\": the project has no imported audio yet. Import a file first with import_audio: {{\"path\":\"/abs/path/to/file.wav\"}}"
        )
    } else {
        format!("unknown audio \"{audio}\". Imported audio: {known}")
    })
}

/// `invalid_args` for a track id that is not in the materialized project:
/// lists every existing track id + name, or explains how to create one.
fn unknown_track_err(project: &Project, track: &str) -> CoreError {
    let known = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown track \"{track}\": the project has no tracks yet. Create one first with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else {
        format!("unknown track \"{track}\". Existing tracks: {known}")
    })
}

/// `invalid_args` for `set_track_volume`/`set_track_pan`'s `track` arg
/// when it is neither `"master"`, a track id nor a return-bus id:
/// lists every valid target kind so the caller can fix the call.
fn unknown_strip_err(project: &Project, target: &str) -> CoreError {
    let tracks = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    let returns = project
        .returns
        .iter()
        .map(|r| format!("{} (\"{}\")", r.id, r.name))
        .collect::<Vec<_>>()
        .join(", ");
    let tracks = if tracks.is_empty() {
        "none — create one with add_track: {\"kind\":\"instrument\"}".to_string()
    } else {
        tracks
    };
    let returns = if returns.is_empty() {
        "none — create one with add_return: {\"name\":\"Reverb\"}".to_string()
    } else {
        returns
    };
    invalid_args(format!(
        "unknown strip target \"{target}\" — pass a track id, \"master\", or a return-bus id. Tracks: {tracks}. Returns: {returns}. Master: \"master\". Example: {{\"track\":\"master\",\"volume_db\":-3}}"
    ))
}

/// `invalid_args` for a return-bus id that is not in the materialized
/// project (`set_send`/`remove_return`): lists every existing return
/// id + name, or explains how to add one.
fn unknown_return_err(project: &Project, return_id: &str) -> CoreError {
    let known = project
        .returns
        .iter()
        .map(|r| format!("{} (\"{}\")", r.id, r.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown return \"{return_id}\": the project has no return buses. Add one with add_return: {{\"name\":\"Reverb\"}}"
        )
    } else {
        format!("unknown return \"{return_id}\". Valid returns: {known}")
    })
}

/// `invalid_args` for `set_send`'s `track` arg when it names the
/// master strip or a return bus — only tracks send. Lists the track
/// ids so the caller can fix the call.
fn send_source_err(project: &Project, got: &str) -> CoreError {
    let tracks = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if tracks.is_empty() {
        format!(
            "\"{got}\" is not a track — only tracks send (returns and the master receive). The project has no tracks; create one with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else {
        format!(
            "\"{got}\" is not a track — only tracks send (returns and the master receive). Tracks: {tracks}"
        )
    })
}

/// `invalid_args` for the automation commands' `track` arg when it
/// names the master strip or a return bus — only tracks carry lanes.
/// Lists the track ids, like `send_source_err`.
fn automation_track_err(project: &Project, got: &str) -> CoreError {
    let tracks = project
        .tracks
        .iter()
        .map(|t| format!("{} (\"{}\")", t.id, t.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if tracks.is_empty() {
        format!(
            "\"{got}\" is not a track — only tracks carry automation lanes. The project has no tracks; create one with add_track: {{\"kind\":\"instrument\"}}"
        )
    } else {
        format!("\"{got}\" is not a track — only tracks carry automation lanes. Tracks: {tracks}")
    })
}

/// `invalid_args` for a lane id not on `tr` — lists the track's lanes
/// with their targets, or explains how to add the first one.
fn unknown_lane_err(tr: &Track, lane: &str) -> CoreError {
    let known = tr
        .automation
        .iter()
        .map(|l| format!("\"{}\" ({})", l.id, automation_target_desc(&l.target)))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown automation lane \"{lane}\" on track \"{}\" — the track has no lanes. Add one with add_automation_lane: {{\"track\":\"{}\",\"target\":{{\"kind\":\"volume\"}}}}",
            tr.id, tr.id
        )
    } else {
        format!(
            "unknown automation lane \"{lane}\" on track \"{}\". Its lanes: {known}",
            tr.id
        )
    })
}

/// `invalid_args` for an `add_automation_lane` target that does not
/// resolve on `tr` — echoes what was asked and lists every target that
/// DOES resolve on that track.
fn invalid_automation_target_err(
    project: &Project,
    tr: &Track,
    target: &AutomationTarget,
) -> CoreError {
    invalid_args(format!(
        "invalid automation target {} on track \"{}\" — it does not resolve there (a send needs a return id from get_context → returns, an instrument_param a param id the instrument has, an effect_param an effect id on the track's strip plus one of its param ids). Valid targets on this track: {}",
        serde_json::to_string(target).unwrap_or_else(|_| "?".to_string()),
        tr.id,
        automation_targets_desc(project, tr)
    ))
}

/// A lane target as a short human label for commit messages and error
/// text: `volume`, `send "r4k2n9"`, `param "threshold_db" of effect
/// "e4k2n9"`.
fn automation_target_desc(target: &AutomationTarget) -> String {
    match target {
        AutomationTarget::Volume => "volume".to_string(),
        AutomationTarget::Pan => "pan".to_string(),
        AutomationTarget::Send { return_id } => format!("send \"{return_id}\""),
        AutomationTarget::InstrumentParam { param } => {
            format!("instrument param \"{param}\"")
        }
        AutomationTarget::EffectParam { effect, param } => {
            format!("param \"{param}\" of effect \"{effect}\"")
        }
    }
}

/// Every automation target that resolves on `tr`, wire-shaped with
/// ranges — `add_automation_lane`'s invalid-target error and an LLM
/// recovering from one read the same list.
fn automation_targets_desc(project: &Project, tr: &Track) -> String {
    let mut out = vec![
        "{\"kind\":\"volume\"} (−120–6 dB)".to_string(),
        "{\"kind\":\"pan\"} (−1–1)".to_string(),
    ];
    for r in &project.returns {
        out.push(format!(
            "{{\"kind\":\"send\",\"return_id\":\"{}\"}} (−120–6 dB into \"{}\")",
            r.id, r.name
        ));
    }
    match &tr.kind {
        TrackKind::Instrument {
            instrument: Instrument::Synth { .. },
        } => {
            for d in SYNTH_PARAMS {
                out.push(format!(
                    "{{\"kind\":\"instrument_param\",\"param\":\"{}\"}} ({}–{})",
                    d.id, d.min, d.max
                ));
            }
        }
        TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Melodic { .. },
                },
        } => {
            out.push("{\"kind\":\"instrument_param\",\"param\":\"root\"} (0–127)".to_string());
        }
        _ => {}
    }
    for fx in &tr.strip.fx {
        for d in effect_params(fx.kind) {
            out.push(format!(
                "{{\"kind\":\"effect_param\",\"effect\":\"{}\",\"param\":\"{}\"}} ({} {}–{})",
                fx.id,
                d.id,
                fx.kind.as_str(),
                d.min,
                d.max
            ));
        }
    }
    out.join(", ")
}

/// `invalid_args` for a pattern id that is not in the materialized
/// project: lists every existing pattern id + name.
fn unknown_pattern_err(project: &Project, pattern: &str) -> CoreError {
    let known = project
        .patterns
        .values()
        .map(|p| format!("{} (\"{}\")", p.id, p.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown pattern \"{pattern}\": the project has no patterns yet. Create one first with create_pattern: {{\"track\":\"<track_id>\"}}"
        )
    } else {
        format!("unknown pattern \"{pattern}\". Existing patterns: {known}")
    })
}

/// `invalid_args` for a slot id that is not in the materialized
/// project: lists every existing slot id + the track it belongs to, or
/// explains how to create one.
fn unknown_slot_err(project: &Project, slot: &str) -> CoreError {
    let known = project
        .slots
        .values()
        .map(|s| format!("{} (track \"{}\")", s.id, s.track))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown slot \"{slot}\": the project has no slots yet. Create one first with create_pattern: {{\"track\":\"<track_id>\"}}"
        )
    } else {
        format!("unknown slot \"{slot}\". Existing slots: {known}")
    })
}

/// `invalid_args` for a section id that is not in the materialized
/// project: lists every existing section id + name.
fn unknown_section_err(project: &Project, section: &str) -> CoreError {
    let known = project
        .sections
        .iter()
        .map(|s| format!("{} (\"{}\")", s.id, s.name))
        .collect::<Vec<_>>()
        .join(", ");
    invalid_args(if known.is_empty() {
        format!(
            "unknown section \"{section}\": the project has no sections yet. Create one first with add_section: {{\"name\":\"Verse\",\"start\":0,\"end\":15360}}"
        )
    } else {
        format!("unknown section \"{section}\". Existing sections: {known}")
    })
}

/// The `add_section`/`update_section` range rule: `end` must exceed
/// `start` and fit the `i64` the doc stores.
fn check_section_range(start: u64, end: u64) -> Result<(), CoreError> {
    if end <= start {
        return Err(invalid_args(format!(
            "end must be > start with both ≥ 0 (got start {start}, end {end}). One bar is 3840, one step is 240. Example: {{\"start\":0,\"end\":7680}}"
        )));
    }
    if end > i64::MAX as u64 {
        return Err(invalid_args(format!(
            "end must be ≤ {} ticks (got {end}). One bar is 3840, one step is 240",
            i64::MAX
        )));
    }
    Ok(())
}

/// Validates the provided note fields against the same rules `add_notes`
/// documents; `ctx` is the per-element prefix (`"notes[2]"` or
/// `"updates[0]"`) so errors name the bad index.
fn check_note_fields(
    ctx: &str,
    key: Option<u64>,
    start: Option<u64>,
    len: Option<u64>,
    vel: Option<f64>,
    detune: Option<f32>,
    pattern_len: u64,
) -> Result<(), CoreError> {
    if let Some(k) = key {
        if k > 127 {
            return Err(invalid_args(format!(
                "{ctx}.key must be 0–127 (got {k}). Example: {{\"key\":36}}"
            )));
        }
    }
    if let Some(s) = start {
        if s >= pattern_len {
            return Err(invalid_args(format!(
                "{ctx}.start must be ≥ 0 and < the pattern's length_ticks {pattern_len} (got {s}). One bar is 3840, one step is 240"
            )));
        }
    }
    if let Some(l) = len {
        if l == 0 || l > i64::MAX as u64 {
            return Err(invalid_args(format!(
                "{ctx}.len must be between 1 and {} ticks (got {l}). One bar is 3840, one step is 240",
                i64::MAX
            )));
        }
    }
    if let Some(v) = vel {
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(invalid_args(format!(
                "{ctx}.vel must be between 0 and 1 (got {v})"
            )));
        }
    }
    if let Some(d) = detune {
        if !d.is_finite() {
            return Err(invalid_args(format!(
                "{ctx}.detune must be a finite number of semitones (got {d})"
            )));
        }
    }
    Ok(())
}

/// The pattern's [`LoroMap`] inside a commit.
pub(crate) fn pattern_map(root: &LoroMap, pattern_id: &str) -> LoroResult<LoroMap> {
    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
    match patterns.get(pattern_id) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => Err(LoroError::ArgErr(
            format!("pattern \"{pattern_id}\" is missing").into(),
        )),
    }
}

/// The section's [`LoroMap`] inside a commit — the write counterpart of
/// the `K_SECTIONS` reader. Commands validate against the materialized
/// project before committing; a missing map is a broken doc, not a
/// caller error.
fn section_map(root: &LoroMap, section_id: &str) -> LoroResult<LoroMap> {
    let sections = root.ensure_mergeable_map(K_SECTIONS)?;
    match sections.get(section_id) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => Err(LoroError::ArgErr(
            format!("section \"{section_id}\" is missing").into(),
        )),
    }
}

/// The pattern's `notes` [`LoroList`] inside a commit, repairing a
/// missing or wrong-typed `notes` key with a fresh list.
pub(crate) fn notes_container(root: &LoroMap, pattern_id: &str) -> LoroResult<LoroList> {
    let pm = pattern_map(root, pattern_id)?;
    match pm.get("notes") {
        Some(ValueOrContainer::Container(Container::List(l))) => Ok(l),
        _ => pm.insert_container("notes", LoroList::new()),
    }
}

/// The slot's [`LoroMap`] inside a commit — the write counterpart of
/// the `K_SLOTS` reader in `doc.rs`. Commands validate against the
/// materialized project before committing; a missing map is a broken
/// doc, not a caller error.
fn slot_map(root: &LoroMap, slot_id: &str) -> LoroResult<LoroMap> {
    let slots = root.ensure_mergeable_map(K_SLOTS)?;
    match slots.get(slot_id) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => Err(LoroError::ArgErr(
            format!("slot \"{slot_id}\" is missing").into(),
        )),
    }
}

/// The slot's `variants` [`LoroList`] inside a commit, repairing a
/// missing or wrong-typed `variants` key with a fresh list.
fn variants_container(sm: &LoroMap) -> LoroResult<LoroList> {
    match sm.get("variants") {
        Some(ValueOrContainer::Container(Container::List(l))) => Ok(l),
        _ => sm.insert_container("variants", LoroList::new()),
    }
}

/// The pattern's `row_lengths` [`LoroMap`] inside a commit, repairing a
/// missing or wrong-typed `row_lengths` key with a fresh map.
fn row_lengths_container(root: &LoroMap, pattern_id: &str) -> LoroResult<LoroMap> {
    let pm = pattern_map(root, pattern_id)?;
    match pm.get("row_lengths") {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => pm.insert_container("row_lengths", LoroMap::new()),
    }
}

/// The track's `clips` [`LoroList`] inside a commit, repairing a missing
/// or wrong-typed `clips` key with a fresh list.
pub(crate) fn clips_container(root: &LoroMap, track_id: &str) -> LoroResult<LoroList> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    for i in 0..tracks.len() {
        if let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) {
            let is_track = matches!(
                tm.get("id"),
                Some(ValueOrContainer::Value(LoroValue::String(id)))
                    if id.as_str() == track_id
            );
            if !is_track {
                continue;
            }
            return match tm.get("clips") {
                Some(ValueOrContainer::Container(Container::List(l))) => Ok(l),
                _ => tm.insert_container("clips", LoroList::new()),
            };
        }
    }
    Err(LoroError::ArgErr(
        format!("track \"{track_id}\" is missing").into(),
    ))
}

/// `(clips list, index)` of the clip `clip_id` inside a commit — scans
/// every track's `clips` list. Clip ids are unique across tracks, so
/// the first match is the only one. Commands validate against the
/// materialized project before committing; a missing map is a broken
/// doc, not a caller error.
pub(crate) fn clip_position(
    root: &LoroMap,
    clip_id: &str,
) -> LoroResult<Option<(LoroList, usize)>> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    for i in 0..tracks.len() {
        let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) else {
            continue;
        };
        let Some(ValueOrContainer::Container(Container::List(clips))) = tm.get("clips") else {
            continue;
        };
        for j in 0..clips.len() {
            let Some(ValueOrContainer::Container(Container::Map(cm))) = clips.get(j) else {
                continue;
            };
            let is_clip = matches!(
                cm.get("id"),
                Some(ValueOrContainer::Value(LoroValue::String(id))) if id.as_str() == clip_id
            );
            if is_clip {
                return Ok(Some((clips, j)));
            }
        }
    }
    Ok(None)
}

/// The clip's [`LoroMap`] inside a commit — the write counterpart of
/// [`resolve_clip`]. A missing clip errors (`ArgErr`), never panics.
fn clip_map(root: &LoroMap, clip_id: &str) -> LoroResult<LoroMap> {
    match clip_position(root, clip_id)?.and_then(|(l, i)| l.get(i)) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Ok(m),
        _ => Err(LoroError::ArgErr(
            format!("clip \"{clip_id}\" is missing").into(),
        )),
    }
}

/// A clip's id — the field the `*_clips` commands match on.
pub(crate) fn clip_id(c: &Clip) -> &str {
    match c {
        Clip::PatternClip { id, .. } | Clip::AudioClip { id, .. } => id,
    }
}

/// A clip's timeline start in ticks.
fn clip_start(c: &Clip) -> u64 {
    match c {
        Clip::PatternClip { start, .. } | Clip::AudioClip { start, .. } => *start,
    }
}

/// A clip's timeline length in ticks.
fn clip_len(c: &Clip) -> u64 {
    match c {
        Clip::PatternClip { len, .. } | Clip::AudioClip { len, .. } => *len,
    }
}

/// A clip's timeline end in ticks (`start + len`).
fn clip_end(c: &Clip) -> u64 {
    clip_start(c) + clip_len(c)
}

/// A clip's muted flag.
fn clip_muted(c: &Clip) -> bool {
    match c {
        Clip::PatternClip { muted, .. } | Clip::AudioClip { muted, .. } => *muted,
    }
}

/// `fill_from_curve`'s role ladder (docs/architecture.md §3.5) —
/// drums first, `Other` trailing so it is only ever a last resort.
fn fill_role_rank(role: TrackRole) -> usize {
    match role {
        TrackRole::Drums => 0,
        TrackRole::Bass => 1,
        TrackRole::Chords => 2,
        TrackRole::Lead => 3,
        TrackRole::Fx => 4,
        TrackRole::Vocal => 5,
        TrackRole::Other => 6,
    }
}

/// The SplitMix64 finalizer — a deterministic u64→u64 mix
/// `fill_from_curve` uses to rotate same-role candidate groups by
/// `seed` (same algorithm family as dice's `Rng`, keyed per group).
fn fill_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `fill_from_curve`'s tiled copy of `clip` at a new position: fresh
/// `id`, new `start`/`len`, unmuted — every other field carried over,
/// so a pattern-clip copy stays linked to the same slot (one stack)
/// and an audio-clip copy keeps its takes, active take, gain and
/// fades. Source audio is referenced, never touched.
fn clip_tiled(clip: &Clip, id: String, start: u64, len: u64) -> Clip {
    match clip {
        Clip::PatternClip { slot, offset, .. } => Clip::PatternClip {
            id,
            slot: slot.clone(),
            start,
            len,
            offset: *offset,
            muted: false,
        },
        Clip::AudioClip {
            takes,
            active,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            ..
        } => Clip::AudioClip {
            id,
            takes: takes.clone(),
            active: *active,
            start,
            len,
            gain_db: *gain_db,
            fade_in: *fade_in,
            fade_out: *fade_out,
            fade_curve: fade_curve.clone(),
            muted: false,
        },
    }
}

/// `fill_from_curve`'s planning piece: the `[start, start+len)` slice
/// of `source` after cutting at every section edge — `head` marks the
/// slice keeping the clip's own id and start (its map is patched in
/// place; every other piece is pushed new). `verdict` is the mute
/// decision of the section the piece starts inside; `None` (start in
/// no section) keeps the clip's own muted.
struct FillPiece<'a> {
    source: &'a Clip,
    head: bool,
    start: u64,
    len: u64,
    verdict: Option<bool>,
}

/// `fill_from_curve`'s branch-side split of one clip at section
/// edges: the head keeps the clip's map — patched `len`, `muted` and
/// (audio clips) edge fades — and each tail becomes a fresh clip map
/// on the same track, written whole by [`write_clip_fields`].
struct FillSplit {
    /// Id of the clip being split (the head keeps it).
    source: String,
    head_len: u64,
    head_muted: bool,
    /// Audio clips only: `(fade_in, fade_out)` for the head — it keeps
    /// `fade_in` clamped to its new length; the cut edge has no fade.
    head_fades: Option<(u64, u64)>,
    tails: Vec<Clip>,
}

/// `fill_from_curve`'s tail piece of `clip` covering `[start,
/// start+len)` — the `split_clip` rules in a fresh map: a pattern
/// clip's `offset` advances into the pattern loop so every note keeps
/// its absolute position, every audio take's `src_offset_sec` shifts
/// by the distance from the clip start, and fades follow the edges —
/// the cut edge gets `fade_in` 0 and only the LAST piece keeps
/// `fade_out`, clamped to its own length.
fn fill_clip_piece(
    project: &Project,
    clip: &Clip,
    id: String,
    start: u64,
    len: u64,
    last: bool,
    muted: bool,
) -> Clip {
    let delta = start.saturating_sub(clip_start(clip));
    match clip {
        Clip::PatternClip { slot, offset, .. } => Clip::PatternClip {
            id,
            slot: slot.clone(),
            start,
            len,
            offset: clip_pattern_len(project, clip)
                .map(|plen| ((*offset as u128 + delta as u128) % plen as u128) as u64)
                .unwrap_or_else(|| offset.saturating_add(delta)),
            muted,
        },
        Clip::AudioClip {
            takes,
            active,
            gain_db,
            fade_out,
            fade_curve,
            ..
        } => {
            let secs = ticks_to_secs(delta, project.tempo_bpm);
            Clip::AudioClip {
                id,
                takes: takes
                    .iter()
                    .map(|t| Take {
                        audio: t.audio.clone(),
                        src_offset_sec: t.src_offset_sec + secs,
                    })
                    .collect(),
                active: *active,
                start,
                len,
                gain_db: *gain_db,
                fade_in: 0,
                fade_out: if last { (*fade_out).min(len) } else { 0 },
                fade_curve: fade_curve.clone(),
                muted,
            }
        }
    }
}

/// Writes every field of `clip` into the fresh clip map `cm` — the
/// exact layout `add_pattern_clip`, `add_audio_clip` and
/// `duplicate_clips` produce (`fill_from_curve` writes its tiled
/// copies the same way).
fn write_clip_fields(cm: &LoroMap, clip: &Clip) -> LoroResult<()> {
    cm.insert("id", clip_id(clip).to_string())?;
    cm.insert("start", clip_start(clip) as i64)?;
    cm.insert("len", clip_len(clip) as i64)?;
    cm.insert("muted", clip_muted(clip))?;
    match clip {
        Clip::PatternClip { slot, offset, .. } => {
            cm.insert("type", "pattern_clip")?;
            cm.insert("slot", slot.clone())?;
            cm.insert("offset", *offset as i64)?;
        }
        Clip::AudioClip {
            takes,
            active,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            ..
        } => {
            cm.insert("type", "audio_clip")?;
            cm.insert("gain_db", *gain_db as f64)?;
            cm.insert("fade_in", *fade_in as i64)?;
            cm.insert("fade_out", *fade_out as i64)?;
            cm.insert("fade_curve", fade_curve.clone())?;
            cm.insert("active", *active as i64)?;
            let tl = cm.insert_container("takes", LoroList::new())?;
            for t in takes {
                let tkm = tl.push_container(LoroMap::new())?;
                tkm.insert("audio", t.audio.clone())?;
                tkm.insert("src_offset_sec", t.src_offset_sec)?;
            }
        }
    }
    Ok(())
}

/// Ticks → seconds at `tempo_bpm` (one beat = `PPQ` ticks) — the
/// conversion audio clip take offsets use on trim and split.
fn ticks_to_secs(ticks: u64, tempo_bpm: f64) -> f64 {
    ticks as f64 * 60.0 / (tempo_bpm * f64::from(PPQ))
}

/// The length of the clip's active pattern in ticks — the loop the
/// clip's `offset` is measured against. `None` for audio clips and a
/// broken doc (a materialized clip always resolves its slot and
/// pattern).
fn clip_pattern_len(project: &Project, c: &Clip) -> Option<u64> {
    let Clip::PatternClip { slot, .. } = c else {
        return None;
    };
    project
        .slots
        .get(slot.as_str())
        .and_then(|s| s.variants.get(s.active))
        .and_then(|pid| project.patterns.get(pid))
        .map(|p| p.length_ticks)
}

/// Shift a pattern clip's loop offset by `shift` ticks (positive trims
/// the head; negative extends left), wrapping into the active pattern's
/// length. Shared by `trim_clip`, `split_clip` and `duplicate_range`.
fn shifted_pattern_offset(project: &Project, c: &Clip, cur_offset: u64, shift: i128) -> u64 {
    clip_pattern_len(project, c)
        .map(|plen| ((cur_offset as i128 + shift).rem_euclid(plen as i128)) as u64)
        .unwrap_or_else(|| (cur_offset as i128 + shift).max(0) as u64)
}

/// Shift every audio take's `src_offset_sec` by `shift` ticks at
/// `tempo_bpm`, clamping at 0.0. Shared by `trim_clip`, `split_clip`
/// and `duplicate_range`.
fn shifted_audio_takes(takes: &[Take], shift: i128, tempo_bpm: f64) -> Vec<Take> {
    let secs = shift as f64 * 60.0 / (tempo_bpm * f64::from(PPQ));
    takes
        .iter()
        .map(|t| Take {
            audio: t.audio.clone(),
            src_offset_sec: (t.src_offset_sec + secs).max(0.0),
        })
        .collect()
}

/// Append a materialized `Clip` into a track's Loro `clips` list under
/// `id` and `start`. Shared by `duplicate_clips` and `duplicate_range`.
fn push_clip_to_list(list: &LoroList, c: &Clip, id: &str, start: u64) -> Result<(), LoroError> {
    let cm = list.push_container(LoroMap::new())?;
    cm.insert("id", id)?;
    cm.insert("start", start as i64)?;
    cm.insert("len", clip_len(c) as i64)?;
    cm.insert("muted", clip_muted(c))?;
    match c {
        Clip::PatternClip { slot, offset, .. } => {
            cm.insert("type", "pattern_clip")?;
            cm.insert("slot", slot.clone())?;
            cm.insert("offset", *offset as i64)?;
        }
        Clip::AudioClip {
            takes,
            active,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            ..
        } => {
            cm.insert("type", "audio_clip")?;
            cm.insert("gain_db", *gain_db as f64)?;
            cm.insert("fade_in", *fade_in as i64)?;
            cm.insert("fade_out", *fade_out as i64)?;
            cm.insert("fade_curve", fade_curve.clone())?;
            cm.insert("active", *active as i64)?;
            let tl = cm.insert_container("takes", LoroList::new())?;
            for t in takes {
                let tkm = tl.push_container(LoroMap::new())?;
                tkm.insert("audio", t.audio.clone())?;
                tkm.insert("src_offset_sec", t.src_offset_sec)?;
            }
        }
    }
    Ok(())
}

/// `(track, clip)` for a clip id — clip ids are unique across tracks.
fn find_clip<'p>(project: &'p Project, id: &str) -> Option<(&'p Track, &'p Clip)> {
    project
        .tracks
        .iter()
        .find_map(|t| t.clips.iter().find(|c| clip_id(c) == id).map(|c| (t, c)))
}

/// `invalid_args` for clip ids that are not in the materialized
/// project: lists every valid clip id grouped by track.
fn unknown_clips_err(project: &Project, ids: &[&str]) -> CoreError {
    invalid_args(format!(
        "unknown clip ids {ids:?}. {}",
        clip_groups(project)
    ))
}

/// The valid clip ids per track for error messages —
/// `Clips by track: track "t1" ("Drums"): c1, c2 · track "t2" ("Bass"): c9` —
/// or guidance to create one when the project has none.
fn clip_groups(project: &Project) -> String {
    let groups = project
        .tracks
        .iter()
        .filter(|t| !t.clips.is_empty())
        .map(|t| {
            let ids = t.clips.iter().map(clip_id).collect::<Vec<_>>().join(", ");
            format!("track \"{}\" (\"{}\"): {ids}", t.id, t.name)
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if groups.is_empty() {
        "the project has no clips; place one with add_pattern_clip: {\"track\":\"<track_id>\",\"slot\":\"<slot_id>\",\"start\":0}".to_string()
    } else {
        format!("Clips by track: {groups}")
    }
}

/// Resolves every id to `(track, clip)` in input order. An unknown id
/// rejects the whole call and lists the valid clip ids grouped by
/// track; a repeated id resolves twice (harmless for writes, deduped
/// where the count matters).
fn resolve_clips<'p>(
    project: &'p Project,
    ids: &[String],
    field: &str,
) -> Result<Vec<(&'p Track, &'p Clip)>, CoreError> {
    if ids.is_empty() {
        return Err(invalid_args(format!(
            "{field} must contain at least one clip id. {}",
            clip_groups(project)
        )));
    }
    let mut out = Vec::with_capacity(ids.len());
    let mut missing: Vec<&str> = Vec::new();
    for id in ids {
        match find_clip(project, id) {
            Some(tc) => out.push(tc),
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        return Err(unknown_clips_err(project, &missing));
    }
    Ok(out)
}

/// Resolves one clip id to `(track, clip)` — the single-clip
/// commands' resolver.
fn resolve_clip<'p>(project: &'p Project, id: &str) -> Result<(&'p Track, &'p Clip), CoreError> {
    find_clip(project, id).ok_or_else(|| unknown_clips_err(project, &[id]))
}

/// The valid AUDIO clip ids per track for error messages — same shape
/// as [`clip_groups`] but filtered to `audio_clip` entries, since
/// `set_clip_gain`/`set_clip_fades` only apply to them.
fn audio_clip_groups(project: &Project) -> String {
    let groups = project
        .tracks
        .iter()
        .filter(|t| t.clips.iter().any(|c| matches!(c, Clip::AudioClip { .. })))
        .map(|t| {
            let ids = t
                .clips
                .iter()
                .filter(|c| matches!(c, Clip::AudioClip { .. }))
                .map(clip_id)
                .collect::<Vec<_>>()
                .join(", ");
            format!("track \"{}\" (\"{}\"): {ids}", t.id, t.name)
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if groups.is_empty() {
        "the project has no audio clips; place one with add_audio_clip: {\"track\":\"<audio_track_id>\",\"audio\":\"<audio_id>\",\"start\":0}".to_string()
    } else {
        format!("Audio clips by track: {groups}")
    }
}

/// Resolves one clip id to `(track, clip)` for the audio-clip-only
/// commands: an unknown id lists the valid audio clip ids, a pattern
/// clip errors saying so.
fn resolve_audio_clip<'p>(
    project: &'p Project,
    id: &str,
) -> Result<(&'p Track, &'p Clip), CoreError> {
    match find_clip(project, id) {
        Some(tc @ (_, Clip::AudioClip { .. })) => Ok(tc),
        Some((_, Clip::PatternClip { .. })) => Err(invalid_args(format!(
            "clip \"{id}\" is a pattern clip — this command applies to audio clips only. {}",
            audio_clip_groups(project)
        ))),
        None => Err(invalid_args(format!(
            "unknown audio clip id \"{id}\". {}",
            audio_clip_groups(project)
        ))),
    }
}

/// [`resolve_audio_clip`] for id lists — the `normalize_clips`/
/// `strip_silence` resolver. An empty list, an unknown id and a
/// pattern clip all reject the whole call before anything is decoded
/// or written; repeated ids resolve once.
fn resolve_audio_clips<'p>(
    project: &'p Project,
    ids: &[String],
) -> Result<Vec<(&'p Track, &'p Clip)>, CoreError> {
    if ids.is_empty() {
        return Err(invalid_args(format!(
            "ids must contain at least one clip id. {}",
            audio_clip_groups(project)
        )));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(ids.len());
    let mut missing: Vec<&str> = Vec::new();
    for id in ids {
        match find_clip(project, id) {
            Some(tc @ (_, Clip::AudioClip { .. })) => {
                if seen.insert(id.as_str()) {
                    out.push(tc);
                }
            }
            Some((_, Clip::PatternClip { .. })) => {
                return Err(invalid_args(format!(
                    "clip \"{id}\" is a pattern clip — this command applies to audio clips only. {}",
                    audio_clip_groups(project)
                )));
            }
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        return Err(invalid_args(format!(
            "unknown audio clip ids {missing:?}. {}",
            audio_clip_groups(project)
        )));
    }
    Ok(out)
}

/// A pattern clip's `offset` advanced `delta` ticks into its loop —
/// the wrapped position `split_clip`/`trim_clip`/`delete_range` write
/// so the kept notes stay at their absolute tick. Broken docs (a clip
/// whose slot or pattern is missing) degrade to a plain saturating
/// advance, matching `split_clip`.
fn advanced_pattern_offset(project: &Project, c: &Clip, delta: u64) -> u64 {
    let Clip::PatternClip { offset, .. } = c else {
        return 0;
    };
    clip_pattern_len(project, c)
        .map(|plen| ((*offset as u128 + delta as u128) % plen as u128) as u64)
        .unwrap_or_else(|| offset.saturating_add(delta))
}

/// Every take's `src_offset_sec` advanced by `delta` ticks in seconds
/// at `tempo_bpm` — the write `trim_clip`-style left-edge removals make
/// so kept audio holds its absolute position.
fn advanced_take_offsets(takes: &[Take], delta: u64, tempo_bpm: f64) -> Vec<f64> {
    let secs = ticks_to_secs(delta, tempo_bpm);
    takes.iter().map(|t| t.src_offset_sec + secs).collect()
}

/// Copies of `takes` with `src_offset_sec` advanced by `delta` ticks —
/// the tail/new clips `split_clip`/`delete_range` build.
fn advanced_takes(takes: &[Take], delta: u64, tempo_bpm: f64) -> Vec<Take> {
    let secs = ticks_to_secs(delta, tempo_bpm);
    takes
        .iter()
        .map(|t| Take {
            audio: t.audio.clone(),
            src_offset_sec: t.src_offset_sec + secs,
        })
        .collect()
}

/// Appends `(a, b)` to `spans`, merging into the last span when they
/// overlap or touch — for `strip_silence`'s pad-widened keep spans,
/// where a gap narrower than the pads on both sides disappears.
fn push_span(spans: &mut Vec<(f64, f64)>, a: f64, b: f64) {
    match spans.last_mut() {
        Some(last) if a <= last.1 => last.1 = last.1.max(b),
        _ => spans.push((a, b)),
    }
}

/// A clip `strip_silence`/`delete_range` pushes onto a track's clips
/// list inside their commit — every field resolved before the write.
enum PlannedClip {
    /// A linked pattern clip tail (`delete_range`'s spanning split).
    Pattern {
        id: String,
        slot: String,
        start: u64,
        len: u64,
        offset: u64,
        muted: bool,
    },
    /// An audio clip piece (`strip_silence` spans, `delete_range`
    /// tails).
    Audio {
        id: String,
        start: u64,
        len: u64,
        takes: Vec<Take>,
        active: usize,
        gain_db: f32,
        fade_in: u64,
        fade_out: u64,
        fade_curve: String,
        muted: bool,
    },
}

impl PlannedClip {
    /// The new clip's id.
    fn id(&self) -> &str {
        match self {
            PlannedClip::Pattern { id, .. } | PlannedClip::Audio { id, .. } => id,
        }
    }
}

/// Inserts one [`PlannedClip`] as a clip map at `index` in `clips` —
/// the write shape `add_audio_clip`, `split_clip` and
/// `duplicate_clips` already produce.
fn insert_planned_clip(clips: &LoroList, index: usize, clip: &PlannedClip) -> LoroResult<()> {
    let cm = clips.insert_container(index, LoroMap::new())?;
    match clip {
        PlannedClip::Pattern {
            id,
            slot,
            start,
            len,
            offset,
            muted,
        } => {
            cm.insert("type", "pattern_clip")?;
            cm.insert("id", id.clone())?;
            cm.insert("slot", slot.clone())?;
            cm.insert("start", *start as i64)?;
            cm.insert("len", *len as i64)?;
            cm.insert("offset", *offset as i64)?;
            cm.insert("muted", *muted)?;
        }
        PlannedClip::Audio {
            id,
            start,
            len,
            takes,
            active,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            muted,
        } => {
            cm.insert("type", "audio_clip")?;
            cm.insert("id", id.clone())?;
            cm.insert("start", *start as i64)?;
            cm.insert("len", *len as i64)?;
            cm.insert("gain_db", *gain_db as f64)?;
            cm.insert("fade_in", *fade_in as i64)?;
            cm.insert("fade_out", *fade_out as i64)?;
            cm.insert("fade_curve", fade_curve.clone())?;
            cm.insert("muted", *muted)?;
            cm.insert("active", *active as i64)?;
            let tl = cm.insert_container("takes", LoroList::new())?;
            for t in takes {
                let tkm = tl.push_container(LoroMap::new())?;
                tkm.insert("audio", t.audio.clone())?;
                tkm.insert("src_offset_sec", t.src_offset_sec)?;
            }
        }
    }
    Ok(())
}

/// One in-place clip rewrite `delete_range` applies inside its
/// commit — only `Some` fields are written.
struct ClipUpdate {
    /// The clip to rewrite.
    clip: String,
    /// New `start`, for right-edge-crossing trims.
    start: Option<u64>,
    /// New `len`, always set on a trim.
    len: Option<u64>,
    /// New `offset` — pattern clips only.
    offset: Option<u64>,
    /// New `src_offset_sec` per take — audio clips only.
    take_offsets: Option<Vec<f64>>,
    /// New `fade_in` — audio clips only.
    fade_in: Option<u64>,
    /// New `fade_out` — audio clips only.
    fade_out: Option<u64>,
}

/// Applies one [`ClipUpdate`] inside a commit. Take offsets write by
/// index over the doc's takes list, like `trim_clip` does.
fn apply_clip_update(root: &LoroMap, u: &ClipUpdate) -> LoroResult<()> {
    let cm = clip_map(root, &u.clip)?;
    if let Some(v) = u.start {
        cm.insert("start", v as i64)?;
    }
    if let Some(v) = u.len {
        cm.insert("len", v as i64)?;
    }
    if let Some(v) = u.offset {
        cm.insert("offset", v as i64)?;
    }
    if let Some(v) = u.fade_in {
        cm.insert("fade_in", v as i64)?;
    }
    if let Some(v) = u.fade_out {
        cm.insert("fade_out", v as i64)?;
    }
    if let Some(offsets) = &u.take_offsets {
        if let Some(ValueOrContainer::Container(Container::List(takes))) = cm.get("takes") {
            for (i, off) in offsets.iter().enumerate() {
                if let Some(ValueOrContainer::Container(Container::Map(tk))) = takes.get(i) {
                    tk.insert("src_offset_sec", *off)?;
                }
            }
        }
    }
    Ok(())
}

/// The slot a `slot`/`clip` argument pair points at — the resolver the
/// `set_active_alternative` command and `get_slot` query share.
/// Exactly one of the two must be given (both or neither errors); a
/// pattern clip resolves to its slot, an audio clip errors — its
/// alternatives are takes, not slot variants.
fn resolve_slot<'p>(
    project: &'p Project,
    slot: Option<&str>,
    clip: Option<&str>,
) -> Result<&'p Slot, CoreError> {
    if slot.is_some() == clip.is_some() {
        return Err(invalid_args(
            "pass exactly one of slot or clip. Example: {\"slot\":\"<slot_id>\"} or {\"clip\":\"<clip_id>\"}",
        ));
    }
    if let Some(cid) = clip {
        let (_, c) = resolve_clip(project, cid)?;
        return match c {
            Clip::PatternClip { slot, .. } => {
                project.slots.get(slot.as_str()).ok_or_else(|| {
                    invalid_args(format!(
                        "clip \"{cid}\" references slot \"{slot}\", which is not in the project"
                    ))
                })
            }
            Clip::AudioClip { .. } => Err(invalid_args(
                "audio clip alternatives are takes, not slot variants — use set_active_take: {\"clip\":\"<clip_id>\",\"take\":<index>}. Pass a pattern clip or a slot id",
            )),
        };
    }
    let sid = slot.expect("exactly one checked");
    project
        .slots
        .get(sid)
        .ok_or_else(|| unknown_slot_err(project, sid))
}

/// [`Core::prepare_audio`]'s result: the sniffed metadata, the
/// content hash, the doc-facing name, and the existing audio id when
/// the hash already lives in `project.audio` (content dedup).
struct PreparedAudio {
    /// `project.audio` id owning this content already, if any — the
    /// caller reuses it and skips the doc entry.
    existing_id: Option<String>,
    /// Lowercase BLAKE3 hex of the file bytes — the blob's file name
    /// in the media dir.
    hash: String,
    /// The source file's basename — display name only, never a path.
    name: String,
    /// Sniffed header values (sample rate, channels, frames).
    info: media::AudioInfo,
    /// The `order` a new entry gets if one is written — one above the
    /// highest `order` in `project.audio` at prepare time.
    next_order: u64,
}

/// The `order` the next `project.audio` entry gets: one above the
/// highest current `order` — 1 when the map is empty or every entry
/// still reads 0 (an older project or bad remote values). Every
/// audio-entry writer goes through [`write_audio_entry`] in the same
/// commit, so the order grows with each landed file (imports, stems,
/// recording takes).
fn next_audio_order(project: &Project) -> u64 {
    project
        .audio
        .values()
        .map(|a| a.order)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// Writes an `audio` metadata map inside a commit — the same layout
/// `import_audio` has always written; shared with `land_recording`
/// and [`Core::add_stem_tracks`], which land the entry and its
/// clip/take in the same commit. `derived_from` is `Some((source
/// audio id, kind))` for derived files (stem splits store
/// `("stem:<stem>")`); `None` writes the plain-import `null`. `order`
/// is the entry's import order — the caller's [`next_audio_order`]
/// plus the count of entries already written in this commit.
fn write_audio_entry(
    root: &LoroMap,
    id: &str,
    hash: &str,
    name: &str,
    info: &media::AudioInfo,
    derived_from: Option<(&str, &str)>,
    order: u64,
) -> LoroResult<()> {
    let audio = root.ensure_mergeable_map(K_AUDIO)?;
    let am = audio.insert_container(id, LoroMap::new())?;
    am.insert("id", id.to_string())?;
    am.insert("hash", hash.to_string())?;
    am.insert("name", name.to_string())?;
    am.insert("sample_rate", i64::from(info.sample_rate))?;
    am.insert("channels", i64::from(info.channels))?;
    am.insert("frames", i64::try_from(info.frames).unwrap_or(i64::MAX))?;
    am.insert("order", i64::try_from(order).unwrap_or(i64::MAX))?;
    // Materialize reads `derived_from` as a PLAIN value map
    // (`LoroValue::Map`) or null — a LoroMap container here would be
    // dropped with a warning.
    let derived = match derived_from {
        Some((source, kind)) => LoroValue::Map(
            vec![
                (
                    "audio".to_string(),
                    LoroValue::String(source.to_string().into()),
                ),
                (
                    "kind".to_string(),
                    LoroValue::String(kind.to_string().into()),
                ),
            ]
            .into(),
        ),
        None => LoroValue::Null,
    };
    am.insert("derived_from", derived)?;
    Ok(())
}

/// Writes `pat` as a fresh pattern map inside a commit — the same
/// layout `create_pattern` writes; used by `make_slot_unique` for the
/// forked variant copies.
/// Where clips land on a destination track (`Core::plan_dest`).
struct DestPlan {
    dest: String,
    /// Slots that move whole: only their `track` changes.
    repoint: Vec<String>,
    /// New slots: (id, active, keeper, pattern copies).
    forks: Vec<(String, usize, Option<usize>, Vec<Pattern>)>,
    /// Old slot id → the slot the clip plays on `dest`.
    slot_map: HashMap<String, String>,
}

impl DestPlan {
    fn write_slots(&self, root: &LoroMap) -> LoroResult<()> {
        let slots = root.ensure_mergeable_map(K_SLOTS)?;
        for s in &self.repoint {
            if let Some(ValueOrContainer::Container(Container::Map(sm))) = slots.get(s) {
                sm.insert("track", self.dest.clone())?;
            }
        }
        for (id, active, keeper, copies) in &self.forks {
            write_forked_slot(root, id, &self.dest, *active, *keeper, copies)?;
        }
        Ok(())
    }

    /// The clip as it lands on `dest` (pattern clips switch slot).
    fn retarget(&self, c: &Clip) -> Clip {
        let mut c = c.clone();
        if let Clip::PatternClip { slot, .. } = &mut c {
            if let Some(s) = self.slot_map.get(slot) {
                *slot = s.clone();
            }
        }
        c
    }
}

/// Writes a new slot on `track` holding `copies` (already fresh ids).
fn write_forked_slot(
    root: &LoroMap,
    slot: &str,
    track: &str,
    active: usize,
    keeper: Option<usize>,
    copies: &[Pattern],
) -> LoroResult<()> {
    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
    for pat in copies {
        write_pattern_map(&patterns, pat)?;
    }
    let slots = root.ensure_mergeable_map(K_SLOTS)?;
    let sm = slots.insert_container(slot, LoroMap::new())?;
    sm.insert("id", slot)?;
    sm.insert("track", track)?;
    let variants = sm.insert_container("variants", LoroList::new())?;
    for p in copies {
        variants.push(p.id.clone())?;
    }
    sm.insert("active", active as i64)?;
    sm.insert(
        "keeper",
        keeper.map_or(LoroValue::Null, |k| LoroValue::I64(k as i64)),
    )?;
    Ok(())
}

pub(crate) fn write_pattern_map(patterns: &LoroMap, pat: &Pattern) -> LoroResult<()> {
    let pm = patterns.insert_container(&pat.id, LoroMap::new())?;
    pm.insert("id", pat.id.clone())?;
    pm.insert("name", pat.name.clone())?;
    pm.insert("length_ticks", pat.length_ticks as i64)?;
    pm.insert("swing", pat.swing)?;
    pm.insert("origin", origin_wire(&pat.origin))?;
    let rl = pm.insert_container("row_lengths", LoroMap::new())?;
    for (k, v) in &pat.row_lengths {
        rl.insert(&k.to_string(), i64::from(*v))?;
    }
    let notes = pm.insert_container("notes", LoroList::new())?;
    for n in &pat.notes {
        let nm = notes.push_container(LoroMap::new())?;
        nm.insert("id", n.id.clone())?;
        nm.insert("key", i64::from(n.key))?;
        nm.insert("start", n.start as i64)?;
        nm.insert("len", n.len as i64)?;
        nm.insert("vel", n.vel)?;
        nm.insert("detune", f64::from(n.detune))?;
    }
    write_performance(&pm, &pat.performance)?;
    Ok(())
}

/// Writes a pattern's performance layer (`perf_on` + `perf` map) into its
/// pattern map — the layout `doc::read_performance` reads.
pub(crate) fn write_performance(pm: &LoroMap, perf: &Performance) -> LoroResult<()> {
    if perf.on && perf.notes.is_empty() {
        return Ok(());
    }
    pm.insert("perf_on", perf.on)?;
    let m = pm.insert_container("perf", LoroMap::new())?;
    for (id, p) in &perf.notes {
        m.insert(id, serde_json::to_string(p).unwrap_or_default())?;
    }
    Ok(())
}

/// The `origin` string `write_pattern_map` stores: `"manual"` for
/// [`PatternOrigin::Manual`] (the pre-dice wire value), the serde JSON
/// for richer origins — `read_pattern_origin` parses both.
fn origin_wire(origin: &PatternOrigin) -> String {
    match origin {
        PatternOrigin::Manual => "manual".to_string(),
        other => serde_json::to_string(other).expect("PatternOrigin serializes"),
    }
}

/// The slots owned by `track`, in map order.
fn slots_on_track<'p>(project: &'p Project, track: &str) -> Vec<&'p Slot> {
    project
        .slots
        .values()
        .filter(|s| s.track == track)
        .collect()
}

/// `"Slots on track \"<id>\": a, b"` or the no-slots guidance message.
fn track_slot_list(project: &Project, track: &str) -> String {
    let slots = slots_on_track(project, track);
    if slots.is_empty() {
        format!(
            "Track \"{track}\" has no slots; create one with create_pattern: {{\"track\":\"{track}\"}}"
        )
    } else {
        let ids = slots
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("Slots on track \"{track}\": {ids}")
    }
}

/// `invalid_args` when `add_pattern_clip`'s slot does not belong to the
/// given track (unknown slots land here too — the fix is the same: pick
/// one of this track's slots).
fn wrong_track_slot_err(project: &Project, track: &str, slot: &str) -> CoreError {
    invalid_args(format!(
        "slot \"{slot}\" does not belong to track \"{track}\". {}",
        track_slot_list(project, track)
    ))
}

/// The default clip length for `add_pattern_clip`: the pattern's
/// `length_ticks` — the resolved pattern when `pattern` was passed, else
/// the slot's active variant.
fn default_clip_len(project: &Project, slot_id: &str, pattern_id: Option<&str>) -> u64 {
    if let Some(pid) = pattern_id {
        if let Some(p) = project.patterns.get(pid) {
            return p.length_ticks;
        }
    }
    project
        .slots
        .get(slot_id)
        .and_then(|s| s.variants.get(s.active))
        .and_then(|pid| project.patterns.get(pid))
        .map_or(1, |p| p.length_ticks)
}

/// Up to 10 valid note ids for error messages, plus a `"(+N more)"` tail.
fn valid_note_ids(pat: &Pattern) -> String {
    if pat.notes.is_empty() {
        return format!("(pattern \"{}\" has no notes)", pat.id);
    }
    let mut s = pat
        .notes
        .iter()
        .take(10)
        .map(|n| n.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if pat.notes.len() > 10 {
        s.push_str(&format!(" (+{} more)", pat.notes.len() - 10));
    }
    s
}

/// `base`, then `"base 2"`, `"base 3"`, … — the first name not in `existing`.
fn unique_name(existing: &HashSet<&str>, base: &str) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    for n in 2.. {
        let candidate = format!("{base} {n}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    unreachable!()
}

/// `"prefix 1"`, `"prefix 2"`, … — the first name not in `existing`.
fn numbered_name(existing: &HashSet<&str>, prefix: &str) -> String {
    for n in 1.. {
        let candidate = format!("{prefix} {n}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    unreachable!()
}

/// `120` for whole tempos, `120.5` otherwise — for commit labels.
fn fmt_bpm(bpm: f64) -> String {
    if bpm.fract() == 0.0 {
        format!("{}", bpm as i64)
    } else {
        format!("{bpm}")
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::model::{DEFAULT_KEY_ROOT, DEFAULT_KEY_SCALE, DEFAULT_NAME, DEFAULT_TEMPO};

    fn user() -> Origin {
        Origin::User("test-user".to_string())
    }

    fn agent() -> Origin {
        Origin::Agent("bot-1".to_string())
    }

    fn dispatch(core: &mut Core, cmd: Command) -> Result<DispatchOk, CoreError> {
        core.dispatch(cmd, user())
    }

    fn tempo(core: &Core) -> f64 {
        core.project().tempo_bpm
    }

    fn dir_str(dir: &Path) -> String {
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn set_tempo_validates_range() {
        let mut core = Core::new_empty();
        for bad in [
            0.0,
            39.9,
            300.1,
            500.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let e = dispatch(&mut core, Command::SetTempo { bpm: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args", "bpm={bad}");
            assert!(
                e.message.contains("between 40 and 300"),
                "bpm={bad}: {}",
                e.message
            );
        }
        // Failed commands write nothing.
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        assert_eq!(core.doc.history().len(), 1);

        let ok = dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        assert!(ok.changed);
        assert_eq!(ok.value, json!({ "tempo_bpm": 150.0 }));
        assert_eq!(tempo(&core), 150.0);
    }

    #[test]
    fn set_tempo_undo_redo() {
        let mut core = Core::new();
        dispatch(&mut core, Command::SetTempo { bpm: 90.0 }).unwrap();
        dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();

        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        assert!(r.changed);
        assert_eq!(tempo(&core), 90.0);

        let r = dispatch(&mut core, Command::Redo {}).unwrap();
        assert_eq!(r.value, json!({ "redone": true }));
        assert_eq!(tempo(&core), 120.0);

        // Undo both changes, then the empty stack reports undone:false.
        dispatch(&mut core, Command::Undo {}).unwrap();
        dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": false }));
        assert!(!r.changed);
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
    }

    #[test]
    fn same_value_set_is_noop() {
        let mut core = Core::new_empty();
        // Setting the value already stored commits nothing: changed:false,
        // no history entry, no undo step — an undo item with an empty
        // inverse would undo/redo nothing.
        for cmd in [
            Command::SetTempo { bpm: DEFAULT_TEMPO },
            Command::SetKey {
                root: DEFAULT_KEY_ROOT.to_string(),
                scale: DEFAULT_KEY_SCALE.to_string(),
            },
            Command::RenameProject {
                name: DEFAULT_NAME.to_string(),
            },
        ] {
            let r = dispatch(&mut core, cmd).unwrap();
            assert!(!r.changed, "{r:?}");
        }
        assert_eq!(core.undo_count(), 0);
        assert_eq!(core.doc.history().len(), 1);
    }

    #[test]
    fn rename_project_validates() {
        let mut core = Core::new_empty();
        for bad in ["".to_string(), "   ".to_string(), "x".repeat(101)] {
            let e = dispatch(&mut core, Command::RenameProject { name: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args");
        }
        // Failed commands write nothing.
        assert_eq!(core.project().name, DEFAULT_NAME);
        assert_eq!(core.doc.history().len(), 1);

        let ok = dispatch(
            &mut core,
            Command::RenameProject {
                name: "  My Song  ".to_string(),
            },
        )
        .unwrap();
        assert!(ok.changed);
        assert_eq!(core.project().name, "My Song");
    }

    #[test]
    fn tx_groups_into_one_undo() {
        let mut core = Core::new();
        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: test".to_string(),
            },
        )
        .unwrap();
        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::RenameProject {
                name: "X".to_string(),
            },
        )
        .unwrap();
        dispatch(&mut core, Command::EndTx {}).unwrap();
        assert_eq!(tempo(&core), 150.0);
        assert_eq!(core.project().name, "X");

        // ONE undo reverts the whole transaction.
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        assert_eq!(core.project().name, DEFAULT_NAME);

        // The initial "New project" commit is not on the undo stack.
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": false }));

        // Redo restores both changes.
        let r = dispatch(&mut core, Command::Redo {}).unwrap();
        assert_eq!(r.value, json!({ "redone": true }));
        assert_eq!(tempo(&core), 150.0);
        assert_eq!(core.project().name, "X");
    }

    #[test]
    fn tx_errors_explain_fix() {
        let mut core = Core::new();

        let e = dispatch(&mut core, Command::EndTx {}).unwrap_err();
        assert_eq!(e.code, "no_tx");
        assert!(e.message.contains("begin_tx"), "{}", e.message);

        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: painting".to_string(),
            },
        )
        .unwrap();

        let e = dispatch(
            &mut core,
            Command::BeginTx {
                label: "second".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("Agent: painting"), "{}", e.message);
        assert!(e.message.contains("end_tx"), "{}", e.message);

        // undo/redo/new/open are refused while a tx is open, naming the fix.
        let e = dispatch(&mut core, Command::Undo {}).unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("end_tx"), "{}", e.message);
        let e = dispatch(&mut core, Command::NewProject {}).unwrap_err();
        assert_eq!(e.code, "tx_open");

        dispatch(&mut core, Command::EndTx {}).unwrap();
        let e = dispatch(&mut core, Command::EndTx {}).unwrap_err();
        assert_eq!(e.code, "no_tx");
    }

    #[test]
    fn user_edit_mid_agent_tx_is_refused_and_turn_stays_one_undo() {
        let mut core = Core::new();
        let tracks_before = core.project().tracks.len();

        // The agent opens its turn and makes its first edit.
        core.dispatch(
            Command::BeginTx {
                label: "Agent: make a beat".to_string(),
            },
            agent(),
        )
        .unwrap();
        core.dispatch(Command::SetTempo { bpm: 100.0 }, agent())
            .unwrap();

        // A user edit mid-turn is refused with tx_open and writes
        // nothing; the message reads for a human blocked on the agent.
        let e = core
            .dispatch(
                Command::AddTrack {
                    kind: "instrument".to_string(),
                    instrument_preset: None,
                    name: None,
                    index: None,
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("The agent is editing"), "{}", e.message);
        assert!(e.message.contains("Agent: make a beat"), "{}", e.message);
        assert_eq!(core.project().tracks.len(), tracks_before);

        // Doc-free commands still work for the user mid-turn.
        core.dispatch(Command::Play {}, user()).unwrap();

        // Another agent's doc write is refused too, naming the owner
        // kind (never a peer id).
        let e = core
            .dispatch(
                Command::SetTempo { bpm: 200.0 },
                Origin::Agent("other".to_string()),
            )
            .unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("(opened by agent)"), "{}", e.message);
        assert!(!e.message.contains("other"), "{}", e.message);

        // The owner keeps editing and closes its own turn.
        core.dispatch(Command::SetTempo { bpm: 110.0 }, agent())
            .unwrap();
        core.dispatch(Command::EndTx {}, agent()).unwrap();
        assert_eq!(tempo(&core), 110.0);

        // ONE undo (as the user) reverts the whole agent turn.
        let r = core.dispatch(Command::Undo {}, user()).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        assert_eq!(core.project().tracks.len(), tracks_before);
    }

    #[test]
    fn other_agent_cannot_end_foreign_tx_user_can_force_close() {
        let mut core = Core::new();
        core.dispatch(
            Command::BeginTx {
                label: "Agent: a".to_string(),
            },
            agent(),
        )
        .unwrap();

        // A different agent cannot close it — the tx stays open.
        let e = core
            .dispatch(Command::EndTx {}, Origin::Agent("other".to_string()))
            .unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("(opened by agent)"), "{}", e.message);
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["open_tx_label"], json!("Agent: a"));

        // A user may force-close any open tx (dead-owner escape hatch).
        core.dispatch(Command::EndTx {}, user()).unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert!(ctx["open_tx_label"].is_null());
        assert!(ctx["open_tx_owner"].is_null());
    }

    #[test]
    fn get_context_reports_open_tx_owner() {
        let mut core = Core::new();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert!(ctx["open_tx_owner"].is_null());

        core.dispatch(
            Command::BeginTx {
                label: "Agent: jam".to_string(),
            },
            agent(),
        )
        .unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["open_tx_label"], json!("Agent: jam"));
        assert_eq!(ctx["open_tx_owner"], json!("agent"));
        core.dispatch(Command::EndTx {}, agent()).unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert!(ctx["open_tx_owner"].is_null());

        core.dispatch(
            Command::BeginTx {
                label: "user edit".to_string(),
            },
            user(),
        )
        .unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["open_tx_owner"], json!("user"));
        core.dispatch(Command::EndTx {}, user()).unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert!(ctx["open_tx_owner"].is_null());
    }

    #[test]
    fn save_open_round_trip() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("song1");

        // No remembered path -> the error says to pass one.
        let mut fresh = Core::new();
        let e = dispatch(&mut fresh, Command::SaveProject { path: None }).unwrap_err();
        assert_eq!(e.code, "no_project_path");
        assert!(e.message.contains("path"), "{}", e.message);

        let mut core = Core::new();
        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::RenameProject {
                name: "Round Trip".to_string(),
            },
        )
        .unwrap();

        // Save creates the directory and writes project.loro atomically.
        let r = dispatch(
            &mut core,
            Command::SaveProject {
                path: Some(dir_str(&dir)),
            },
        )
        .unwrap();
        assert_eq!(r.value["path"], json!(dir_str(&dir)));
        assert!(dir.join(PROJECT_FILE).is_file());
        assert!(!dir.join(".project.loro.tmp").exists());

        // Bare save reuses the remembered path.
        dispatch(&mut core, Command::SetTempo { bpm: 140.0 }).unwrap();
        dispatch(&mut core, Command::SaveProject { path: None }).unwrap();

        let mut core2 = Core::new();
        let r = dispatch(
            &mut core2,
            Command::OpenProject {
                path: dir_str(&dir),
            },
        )
        .unwrap();
        assert!(r.changed);
        assert_eq!(tempo(&core2), 140.0);
        assert_eq!(core2.project().name, "Round Trip");

        // The opened path is remembered for later bare saves.
        dispatch(&mut core2, Command::SetTempo { bpm: 133.0 }).unwrap();
        dispatch(&mut core2, Command::SaveProject { path: None }).unwrap();
        let mut core3 = Core::new();
        dispatch(
            &mut core3,
            Command::OpenProject {
                path: dir_str(&dir),
            },
        )
        .unwrap();
        assert_eq!(tempo(&core3), 133.0);
    }

    #[test]
    fn open_missing_path_errors() {
        let mut core = Core::new();
        let tmp = TempDir::new().unwrap();

        // Directory does not exist.
        let missing = tmp.path().join("nope");
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&missing),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "io");
        assert!(
            e.message
                .contains(&missing.join(PROJECT_FILE).display().to_string()),
            "error must name the exact path tried: {}",
            e.message
        );

        // Directory exists but has no project.loro.
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&empty),
            },
        )
        .unwrap_err();
        assert!(
            e.message
                .contains(&empty.join(PROJECT_FILE).display().to_string()),
            "error must name the exact path tried: {}",
            e.message
        );

        // File exists but is not a Loro snapshot.
        let garbage = tmp.path().join("garbage");
        fs::create_dir_all(&garbage).unwrap();
        fs::write(garbage.join(PROJECT_FILE), b"not a loro snapshot").unwrap();
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&garbage),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_snapshot");
        assert!(
            e.message.contains(&garbage.display().to_string()),
            "{}",
            e.message
        );

        // A failed open leaves the current project untouched.
        assert_eq!(core.project().name, DEFAULT_NAME);
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
    }

    #[test]
    fn list_history_newest_first_with_origin() {
        let mut core = Core::new_empty();
        core.dispatch(
            Command::SetTempo { bpm: 120.0 },
            Origin::User("alice".to_string()),
        )
        .unwrap();
        core.dispatch(
            Command::RenameProject {
                name: "Song".to_string(),
            },
            Origin::Agent("bot-1".to_string()),
        )
        .unwrap();
        // begin_tx/end_tx produce no history entries themselves.
        core.dispatch(
            Command::BeginTx {
                label: "Agent: fix".to_string(),
            },
            agent(),
        )
        .unwrap();
        core.dispatch(Command::EndTx {}, agent()).unwrap();

        let r = dispatch(&mut core, Command::ListHistory { limit: None }).unwrap();
        let entries = r.value["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(entries[0]["message"], json!("Rename project to \"Song\""));
        assert_eq!(entries[0]["origin"], json!("agent:bot-1"));
        assert_eq!(entries[1]["message"], json!("Set tempo to 120 BPM"));
        assert_eq!(entries[1]["origin"], json!("user:alice"));
        assert_eq!(entries[2]["message"], json!("New project"));
        for e in entries {
            assert!(e["id"].is_string(), "{e:?}");
            assert!(e["timestamp"].is_i64(), "{e:?}");
            assert!(e["peer"].is_u64(), "{e:?}");
        }

        // limit is honoured.
        let r = dispatch(&mut core, Command::ListHistory { limit: Some(1) }).unwrap();
        assert_eq!(r.value["entries"].as_array().unwrap().len(), 1);
        assert_eq!(
            r.value["entries"][0]["message"],
            json!("Rename project to \"Song\"")
        );

        // Out-of-range limits error with the valid range.
        let e = dispatch(&mut core, Command::ListHistory { limit: Some(1001) }).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("1000"), "{}", e.message);
        let e = dispatch(&mut core, Command::ListHistory { limit: Some(0) }).unwrap_err();
        assert_eq!(e.code, "invalid_args");
    }

    #[test]
    fn get_context_reflects_state() {
        let mut core = Core::new();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["project"]["name"], json!(DEFAULT_NAME));
        assert_eq!(ctx["project"]["tempo_bpm"], json!(DEFAULT_TEMPO));
        assert_eq!(ctx["project"]["schema_version"], json!(1));
        assert_eq!(ctx["can_undo"], json!(false));
        assert_eq!(ctx["can_redo"], json!(false));
        assert!(ctx["project_path"].is_null());
        assert!(ctx["open_tx_label"].is_null());
        assert_eq!(ctx["warnings"], json!([]));

        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: jam".to_string(),
            },
        )
        .unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["project"]["tempo_bpm"], json!(150.0));
        assert_eq!(ctx["can_undo"], json!(true));
        assert_eq!(ctx["open_tx_label"], json!("Agent: jam"));
        dispatch(&mut core, Command::EndTx {}).unwrap();

        // After a save the project path is reported.
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("song");
        dispatch(
            &mut core,
            Command::SaveProject {
                path: Some(dir_str(&dir)),
            },
        )
        .unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["project_path"], json!(dir_str(&dir)));

        dispatch(&mut core, Command::Undo {}).unwrap();
        let ctx = core.query(Query::GetContext { full: None }).unwrap();
        assert_eq!(ctx["can_redo"], json!(true));
        assert_eq!(ctx["project"]["tempo_bpm"], json!(DEFAULT_TEMPO));
    }

    /// `clear_chat` empties the chat, stays out of undo and history.
    #[test]
    fn clear_chat_empties_chat_outside_undo() {
        let mut core = Core::new();
        add_chat(&mut core, "user", "make a beat", None);
        add_chat(&mut core, "assistant", "done", None);
        let before = dispatch(&mut core, Command::ListHistory { limit: None })
            .unwrap()
            .value;
        let r = dispatch(&mut core, Command::ClearChat {}).unwrap();
        assert_eq!(r.value, json!({ "removed": 2 }));
        let chat = core.query(Query::GetChat { limit: None }).unwrap();
        assert_eq!(chat["messages"], json!([]));
        let after = dispatch(&mut core, Command::ListHistory { limit: None })
            .unwrap()
            .value;
        assert_eq!(after, before);
        let again = dispatch(&mut core, Command::ClearChat {}).unwrap();
        assert_eq!(again.value, json!({ "removed": 0 }));
        assert!(!again.changed);
    }

    fn add_chat(core: &mut Core, role: &str, text: &str, chips: Option<Vec<String>>) -> DispatchOk {
        dispatch(
            core,
            Command::AddChatMessage {
                role: role.to_string(),
                text: text.to_string(),
                chips,
            },
        )
        .unwrap()
    }

    /// M3: chat commits inside a `begin_tx` group stay out of the undo
    /// group — one undo reverts the turn's edits, both messages remain.
    #[test]
    fn chat_inside_tx_survives_undo() {
        let mut core = Core::new();
        let pattern = core.project().patterns.keys().next().unwrap().clone();

        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: beat".to_string(),
            },
        )
        .unwrap();
        let m1 = add_chat(&mut core, "user", "make a beat", None);
        assert!(m1.changed);
        let id1 = m1.value["id"].as_str().unwrap().to_string();
        for step in [0_u64, 4] {
            dispatch(
                &mut core,
                Command::ToggleStep {
                    pattern: pattern.clone(),
                    key: 36,
                    step,
                    vel: None,
                    detune: None,
                },
            )
            .unwrap();
        }
        add_chat(
            &mut core,
            "assistant",
            "done",
            Some(vec!["toggle_step".to_string()]),
        );
        dispatch(&mut core, Command::EndTx {}).unwrap();

        let project = core.project();
        assert_eq!(project.chat.len(), 2);
        assert_eq!(project.chat[0].id, id1);
        assert_eq!(project.chat[0].role, crate::model::ChatRole::User);
        assert_eq!(project.chat[0].text, "make a beat");
        assert_eq!(project.chat[0].origin, user().to_string());
        assert!(project.chat[0].timestamp > 0);
        assert!(project.chat[0].chips.is_empty());
        assert_eq!(project.chat[1].chips, vec!["toggle_step".to_string()]);
        // The two toggles landed inside the tx.
        assert_eq!(project.patterns[&pattern].notes.len(), 2);

        // One undo = the whole tx; chat is untouched and no second
        // undo step exists (chat commits recorded nothing).
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        let project = core.project();
        assert!(project.patterns[&pattern].notes.is_empty());
        assert_eq!(project.chat.len(), 2);
        assert!(!core.undo.can_undo());
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": false }));
        assert_eq!(core.project().chat.len(), 2);
    }

    /// Chat is document state: it round-trips save/load, and a fresh
    /// project starts with an empty chat.
    #[test]
    fn chat_round_trips_save_load() {
        let dir = TempDir::new().unwrap();
        let mut core = Core::new();
        add_chat(&mut core, "user", "hi", None);
        add_chat(
            &mut core,
            "assistant",
            "yo",
            Some(vec!["a".to_string(), "b".to_string()]),
        );
        dispatch(
            &mut core,
            Command::SaveProject {
                path: Some(dir_str(dir.path())),
            },
        )
        .unwrap();

        let r = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(dir.path()),
            },
        )
        .unwrap();
        assert!(r.changed);
        let chat = core.project().chat;
        assert_eq!(chat.len(), 2);
        assert_eq!(chat[0].text, "hi");
        assert_eq!(chat[1].chips.len(), 2);

        // new_project starts an empty chat.
        dispatch(&mut core, Command::NewProject {}).unwrap();
        assert!(core.project().chat.is_empty());
    }

    /// Remote ops are untrusted: malformed chat entries drop with a
    /// warning, over-long text truncates, nothing panics.
    #[test]
    fn chat_garbage_materializes_without_panic() {
        let core = Core::new_empty();
        let root = core.doc.raw_doc().get_map("project");
        let chat = root
            .insert_container("chat", LoroList::new())
            .expect("chat list");
        chat.insert(0, "not a map").expect("garbage element");
        let bad_role = chat.insert_container(1, LoroMap::new()).expect("map");
        bad_role.insert("id", "bad1").expect("id");
        bad_role.insert("role", "robot").expect("role");
        bad_role.insert("text", "hi").expect("text");
        let bad_text = chat.insert_container(2, LoroMap::new()).expect("map");
        bad_text.insert("id", "bad2").expect("id");
        bad_text.insert("role", "user").expect("role");
        bad_text.insert("text", 42_i64).expect("text");
        let good = chat.insert_container(3, LoroMap::new()).expect("map");
        good.insert("id", "ok1").expect("id");
        good.insert("role", "assistant").expect("role");
        good.insert("text", "x".repeat(20_500)).expect("text");
        good.insert("chips", "not a list").expect("chips");
        good.insert("timestamp", "yesterday").expect("timestamp");
        // A duplicate id is dropped too.
        let dup = chat.insert_container(4, LoroMap::new()).expect("map");
        dup.insert("id", "ok1").expect("id");
        dup.insert("role", "user").expect("role");
        dup.insert("text", "dup").expect("text");
        core.doc.raw_doc().commit();

        let m = core.doc.materialize();
        assert!(!m.warnings.is_empty());
        let chat = &m.project.chat;
        assert_eq!(chat.len(), 1, "chat: {chat:?}");
        assert_eq!(chat[0].id, "ok1");
        assert_eq!(
            chat[0].text.chars().count(),
            crate::model::CHAT_TEXT_MAX_CHARS
        );
        assert_eq!(chat[0].timestamp, 0);
        assert!(chat[0].chips.is_empty());
    }

    /// Chat commits are hidden from `list_history` (still in the doc
    /// and in `doc.history()`).
    #[test]
    fn list_history_skips_chat() {
        let mut core = Core::new();
        let before = dispatch(&mut core, Command::ListHistory { limit: None }).unwrap();
        let n0 = before.value["entries"].as_array().unwrap().len();

        add_chat(&mut core, "user", "hi", None);
        // The chat commit exists in the raw change log, marked hidden.
        let last = core.doc.history().last().expect("chat change").clone();
        assert!(last.hidden);
        assert_eq!(last.origin, Some(user()));

        let after = dispatch(&mut core, Command::ListHistory { limit: None }).unwrap();
        let entries = after.value["entries"].as_array().unwrap();
        assert_eq!(entries.len(), n0, "chat must not appear: {entries:?}");
        assert!(entries
            .iter()
            .all(|e| e["message"] != json!("Chat message")));
    }

    /// add_chat_message/get_chat argument errors state the limits.
    #[test]
    fn chat_limits_error_with_fix() {
        let mut core = Core::new();
        let e = dispatch(
            &mut core,
            Command::AddChatMessage {
                role: "robot".to_string(),
                text: "hi".to_string(),
                chips: None,
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("\"user\""), "{}", e.message);
        assert!(e.message.contains("\"assistant\""), "{}", e.message);

        let e = dispatch(
            &mut core,
            Command::AddChatMessage {
                role: "user".to_string(),
                text: "x".repeat(20_001),
                chips: None,
            },
        )
        .unwrap_err();
        assert!(e.message.contains("20000"), "{}", e.message);

        let e = dispatch(
            &mut core,
            Command::AddChatMessage {
                role: "user".to_string(),
                text: "t".to_string(),
                chips: Some(vec!["c".to_string(); 51]),
            },
        )
        .unwrap_err();
        assert!(e.message.contains("50"), "{}", e.message);

        let e = dispatch(
            &mut core,
            Command::AddChatMessage {
                role: "user".to_string(),
                text: "t".to_string(),
                chips: Some(vec!["c".repeat(161)]),
            },
        )
        .unwrap_err();
        assert!(e.message.contains("160"), "{}", e.message);
        assert!(e.message.contains("chips[0]"), "{}", e.message);

        // Failed calls wrote nothing.
        assert!(core.project().chat.is_empty());

        for bad in [Some(0), Some(1001)] {
            let e = core.query(Query::GetChat { limit: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args");
            assert!(e.message.contains("1000"), "{}", e.message);
        }
    }

    /// `get_chat` returns the most recent `limit` messages, oldest first.
    #[test]
    fn get_chat_returns_last_limit_oldest_first() {
        let mut core = Core::new();
        for i in 0..5 {
            add_chat(&mut core, "user", &format!("m{i}"), None);
        }
        let v = core.query(Query::GetChat { limit: Some(2) }).unwrap();
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["text"], json!("m3"));
        assert_eq!(msgs[1]["text"], json!("m4"));
        assert_eq!(msgs[0]["role"], json!("user"));
        assert!(msgs[0]["id"].is_string());
        assert!(msgs[0]["origin"].is_string());
        assert!(msgs[0]["timestamp"].is_number());

        // Default limit (200) returns everything.
        let v = core.query(Query::GetChat { limit: None }).unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 5);
    }

    /// C-149: `set_latency_offset` validates 0.0–500.0 with a fixable
    /// error and stores runtime state only.
    #[test]
    fn set_latency_offset_validates_and_stores() {
        let mut core = Core::new();
        for bad in [-0.1, 500.1, f64::NAN, f64::INFINITY] {
            let e = dispatch(&mut core, Command::SetLatencyOffset { ms: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args", "ms={bad}");
            assert!(
                e.message.contains("0.0 and 500.0"),
                "ms={bad}: {}",
                e.message
            );
        }

        let ok = dispatch(&mut core, Command::SetLatencyOffset { ms: 10.0 }).unwrap();
        assert!(!ok.changed, "runtime setting, not a doc change");
        assert_eq!(ok.value, json!({ "latency_offset_ms": 10.0 }));
        assert_eq!(core.latency_offset_ms(), 10.0);
    }

    /// C-149: the offset is reported by the audio-settings query and
    /// never enters the undo history.
    #[test]
    fn latency_offset_shows_in_list_audio_devices_not_undo() {
        let mut core = Core::new();
        dispatch(&mut core, Command::SetLatencyOffset { ms: 12.5 }).unwrap();

        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["latency_offset_ms"], json!(12.5));

        // Runtime-only: nothing recorded, nothing to undo.
        let h = core.query(Query::UndoHistory { limit: None }).unwrap();
        assert_eq!(h["can_undo"], json!(false), "{h}");
        assert!(h["undo"].as_array().unwrap().is_empty(), "{h}");
        assert_eq!(core.undo_count(), 0);
    }

    /// C-341: `set_display_name` trims, rejects control characters and
    /// over-32-char names with fixable errors, clears on an empty
    /// name, and stores runtime state only — no session or net feature
    /// needed.
    #[test]
    fn set_display_name_validates_and_clears() {
        let mut core = Core::new();
        assert_eq!(core.display_name(), None);

        // Trims and stores; the reply echoes the stored name.
        let ok = dispatch(
            &mut core,
            Command::SetDisplayName {
                name: "  Sam  ".to_string(),
            },
        )
        .unwrap();
        assert!(!ok.changed, "runtime setting, not a doc change");
        assert_eq!(ok.value, json!({ "display_name": "Sam" }));
        assert_eq!(core.display_name(), Some("Sam"));

        // Interior control characters are rejected — the error says
        // what to pass instead.
        for bad in ["Sa\nm", "Sa\tm", "Sa\u{0}m", "Sa\u{7f}m"] {
            let e = dispatch(
                &mut core,
                Command::SetDisplayName {
                    name: bad.to_string(),
                },
            )
            .unwrap_err();
            assert_eq!(e.code, "invalid_args", "{bad:?}");
            assert!(e.message.contains("control"), "{bad:?}: {}", e.message);
        }

        // The cap counts Unicode scalars, not bytes: 33 'é' fails
        // naming the limit, exactly 32 (64 bytes) passes.
        let e = dispatch(
            &mut core,
            Command::SetDisplayName {
                name: "é".repeat(33),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("32"), "{}", e.message);
        assert!(e.message.contains("33"), "{}", e.message);
        dispatch(
            &mut core,
            Command::SetDisplayName {
                name: "é".repeat(32),
            },
        )
        .unwrap();
        assert_eq!(core.display_name().map(str::len), Some(64));

        // The rejects above never touched the stored name; whitespace
        // alone clears it to null.
        let ok = dispatch(
            &mut core,
            Command::SetDisplayName {
                name: "   ".to_string(),
            },
        )
        .unwrap();
        assert_eq!(ok.value, json!({ "display_name": null }));
        assert_eq!(core.display_name(), None);

        // Runtime-only: nothing entered the undo history.
        let h = core.query(Query::UndoHistory { limit: None }).unwrap();
        assert_eq!(h["can_undo"], json!(false), "{h}");
        assert_eq!(core.undo_count(), 0);
    }

    /// C-149: a document-only core answers `engine_required` for
    /// `run_latency_calibration` — the host intercepts it like
    /// `render_and_analyze`.
    #[test]
    fn run_latency_calibration_needs_an_engine() {
        let mut core = Core::new();
        let e = dispatch(&mut core, Command::RunLatencyCalibration {}).unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("set_latency_offset"), "{}", e.message);
        // The failure changed nothing: offset still default.
        assert_eq!(core.latency_offset_ms(), 0.0);
    }

    /// C-48: before the host injects a device list a non-null id is
    /// rejected — there is nothing valid to point the caller at — while
    /// null (the system default) still works. The rejection names null
    /// as the escape hatch and changes nothing. Saved selections
    /// survive launch through `restore_device_selection` instead.
    #[test]
    fn set_audio_device_rejects_id_when_no_devices() {
        let mut core = Core::new();
        let e = dispatch(
            &mut core,
            Command::SetAudioDevice {
                id: Some("out-a".to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("null"), "{}", e.message);
        assert!(e.message.contains("empty"), "{}", e.message);

        let e = dispatch(
            &mut core,
            Command::SetInputDevice {
                id: Some("in-a".to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("null"), "{}", e.message);
        assert!(e.message.contains("empty"), "{}", e.message);

        // The rejections changed nothing; null still selects the
        // system default on both.
        assert_eq!(core.audio_device_id(), None);
        assert_eq!(core.input_device_id(), None);
        dispatch(&mut core, Command::SetAudioDevice { id: None }).unwrap();
        dispatch(&mut core, Command::SetInputDevice { id: None }).unwrap();
        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["current"], json!(null));
        assert_eq!(v["current_input"], json!(null));

        // A saved selection restores verbatim without a list — the
        // first open falls back if the device is gone.
        core.restore_device_selection(
            Some("out-b".to_string()),
            Some("  ".to_string()), // blank is ignored
        );
        assert_eq!(core.audio_device_id(), Some("out-b"));
        assert_eq!(core.input_device_id(), None);
    }

    /// C-334: `set_input_device` validates against the host's reported
    /// input list and stores runtime state only — the input twin of
    /// `set_audio_device`.
    #[test]
    fn set_input_device_validates_against_reported_inputs() {
        let mut core = Core::new();
        core.set_input_devices(vec![AudioDeviceInfo {
            id: "mic-a".to_string(),
            name: "Mic A".to_string(),
            is_default: true,
        }]);
        dispatch(
            &mut core,
            Command::SetInputDevice {
                id: Some("mic-a".to_string()),
            },
        )
        .unwrap();

        let e = dispatch(
            &mut core,
            Command::SetInputDevice {
                id: Some("mic-b".to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("mic-a"), "{}", e.message);
        assert!(e.message.contains("null"), "{}", e.message);
        // The failed call changed nothing.
        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["current_input"], json!("mic-a"));

        let e = dispatch(
            &mut core,
            Command::SetInputDevice {
                id: Some("  ".to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args");

        // null = the system default input.
        let ok = dispatch(&mut core, Command::SetInputDevice { id: None }).unwrap();
        assert!(!ok.changed, "runtime setting, not a doc change");
        assert_eq!(ok.value, json!({ "input_device": null }));
        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["current_input"], json!(null));
    }

    /// C-334: `set_audio_config` rejects rates/frames outside the
    /// supported sets — the error lists the valid values — and stores
    /// the valid ones; omitted fields are unchanged.
    #[test]
    fn set_audio_config_rejects_unlisted_values_and_lists_valid_ones() {
        let mut core = Core::new();
        for bad in [22_050, 44_099, 48_001, 96_001] {
            let e = dispatch(
                &mut core,
                Command::SetAudioConfig {
                    sample_rate: Some(bad),
                    buffer_size: None,
                },
            )
            .unwrap_err();
            assert_eq!(e.code, "invalid_args", "rate={bad}");
            assert!(e.message.contains("44100"), "{}", e.message);
            assert!(e.message.contains("96000"), "{}", e.message);
        }
        for bad in [0, 32, 100, 4096] {
            let e = dispatch(
                &mut core,
                Command::SetAudioConfig {
                    sample_rate: None,
                    buffer_size: Some(bad),
                },
            )
            .unwrap_err();
            assert_eq!(e.code, "invalid_args", "frames={bad}");
            assert!(e.message.contains("64"), "{}", e.message);
            assert!(e.message.contains("2048"), "{}", e.message);
        }
        // A valid rate with a bad buffer is rejected whole.
        dispatch(
            &mut core,
            Command::SetAudioConfig {
                sample_rate: Some(44_100),
                buffer_size: Some(100),
            },
        )
        .unwrap_err();
        // Rejections changed nothing: still the defaults.
        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["sample_rate"], json!(48_000));
        assert_eq!(v["buffer_size"], json!(256));

        let ok = dispatch(
            &mut core,
            Command::SetAudioConfig {
                sample_rate: Some(44_100),
                buffer_size: Some(512),
            },
        )
        .unwrap();
        assert!(!ok.changed, "runtime setting, not a doc change");
        assert_eq!(ok.value["sample_rate"], json!(44_100));
        assert_eq!(ok.value["buffer_size"], json!(512));
        assert_eq!(
            ok.value["applied"],
            json!(false),
            "a document-only core cannot apply the config"
        );

        // Omitted fields keep their values.
        let ok = dispatch(
            &mut core,
            Command::SetAudioConfig {
                sample_rate: None,
                buffer_size: None,
            },
        )
        .unwrap();
        assert_eq!(ok.value["sample_rate"], json!(44_100));
        assert_eq!(ok.value["buffer_size"], json!(512));
        assert_eq!(core.audio_sample_rate(), 44_100);
        assert_eq!(core.audio_buffer_size(), 512);
    }

    /// C-334: `list_audio_devices` reports the input device list, the
    /// current input, the configured rate/frames and the audio host —
    /// alongside the existing fields.
    #[test]
    fn list_audio_devices_reports_inputs_and_config() {
        let mut core = Core::new();
        core.set_audio_devices(vec![AudioDeviceInfo {
            id: "out-1".to_string(),
            name: "Out 1".to_string(),
            is_default: true,
        }]);
        core.set_input_devices(vec![
            AudioDeviceInfo {
                id: "in-1".to_string(),
                name: "In 1".to_string(),
                is_default: true,
            },
            AudioDeviceInfo {
                id: "in-2".to_string(),
                name: "In 2".to_string(),
                is_default: false,
            },
        ]);
        core.set_audio_host("WASAPI");
        dispatch(
            &mut core,
            Command::SetInputDevice {
                id: Some("in-2".to_string()),
            },
        )
        .unwrap();
        dispatch(
            &mut core,
            Command::SetAudioConfig {
                sample_rate: Some(96_000),
                buffer_size: Some(1024),
            },
        )
        .unwrap();

        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["devices"][0]["id"], json!("out-1"));
        assert_eq!(v["inputs"].as_array().unwrap().len(), 2);
        assert_eq!(v["inputs"][1]["id"], json!("in-2"));
        assert_eq!(v["inputs"][0]["is_default"], json!(true));
        assert_eq!(v["current"], json!(null));
        assert_eq!(v["current_input"], json!("in-2"));
        assert_eq!(v["sample_rate"], json!(96_000));
        assert_eq!(v["buffer_size"], json!(1024));
        assert_eq!(v["host"], json!("WASAPI"));
        assert_eq!(v["latency_offset_ms"], json!(0.0));

        // Defaults before any injection: empty lists, null currents,
        // "none" host.
        let core = Core::new();
        let v = core.query(Query::ListAudioDevices {}).unwrap();
        assert_eq!(v["devices"], json!([]));
        assert_eq!(v["inputs"], json!([]));
        assert_eq!(v["current"], json!(null));
        assert_eq!(v["current_input"], json!(null));
        assert_eq!(v["host"], json!("none"));
        assert_eq!(v["sample_rate"], json!(48_000));
        assert_eq!(v["buffer_size"], json!(256));
    }

    /// C-211: a document-only core answers `engine_required` for
    /// `download_model` and `ml_status` — model files and index jobs
    /// are host state, intercepted like `render_and_analyze`.
    #[test]
    fn ml_commands_need_a_host() {
        let mut core = Core::new();
        let e = dispatch(
            &mut core,
            Command::DownloadModel {
                name: "clap".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
        let e = core.query(Query::MlStatus {}).unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
    }

    /// C-232: `split_stems`, `cancel_job` and `job_status` are the
    /// host's job table — a document-only core answers
    /// `engine_required` like `download_model`/`ml_status`.
    #[test]
    fn job_commands_need_a_host() {
        let mut core = Core::new();
        for cmd in [
            Command::SplitStems {
                audio: "a1".to_string(),
                stems: None,
                range: None,
            },
            Command::CancelJob {
                job_id: "j1".to_string(),
            },
        ] {
            let e = dispatch(&mut core, cmd).unwrap_err();
            assert_eq!(e.code, "engine_required");
            assert!(e.message.contains("headless"), "{}", e.message);
        }
        let e = core
            .query(Query::JobStatus {
                job_id: "j1".to_string(),
            })
            .unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
    }

    /// C-278: the multiplayer commands run on the host's network
    /// session — a document-only core answers `engine_required` like
    /// `split_stems`/`ml_status`, and the message names the host.
    #[test]
    fn bare_core_answers_engine_required_for_network_commands() {
        let mut core = Core::new();
        for cmd in [
            Command::CreateInvite {},
            Command::RevokeInvites {},
            Command::Join {
                ticket: "rdaw1abc".to_string(),
            },
            Command::Leave {},
            Command::FollowPeer {
                peer: Some("peer-id".to_string()),
            },
        ] {
            let name = cmd.name().to_string();
            let e = dispatch(&mut core, cmd).unwrap_err();
            assert_eq!(e.code, "engine_required", "{name}");
            assert!(e.message.contains("headless"), "{name}: {}", e.message);
        }
        let e = core.query(Query::ListPeers {}).unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
    }

    /// C-333: `set_mcp_server`/`get_mcp_server` are host state (a bound
    /// socket and its bearer token) — a document-only core answers
    /// `engine_required` like the other host tools.
    #[test]
    fn mcp_server_commands_need_a_host() {
        let mut core = Core::new();
        let e = dispatch(
            &mut core,
            Command::SetMcpServer {
                enabled: true,
                port: None,
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
        let e = core.query(Query::GetMcpServer {}).unwrap_err();
        assert_eq!(e.code, "engine_required");
        assert!(e.message.contains("headless"), "{}", e.message);
    }

    /// C-342: `remote_edits` attributes an imported burst to the remote
    /// doc peer — one entry for its `user:` changes and one for its
    /// `agent:` change — naming the track/pattern/slot/clip/note ids
    /// the UI flashes. The local peer's own ops inside the window are
    /// never reported.
    #[test]
    fn remote_edits_name_entities_and_author() {
        let mut a = Core::new();
        let a_track = dispatch(
            &mut a,
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
        )
        .unwrap()
        .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();

        let mut b = a.fork();
        let b_peer = b.peer_id();
        let mut b_user = |cmd: Command| b.dispatch(cmd, Origin::User(b_peer.to_string())).unwrap();
        let track = b_user(Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        })
        .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let pat = b_user(Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        })
        .value;
        let pattern = pat["pattern_id"].as_str().unwrap().to_string();
        let slot = pat["slot_id"].as_str().unwrap().to_string();
        let note_ids = b_user(Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![
                NewNote {
                    key: 36,
                    start: 0,
                    len: 240,
                    vel: None,
                    detune: None,
                },
                NewNote {
                    key: 38,
                    start: 480,
                    len: 240,
                    vel: None,
                    detune: None,
                },
            ],
        })
        .value["note_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        let clip = b_user(Command::AddPatternClip {
            track: track.clone(),
            slot: None,
            pattern: Some(pattern.clone()),
            start: 0,
            len: None,
        })
        .value["clip_id"]
            .as_str()
            .unwrap()
            .to_string();
        b_user(Command::SetTrackVolume {
            track: track.clone(),
            volume_db: -6.0,
        });
        // One edit authored by B's agent.
        b.dispatch(
            Command::MoveClips {
                clips: vec![clip.clone()],
                delta: 3840,
                track: None,
            },
            Origin::Agent(b_peer.to_string()),
        )
        .unwrap();

        // A's own local edit falls inside the diff window — its peer
        // must never be reported.
        let before = a.version();
        dispatch(
            &mut a,
            Command::RenameTrack {
                track: a_track,
                name: "mine".to_string(),
            },
        )
        .unwrap();
        let bytes = b.export_updates(&[]).unwrap();
        assert!(a.import_remote(&bytes).unwrap());

        let edits = a.remote_edits(&before);
        assert!(!edits.is_empty(), "remote edits recorded: {edits:?}");
        assert!(
            edits.iter().all(|e| e.doc_peer == b_peer),
            "own-peer ops are never reported: {edits:?}"
        );
        let user_entry = edits
            .iter()
            .find(|e| e.doc_peer == b_peer && !e.agent)
            .expect("a user-origin entry for B");
        for id in [&track, &pattern, &slot, &clip]
            .into_iter()
            .chain(note_ids.iter())
        {
            assert!(
                user_entry.entities.contains(id),
                "user entry names {id}: {:?}",
                user_entry.entities
            );
        }
        let agent_entry = edits
            .iter()
            .find(|e| e.doc_peer == b_peer && e.agent)
            .expect("an agent-origin entry for B");
        assert!(
            agent_entry.entities.contains(&clip),
            "agent entry names the moved clip: {:?}",
            agent_entry.entities
        );
    }

    /// C-342: foreign ops — containers and keys nothing materializes,
    /// a root text container, junk under `project` — never panic
    /// `remote_edits`; a real entity edit in the same burst still
    /// resolves.
    #[test]
    fn remote_edits_survive_foreign_ops() {
        let mut a = Core::new();
        let mut b = a.fork();
        let b_peer = b.peer_id();

        let track = b
            .dispatch(
                Command::AddTrack {
                    kind: "instrument".to_string(),
                    instrument_preset: None,
                    name: None,
                    index: None,
                },
                Origin::User(b_peer.to_string()),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Foreign writes no command produces: an unlabeled commit with
        // a root text container, junk keys and containers under
        // `project`, and a bogus member of a keyed collection.
        let raw = b.doc.raw_doc();
        raw.get_text("garbage").insert(0, "hello").unwrap();
        let root = raw.get_map("project");
        root.insert("mystery", 42i64).unwrap();
        let junk = root.insert_container("junk", LoroMap::new()).unwrap();
        junk.insert("x", 1i64).unwrap();
        let pats = root.ensure_mergeable_map("patterns").unwrap();
        pats.insert("not-a-pattern", "junk").unwrap();
        raw.commit();

        let before = a.version();
        let bytes = b.export_updates(&[]).unwrap();
        assert!(a.import_remote(&bytes).unwrap());

        // Never panics; foreign ops are empty-or-partial — the real
        // track edit still resolves and every author is remote.
        let edits = a.remote_edits(&before);
        assert!(
            edits.iter().all(|e| e.doc_peer == b_peer),
            "every entry is remote-authored: {edits:?}"
        );
        assert!(
            edits
                .iter()
                .flat_map(|e| e.entities.iter())
                .any(|id| id == &track),
            "the real entity still resolves: {edits:?}"
        );
    }
}
