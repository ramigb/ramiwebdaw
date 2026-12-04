//! One tool surface shared by the websocket server and the MCP server.
//!
//! [`tool_list`] is built from [`schema::tools_json`](crate::schema::tools_json)
//! — the same function that writes `ui/src/gen/tools.json` — so both
//! transports always expose exactly the tools the UI's agent sees, and a new
//! `Command`/`Query` variant shows up everywhere at once.
//!
//! [`Dispatcher`] turns a tool call (`name` + args object) back into the
//! `{"cmd"|"query": name, "args": args}` wire value, deserializes it into
//! `Command`/`Query`, and calls [`Core`]. Every failure is a [`CoreError`]
//! whose message names the tool, the bad or missing field (from serde), and
//! the tool's `Example:` line, so an LLM can fix the call without guessing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rdaw_analysis::{spectrogram_png, SpectrogramOpts, XAxis};
use rdaw_core::{
    analyze_features, compare_features, effect_params, media, spectrogram_json, AnalyzeOpts,
    AudioDeviceInfo, AuditionTarget, CaptureSource, Clip, Command, Core, CoreError, DispatchOk,
    EffectKind, Instrument, Origin, PreviewParamTarget, PreviewSource, Project, Query, SamplerMode,
    SecRange, TickRange, TrackKind, TransportState, BAR_TICKS, DEFAULT_VELOCITY, PPQ,
};
use rdaw_engine::{
    audition, audition_instrument, channel, compile_with_audio, decode_mono, kit_sample,
    synth_field, wav_file, AudioBuffers, AudioRenderer, ControlSendError, Engine, EngineHandle,
    EngineProject, InputSource, LiveParam, LoopbackLine, NullOutput, PluginNote, Preview,
    Recording, METER_BUS_CAP,
};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::audio::{self, Output};
use crate::mcp::{self, McpBackend};
use crate::mcp_http;
use crate::ml;
#[cfg(feature = "net")]
use crate::net;
use crate::net::Net;
use crate::plugins::Rack;
use crate::schema::tools_json;

/// Whether a tool mutates state (a `Command`) or only reads (a `Query`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// A `{"cmd": name, ...}` dispatch.
    Command,
    /// A `{"query": name, ...}` read.
    Query,
}

impl ToolKind {
    /// The wire tag this kind expects.
    fn tag(self) -> &'static str {
        match self {
            ToolKind::Command => "cmd",
            ToolKind::Query => "query",
        }
    }
}

/// One entry of the shared tool surface.
#[derive(Debug, Clone)]
pub struct ToolDef {
    /// Snake-case wire name, e.g. `"set_tempo"`.
    pub name: String,
    /// Command or query.
    pub kind: ToolKind,
    /// The full doc-comment text shown to agents (LLM-facing).
    pub description: String,
    /// JSON Schema of the tool's `args` object (for MCP `input_schema`).
    pub input_schema: Value,
    /// The wire message quoted from `description`'s `Example:` line,
    /// backticks stripped. Echoed back in error messages.
    pub example: String,
}

/// The shared tool list: every `Command` then every `Query`, in declaration
/// order — identical to `ui/src/gen/tools.json`.
pub fn tool_list() -> Vec<ToolDef> {
    let value = tools_json();
    let tools = value["tools"]
        .as_array()
        .expect("tools_json has a tools array");
    tools
        .iter()
        .map(|t| {
            let name = t["name"]
                .as_str()
                .expect("every tool has a name")
                .to_owned();
            let kind = match t["kind"].as_str() {
                Some("command") => ToolKind::Command,
                Some("query") => ToolKind::Query,
                other => panic!("tool '{name}' has unknown kind {other:?}"),
            };
            let description = t["description"].as_str().unwrap_or_default().to_owned();
            let example = description
                .split_once("Example:")
                .map(|(_, e)| e.trim().trim_matches('`').trim().to_owned())
                .unwrap_or_default();
            ToolDef {
                name,
                kind,
                description,
                input_schema: t["input_schema"].clone(),
                example,
            }
        })
        .collect()
}

/// Which [`Origin`] a transport tags its ops with (`user:<peer>` or
/// `agent:<peer>`; the payload is always the core's own peer id).
#[derive(Debug, Clone, Copy)]
pub enum OriginKind {
    /// The websocket/UI transport acts as the human user.
    User,
    /// The MCP transport acts as an agent.
    Agent,
}

impl OriginKind {
    fn origin(self, peer: u64) -> Origin {
        let peer = peer.to_string();
        match self {
            OriginKind::User => Origin::User(peer),
            OriginKind::Agent => Origin::Agent(peer),
        }
    }
}

/// Analysis renders (`render_and_analyze`, `view_spectrogram`) always
/// run at 48 kHz; `export_mix` renders at its chosen rate instead.
const RENDER_RATE: u32 = 48_000;

/// What [`Dispatcher::render_range`] hands back: the interleaved
/// stereo mixdown of an offline render plus the metadata callers need
/// — the rendered tick span, the project tempo (the spectrogram's bars
/// axis) and the track ids that played.
struct RenderedSpan {
    stereo: Vec<f32>,
    start: u64,
    end: u64,
    tempo_bpm: f64,
    tracks: Vec<String>,
}

impl RenderedSpan {
    /// The mono mixdown `render_and_analyze`/`view_spectrogram`
    /// analyze — the stereo average, exactly what the pre-stereo
    /// renderer produced.
    fn mono(&self) -> Vec<f32> {
        self.stereo
            .chunks_exact(2)
            .map(|c| (c[0] + c[1]) * 0.5)
            .collect()
    }
}

/// A live engine wired into a [`Dispatcher`] via [`Dispatcher::attach_engine`]:
/// the [`EngineHandle`] every output backend exposes (NullOutput, cpal)
/// plus the sample rate [`compile`] must target on each project swap.
struct EngineLink {
    handle: EngineHandle,
    sample_rate: u32,
    /// The last play/stop intent this dispatcher sent. Authoritative for
    /// `playing` — the engine never stops by itself, and the published
    /// `handle.is_playing()` lags one drain behind, so reading it would
    /// lose a stop sent before an earlier play drained.
    playing: bool,
    /// The moment id whose snapshot the engine was last sent
    /// (`Some` = that preview, `None` = the live project) — recorded
    /// only on a landed `set_project`/`set_project_quantized` send, so
    /// `get_transport` → `previewing` reports what the engine actually
    /// plays, which can differ from the core's own preview flag while
    /// a send is still queued.
    previewing: Option<String>,
    /// Most recently compiled `EngineProject` sent to the audio thread,
    /// used to read lock-free atomic telemetry (e.g. Pandora CPU/fault stats).
    last_compiled: Option<Arc<EngineProject>>,
}

impl EngineLink {
    /// Drain and discard every accumulated strip peak — called on the
    /// control thread before sending `play` on a stopped→playing edge.
    /// The tap is peak-since-last-read with no stop/swap reset, so
    /// peaks nobody polled while stopped would otherwise surface as
    /// the next playback's first `get_meters` (the stale-bus flake).
    /// `take_meters` swaps every bus slot it reads back to zero, so
    /// reading the tap's whole capacity clears it; the values are
    /// dropped. Control-thread work: one scratch `Vec` per call.
    fn drain_meters(&self) {
        let mut scratch = Vec::new();
        self.handle.take_meters(METER_BUS_CAP, &mut scratch);
    }
}

/// A fake recording input remembered across engine channel rebuilds —
/// an output reopen creates a fresh engine that knows nothing about the
/// installed `InputSource`, so the dispatcher re-installs it (Buffer:
/// the same samples; Loopback: a fresh line with the same delay, since
/// the old line's `fed` history belongs to the dead engine anyway).
/// `Ring` is deliberately not remembered: the live mic is reopened by
/// `switch_input` at the new engine rate instead.
#[derive(Clone)]
enum RememberedInput {
    /// `--fake-input`-style fixed buffer; the Arc makes remembering free.
    Buffer(Arc<[f32]>),
    /// Fake loopback, kept as its frame delay only.
    Loopback { delay_frames: u64 },
}

/// How many ended capture jobs `job_status`/`cancel_job` remember —
/// older ones fall off and answer `invalid_args` like any unknown id.
const CAPTURE_DONE_CAP: usize = 16;

/// Where a `record_bars` capture job is — `job_status`/`cancel_job`
/// report it as `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapturePhase {
    /// The engine recorder is still filling the scratch WAV — or the
    /// take is complete but no dispatch has run the harvest yet.
    Running,
    /// The take transcribed and landed (ONE commit = one undo step).
    Done,
    /// `cancel_job` or a transport `stop` ended it — nothing landed.
    Cancelled,
    /// The take stalled, a project/engine swap killed it, or the
    /// trim/transcribe/landing failed — `error` says why and the fix.
    Error,
}

impl CapturePhase {
    fn as_str(self) -> &'static str {
        match self {
            CapturePhase::Running => "running",
            CapturePhase::Done => "done",
            CapturePhase::Cancelled => "cancelled",
            CapturePhase::Error => "error",
        }
    }
}

/// Which tool armed a `record_bars` take — decides the transcribe +
/// landing calls and the `kind` `job_status` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureJobKind {
    /// `hum_to_notes` → Basic Pitch → [`Core::land_hum`].
    Hum,
    /// `beatbox_to_pattern` → onset detect + label →
    /// [`Core::land_beatbox`].
    Beatbox,
}

impl CaptureJobKind {
    /// The tool name `job_status` reports as `kind` and errors name.
    fn tool(self) -> &'static str {
        match self {
            CaptureJobKind::Hum => "hum_to_notes",
            CaptureJobKind::Beatbox => "beatbox_to_pattern",
        }
    }
}

/// One `record_bars` take — the job half of `hum_to_notes`/
/// `beatbox_to_pattern`. Armed in the arming call's dispatch (which
/// returns `{"job_id","bars"}` at once), polled through `job_status`,
/// and landed by the harvest on the next dispatch once
/// `captured_frames` reaches `target` — or ended by `cancel_job`, a
/// transport `stop`, a project swap or an engine swap.
struct CaptureJob {
    /// `job_status`/`cancel_job` → `state`.
    phase: CapturePhase,
    /// The running engine capture — `Some` only while `phase` is
    /// Running; taken by the finish (`stop_recording`) or the abort.
    recording: Option<Recording>,
    /// Which landing the take feeds.
    kind: CaptureJobKind,
    /// The target track id — re-validated at the landing, so a
    /// `remove_track` mid-take fails there (with the valid ids) and
    /// never lands on the wrong track.
    track: String,
    /// `hum_to_notes`'s `key_snap` (ignored by beatbox).
    key_snap: bool,
    /// The landing commit's origin — the arming call's.
    origin: Origin,
    /// Frames the take must reach: `bars` bars at the armed tempo.
    target: u64,
    /// Whether the transport was already rolling at arm — C-261: a
    /// finish/cancel returns to stopped + `start_tick` only when this
    /// is false; when true the transport is left alone.
    was_playing: bool,
    /// The playhead the take rolled from — restored on end when
    /// `was_playing` is false.
    start_tick: u64,
    /// Last read of the take's frame count — the Running progress
    /// numerator, kept for the final `job_status` once the recorder
    /// is gone.
    captured: u64,
    /// Stalled-output cutoff: the expected take length + slack, armed
    /// with the recorder. A take that cannot reach `target` by then
    /// dies `engine_busy` instead of hanging.
    deadline: Instant,
    /// Bars requested — `bars_total` in `job_status` replies.
    bars: u32,
    /// `capture-<n>` — the id `job_status`/`cancel_job` take.
    job_id: String,
    /// The scratch WAV — removed on every exit path.
    wav: PathBuf,
    /// Once `phase` is Done: `{"pattern_id"}` — beatbox adds
    /// `"hits"`/`"labeler"`.
    result: Option<Value>,
    /// Once `phase` is Error: why, with the fix.
    error: Option<String>,
    /// A `job_status` poll already reported the take complete — the
    /// next poll lands it, so one reply says `running` with every bar
    /// in (the "processing" moment) before the transcribe blocks.
    complete_seen: bool,
}

/// A [`Core`] plus the shared tool list, behind a transport. One
/// `Dispatcher` serves a whole transport; concurrent clients share it under
/// a mutex.
pub struct Dispatcher {
    core: Core,
    /// Live plugin instances, one per plugin slot in the project.
    rack: Rack,
    tools: Vec<ToolDef>,
    by_name: HashMap<String, usize>,
    /// Fallback `path` for `save_project {}` while the project has no saved
    /// directory yet: the `--project <dir>` argument.
    save_dir: Option<PathBuf>,
    origin: OriginKind,
    /// The live engine, when a host attached one. `None` keeps the
    /// dispatcher document-only (tests, `--dump-schema` paths).
    engine: Option<EngineLink>,
    /// The running output driving `engine`'s renderer (NullOutput or, under
    /// `audio-out`, a cpal device stream). Kept alive here for the
    /// dispatcher's lifetime; replaced by [`Dispatcher::switch_output`].
    output: Option<Output>,
    /// The live mic input stream (feature `audio-out`), kept alive so
    /// its ring keeps feeding the installed `InputSource::Ring`. Kept
    /// separate from `output` on purpose: an output device switch must
    /// not drop the input. Dropping it stops the mic.
    #[cfg(feature = "audio-out")]
    input_device: Option<rdaw_engine::cpal_in::CpalInput>,
    /// Decoded audio buffers for the engine, keyed by `(AudioFile::hash,
    /// sample_rate)` — a rate change just adds entries. INVARIANT: an
    /// entry is evicted only right after a swapped-in `EngineProject`
    /// no longer uses its hash, so a voice still holding the buffer
    /// may own the last `Arc` — the engine retires displaced buffers
    /// through its return ring and the free lands on this thread,
    /// never the audio thread.
    audio_buffers: HashMap<(String, u32), Arc<[f32]>>,
    /// `AudioFile::hash`es whose decode failed — remembered so a bad
    /// file is not re-decoded on every dispatch. A blob that is not on
    /// disk yet is NOT failed: it is retried on the next dispatch.
    audio_decode_failed: HashSet<String>,
    /// SoundFont blob hashes that failed to parse — not re-parsed on
    /// every compile.
    font_load_failed: HashSet<String>,
    /// The running engine capture (`start_recording` while an engine
    /// is attached): the control-side session — writer thread + shared
    /// counters — filling its own scratch WAV. `stop_recording` joins
    /// the writer and lands the take; a swap/drop aborts it.
    recording: Option<Recording>,
    /// The running `record_bars` take (`hum_to_notes`/
    /// `beatbox_to_pattern`): armed like `recording` but served as a
    /// background job — the arming call returns `{"job_id","bars"}` at
    /// once and the take lands from a later dispatch's
    /// [`harvest_capture`](Self::harvest_capture). Mutually exclusive
    /// with `recording` — each refuses while the other runs.
    capture: Option<CaptureJob>,
    /// The last [`CAPTURE_DONE_CAP`] ended capture jobs, newest last —
    /// `job_status`/`cancel_job` answer from here once `capture` has
    /// moved on. Capped so the table never grows.
    capture_done: VecDeque<CaptureJob>,
    /// Capture job id counter — job ids are `capture-<n>`.
    next_capture: u64,
    /// ML state: model downloads and per-folder index jobs running on
    /// worker threads. `download_model`/`ml_status` are served from
    /// here (never reaching the document core), and
    /// `add/remove_library_folder` reconcile jobs after they commit.
    ml: Arc<std::sync::Mutex<ml::MlState>>,
    /// Multiplayer state: the rdaw-net endpoint and sync session,
    /// bound lazily by create_invite/join — never at startup. Remote
    /// ops reach the core only through its `SyncDoc` adapter, which
    /// serializes on the shared dispatcher lock (see net.rs).
    /// `pub(crate)`: net.rs's attach/teardown fns take the dispatcher
    /// lock and then mutate this — its own fields stay module-private.
    pub(crate) net: Net,
    /// The `project_changed` broadcast `ws::serve` fans out to every
    /// client — remote sync imports fire it too (remote_imported), so
    /// it lives here where both producers can reach it.
    events: broadcast::Sender<()>,
    /// The `peers_changed` broadcast `ws::serve` fans out alongside —
    /// fired by the presence watch (`presence_changed`) whenever the
    /// session's peers/presence picture moves.
    peer_events: broadcast::Sender<()>,
    /// The host-supplied dispatch handle `set_mcp_server`'s HTTP server
    /// serves — a `name + args → Result<Value, CoreError>` closure.
    /// `attach_net` installs one over the shared tokio Mutex;
    /// `attach_mcp_backend` lets a host holding the dispatcher
    /// differently supply its own (every built-in host shares the
    /// tokio Mutex). `None` → `set_mcp_server` answers `unavailable`.
    mcp_backend: Option<McpBackend>,
    /// The runtime the MCP HTTP server spawns its listener on —
    /// captured alongside `mcp_backend` because the dispatch that runs
    /// `set_mcp_server` may not itself be inside a runtime.
    mcp_runtime: Option<tokio::runtime::Handle>,
    /// The running MCP streamable-HTTP server — url, bearer token and
    /// the shutdown handles. Host state only: never in the document,
    /// never synced to peers, never in `get_context` or taste exports.
    /// `None` = off (the default); dropping it closes the port.
    mcp_http: Option<mcp_http::McpHttp>,
    /// The app-settings directory (`<dir>/settings.json`). `None` =
    /// persistence off (the default — tests and embedded hosts opt in
    /// with [`Dispatcher::set_settings_dir`]; `main` always sets it to
    /// [`crate::settings::settings_dir`]).
    settings_dir: Option<PathBuf>,
    /// The fake input `set_input` last installed (Buffer/Loopback) —
    /// re-installed by [`Dispatcher::reinstall_input`] after every
    /// output reopen, which swaps in a fresh engine with no input.
    /// A remembered fake wins over the live mic; installing a `Ring`
    /// clears it.
    remembered_input: Option<RememberedInput>,
}

impl Dispatcher {
    /// Wraps `core`. `save_dir` is the `--project <dir>` fallback (or the
    /// opened dir, which `core` also remembers); `origin` picks the
    /// `user:`/`agent:` tag for commits.
    pub fn new(core: Core, save_dir: Option<PathBuf>, origin: OriginKind) -> Self {
        Self::new_ml(core, save_dir, origin, ml::MlDirs::default())
    }

    /// [`Dispatcher::new`] with explicit model/index dirs — tests
    /// point them at tempdirs so nothing touches the real app-data
    /// dirs.
    fn new_ml(core: Core, save_dir: Option<PathBuf>, origin: OriginKind, dirs: ml::MlDirs) -> Self {
        let tools = tool_list();
        let by_name = tools
            .iter()
            .enumerate()
            .map(|(i, t)| (t.name.clone(), i))
            .collect();
        let ml = ml::shared(dirs);
        // Folders already on the core (e.g. host-injected before
        // creation) start indexing right away when the model is ready.
        ml::sync_folders(&ml, core.library_folders());
        Dispatcher {
            core,
            rack: Rack::new(crate::plugins::default_backend()),
            tools,
            by_name,
            save_dir,
            origin,
            engine: None,
            output: None,
            #[cfg(feature = "audio-out")]
            input_device: None,
            audio_buffers: HashMap::new(),
            audio_decode_failed: HashSet::new(),
            font_load_failed: HashSet::new(),
            recording: None,
            capture: None,
            capture_done: VecDeque::new(),
            next_capture: 0,
            ml,
            net: Net::default(),
            events: broadcast::channel(64).0,
            peer_events: broadcast::channel(64).0,
            mcp_backend: None,
            mcp_runtime: None,
            mcp_http: None,
            settings_dir: None,
            remembered_input: None,
        }
    }

    /// The finished embedding index for a canonical library `folder`,
    /// once its background job lands — `None` while idle, indexing or
    /// failed. `search_samples`' vibe mode (C-222) reads these.
    /// `ml` feature only: the return type names `rdaw_ml` directly.
    #[cfg(feature = "ml")]
    pub fn ml_index(&self, folder: &Path) -> Option<Arc<rdaw_ml::FolderIndex>> {
        ml::folder_index(&self.ml, folder)
    }

    /// Attach a live engine (the [`EngineHandle`] half of
    /// [`rdaw_engine::channel`], driven by any output backend).
    /// Immediately pushes the compiled project and the core's transport —
    /// project first, then playhead, then play — so engine and core start
    /// in sync; every later dispatch keeps them in step. Without an
    /// attached engine the dispatcher is document-only and behaves
    /// exactly as before.
    pub fn attach_engine(&mut self, handle: EngineHandle, sample_rate: u32) {
        // A capture belongs to the old channel's audio thread — it can
        // never drain a stop now. Abort it (the writer still finalizes
        // its scratch file) before the fresh engine takes over. A
        // `record_bars` take ends the same way — it can never land on
        // the new engine, so the job dies `error` and, when it had
        // started playback, the core transport is handed back before
        // the new engine is seeded from it.
        self.abort_recording();
        self.abort_capture(
            "the audio engine was restarted while the take was recording (an output device or \
             config change) — nothing landed; retry the call",
        );
        let project = Arc::new(self.compile_for_engine(sample_rate));
        // A fresh ring is never full; a send that still fails means the
        // renderer never ran, and the next dispatched call reports it as
        // `engine_busy` instead of panicking here.
        let sent = handle.set_project(Arc::clone(&project));
        let t = self.core.transport();
        let _ = handle.set_playhead(t.playhead_ticks);
        if t.playing {
            let _ = handle.play();
        }
        self.engine = Some(EngineLink {
            handle,
            sample_rate,
            playing: t.playing,
            previewing: if sent.is_ok() {
                self.core.preview_id().map(String::from)
            } else {
                None
            },
            last_compiled: sent.is_ok().then_some(project),
        });
    }

    /// Compile the current project for the engine at `sample_rate`,
    /// first decoding any `project.audio` entry not yet in the cache —
    /// all file I/O and WAV decode happens on THIS (dispatch) thread,
    /// never the audio thread.
    fn compile_for_engine(&mut self, sample_rate: u32) -> EngineProject {
        let project = self.project_for_engine();
        let audio = self.engine_audio(&project, sample_rate);
        let mut ep = compile_with_audio(&project, sample_rate, &audio);
        if self.net.remote_dirty {
            // A peer's ops are in the doc but their follow-up has not
            // run: nothing of theirs may load through this push.
            self.rack.block_foreign(&project);
        }
        ep.attach_plugins(&project, &self.rack.sync(&project, sample_rate));
        ep
    }

    /// Store what plugin windows changed since the last command — one
    /// undo step per plugin, before the command being served. Skipped
    /// while a history moment is previewed (the rack plays that moment).
    fn harvest_plugins(&mut self) -> bool {
        if self.core.preview_id().is_some() {
            return false;
        }
        let origin = OriginKind::User.origin(self.core.peer_id());
        let mut landed = false;
        for (id, state) in self.rack.harvest() {
            match self.core.store_plugin_state(&id, &state, &origin) {
                Ok(()) => landed = true,
                Err(e) => eprintln!("warning: plugin edit not stored: {}", e.message),
            }
        }
        landed
    }

    /// Test-only: load plugins through a fake.
    #[cfg(test)]
    pub(crate) fn set_plugin_backend(
        &mut self,
        backend: std::sync::Arc<dyn crate::plugins::PluginBackend>,
    ) {
        self.rack = Rack::new(backend);
    }

    /// Test-only: the live rack.
    #[cfg(test)]
    pub(crate) fn rack_for_test(&mut self) -> &mut Rack {
        &mut self.rack
    }

    /// Open, allow and scan are machine-local: no doc write, no undo.
    fn plugin_command(&mut self, cmd: &Command) -> Option<Result<Value, CoreError>> {
        Some(match cmd {
            Command::ScanPlugins {} => {
                self.rack.start_scan();
                Ok(json!({ "scanning": true }))
            }
            Command::AllowPlugin { id } => {
                self.rack.allow(id);
                self.load_plugins();
                self.rack
                    .get(id)
                    .map(|_| json!({ "id": id, "allowed": true }))
            }
            Command::OpenPlugin { id } => {
                self.load_plugins();
                self.rack.get(id).and_then(|p| {
                    p.open_window().map_err(|m| {
                        CoreError::new("plugin_window", format!("the window did not open: {m}"))
                    })?;
                    Ok(json!({ "id": id, "opened": true }))
                })
            }
            _ => return None,
        })
    }

    /// Load the project's plugins even with no engine attached.
    fn load_plugins(&mut self) {
        let rate = self.engine.as_ref().map_or(48_000, |l| l.sample_rate);
        let project = self.project_for_engine();
        if self.net.remote_dirty {
            self.rack.block_foreign(&project);
        }
        self.rack.sync(&project, rate);
    }

    /// Decode every `project.audio` blob not already in the cache at
    /// `sample_rate` and return the `(hash → mono buffer)` map
    /// `compile_with_audio` wants — the decode half of
    /// [`compile_for_engine`], factored so `render_and_analyze` can
    /// compile a *modified* project through the same cache.
    ///
    /// `audio_path` returning `None` means the blob has not synced to
    /// this machine yet: skipped (the clip compiles silent) and retried
    /// on the next compile — it is NOT remembered as failed. A real
    /// decode error lands in `audio_decode_failed` so a bad file is not
    /// re-decoded on every dispatch.
    fn engine_audio(&mut self, project: &Project, sample_rate: u32) -> AudioBuffers {
        self.load_fonts(project);
        for file in project.audio.values() {
            if self.audio_decode_failed.contains(&file.hash)
                || self
                    .audio_buffers
                    .contains_key(&(file.hash.clone(), sample_rate))
            {
                continue;
            }
            // The blob path comes from THIS project's own hash, not
            // `core.audio_path(id)`: an audio id that exists only in
            // the project being rendered (a moment snapshot or another
            // branch — added there, or deleted live) still finds its
            // blob in the media dir. The hash is untrusted doc data:
            // only a well-formed blake3 hex string may name a media
            // file (no traversal), and it is re-emitted canonically so
            // the join can never escape the dir. A blob that has not
            // synced to this machine yet skips quietly — same as
            // `audio_path` returning `None`.
            let Ok(hash) = blake3::Hash::from_hex(&file.hash) else {
                continue;
            };
            let path = self.core.media_dir().join(hash.to_hex().as_str());
            if !path.is_file() {
                continue;
            }
            match decode_mono(&path, sample_rate) {
                Ok(buf) => {
                    self.audio_buffers
                        .insert((file.hash.clone(), sample_rate), Arc::from(buf.as_slice()));
                }
                Err(_) => {
                    self.audio_decode_failed.insert(file.hash.clone());
                }
            }
        }
        self.audio_buffers
            .iter()
            .filter(|((_, sr), _)| *sr == sample_rate)
            .map(|((hash, _), buf)| (hash.clone(), Arc::clone(buf)))
            .collect()
    }

    /// Parse every SoundFont the project plays into the engine's font
    /// table (a no-op for fonts already there). Same trust rules as audio
    /// blobs: only a well-formed hash names a media file; an unsynced
    /// blob skips quietly and is retried; a parse failure is remembered.
    fn load_fonts(&mut self, project: &Project) {
        for track in &project.tracks {
            let TrackKind::Instrument {
                instrument: Instrument::SoundFont { font, .. },
            } = &track.kind
            else {
                continue;
            };
            if self.font_load_failed.contains(font) {
                continue;
            }
            let Ok(hash) = blake3::Hash::from_hex(font) else {
                continue;
            };
            let path = self.core.media_dir().join(hash.to_hex().as_str());
            if !path.is_file() {
                continue;
            }
            if let Err(e) = rdaw_engine::load_font(font, &path) {
                eprintln!("warning: SoundFont {font} did not load: {e}");
                self.font_load_failed.insert(font.clone());
            }
        }
    }

    /// Drop every cached decode (and remembered decode failure) whose
    /// hash the just-swapped-in project does not reference — at any
    /// sample rate. Called by [`push_to_engine`](Self::push_to_engine)
    /// right after a swap lands: a voice still holding an evicted
    /// buffer owns the last `Arc`, and the engine retires displaced
    /// voice buffers through its return ring, so the free always
    /// lands on this (dispatch) thread.
    fn evict_unused_audio(&mut self) {
        let project = self.project_for_engine();
        let used: HashSet<&str> = project.audio.values().map(|f| f.hash.as_str()).collect();
        self.audio_buffers
            .retain(|(hash, _), _| used.contains(hash.as_str()));
        self.audio_decode_failed
            .retain(|hash| used.contains(hash.as_str()));
    }

    /// `render_and_analyze`: offline-render `range` at 48 kHz through
    /// the shared [`render_range`](Self::render_range) path
    /// (the same `Engine` code as playback, on values only — the live
    /// engine, the transport and the document are never touched) and
    /// hand the mono mixdown to core's [`analyze_features`]. The
    /// `moment`/`branch` args pick WHICH project renders through
    /// [`Core::project_at`] (a history snapshot or another branch's
    /// doc — the live doc is never switched or previewed); neither
    /// means today's behaviour, active preview included.
    #[allow(clippy::too_many_arguments)]
    fn render_and_analyze(
        &mut self,
        range: Option<TickRange>,
        tracks: Option<Vec<String>>,
        features: Option<Vec<String>>,
        threshold_db: Option<f64>,
        min_silence_ms: Option<f64>,
        sensitivity: Option<f64>,
        per_track: Option<bool>,
        moment: Option<String>,
        branch: Option<String>,
        compare_to: Option<String>,
    ) -> Result<Value, CoreError> {
        let project = match self.core.project_at(moment.as_deref(), branch.as_deref())? {
            Some(project) => project,
            None => self.project_for_engine(),
        };
        // `compare_to`: the reference stays out of the main render.
        let mut mix = project.clone();
        if let Some(id) = &compare_to {
            if tracks.as_ref().is_some_and(|ts| ts.contains(id)) {
                return Err(CoreError::new(
                    "invalid_args",
                    format!("compare_to \"{id}\" is also in tracks — drop it from tracks; the reference always renders on its own"),
                ));
            }
            for t in mix.tracks.iter_mut().filter(|t| t.id == *id) {
                t.mute = true;
                t.solo = false;
            }
        }
        let r = self.render_range(&mix, range, tracks, RENDER_RATE, "render_and_analyze")?;
        let opts = AnalyzeOpts::resolve(threshold_db, min_silence_ms, sensitivity);
        let mut out = analyze_features(
            &r.mono(),
            RENDER_RATE,
            features.as_deref().unwrap_or(&[]),
            opts,
        )?;
        // `per_track`: every track that played is rendered alone over
        // the same resolved span and ranked by loudness — "which
        // track is loud?" in one call.
        if per_track == Some(true) {
            out["per_track"] = self.per_track_levels(&mix, r.start, r.end, &r.tracks, opts)?;
        }
        if let Some(id) = compare_to {
            let span = Some(TickRange {
                start: r.start,
                end: r.end,
            });
            let reference = self.render_range(
                &project,
                span,
                Some(vec![id]),
                RENDER_RATE,
                "render_and_analyze",
            )?;
            out["compare"] = compare_features(&r.mono(), &reference.mono(), RENDER_RATE, opts);
        }
        out["range"] = json!({ "start": r.start, "end": r.end });
        out["tracks"] = json!(r.tracks);
        out["sample_rate"] = json!(RENDER_RATE);
        Ok(out)
    }

    /// `hear`: perceptually calibrated hearing audit on the rendered mix and
    /// isolated stems (`crate::hear::hear_project`). Never touches the live
    /// engine, transport, or document.
    #[allow(clippy::too_many_arguments)]
    fn hear(
        &mut self,
        range: Option<TickRange>,
        tracks: Option<Vec<String>>,
        moment: Option<String>,
        branch: Option<String>,
        compare_moment: Option<String>,
        compare_branch: Option<String>,
        include_hits: Option<bool>,
    ) -> Result<Value, CoreError> {
        if compare_moment.is_some() && compare_branch.is_some() {
            return Err(CoreError::new(
                "invalid_args",
                "pass either compare_moment or compare_branch, not both",
            ));
        }
        let project = match self.core.project_at(moment.as_deref(), branch.as_deref())? {
            Some(project) => project,
            None => self.project_for_engine(),
        };
        let audio = self.engine_audio(&project, crate::hear::HEAR_RATE);
        let opts = crate::hear::HearOpts {
            range,
            tracks,
            include_hits: include_hits == Some(true),
            audio: &audio,
        };
        if compare_moment.is_some() || compare_branch.is_some() {
            let baseline_project = self
                .core
                .project_at(compare_moment.as_deref(), compare_branch.as_deref())?
                .ok_or_else(|| {
                    CoreError::new(
                        "invalid_args",
                        "compare_moment or compare_branch did not resolve to a project snapshot",
                    )
                })?;
            let baseline_audio = self.engine_audio(&baseline_project, crate::hear::HEAR_RATE);
            let rack = &self.rack;
            crate::hear::hear_project_diff(
                &project,
                opts,
                crate::hear::CompareTarget {
                    project: &baseline_project,
                    audio: &baseline_audio,
                    moment: compare_moment.as_deref(),
                    branch: compare_branch.as_deref(),
                },
                |p, ep| {
                    ep.attach_plugins(p, &rack.offline(p, crate::hear::HEAR_RATE));
                },
            )
        } else {
            let rack = &self.rack;
            crate::hear::hear_project(&project, opts, |p, ep| {
                ep.attach_plugins(p, &rack.offline(p, crate::hear::HEAR_RATE));
            })
        }
    }

    /// `listen`: offline stereo 16-bit PCM WAV snippet (max 30 s, default
    /// 24 kHz) for audio-capable models. Read-only: never touches the live
    /// engine, transport, or document.
    fn listen(
        &mut self,
        range: Option<TickRange>,
        tracks: Option<Vec<String>>,
        moment: Option<String>,
        branch: Option<String>,
        sample_rate: Option<u32>,
    ) -> Result<Value, CoreError> {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;

        const LISTEN_MAX_SECS: f64 = 30.0;
        const LISTEN_DEFAULT_RATE: u32 = 24_000;

        let rate = match sample_rate.unwrap_or(LISTEN_DEFAULT_RATE) {
            r @ (16_000 | 24_000 | 48_000) => r,
            other => {
                return Err(CoreError::new(
                    "invalid_args",
                    format!(
                        "unsupported sample_rate {other} — valid rates for listen are 16000, 24000 (default), or 48000 Hz"
                    ),
                ));
            }
        };
        let project = match self.core.project_at(moment.as_deref(), branch.as_deref())? {
            Some(project) => project,
            None => self.project_for_engine(),
        };
        // Enforce the 30 s cap before rendering so a long song fails fast
        // without wasting CPU.
        let preview_span = match range {
            Some(TickRange { start, end }) if end > start => Some((start, end)),
            Some(_) => None, // render_range will return the standard range error
            None => project
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter())
                .map(clip_end)
                .max()
                .map(|end| (0, end)),
        };
        if let Some((start, end)) = preview_span {
            let span_secs =
                (end - start) as f64 * 60.0 / (project.tempo_bpm.max(1.0) * f64::from(PPQ));
            if span_secs > LISTEN_MAX_SECS {
                return Err(CoreError::new(
                    "invalid_args",
                    format!(
                        "listen is capped at {LISTEN_MAX_SECS:.0} s (requested {span_secs:.1} s) — pass a shorter \"range\" in ticks (e.g. 2–4 bars: {{\"start\":0,\"end\":15360}})"
                    ),
                ));
            }
        }
        let scope_label = match &tracks {
            None => "mix".to_string(),
            Some(ids) if ids.len() == 1 => project
                .tracks
                .iter()
                .find(|t| t.id == ids[0])
                .map(|t| t.name.clone())
                .unwrap_or_else(|| ids[0].clone()),
            Some(ids) => format!("{} tracks", ids.len()),
        };
        let r = self.render_range(&project, range, tracks, rate, "listen")?;
        let wav = encode_wav16(&r.stereo, rate)?;
        let frames = r.stereo.len() / 2;
        let duration_sec = (frames as f64 / f64::from(rate) * 1000.0).round() / 1000.0;
        let start_bar = r.start as f64 / 3840.0 + 1.0;
        let end_bar = r.end as f64 / 3840.0 + 1.0;
        let caption = format!(
            "Stereo WAV ({duration_sec:.2} s, {rate} Hz, 16-bit, bars {start_bar:.1}–{end_bar:.1}, {scope_label})"
        );
        let bytes = wav.len();
        let wav_base64 = STANDARD.encode(&wav);
        Ok(json!({
            "mime": "audio/wav",
            "wav_base64": wav_base64,
            "sample_rate": rate,
            "channels": 2,
            "bits_per_sample": 16,
            "duration_sec": duration_sec,
            "bytes": bytes,
            "range": { "start": r.start, "end": r.end },
            "tempo_bpm": r.tempo_bpm,
            "tracks": r.tracks,
            "caption": caption,
        }))
    }

    /// `render_and_analyze`'s `per_track` pass: each track in the
    /// render set is rendered alone over the mix's resolved span
    /// (same clone-and-override path — the doc, the transport and the
    /// live engine stay untouched) and reported as
    /// `{track, name, lufs, peak_db}`, loudest first by `lufs` with
    /// silent (`null`) tracks last. `project` is the project the mix
    /// rendered — a moment/branch snapshot when the caller asked for
    /// one — so names and ranks follow THAT project's tracks.
    fn per_track_levels(
        &mut self,
        project: &Project,
        start: u64,
        end: u64,
        track_ids: &[String],
        opts: AnalyzeOpts,
    ) -> Result<Value, CoreError> {
        let names: HashMap<&str, &str> = project
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t.name.as_str()))
            .collect();
        let levels = ["lufs".to_string(), "peak_db".to_string()];
        let span = Some(TickRange { start, end });
        let mut rows = Vec::with_capacity(track_ids.len());
        for id in track_ids {
            let r = self.render_range(
                project,
                span,
                Some(vec![id.clone()]),
                RENDER_RATE,
                "render_and_analyze",
            )?;
            let mut a = analyze_features(&r.mono(), RENDER_RATE, &levels, opts)?;
            rows.push(json!({
                "track": id,
                "name": names.get(id.as_str()).copied().unwrap_or(id.as_str()),
                "lufs": a["lufs"].take(),
                "peak_db": a["peak_db"].take(),
            }));
        }
        // Loudest first; `null` (silent) sinks to the end. Stable, so
        // equal levels keep project order.
        rows.sort_by(|a, b| {
            let lufs = |v: &Value| v["lufs"].as_f64().unwrap_or(f64::NEG_INFINITY);
            lufs(b).total_cmp(&lufs(a))
        });
        Ok(Value::Array(rows))
    }

    /// `search_samples` modes `"vibe"`/`"both"`: the host path — the
    /// document core only knows `"name"` (and errors naming this host
    /// for the vibe modes). The name-mode pass doubles as argument
    /// validation — query/kind/limit errors are identical to mode
    /// `"name"` — and supplies the results `"both"` leads with.
    /// [`ml::search_samples`] embeds the query and ranks the ready
    /// folder indexes; the `ml`-less stub answers `engine_required`.
    fn search_samples_vibe(
        &self,
        query: &str,
        mode: &str,
        kind: Option<&str>,
        limit: Option<u64>,
    ) -> Result<Value, CoreError> {
        let name_mode = self.core.query(Query::SearchSamples {
            query: query.to_string(),
            mode: Some("name".to_string()),
            kind: kind.map(str::to_string),
            limit,
        })?;
        // Reconcile the shared folder/index view before reading it —
        // the same sync `ml_status` does, so host-injected folder
        // lists count too.
        ml::sync_folders(&self.ml, self.core.library_folders());
        ml::search_samples(&self.ml, query, mode, kind, limit, name_mode)
    }

    /// `view_spectrogram` for the sources that need the offline
    /// renderer: `None`/`"mix"` renders the mix as the project is set,
    /// a track id renders just that track — both through
    /// [`render_range`](Self::render_range), so the doc, the
    /// transport and the live engine are never touched. The mono
    /// mixdown goes to `spectrogram_png` with a bar-numbered x axis.
    /// `sec_range` is an audio-id-only arg and errors naming `range`.
    fn view_spectrogram_render(
        &mut self,
        source: Option<String>,
        range: Option<TickRange>,
        sec_range: Option<SecRange>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Value, CoreError> {
        if sec_range.is_some() {
            return Err(CoreError::new(
                "invalid_args",
                "\"sec_range\" applies to a raw audio id source only — for a track or \"mix\" pass \"range\" in ticks (PPQ 960, one bar = 3840), e.g. {\"range\":{\"start\":0,\"end\":3840}}",
            ));
        }
        let track = source.as_deref().filter(|s| *s != "mix");
        let project = self.project_for_engine();
        let r = self.render_range(
            &project,
            range,
            track.map(|id| vec![id.to_string()]),
            RENDER_RATE,
            "view_spectrogram",
        )?;
        let spec = spectrogram_png(
            &r.mono(),
            RENDER_RATE,
            &SpectrogramOpts {
                width: width.unwrap_or(1024),
                height: height.unwrap_or(512),
                x_axis: XAxis::Bars {
                    bpm: r.tempo_bpm,
                    start_tick: r.start,
                    // The project model has no time signature yet —
                    // the bars axis assumes 4/4.
                    beats_per_bar: 4,
                },
            },
        );
        Ok(spectrogram_json(&spec, "bars", track.unwrap_or("mix")))
    }

    /// Whether a `view_spectrogram` `source` is a render (a track id
    /// or `None`/`"mix"`, served here) rather than a doc source core
    /// answers (an audio id or audio clip id — and any unknown id,
    /// whose error core lists every valid source in).
    fn spectrogram_is_render(&self, source: Option<&str>) -> bool {
        let project = self.project_for_engine();
        source.is_none_or(|s| s == "mix" || project.tracks.iter().any(|t| t.id == s))
    }

    /// The offline render `render_and_analyze`, `view_spectrogram` and
    /// `export_mix` share: compile `project` (with the `tracks`
    /// override applied to a CLONE — never the doc), run `range` at
    /// `rate` through the same `Engine` code path as playback and
    /// return the interleaved stereo mixdown. `project` is what the
    /// caller chose — the live/previewed project from
    /// [`project_for_engine`](Self::project_for_engine), or a
    /// moment/branch snapshot from [`Core::project_at`]. `tool` names
    /// the calling tool in error messages. Everything below works on
    /// values: the live engine, the transport and the document are
    /// never touched.
    fn render_range(
        &mut self,
        project: &Project,
        range: Option<TickRange>,
        tracks: Option<Vec<String>>,
        rate: u32,
        tool: &str,
    ) -> Result<RenderedSpan, CoreError> {
        /// Render cap — 10 minutes.
        const MAX_SECS: f64 = 600.0;
        /// Offline block size — immaterial to the output.
        const BLOCK: usize = 512;

        // `tracks` becomes a mute/solo override on a cloned
        // materialized project: the listed ids play, everything else
        // is muted — for this render only. The doc and the live engine
        // never see it.
        let mut render = project.clone();
        if let Some(ids) = &tracks {
            if ids.is_empty() {
                return Err(CoreError::new(
                    "invalid_args",
                    "tracks must list at least one track id — omit \"tracks\" to analyze the whole mix",
                ));
            }
            let missing: Vec<&str> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| !render.tracks.iter().any(|t| t.id == **id))
                .collect();
            if !missing.is_empty() {
                let known = render
                    .tracks
                    .iter()
                    .map(|t| format!("{} (\"{}\")", t.id, t.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(CoreError::new(
                    "invalid_args",
                    format!("unknown track ids {missing:?}. Existing tracks: {known}"),
                ));
            }
            for t in &mut render.tracks {
                t.mute = !ids.contains(&t.id);
                t.solo = false;
            }
        }
        // A range render is a linear pass over the timeline — never
        // wrap on the loop region.
        render.loop_region = None;

        // The rendered tick span: the caller's `range`, else 0 .. the
        // end of the last clip in the project.
        let (start, end) = match range {
            Some(TickRange { start, end }) if end > start => (start, end),
            Some(TickRange { start, end }) => {
                return Err(CoreError::new(
                    "invalid_args",
                    format!(
                        "range.end must be > range.start (got {start}..{end}). One bar is 3840 ticks, one 16th step is 240"
                    ),
                ));
            }
            None => {
                let end = render
                    .tracks
                    .iter()
                    .flat_map(|t| t.clips.iter())
                    .map(clip_end)
                    .max();
                match end {
                    Some(end) => (0, end),
                    None => {
                        return Err(CoreError::new(
                            "invalid_args",
                            "the project has no clips to render — place one first with add_pattern_clip or add_audio_clip",
                        ));
                    }
                }
            }
        };
        let span_secs = (end - start) as f64 * 60.0 / (render.tempo_bpm.max(1.0) * f64::from(PPQ));
        if span_secs > MAX_SECS {
            return Err(CoreError::new(
                "invalid_args",
                format!(
                    "the range is {span_secs:.1} s — {tool} caps at {MAX_SECS:.0} s (10 min). Pass a narrower range"
                ),
            ));
        }

        let audio = self.engine_audio(&render, rate);
        let mut ep = compile_with_audio(&render, rate, &audio);
        ep.attach_plugins(&render, &self.rack.offline(&render, rate));
        let ep = Arc::new(ep);
        let start_frame = ep.tick_to_frame(start);
        let end_frame = ep.tick_to_frame(end);
        if end_frame <= start_frame {
            return Err(CoreError::new(
                "invalid_args",
                format!("range {start}..{end} ticks is under one sample at {rate} Hz — widen it"),
            ));
        }
        // render_offline itself always starts at frame zero; a range
        // render runs the same loop but seeks to `start` first so a
        // mid-timeline span renders only its own frames.
        let frames = (end_frame - start_frame) as usize;
        let mut engine = Engine::new(rate);
        engine.set_project(ep);
        engine.set_playhead(start);
        engine.play();
        let mut stereo = vec![0.0f32; frames * 2];
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(BLOCK);
            engine.process(&mut stereo[done * 2..(done + n) * 2]);
            done += n;
        }

        let tracks = match &tracks {
            Some(ids) => ids.clone(),
            None => render.tracks.iter().map(|t| t.id.clone()).collect(),
        };
        Ok(RenderedSpan {
            stereo,
            start,
            end,
            tempo_bpm: render.tempo_bpm,
            tracks,
        })
    }

    /// `export_mix`: render the requested span through the shared
    /// [`render_range`](Self::render_range) path at the chosen rate —
    /// on values only, the live engine, the transport and the doc are
    /// never touched — write a stereo WAV (16/24-bit PCM) or MP3
    /// (LAME CBR), picked by the path's extension, then fold the mix
    /// into the active taste profile once via
    /// [`Core::record_export_signal`]. A taste-save failure surfaces
    /// as a `warning` field in the reply, never as an error.
    fn export_mix(
        &mut self,
        path: Option<String>,
        bit_depth: Option<u16>,
        bitrate_kbps: Option<u16>,
        sample_rate: Option<u32>,
        span: Option<String>,
        range: Option<TickRange>,
    ) -> Result<Value, CoreError> {
        // The extension is the format (an omitted path lands on
        // <slug>.wav); format-specific args are checked before any
        // render — the mismatched-arg errors name the right arg to use.
        let wants_mp3 = path
            .as_deref()
            .and_then(|p| Path::new(p).extension())
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
        if wants_mp3 {
            if bit_depth.is_some() {
                return Err(CoreError::new(
                    "invalid_args",
                    "bit_depth applies to .wav only; use bitrate_kbps for .mp3".to_string(),
                ));
            }
        } else if bitrate_kbps.is_some() {
            return Err(CoreError::new(
                "invalid_args",
                "bitrate_kbps applies to .mp3 only; use bit_depth for .wav".to_string(),
            ));
        }
        let bit_depth = bit_depth.unwrap_or(24);
        if !matches!(bit_depth, 16 | 24) {
            return Err(CoreError::new(
                "invalid_args",
                format!("bit_depth must be 16 or 24 (got {bit_depth})"),
            ));
        }
        let bitrate_kbps = if wants_mp3 {
            let b = bitrate_kbps.unwrap_or(320);
            if !matches!(b, 128 | 160 | 192 | 224 | 256 | 320) {
                return Err(CoreError::new(
                    "invalid_args",
                    format!("bitrate_kbps must be one of 128, 160, 192, 224, 256, 320 (got {b})"),
                ));
            }
            Some(b)
        } else {
            None
        };
        let rate = sample_rate.unwrap_or(RENDER_RATE);
        if !matches!(rate, 44_100 | 48_000) {
            return Err(CoreError::new(
                "invalid_args",
                format!("sample_rate must be 44100 or 48000 (got {rate})"),
            ));
        }
        // The tick span: an explicit `range` wins over `span`; "song"
        // defers to render_range's last-clip-end default, "loop" reads
        // the project loop region.
        let range = match range {
            Some(r) => Some(r),
            None => match span.as_deref().unwrap_or("song") {
                "song" => None,
                "loop" => {
                    let region = self.project_for_engine().loop_region.ok_or_else(|| {
                        CoreError::new(
                            "invalid_args",
                            "span \"loop\" needs a loop region and the project has none — set one first with set_loop (e.g. {\"cmd\":\"set_loop\",\"args\":{\"start\":0,\"end\":7680}}) or use span \"song\"".to_string(),
                        )
                    })?;
                    Some(TickRange {
                        start: region.start,
                        end: region.end,
                    })
                }
                other => {
                    return Err(CoreError::new(
                        "invalid_args",
                        format!(
                            "unknown span {other:?}. Valid spans: \"song\" (default — tick 0 to the end of the last clip), \"loop\" (the project loop region) — or pass \"range\" in ticks"
                        ),
                    ));
                }
            },
        };
        let target = self.export_target(path.as_deref())?;
        let project = self.project_for_engine();
        let r = self.render_range(&project, range, None, rate, "export_mix")?;
        let frames = r.stereo.len() / 2;
        let mut out = match bitrate_kbps {
            Some(kbps) => {
                write_mp3(&target, &r.stereo, rate, kbps)?;
                json!({
                    "path": target.to_string_lossy(),
                    "format": "mp3",
                    "frames": frames,
                    "seconds": frames as f64 / f64::from(rate),
                    "sample_rate": rate,
                    "bitrate_kbps": kbps,
                    // Same convention as analyze_features' peak_db:
                    // null for digital silence, else dBFS at 0.1
                    // precision.
                    "peak_db": peak_db_json(&r.stereo),
                })
            }
            None => {
                write_wav(&target, &r.stereo, rate, bit_depth)?;
                json!({
                    "path": target.to_string_lossy(),
                    "format": "wav",
                    "frames": frames,
                    "seconds": frames as f64 / f64::from(rate),
                    "sample_rate": rate,
                    "bit_depth": bit_depth,
                    // Same convention as analyze_features' peak_db:
                    // null for digital silence, else dBFS at 0.1
                    // precision.
                    "peak_db": peak_db_json(&r.stereo),
                })
            }
        };
        // The file is fully written and flushed at this point: fold
        // the fader offsets into the taste profile exactly once. A
        // save failure rides the reply, never fails the export.
        if let Some(warning) = self.core.record_export_signal() {
            out["warning"] = json!(warning);
        }
        Ok(out)
    }

    /// Resolve `export_mix`'s `path` arg to the file to write and
    /// apply the safety rules in order: the target may never BE one
    /// of the project's pool blobs or a file under a library folder
    /// (non-destructive audio is a non-negotiable — canonicalized
    /// where it exists, so links resolve), and the extension must be
    /// `.wav` or `.mp3` — `.mp3` additionally requires the `mp3`
    /// build feature.
    fn export_target(&self, path: Option<&str>) -> Result<PathBuf, CoreError> {
        let needs_saved = || {
            CoreError::new(
                "invalid_args",
                "an unsaved project has no exports dir — pass an absolute .wav path or call save_project first".to_string(),
            )
        };
        let target = match path {
            Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
            Some(p) => self
                .core
                .project_dir()
                .ok_or_else(needs_saved)?
                .join("exports")
                .join(p),
            None => {
                let dir = self.core.project_dir().ok_or_else(needs_saved)?;
                dir.join("exports").join(format!(
                    "{}.wav",
                    export_slug(&self.project_for_engine().name)
                ))
            }
        };
        let canon = std::fs::canonicalize(&target).ok();
        let project = self.project_for_engine();
        for id in project.audio.keys() {
            let Some(blob) = self.core.audio_path(id) else {
                continue;
            };
            let blob = std::fs::canonicalize(&blob).unwrap_or(blob);
            if canon.as_deref() == Some(blob.as_path()) {
                return Err(CoreError::new(
                    "invalid_args",
                    format!(
                        "path \"{}\" is the project audio file \"{id}\" — exports never overwrite source audio; pick another export path",
                        target.display()
                    ),
                ));
            }
        }
        if let Some(canon) = &canon {
            for folder in self.core.library_folders() {
                let root = std::fs::canonicalize(folder).unwrap_or_else(|_| PathBuf::from(folder));
                if canon.starts_with(&root) {
                    return Err(CoreError::new(
                        "invalid_args",
                        format!(
                            "path \"{}\" is a file inside library folder \"{folder}\" — exports never overwrite library files; pick a path outside the library",
                            canon.display()
                        ),
                    ));
                }
            }
        }
        match target
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("wav") => Ok(target),
            #[cfg(feature = "mp3")]
            Some("mp3") => Ok(target),
            #[cfg(not(feature = "mp3"))]
            Some("mp3") => Err(CoreError::new(
                "invalid_args",
                "this build has no MP3 encoder; export a .wav path instead".to_string(),
            )),
            _ => Err(CoreError::new(
                "invalid_args",
                if cfg!(feature = "mp3") {
                    format!(
                        "path \"{}\" must end in .wav or .mp3 — export_mix writes WAV and MP3 files",
                        target.display()
                    )
                } else {
                    format!(
                        "path \"{}\" must end in .wav — export_mix writes WAV files only (this build has no MP3 encoder)",
                        target.display()
                    )
                },
            )),
        }
    }

    /// The project the engine should play right now: the previewed
    /// history moment while `preview_moment` is active, else the live
    /// project. What [`Dispatcher::compile_for_engine`] compiles.
    pub fn project_for_engine(&self) -> Project {
        self.core
            .preview_project()
            .cloned()
            .unwrap_or_else(|| self.core.project())
    }

    /// Test-only: how many decoded buffers the engine cache holds.
    #[cfg(test)]
    fn cached_audio_buffers(&self) -> usize {
        self.audio_buffers.len()
    }

    /// Injects the host's audio output device list into the core
    /// (`list_audio_devices` serves exactly this list and
    /// `set_audio_device` validates ids against it). Host-only — see
    /// [`Core::set_audio_devices`].
    pub fn set_audio_devices(&mut self, devices: Vec<AudioDeviceInfo>) {
        self.core.set_audio_devices(devices);
    }

    /// Injects the host's audio input device list into the core —
    /// `list_audio_devices`' `inputs` and `set_input_device`'s
    /// validation list. Host-only — see [`Core::set_input_devices`].
    pub fn set_input_devices(&mut self, devices: Vec<AudioDeviceInfo>) {
        self.core.set_input_devices(devices);
    }

    /// Injects the audio host's name ("WASAPI", "ALSA", …) — what
    /// `list_audio_devices` reports as `host`. Host-only.
    pub fn set_audio_host(&mut self, host: &str) {
        self.core.set_audio_host(host);
    }

    /// The rate the live engine channel runs at — the configured rate,
    /// or the rate the device negotiated on the last open. Falls back
    /// to the core's configured rate while document-only. Hosts decode
    /// fake inputs and buffers at this rate.
    pub fn engine_sample_rate(&self) -> u32 {
        self.engine
            .as_ref()
            .map(|l| l.sample_rate)
            .unwrap_or_else(|| self.core.audio_sample_rate())
    }

    /// Point app-settings persistence at `dir`
    /// (`<dir>/settings.json`) and enable it. Hosts call this once at
    /// startup with [`crate::settings::settings_dir`], then
    /// [`load_settings`](Self::load_settings) before audio attaches.
    pub fn set_settings_dir(&mut self, dir: impl Into<PathBuf>) {
        self.settings_dir = Some(dir.into());
    }

    /// Load `<settings dir>/settings.json` and apply it through the
    /// Core's own setters — saved device selections, engine rate/buffer,
    /// latency offset and library folders. Invalid or stale values are
    /// dropped by the commands' own validation, never fatal. Call
    /// BEFORE audio attaches so saved selections steer the first opens.
    pub fn load_settings(&mut self) {
        let Some(dir) = self.settings_dir.clone() else {
            return;
        };
        self.rack.load_catalog(&dir);
        self.core.set_plugins(self.rack.catalog());
        let settings = crate::settings::load(&dir);
        crate::settings::apply(&mut self.core, &settings);
    }

    /// Rewrite `<settings dir>/settings.json` from the core's current
    /// runtime settings (temp file + rename). A write failure is a
    /// warning string the caller folds into the tool reply — never a
    /// failure of the setting itself.
    fn save_settings(&self) -> Result<(), String> {
        let Some(dir) = &self.settings_dir else {
            return Ok(());
        };
        crate::settings::save(dir, &self.core)
    }

    /// Install the engine's recording input (`--fake-input`, or a live
    /// input ring later): a capture pulls one input frame per recorded
    /// frame. Errors when no engine is attached. A `Buffer`/`Loopback`
    /// source is remembered and re-installed after every output reopen
    /// (the fresh engine would otherwise record silence); a `Ring`
    /// clears that memory — the live mic owns the input again.
    pub fn set_input(&mut self, input: InputSource) -> Result<(), CoreError> {
        let remembered = match &input {
            InputSource::Buffer(samples) => Some(RememberedInput::Buffer(Arc::clone(samples))),
            InputSource::Loopback(line) => Some(RememberedInput::Loopback {
                delay_frames: line.delay_frames(),
            }),
            InputSource::Ring(_) => None,
        };
        let Some(link) = self.engine.as_ref() else {
            return Err(CoreError::new(
                "engine_required",
                "no audio engine is attached — recording input needs one",
            ));
        };
        link.handle.set_input(input).map_err(engine_busy)?;
        self.remembered_input = remembered;
        Ok(())
    }

    /// Restore the recording input on the fresh engine an output reopen
    /// attached — a remembered fake input wins over the mic (`main`
    /// installs it after `start_audio` opened the mic); else the live
    /// mic is reopened at the new engine rate. Returns a warning
    /// message on failure — the setting call itself still succeeds.
    fn reinstall_input(&mut self) -> Option<String> {
        if let Some(fake) = self.remembered_input.clone() {
            // shortcut: a Buffer keeps its samples — it is NOT
            // resampled when the engine rate changed (test input).
            let source = match fake {
                RememberedInput::Buffer(samples) => InputSource::Buffer(samples),
                RememberedInput::Loopback { delay_frames } => {
                    InputSource::Loopback(LoopbackLine::new(delay_frames))
                }
            };
            return self.set_input(source).err().map(|e| {
                format!(
                    "the recording input could not be restored after the output reopen: {}",
                    e.message
                )
            });
        }
        #[cfg(feature = "audio-out")]
        if self.input_device.is_some() {
            return self.switch_input().err().map(|e| {
                format!(
                    "the live input could not be reopened after the output switch: {}",
                    e.message
                )
            });
        }
        None
    }

    /// Keep a live cpal input stream alive for the dispatcher's
    /// lifetime — dropping it stops the mic. The ring it feeds is
    /// installed separately via [`set_input`](Self::set_input); a fake
    /// input replacing the consumer does not stop the device, so hosts
    /// that always want fakes should not open one.
    #[cfg(feature = "audio-out")]
    pub fn set_input_device(&mut self, input: rdaw_engine::cpal_in::CpalInput) {
        self.input_device = Some(input);
    }

    /// Open an output on a fresh engine channel and attach its handle:
    /// `open` turns the audio-side [`AudioRenderer`] into a running
    /// [`Output`]. The channel is built at the core's configured rate
    /// (`set_audio_config`/restored settings). The dispatcher keeps the
    /// output alive for its own lifetime and the new engine is synced to
    /// the core (project, then playhead, then playing) by
    /// [`attach_engine`](Self::attach_engine).
    pub fn start_output(&mut self, open: impl FnOnce(AudioRenderer) -> Output) {
        let rate = self.core.audio_sample_rate();
        let (handle, renderer) = channel(rate);
        let output = open(renderer);
        self.attach_engine(handle, rate);
        self.core.set_audible(output.is_audible());
        self.output = Some(output);
    }

    /// Reopen the output on the device id the core's current selection
    /// names, at the core's configured rate and buffer size, with
    /// `open` doing the actual device open. `open` is a parameter so
    /// tests can inject a failing opener without hardware; production
    /// passes [`audio::open_device_output`]. It may be called twice: a
    /// named id that fails is retried on the system default (`None`)
    /// before silence.
    ///
    /// A fresh channel is always used: `Output::close` may return a
    /// renderer disconnected from the old handle (`CpalOutput::close`
    /// can time out on a dead device), so the returned renderer is
    /// dropped and the new engine is re-seeded with project + playhead +
    /// playing exactly like [`attach_engine`](Self::attach_engine). When
    /// the device negotiated a different rate than requested, the
    /// channel is rebuilt once at the negotiated rate — a stream running
    /// off-rate would play the project at the wrong speed.
    ///
    /// On `open` failure the engine still comes back — on the system
    /// default when that opens, else on a [`NullOutput`], with
    /// transport preserved — the core's selection resets to null
    /// (system default), and the returned `audio_device_unavailable`
    /// error reports what failed plus the valid device ids.
    pub fn switch_output(
        &mut self,
        open: impl Fn(Option<&str>, AudioRenderer, u32) -> Result<Output, (String, AudioRenderer)>,
    ) -> Result<(), CoreError> {
        // Intent + live position, captured before teardown: the fresh
        // engine resumes exactly here.
        let (playing, playhead_ticks) = self
            .engine
            .as_ref()
            .map(|l| (l.playing, l.handle.playhead_ticks()))
            .unwrap_or_default();
        if let Some(output) = self.output.take() {
            // The returned renderer may be a fresh, disconnected one —
            // never reuse it.
            drop(output.close());
        }
        // No output is attached between the close and the reopen below.
        self.core.set_audible(false);
        self.engine = None;
        // attach_engine pushes this transport onto the new engine.
        self.core.set_transport(TransportState {
            playing,
            playhead_ticks,
            // The engine went away — nothing is queued on it.
            pending_switch_ticks: None,
            // Core-owned (start_recording): set_transport keeps it.
            recording: None,
        });
        let id = self.selected_audio_device();
        let rate = self.core.audio_sample_rate();
        let frames = self.core.audio_buffer_size();
        // Open `id` on a fresh channel at the requested rate; a device
        // that negotiated a different rate gets the channel rebuilt at
        // that rate so the engine always runs at the stream's real rate.
        let open_on = |id: Option<&str>| -> Result<(EngineHandle, u32, Output), String> {
            let (handle, renderer) = channel(rate);
            let output = open(id, renderer, frames).map_err(|(msg, _r)| msg)?;
            match output.applied_config() {
                Some((applied, _)) if applied != rate => {
                    drop(handle);
                    drop(output.close());
                    let (handle, renderer) = channel(applied);
                    let output = open(id, renderer, frames).map_err(|(msg, _r)| msg)?;
                    Ok((handle, applied, output))
                }
                _ => Ok((handle, rate, output)),
            }
        };
        let (handle, rate, output, open_err) = match open_on(id.as_deref()) {
            Ok(ok) => (ok.0, ok.1, ok.2, None),
            Err(msg) if id.is_some() => match open_on(None) {
                // A bad pick falls back to the system default, not to
                // silence — sound keeps playing.
                Ok(ok) => (
                    ok.0,
                    ok.1,
                    ok.2,
                    Some(format!("{msg}; now playing on the system default")),
                ),
                Err(msg2) => {
                    let (handle, r) = channel(rate);
                    (
                        handle,
                        rate,
                        Output::Null(NullOutput::start(r, frames as usize)),
                        Some(format!("{msg}; the system default also failed: {msg2}")),
                    )
                }
            },
            Err(msg) => {
                let (handle, r) = channel(rate);
                (
                    handle,
                    rate,
                    Output::Null(NullOutput::start(r, frames as usize)),
                    Some(msg),
                )
            }
        };
        self.attach_engine(handle, rate);
        self.core.set_audible(output.is_audible());
        self.output = Some(output);
        let Some(msg) = open_err else {
            return Ok(());
        };
        // The selection committed but the device could not be opened:
        // fall back to the system default and report the failure.
        let _ = self.core.dispatch(
            Command::SetAudioDevice { id: None },
            self.origin.origin(self.core.peer_id()),
        );
        Err(self.device_unavailable(id.as_deref(), &msg))
    }

    /// Reopen the output on the core's selection with this build's
    /// opener (cpal under `audio-out`, [`NullOutput`]-only without).
    fn reopen_output(&mut self) -> Result<(), CoreError> {
        self.switch_output(audio::open_device_output)
    }

    /// Reopen the live mic input on the device id the core's input
    /// selection names (`None` = the system default) at the engine's
    /// rate, and install its ring as the recording input. A named id
    /// that fails is retried on the system default; on total failure
    /// the previous input keeps running, the selection resets to null,
    /// and `audio_device_unavailable` names the valid input ids.
    #[cfg(feature = "audio-out")]
    pub fn switch_input(&mut self) -> Result<(), CoreError> {
        use rdaw_engine::cpal_in::CpalInput;
        let id = self.core.input_device_id().map(str::to_owned);
        let rate = self.engine_sample_rate();
        let opened = match CpalInput::open(id.as_deref(), rate) {
            Ok(ok) => Ok((ok, false)),
            Err(first) if id.is_some() => match CpalInput::open(None, rate) {
                Ok(ok) => Ok((ok, true)),
                Err(msg) => Err(format!("{first}; the system default also failed: {msg}")),
            },
            Err(msg) => Err(msg),
        };
        let ((input, rx), fell_back) = match opened {
            Ok(ok) => ok,
            Err(msg) => {
                let _ = self.core.dispatch(
                    Command::SetInputDevice { id: None },
                    self.origin.origin(self.core.peer_id()),
                );
                return Err(self.input_unavailable(id.as_deref(), &msg));
            }
        };
        self.set_input(InputSource::Ring(rx))?;
        self.input_device = Some(input);
        if fell_back {
            let _ = self.core.dispatch(
                Command::SetInputDevice { id: None },
                self.origin.origin(self.core.peer_id()),
            );
        }
        Ok(())
    }

    /// The core's device selection (`None` = system default), read
    /// through the same value `list_audio_devices` reports as `current`.
    fn selected_audio_device(&self) -> Option<String> {
        self.core
            .query(Query::ListAudioDevices {})
            .ok()
            .and_then(|v| v["current"].as_str().map(str::to_owned))
    }

    /// `audio_device_unavailable`: names the selection that failed, the
    /// underlying open error, the valid device ids, and the
    /// null-for-default escape hatch — an LLM must be able to fix the
    /// call from this message alone.
    fn device_unavailable(&self, id: Option<&str>, msg: &str) -> CoreError {
        let valid = self
            .core
            .query(Query::ListAudioDevices {})
            .ok()
            .and_then(|v| {
                v["devices"].as_array().map(|ds| {
                    ds.iter()
                        .filter_map(|d| d["id"].as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(none)".to_string());
        let which = id.map_or_else(|| "the system default".to_string(), |i| format!("\"{i}\""));
        CoreError::new(
            "audio_device_unavailable",
            format!(
                "cannot open audio output {which}: {msg}. Valid device ids: {valid}; \
                 pass null for the system default"
            ),
        )
    }

    /// `audio_device_unavailable` for inputs: same shape as
    /// [`device_unavailable`](Self::device_unavailable) but lists the
    /// `inputs` ids `set_input_device` accepts.
    #[cfg(feature = "audio-out")]
    fn input_unavailable(&self, id: Option<&str>, msg: &str) -> CoreError {
        let valid = self
            .core
            .query(Query::ListAudioDevices {})
            .ok()
            .and_then(|v| {
                v["inputs"].as_array().map(|ds| {
                    ds.iter()
                        .filter_map(|d| d["id"].as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(none)".to_string());
        let which = id.map_or_else(|| "the system default".to_string(), |i| format!("\"{i}\""));
        CoreError::new(
            "audio_device_unavailable",
            format!(
                "cannot open audio input {which}: {msg}. Valid input ids: {valid}; \
                 pass null for the system default input"
            ),
        )
    }

    /// The ordered tool list (`tools/list`, error messages).
    pub fn tools(&self) -> &[ToolDef] {
        &self.tools
    }

    /// The document core the `SyncDoc`/`BlobStore` adapters reach
    /// through the dispatcher lock — `pub(crate)` so net.rs can serve
    /// sync ops. Never a second handle on the Loro doc.
    /// `net` feature only: nothing else calls it.
    #[cfg(feature = "net")]
    pub(crate) fn core(&self) -> &Core {
        &self.core
    }

    /// [`Dispatcher::core`], mutable — remote `import_remote` commits
    /// through this under the same dispatcher lock dispatch uses.
    /// Tests also use it to set a device selection without triggering
    /// `call`'s reopen intercept.
    #[cfg(any(test, feature = "net"))]
    pub(crate) fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    /// Gives the multiplayer half its back-reference to the shared
    /// dispatcher handle — the `SyncDoc` adapter and the blob store
    /// reach the core only through this lock. Both transports call it
    /// at startup; a test's `Dispatcher::new` must too.
    ///
    /// The same handle also backs the MCP HTTP server's dispatch
    /// (an [`McpBackend`] that awaits the lock — never a blocking
    /// lock on a worker) plus the runtime its listener spawns on;
    /// without a runtime in context the backend stays unattached and
    /// `set_mcp_server` answers `unavailable`.
    pub fn attach_net(&mut self, shared: &Arc<tokio::sync::Mutex<Dispatcher>>) {
        self.net.this = Some(Arc::downgrade(shared));
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            self.attach_mcp_backend(mcp::tokio_backend(Arc::downgrade(shared)), rt);
        }
    }

    /// Attach the dispatch handle the MCP HTTP server serves through,
    /// plus the runtime its listener spawns on — for hosts that do not
    /// hold `Arc<tokio::Mutex<Dispatcher>>` (none of the built-in ones
    /// do: src-tauri shares the same handle via `host::start_host`).
    /// The shared-handle transports never call this —
    /// [`Dispatcher::attach_net`] does it for them.
    pub fn attach_mcp_backend(&mut self, backend: McpBackend, runtime: tokio::runtime::Handle) {
        self.mcp_backend = Some(backend);
        self.mcp_runtime = Some(runtime);
    }

    /// `--net-local-only`: bind the multiplayer endpoint to 127.0.0.1
    /// only — no relays or address lookup. Read when the endpoint
    /// binds (first create_invite/join), never at startup.
    pub fn set_net_local_only(&mut self, local_only: bool) {
        self.net.local_only = local_only;
    }

    /// The `project_changed` broadcast — `ws::serve` subscribes each
    /// client to it; remote sync imports send on it too.
    pub fn change_events(&self) -> broadcast::Sender<()> {
        self.events.clone()
    }

    /// The `peers_changed` broadcast — `ws::serve` subscribes each
    /// client next to `change_events`; the presence watch sends on it.
    pub fn peer_events(&self) -> broadcast::Sender<()> {
        self.peer_events.clone()
    }

    /// Where imported/synced audio blobs live
    /// (`<media_dir>/<blake3 hex>`). Moves with save_project /
    /// open_project / join — read per call, never cached.
    pub fn media_dir(&self) -> &Path {
        self.core.media_dir()
    }

    /// This doc's Loro peer id — the `peer` value `list_history`
    /// reports for this node's commits.
    pub fn core_peer_id(&self) -> u64 {
        self.core.peer_id()
    }

    /// The dispatcher-identity key the lock-holder recorder uses — the
    /// shared handle's pointer when attached, this dispatcher's own
    /// address otherwise.
    fn hold_key(&self) -> usize {
        self.net
            .this
            .as_ref()
            .map(|w| w.as_ptr() as usize)
            .unwrap_or(self as *const Dispatcher as usize)
    }

    /// Dispatch a tool call by name (the MCP `tools/call` path): `args` is
    /// the tool's arguments object — `{}` for tools without parameters.
    pub fn call(&mut self, name: &str, args: Value) -> Result<DispatchOk, CoreError> {
        self.call_as(name, args, self.origin)
    }

    /// Like [`Dispatcher::call`], but tagged with `origin` instead of
    /// the transport's default — MCP always acts as an agent, even on
    /// the app's user-origin dispatcher.
    pub fn call_as(
        &mut self,
        name: &str,
        args: Value,
        origin: OriginKind,
    ) -> Result<DispatchOk, CoreError> {
        let _h = crate::net::d_hold_at(self.hold_key(), format!("call:{name}"));
        let i = self.lookup(name)?;
        let mut ok = self.run(i, args, origin)?;
        tidy_f32_noise(&mut ok.value);
        self.net.update_presence(&self.core);
        self.net.sync_media_dir(self.core.media_dir());
        self.net.notify_changed(ok.changed);
        Ok(ok)
    }

    /// Dispatch a websocket request where the client already declared the
    /// wire tag (`"cmd"` or `"query"`). A name dispatched under the wrong tag
    /// gets an error naming the correct frame shape.
    pub fn call_tagged(
        &mut self,
        tag: &str,
        name: &str,
        args: Value,
    ) -> Result<DispatchOk, CoreError> {
        self.call_tagged_as(tag, name, args, None)
    }

    /// Like [`Dispatcher::call_tagged`], but `origin` may override the
    /// transport's default [`OriginKind`] for this one call (`None` keeps
    /// the default). Transports carrying an optional per-request
    /// `"origin":"user"|"agent"` field (the in-UI agent shares the user's
    /// WS/Tauri transport) pass it here.
    pub fn call_tagged_as(
        &mut self,
        tag: &str,
        name: &str,
        args: Value,
        origin: Option<OriginKind>,
    ) -> Result<DispatchOk, CoreError> {
        let _h = crate::net::d_hold_at(self.hold_key(), format!("call_tagged:{name}"));
        let i = self.lookup(name)?;
        let want = self.tools[i].kind.tag();
        if tag != want {
            let kind = match self.tools[i].kind {
                ToolKind::Command => "command",
                ToolKind::Query => "query",
            };
            return Err(CoreError::new(
                "bad_tag",
                format!("'{name}' is a {kind}: send {{\"{want}\":\"{name}\",\"args\":{{...}}}}"),
            ));
        }
        let mut ok = self.run(i, args, origin.unwrap_or(self.origin))?;
        tidy_f32_noise(&mut ok.value);
        self.net.update_presence(&self.core);
        self.net.sync_media_dir(self.core.media_dir());
        self.net.notify_changed(ok.changed);
        Ok(ok)
    }

    fn lookup(&self, name: &str) -> Result<usize, CoreError> {
        self.by_name.get(name).copied().ok_or_else(|| {
            let valid = self
                .tools
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            CoreError::new(
                "unknown_tool",
                format!("unknown tool '{name}'. Valid tools: {valid}"),
            )
        })
    }

    fn run(&mut self, i: usize, args: Value, kind: OriginKind) -> Result<DispatchOk, CoreError> {
        // Before every call the engine's live transport goes into the
        // core, so `get_transport` reports the real playhead and the
        // post-command diff measures exactly what this dispatch changed.
        let mut before = self.sync_transport_from_engine();
        // A running take can end below — the doc-swap ending or the
        // harvest's finish/deadline — and its restore already pushes
        // stop+playhead to the engine. The served command's own diff
        // must then measure from the POST-restore core state, never
        // from the stale `before` (a `play` on the very call that ends
        // the take would diff playing==playing, send nothing, and be
        // lost) — and never re-synced from the engine either: its
        // published playhead lags a rendered block.
        let take_was_running = self.capture.is_some();
        // A running take belongs to the project it armed on: a doc
        // swap must end it BEFORE the harvest below could land it into
        // the outgoing project (join swaps inside `net_join`, after the
        // handshake). An engine swap is covered by `attach_engine`.
        if self.tools[i].kind == ToolKind::Command
            && matches!(
                self.tools[i].name.as_str(),
                "new_project" | "open_project" | "switch_branch"
            )
        {
            self.end_capture(
                CapturePhase::Error,
                Some(
                    "the project changed while the take was recording — nothing landed; \
                     retry the call on the new project"
                        .to_string(),
                ),
                before.clone(),
            );
        }
        // A split_stems worker that finished since the last call lands
        // its tracks now — one commit pushed to the engine like any
        // change — so the command being served already sees them (and
        // ws clients get the project_changed push through `changed`).
        // A finished `record_bars` take lands the same way. The
        // job_status query harvests inside its own arm below.
        let landed = if self.tools[i].kind == ToolKind::Command {
            let stems = self.harvest_stem_jobs(before.clone())?;
            let capture = self.harvest_capture(before.clone())?;
            let plugins = self.harvest_plugins();
            stems || capture || plugins
        } else {
            false
        };
        if take_was_running && self.capture.is_none() && self.engine.is_some() {
            before = Some(self.core.transport());
        }
        let tool = &self.tools[i];
        match tool.kind {
            ToolKind::Command => {
                let wire = json!({"cmd": tool.name, "args": args});
                let mut cmd: Command =
                    serde_json::from_value(wire).map_err(|e| self.bad_args(&self.tools[i], e))?;
                // `save_project {}` with a --project dir and no saved path
                // yet writes into that dir.
                if let Command::SaveProject { path: path @ None } = &mut cmd {
                    if self.core.project_dir().is_none() {
                        if let Some(dir) = &self.save_dir {
                            *path = Some(dir.to_string_lossy().into_owned());
                        }
                    }
                }
                let origin = kind.origin(self.core.peer_id());
                // `run_latency_calibration` drives the engine's recorder,
                // which the document core deliberately does not know —
                // its `dispatch` answers `engine_required`. With an
                // engine attached the dispatcher serves it here,
                // like `render_and_analyze` for queries.
                if matches!(cmd, Command::RunLatencyCalibration {}) && self.engine.is_some() {
                    let value = self.run_latency_calibration(&origin)?;
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                // `download_model` is also a host job — a background
                // fetch plus the index kick when it lands — served
                // here like the calibration but unconditionally (it
                // needs no engine). The document core answers
                // `engine_required` if the variant ever reaches it.
                if let Command::DownloadModel { name } = &cmd {
                    let value = ml::download_model(&self.ml, name)?;
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                // `split_stems`/`cancel_job` are the host's background
                // job table — the document core answers
                // `engine_required`. Validation is the core's shared
                // `validate_split_stems` (resolves the audio id to its
                // on-disk blob and normalizes the stem list); the job
                // itself runs on an ml worker thread and lands through
                // the harvest at the top of this dispatch.
                if let Command::SplitStems {
                    audio,
                    stems,
                    range,
                } = &cmd
                {
                    let split = self
                        .core
                        .validate_split_stems(audio, stems.as_deref(), *range)?;
                    let value = ml::split_stems(&self.ml, split, origin.clone())?;
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                if let Command::ResynthesizeNote { audio, range } = &cmd {
                    let value = self.run_resynthesize_note(audio, *range, &origin, before)?;
                    return Ok(DispatchOk {
                        value,
                        changed: true,
                    });
                }
                if let Command::ResynthInstrument {
                    audio,
                    range,
                    track,
                    name,
                } = &cmd
                {
                    let value = self.run_resynth_instrument(
                        audio,
                        *range,
                        track.as_deref(),
                        name.as_deref(),
                        &origin,
                        before,
                    )?;
                    return Ok(DispatchOk {
                        value,
                        changed: true,
                    });
                }
                if let Command::SetResynthMorphTarget {
                    track,
                    audio,
                    range,
                    amount,
                } = &cmd
                {
                    let value = self.run_set_resynth_morph_target(
                        track, audio, *range, *amount, &origin, before,
                    )?;
                    return Ok(DispatchOk {
                        value,
                        changed: true,
                    });
                }
                if let Command::MatchSynth {
                    track,
                    target,
                    range,
                    max_renders,
                    seed,
                } = &cmd
                {
                    let value = self.run_match_synth(
                        track,
                        target,
                        *range,
                        *max_renders,
                        *seed,
                        &origin,
                        before,
                    )?;
                    return Ok(DispatchOk {
                        value,
                        changed: true,
                    });
                }
                if let Command::CancelJob { job_id } = &cmd {
                    // Capture jobs are the dispatcher's own table —
                    // checked first so a running take is aborted (its
                    // cancel also hands the transport back). Then the
                    // stems table; an id neither knows errors listing
                    // the valid ids of both kinds.
                    let value = if self.capture_job_status(job_id).is_some() {
                        self.cancel_capture(job_id, before.clone())?
                    } else if ml::job_ids(&self.ml).iter().any(|id| id == job_id) {
                        ml::cancel_job(&self.ml, job_id)?
                    } else {
                        return Err(self.unknown_job(job_id));
                    };
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                // `export_mix` needs the engine's offline renderer,
                // which the document core deliberately does not know —
                // its `dispatch` answers `engine_required`. The
                // dispatcher serves it here, on values only: never the
                // live engine, never the transport, never the doc.
                if let Command::ExportMix {
                    path,
                    bit_depth,
                    bitrate_kbps,
                    sample_rate,
                    span,
                    range,
                } = &cmd
                {
                    let value = self.export_mix(
                        path.clone(),
                        *bit_depth,
                        *bitrate_kbps,
                        *sample_rate,
                        span.clone(),
                        *range,
                    )?;
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                // `set_mcp_server` is host work like `export_mix` —
                // the document core answers `engine_required`. The
                // server (listener, bearer token) lives on the
                // dispatcher only: never in the doc, never synced.
                if let Command::SetMcpServer { enabled, port } = &cmd {
                    let value = self.set_mcp_server(*enabled, *port)?;
                    return Ok(DispatchOk {
                        value,
                        changed: landed,
                    });
                }
                // `hum_to_notes` is host work like `split_stems` —
                // the document core answers `engine_required`.
                // Validation is the shared `validate_hum_to_notes`.
                // `audio` is the blob on disk and runs synchronously:
                // transcribe with Basic Pitch and land through
                // `land_hum` — one commit, one undo step — pushed to
                // the engine like a changed command. `record_bars` is
                // a background job instead: `arm_capture` starts the
                // engine recorder and returns `{"job_id","bars"}` at
                // once; the harvest on a later dispatch transcribes +
                // lands it (same `land_hum`, still one undo step).
                if let Command::HumToNotes {
                    track,
                    audio,
                    record_bars,
                    key_snap,
                } = &cmd
                {
                    let source =
                        self.core
                            .validate_hum_to_notes(track, audio.as_deref(), *record_bars)?;
                    let source_path = match source {
                        CaptureSource::Audio(source_path) => source_path,
                        CaptureSource::RecordBars(bars) => {
                            let job_id = self.arm_capture(
                                CaptureJobKind::Hum,
                                track,
                                key_snap.unwrap_or(true),
                                bars,
                                &origin,
                                before.clone(),
                            )?;
                            return Ok(DispatchOk {
                                value: json!({ "job_id": job_id, "bars": bars }),
                                changed: landed,
                            });
                        }
                    };
                    let pattern_id = self.core.land_hum(
                        track,
                        &ml::hum_to_notes(&self.ml, &source_path)?,
                        key_snap.unwrap_or(true),
                        &origin,
                    )?;
                    // land_hum wrote the doc outside a Command
                    // dispatch — push the new project like the
                    // stems landing does.
                    let ok = DispatchOk {
                        value: json!({ "pattern_id": pattern_id }),
                        changed: true,
                    };
                    self.push_project_change(before)?;
                    return Ok(ok);
                }
                // `transcribe_audio`: the core validates and decodes
                // the source (+ range) BEFORE the model runs, Basic
                // Pitch transcribes the samples, and `land_transcription`
                // lands them — one commit, one undo step, pushed like
                // `hum_to_notes`.
                if let Command::TranscribeAudio {
                    track,
                    source,
                    range,
                    quantize,
                    min_key,
                    max_key,
                    key_snap,
                } = &cmd
                {
                    let (mono, rate, opts) = self.core.validate_transcribe_audio(
                        track,
                        source,
                        *range,
                        quantize.as_deref(),
                        *min_key,
                        *max_key,
                        *key_snap,
                    )?;
                    let notes = ml::transcribe_mono(&self.ml, &mono, rate)?;
                    let source_bpm = analyze_features(
                        &mono,
                        rate,
                        &["bpm".to_string()],
                        AnalyzeOpts::resolve(None, None, None),
                    )?["bpm"]
                        .as_f64();
                    let (pattern_id, count) = self
                        .core
                        .land_transcription(track, &notes, &opts, &origin)?;
                    let mut value = json!({ "pattern_id": pattern_id, "notes": count });
                    if let Some(src) = source_bpm {
                        value["source_bpm"] = json!(src);
                        let project_bpm = self.project_for_engine().tempo_bpm;
                        if let Some(w) = tempo_warning(src, project_bpm) {
                            value["tempo_warning"] = json!(w);
                        }
                    }
                    let ok = DispatchOk {
                        value,
                        changed: true,
                    };
                    self.push_project_change(before)?;
                    return Ok(ok);
                }
                // `beatbox_to_pattern` is host work like
                // `hum_to_notes` — the document core answers
                // `engine_required`. Validation is the shared
                // `validate_beatbox_to_pattern`. `audio` is the blob
                // on disk and runs synchronously: detect + label the
                // hits (CLAP zero-shot when confident, spectral
                // otherwise — the reply's `labeler` says which ran)
                // and land through `land_beatbox` — one commit, one
                // undo step — pushed to the engine like a changed
                // command. `record_bars` is a background job instead
                // — same arm/harvest as `hum_to_notes`.
                if let Command::BeatboxToPattern {
                    track,
                    audio,
                    record_bars,
                } = &cmd
                {
                    let source = self.core.validate_beatbox_to_pattern(
                        track,
                        audio.as_deref(),
                        *record_bars,
                    )?;
                    let source_path = match source {
                        CaptureSource::Audio(source_path) => source_path,
                        CaptureSource::RecordBars(bars) => {
                            let job_id = self.arm_capture(
                                CaptureJobKind::Beatbox,
                                track,
                                false,
                                bars,
                                &origin,
                                before.clone(),
                            )?;
                            return Ok(DispatchOk {
                                value: json!({ "job_id": job_id, "bars": bars }),
                                changed: landed,
                            });
                        }
                    };
                    let (hits, labeler) = ml::beatbox_hits(&self.ml, &source_path)?;
                    let pattern_id = self.core.land_beatbox(track, &hits, &origin)?;
                    // land_beatbox wrote the doc outside a
                    // Command dispatch — push the new project
                    // like the hum landing does.
                    let ok = DispatchOk {
                        value: json!({
                            "pattern_id": pattern_id,
                            "hits": hits.len(),
                            "labeler": labeler,
                        }),
                        changed: true,
                    };
                    self.push_project_change(before)?;
                    return Ok(ok);
                }
                if let Some(res) = self.plugin_command(&cmd) {
                    // Allowing a plugin makes it sound: recompile.
                    if matches!(cmd, Command::AllowPlugin { .. }) {
                        self.push_project_change(before)?;
                    }
                    return res.map(|value| DispatchOk {
                        value,
                        changed: landed || matches!(cmd, Command::AllowPlugin { .. }),
                    });
                }
                match &cmd {
                    Command::SavePandoraProgram {
                        track,
                        effect,
                        name,
                        description,
                        tags,
                    } => {
                        let status = self.core.query(Query::GetPandoraStatus {
                            track: track.clone(),
                            effect: effect.clone(),
                        })?;
                        let source = status
                            .get("source")
                            .and_then(Value::as_str)
                            .unwrap_or(rdaw_pandora::DEFAULT_PANDORA_SOURCE);
                        let saved = crate::pandora_lib::save_program(
                            name,
                            description.as_deref(),
                            tags.clone(),
                            source,
                        )?;
                        return Ok(DispatchOk {
                            value: json!({
                                "program_id": saved.id,
                                "name": saved.name,
                                "description": saved.description,
                                "tags": saved.tags,
                                "params": saved.params,
                            }),
                            changed: false,
                        });
                    }
                    Command::LoadPandoraProgram {
                        track,
                        effect,
                        program_id,
                    } => {
                        let prog = crate::pandora_lib::get_program(program_id)?;
                        let ok = self.core.set_pandora_code_with_preset(
                            track,
                            effect,
                            &prog.source,
                            Some(&prog.name),
                            Some(&prog.id),
                            &origin,
                        )?;
                        self.push_project_change(before)?;
                        return Ok(ok);
                    }
                    Command::DeletePandoraProgram { program_id } => {
                        crate::pandora_lib::delete_program(program_id)?;
                        return Ok(DispatchOk {
                            value: json!({ "program_id": program_id, "deleted": true }),
                            changed: false,
                        });
                    }
                    _ => {}
                }
                if let Command::SetPluginParam { id, param, .. } = &cmd {
                    self.rack.check_param(id, param)?;
                }
                if matches!(
                    cmd,
                    Command::AddPluginEffect { .. } | Command::SetPluginInstrument { .. }
                ) && self.rack.poll_scan()
                {
                    self.core.set_plugins(self.rack.catalog());
                }
                // Multiplayer commands are host work — the document
                // core answers `engine_required` (a bare core stays
                // that way). The iroh endpoint binds lazily inside —
                // never at startup; `join` handshakes under this lock
                // and attaches its session off it (net.rs owns the
                // lock discipline).
                match &cmd {
                    Command::CreateInvite {} => {
                        let value = self.net_create_invite()?;
                        return Ok(DispatchOk {
                            value,
                            changed: landed,
                        });
                    }
                    Command::RevokeInvites {} => {
                        let value = self.net_revoke_invites()?;
                        return Ok(DispatchOk {
                            value,
                            changed: landed,
                        });
                    }
                    Command::Leave {} => {
                        let value = self.net_leave()?;
                        return Ok(DispatchOk {
                            value,
                            changed: landed,
                        });
                    }
                    Command::Join { ticket } => return self.net_join(ticket, before),
                    Command::FollowPeer { peer } => {
                        let value = self.net_follow_peer(peer.as_deref())?;
                        return Ok(DispatchOk {
                            value,
                            changed: landed,
                        });
                    }
                    _ => {}
                }
                // A project swap severs every sync link: the peers were
                // merging the OLD doc — a live session would feed the
                // new doc's ops into it and its ops into the new one.
                if matches!(cmd, Command::NewProject {} | Command::OpenProject { .. }) {
                    self.net.end_sessions();
                }
                // `start_recording` is refused while a `record_bars`
                // take runs — one recorder at a time, like the core's
                // own second-take refusal but naming the job to poll
                // or cancel.
                if matches!(cmd, Command::StartRecording {}) {
                    if let Some(running) = &self.capture {
                        return Err(CoreError::new(
                            "recording_in_progress",
                            format!(
                                "a record_bars take is already running as \"{}\": poll it with \
                                 job_status or end it with cancel_job {{\"job_id\":\"{}\"}} or \
                                 stop, then retry start_recording",
                                running.job_id, running.job_id
                            ),
                        ));
                    }
                }
                let device_switch = matches!(cmd, Command::SetAudioDevice { .. });
                let config_switch = matches!(cmd, Command::SetAudioConfig { .. });
                let ok = self.core.dispatch(cmd.clone(), origin.clone())?;
                // A StartRecording arms the engine's capture BEFORE
                // push_to_engine sends `play` (the control ring drains
                // them in order); a StopRecording joins the writer and
                // lands the takes BEFORE push_to_engine swaps the
                // recompiled project in.
                let mut ok = self.drive_recorder(&cmd, ok, &origin)?;
                // A `stop` ends a running `record_bars` take exactly
                // like `cancel_job`: abort, nothing lands. The playhead
                // restore rides the same push_to_engine diff as the
                // stop below — no extra sends.
                if matches!(cmd, Command::Stop {}) {
                    if let Some(mut job) = self.capture.take() {
                        if let Some(rec) = job.recording.take() {
                            job.captured = rec.captured_frames();
                            drop(rec); // aborts honestly — the file still finalizes
                        }
                        let _ = std::fs::remove_file(&job.wav);
                        let _ = self.restore_capture_core(&job);
                        job.phase = CapturePhase::Cancelled;
                        self.push_capture_done(job);
                    }
                }
                self.push_to_engine(&cmd, &ok, before)?;
                // Continuous-control gestures: apply the already
                // validated value to the live graph without recompiling
                // or touching the document. `preview_sample`/
                // `audition_note` feed the preview voice (both are
                // no-ops for every other command and with no engine).
                self.push_live_param(&cmd)?;
                self.push_preview(&cmd)?;
                // A marked keeper on a kit slot also folds the pads'
                // sample embeddings into the track role's taste
                // sound-centroid (M14-5): host work like the folder
                // sync — the doc core doesn't know the indexes. A
                // no-op without `ml` or when no index holds a sample.
                if matches!(cmd, Command::SetKeeper { .. }) && ok.changed {
                    self.record_keeper_sounds(&ok);
                }
                // Library folder set changed: reconcile index jobs —
                // spawn for added folders, cancel+dropped for removed
                // ones (cheap: never waits on a job). Re-adding a folder
                // already there rescans it for new files.
                if let Command::AddLibraryFolder { path } = &cmd {
                    ml::rescan_folder(&self.ml, path);
                }
                if matches!(
                    cmd,
                    Command::AddLibraryFolder { .. } | Command::RemoveLibraryFolder { .. }
                ) {
                    ml::sync_folders(&self.ml, self.core.library_folders());
                }
                // A successful device selection reopens the live output
                // on that device. A failed open still committed (and the
                // selection reset to null): the error reports the
                // fallback. Either way the fresh engine has no recording
                // input — restore it on every path, fallback included.
                if device_switch && self.engine.is_some() {
                    let res = self.reopen_output();
                    if let Some(msg) = self.reinstall_input() {
                        warn(&mut ok.value, &msg);
                    }
                    res?;
                }
                // A new engine config reopens the live output on the
                // requested rate/buffer; the reply reports what the
                // device actually negotiated (`applied:false` on the
                // silent NullOutput or with no engine).
                if config_switch && self.engine.is_some() {
                    let res = self.reopen_output();
                    if let Some(msg) = self.reinstall_input() {
                        warn(&mut ok.value, &msg);
                    }
                    res?;
                    if let Some((rate, frames)) =
                        self.output.as_ref().and_then(Output::applied_config)
                    {
                        let frames = frames.unwrap_or_else(|| self.core.audio_buffer_size());
                        if (rate, frames)
                            != (self.core.audio_sample_rate(), self.core.audio_buffer_size())
                        {
                            // The device could not run the request —
                            // report the negotiated config and keep the
                            // stored setting honest with what plays.
                            warn(
                                &mut ok.value,
                                &format!(
                                    "device cannot run {} Hz / {} frames; opened at {} Hz / {} frames (nearest supported)",
                                    self.core.audio_sample_rate(),
                                    self.core.audio_buffer_size(),
                                    rate,
                                    frames
                                ),
                            );
                            let _ = self.core.dispatch(
                                Command::SetAudioConfig {
                                    sample_rate: Some(rate),
                                    buffer_size: Some(frames),
                                },
                                origin.clone(),
                            );
                        }
                        ok.value["sample_rate"] = json!(rate);
                        ok.value["buffer_size"] = json!(frames);
                        ok.value["applied"] = json!(true);
                    }
                }
                // A new input selection reopens the live mic input on
                // that device — same reset-to-default discipline as the
                // output path.
                #[cfg(feature = "audio-out")]
                if matches!(cmd, Command::SetInputDevice { .. }) && self.engine.is_some() {
                    self.switch_input()?;
                }
                // Persist app-level settings after a successful settings
                // command — a write failure folds into the reply as
                // `warning`, never an error.
                if matches!(
                    cmd,
                    Command::SetAudioDevice { .. }
                        | Command::SetInputDevice { .. }
                        | Command::SetAudioConfig { .. }
                        | Command::SetLatencyOffset { .. }
                        | Command::SetDisplayName { .. }
                        | Command::AddLibraryFolder { .. }
                        | Command::RemoveLibraryFolder { .. }
                ) {
                    if let Err(e) = self.save_settings() {
                        warn(&mut ok.value, &e);
                    }
                }
                // A stems harvest that landed during this dispatch
                // changed the project too — ws clients need the push.
                ok.changed |= landed;
                Ok(ok)
            }
            ToolKind::Query => {
                let wire = json!({"query": tool.name, "args": args});
                let q: Query =
                    serde_json::from_value(wire).map_err(|e| self.bad_args(&self.tools[i], e))?;
                // `render_and_analyze` needs the engine, which the
                // document core deliberately does not know — its
                // `query` answers `engine_required`. The dispatcher is
                // the host that serves it, on values only: never the
                // live engine, never the doc.
                let value = match q {
                    Query::ListPlugins {} => {
                        let (value, adopted) = self.rack.list();
                        if adopted {
                            self.core.set_plugins(self.rack.catalog());
                            // A plugin that was missing may load now.
                            let _ = self.push_engine_inner(true, false, None, None);
                        }
                        value
                    }
                    Query::GetPlugin {
                        id,
                        filter,
                        ids,
                        offset,
                    } => {
                        self.load_plugins();
                        let project = self.project_for_engine();
                        let slots = project.plugins();
                        let Some(slot) = slots.iter().find(|s| s.id == id) else {
                            let ids: Vec<&str> = slots.iter().map(|s| s.id).collect();
                            return Err(CoreError::new(
                                "invalid_args",
                                format!(
                                    "no plugin at \"{id}\". Plugin ids in this project: {}",
                                    if ids.is_empty() {
                                        "none".into()
                                    } else {
                                        ids.join(", ")
                                    }
                                ),
                            ));
                        };
                        self.rack.describe(
                            slot,
                            filter.as_deref().unwrap_or(""),
                            ids.as_deref().unwrap_or_default(),
                            offset.unwrap_or(0) as usize,
                        )?
                    }
                    Query::ListPandoraPrograms {} => {
                        let programs = crate::pandora_lib::list_programs();
                        json!({ "programs": programs })
                    }
                    Query::GetPandoraStatus { track, effect } => {
                        let mut val = self.core.query(Query::GetPandoraStatus {
                            track,
                            effect: effect.clone(),
                        })?;
                        if let Some(tel) = self
                            .engine
                            .as_ref()
                            .and_then(|l| l.last_compiled.as_ref())
                            .and_then(|ep| ep.pandora_telemetry(&effect))
                        {
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("telemetry".into(), json!(tel));
                            }
                        }
                        val
                    }
                    Query::RenderAndAnalyze {
                        range,
                        tracks,
                        features,
                        threshold_db,
                        min_silence_ms,
                        sensitivity,
                        per_track,
                        moment,
                        branch,
                        compare_to,
                    } => self.render_and_analyze(
                        range,
                        tracks,
                        features,
                        threshold_db,
                        min_silence_ms,
                        sensitivity,
                        per_track,
                        moment,
                        branch,
                        compare_to,
                    )?,
                    Query::Hear {
                        range,
                        tracks,
                        moment,
                        branch,
                        compare_moment,
                        compare_branch,
                        include_hits,
                    } => self.hear(
                        range,
                        tracks,
                        moment,
                        branch,
                        compare_moment,
                        compare_branch,
                        include_hits,
                    )?,
                    Query::Listen {
                        range,
                        tracks,
                        moment,
                        branch,
                        sample_rate,
                    } => self.listen(range, tracks, moment, branch, sample_rate)?,
                    // `view_spectrogram` on a track or the mix is an
                    // offline render — served here like
                    // `render_and_analyze`, never touching the live
                    // engine or the doc. Audio-id/clip sources (and
                    // unknown ids, whose error lists every valid
                    // source) go to core.
                    Query::ViewSpectrogram { ref source, .. }
                        if self.spectrogram_is_render(source.as_deref()) =>
                    {
                        let Query::ViewSpectrogram {
                            source,
                            range,
                            sec_range,
                            width,
                            height,
                        } = q
                        else {
                            unreachable!("matched ViewSpectrogram above")
                        };
                        self.view_spectrogram_render(source, range, sec_range, width, height)?
                    }
                    // `get_meters` answers from core state — pull the
                    // engine's live peaks in first, like the transport
                    // sync does for `get_transport`.
                    Query::GetMeters {} => {
                        self.sync_meters_from_engine();
                        self.core.query(Query::GetMeters {})?
                    }
                    // `ml_status` is host state — model downloads and
                    // folder index jobs the document core never sees
                    // (it would answer `engine_required`). Served
                    // here, instantly. The folder sync rides along so
                    // host-injected folder lists reconcile too.
                    Query::MlStatus {} => {
                        ml::sync_folders(&self.ml, self.core.library_folders());
                        ml::status(&self.ml)?
                    }
                    // `job_status` reads the host's job table — the
                    // document core answers `engine_required`. The
                    // harvest runs first so a just-finished split
                    // reports done; landing new tracks counts as
                    // changed so ws clients get the push.
                    Query::JobStatus { ref job_id } => {
                        let stems = self.harvest_stem_jobs(before.clone())?;
                        // The first poll that sees a take complete reports
                        // it `running` with every bar in (the "processing"
                        // beat a UI can show) and the NEXT one lands it —
                        // the transcribe blocks that call for seconds.
                        // Commands still harvest at once (a `stop` right
                        // after the last bar must not drop the take).
                        let defer = self.capture.as_mut().is_some_and(|j| {
                            let complete = j
                                .recording
                                .as_ref()
                                .is_some_and(|r| r.captured_frames() >= j.target);
                            let first = complete && !j.complete_seen;
                            j.complete_seen |= complete;
                            first
                        });
                        let capture = if defer {
                            false
                        } else {
                            self.harvest_capture(before.clone())?
                        };
                        // The dispatcher's capture table answers first;
                        // the stems table answers what it knows; an id
                        // neither knows errors listing both.
                        let value = if let Some(v) = self.capture_job_status(job_id) {
                            v
                        } else if ml::job_ids(&self.ml).iter().any(|id| id == job_id) {
                            ml::job_status(&self.ml, job_id)?
                        } else {
                            return Err(self.unknown_job(job_id));
                        };
                        return Ok(DispatchOk {
                            value,
                            changed: stems || capture,
                        });
                    }
                    // `search_samples` modes "vibe"/"both" rank the
                    // host's folder indexes by CLAP similarity — the
                    // document core only knows "name" (its own vibe
                    // error now names the host). "name", missing and
                    // unknown modes go to core untouched.
                    Query::SearchSamples { ref mode, .. }
                        if matches!(mode.as_deref(), Some("vibe" | "both")) =>
                    {
                        let Query::SearchSamples {
                            query,
                            mode,
                            kind,
                            limit,
                        } = q
                        else {
                            unreachable!("matched SearchSamples above")
                        };
                        self.search_samples_vibe(
                            &query,
                            mode.as_deref().expect("mode guarded above"),
                            kind.as_deref(),
                            limit,
                        )?
                    }
                    // `list_peers` is host session state — the document
                    // core answers `engine_required`. Served from the
                    // live Net handle without touching the doc.
                    Query::ListPeers {} => self.net_list_peers()?,
                    // `get_mcp_server` is host state too — the server's
                    // url/token live on the dispatcher, never the doc.
                    Query::GetMcpServer {} => self.mcp_server_info(),
                    Query::DescribeTool { name } => {
                        let t = &self.tools[self.lookup(&name)?];
                        json!({
                            "name": t.name,
                            "kind": if matches!(t.kind, ToolKind::Command) { "command" } else { "query" },
                            "description": t.description,
                        })
                    }
                    other => self.core.query(other)?,
                };
                Ok(DispatchOk {
                    value,
                    changed: false,
                })
            }
        }
    }

    /// `set_mcp_server` — served by the host like `export_mix`:
    /// starts or stops the streamable-HTTP MCP server on 127.0.0.1.
    /// The [`McpBackend`] is the dispatch closure a host attached
    /// (`attach_net` for the tokio-Mutex transports,
    /// `attach_mcp_backend` otherwise) — a dispatcher without one
    /// answers `unavailable`, never panics.
    fn set_mcp_server(&mut self, enabled: bool, port: Option<u16>) -> Result<Value, CoreError> {
        if !enabled {
            // Dropping it cancels the accept loop and graceful-shuts
            // live connections — the port closes.
            self.mcp_http = None;
            return Ok(json!({"enabled": false, "url": null, "token": null}));
        }
        // Idempotent: already running returns the current url/token —
        // the token does NOT rotate and `port` does not rebind.
        if let Some(running) = &self.mcp_http {
            return Ok(running.info());
        }
        let (backend, rt) = match (&self.mcp_backend, &self.mcp_runtime) {
            (Some(backend), Some(rt)) => (backend.clone(), rt.clone()),
            _ => {
                return Err(CoreError::new(
                    "unavailable",
                    "the MCP server is not available in this build — the host must attach a \
                     dispatch handle and a tokio runtime (rdaw-headless's transports do this via \
                     attach_net; a bare Dispatcher::new cannot serve it)",
                ));
            }
        };
        let running = mcp_http::start(backend, &rt, &self.tools, port.unwrap_or(4848))?;
        let info = running.info();
        self.mcp_http = Some(running);
        Ok(info)
    }

    /// `get_mcp_server`: `{"enabled",url,token}` — off (the default)
    /// reports nulls; the doc core's arm answers `engine_required`
    /// and is intercepted above before it can.
    fn mcp_server_info(&self) -> Value {
        match &self.mcp_http {
            Some(running) => running.info(),
            None => json!({"enabled": false, "url": null, "token": null}),
        }
    }

    /// The only place `split_stems` results become tracks: every
    /// finished, non-cancelled worker's stems go through
    /// [`Core::add_stem_tracks`] — one commit (one undo step) per job —
    /// and the landing is pushed to the engine exactly like a changed
    /// command. Runs at the start of every command dispatch and inside
    /// the `job_status` query. Returns whether anything landed so the
    /// dispatch's reply can carry `changed` (the ws `project_changed`
    /// push). A failed `add_stem_tracks` marks the job `error` and
    /// leaves the doc untouched.
    fn harvest_stem_jobs(&mut self, before: Option<TransportState>) -> Result<bool, CoreError> {
        let mut landed = false;
        for job in ml::stems_take_ready(&self.ml) {
            match self
                .core
                .add_stem_tracks(&job.source_audio, &job.stems, job.at, &job.origin)
            {
                Ok(tracks) => {
                    ml::stems_landed(&self.ml, &job.job_id, tracks);
                    landed = true;
                }
                Err(e) => ml::stems_land_failed(&self.ml, &job.job_id, e.message),
            }
            // The stems WAVs live under the job's temp dir — gone
            // either way once the landing is resolved.
            let _ = std::fs::remove_dir_all(&job.dir);
        }
        if !landed {
            return Ok(false);
        }
        // The stems went through add_stem_tracks directly, not a
        // Command — push the new project so the attached engine
        // recompiles.
        self.push_project_change(before)?;
        Ok(true)
    }

    /// Host-served `resynthesize_note`: analyze a single pitched note from an
    /// audio file or clip, rebuild it from additive sine partials + shaped
    /// band noise, score with the multi-resolution STFT ruler, and land a new
    /// derived audio track `"Resynth: <name>"` in one undo step.
    fn run_resynthesize_note(
        &mut self,
        audio: &str,
        range: Option<rdaw_core::SecRange>,
        origin: &Origin,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        let region = self.core.validate_audio_region(audio, range)?;
        let (rate, samples) = decode_audio_region_mono(&region)?;
        let model = rdaw_analysis::analyze_note(&samples, rate).map_err(|msg| {
            CoreError::new(
                "invalid_args",
                format!(
                    "resynthesize_note failed on \"{}\" ({}): {msg}. Pass a single pitched note or narrow `range` {{start_sec,end_sec}} to one note",
                    region.name, region.audio_id
                ),
            )
        })?;
        let rendered = rdaw_analysis::render_note(&model, rate);
        let score = rdaw_analysis::ruler(&samples, &rendered, rate);

        let wav_name = format!("resynth_{}.wav", region.name);
        let tmp_wav = write_temp_mono_wav(&rendered, rate, &wav_name)?;
        let track_name = format!("Resynth: {}", region.name);
        let commit_label = format!("Resynthesize note: {}", region.name);
        let landed = self.core.add_derived_audio_track(
            &region.audio_id,
            "resynth",
            &track_name,
            &tmp_wav,
            region.at,
            &commit_label,
            origin,
        );
        if let Some(dir) = tmp_wav.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        let (audio_id, track_id, _clip_id) = landed?;
        self.push_project_change(before)?;

        let f0_hz = (f64::from(model.f0_hz) * 100.0).round() / 100.0;
        let dist = (f64::from(score.distance) * 1000.0).round() / 1000.0;
        let partials = model.partials.len();
        let summary = format!(
            "Resynthesized \"{}\" ({f0_hz:.1} Hz, {partials} partials, ruler distance {dist:.3}, {})",
            region.name,
            if score.passed { "passed" } else { "guard tripped" }
        );
        Ok(json!({
            "audio_id": audio_id,
            "track_id": track_id,
            "f0_hz": f0_hz,
            "partials": partials,
            "ruler": {
                "distance": dist,
                "passed": score.passed,
                "clipping": score.clipping,
                "non_finite": score.non_finite,
                "dc_offset": score.dc_offset,
            },
            "summary": summary,
        }))
    }

    /// Host-served `resynth_instrument`: analyze a single pitched note, splice
    /// its first ~30 ms into a derived attack WAV blob (source untouched),
    /// compress the model into a compact `ResynthModel`, and land a playable
    /// `Instrument::Resynth` track (or update `track`) in ONE undo step.
    fn run_resynth_instrument(
        &mut self,
        audio: &str,
        range: Option<rdaw_core::SecRange>,
        track: Option<&str>,
        name: Option<&str>,
        origin: &Origin,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        let region = self.core.validate_audio_region(audio, range)?;
        let (rate, samples) = decode_audio_region_mono(&region)?;
        let analysis = rdaw_analysis::analyze_note(&samples, rate).map_err(|msg| {
            CoreError::new(
                "invalid_args",
                format!(
                    "resynth_instrument failed on \"{}\" ({}): {msg}. Pass a single pitched note or narrow `range` {{start_sec,end_sec}} to one note",
                    region.name, region.audio_id
                ),
            )
        })?;

        // Extract first ~30 ms as a derived attack splice WAV (with a 2 ms
        // fade-out so the blob is click-free). Never modifies the source file.
        let atk_len = ((0.030 * f64::from(rate)).round() as usize)
            .min(samples.len())
            .max(1);
        let mut atk = samples[..atk_len].to_vec();
        let fade = ((0.002 * f64::from(rate)).round() as usize)
            .min(atk.len() / 2)
            .max(1);
        let fade_start = atk.len().saturating_sub(fade);
        for (i, s) in atk[fade_start..].iter_mut().enumerate() {
            let g = 1.0 - (i as f32 / fade as f32);
            *s *= g;
        }
        let atk_wav = write_temp_mono_wav(&atk, rate, &format!("attack_{}.wav", region.name))?;

        let model = rdaw_core::ResynthModel::from_analysis(region.name.clone(), &analysis, None);
        let f0_hz = (f64::from(model.f0_hz) * 100.0).round() / 100.0;
        let root_key = model.root_key;
        let partials = model.partials.len();

        let landed = self.core.land_resynth_instrument(
            &region.audio_id,
            model,
            Some(&atk_wav),
            track,
            name,
            origin,
        );
        if let Some(dir) = atk_wav.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        let mut v = landed?;
        self.push_project_change(before)?;

        let summary = format!(
            "Created playable resynth instrument from \"{}\" ({f0_hz:.1} Hz, root MIDI {root_key}, {partials} partials, 30 ms attack splice)",
            region.name
        );
        if let Some(obj) = v.as_object_mut() {
            obj.insert("f0_hz".to_string(), json!(f0_hz));
            obj.insert("root_key".to_string(), json!(root_key));
            obj.insert("partials".to_string(), json!(partials));
            obj.insert("summary".to_string(), json!(summary));
        }
        Ok(v)
    }

    /// Host-served `set_resynth_morph_target`: analyze a second pitched note
    /// and attach it as the morph target of an existing `resynth` track in ONE
    /// undo step.
    fn run_set_resynth_morph_target(
        &mut self,
        track: &str,
        audio: &str,
        range: Option<rdaw_core::SecRange>,
        amount: Option<f64>,
        origin: &Origin,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        let region = self.core.validate_audio_region(audio, range)?;
        let (rate, samples) = decode_audio_region_mono(&region)?;
        let analysis = rdaw_analysis::analyze_note(&samples, rate).map_err(|msg| {
            CoreError::new(
                "invalid_args",
                format!(
                    "set_resynth_morph_target failed on \"{}\" ({}): {msg}. Pass a single pitched note or narrow `range`",
                    region.name, region.audio_id
                ),
            )
        })?;
        let compact = rdaw_core::ResynthModel::from_analysis(region.name.clone(), &analysis, None);
        let target = rdaw_core::ResynthMorphTarget {
            source_name: compact.source_name,
            partials: compact.partials,
            noise_bands: compact.noise_bands,
        };
        let v = self
            .core
            .land_resynth_morph_target(track, target, amount, origin)?;
        self.push_project_change(before)?;
        Ok(v)
    }

    /// Host-served `match_synth`: fit an Osmium (`synth_model = 1`) track's
    /// params to a target audio file/clip using a measurement-based first guess
    /// and seeded evolution search scored by the STFT ruler, landing all fitted
    /// params in ONE undo step.
    #[allow(clippy::too_many_arguments)]
    fn run_match_synth(
        &mut self,
        track: &str,
        target: &str,
        range: Option<rdaw_core::SecRange>,
        max_renders: Option<u32>,
        seed: Option<u64>,
        origin: &Origin,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        let current_params = self.core.validate_osmium_track(track)?;
        let region = self.core.validate_audio_region(target, range)?;
        let (rate, samples) = decode_audio_region_mono(&region)?;
        let cap = max_renders.unwrap_or(48);
        if !(8..=120).contains(&cap) {
            return Err(CoreError::new(
                "invalid_args",
                format!("max_renders {cap} out of range — must be in 8..=120 (default 48)"),
            ));
        }
        let fit = crate::match_synth::fit_osmium(
            &current_params,
            &samples,
            rate,
            cap,
            seed.unwrap_or(0x051A_0001),
        )
        .map_err(|msg| {
            CoreError::new(
                "invalid_args",
                format!(
                    "match_synth failed on \"{}\" ({}): {msg}. Pass a single pitched note or narrow `range`",
                    region.name, region.audio_id
                ),
            )
        })?;
        self.core.set_synth_params_batch(
            track,
            &fit.params,
            &format!("Match Osmium: {}", region.name),
            origin,
        )?;
        self.push_project_change(before)?;

        let f0_hz = (f64::from(fit.f0_hz) * 100.0).round() / 100.0;
        let dist_before = (f64::from(fit.distance_before) * 1000.0).round() / 1000.0;
        let dist_after = (f64::from(fit.distance_after) * 1000.0).round() / 1000.0;
        let summary = format!(
            "Matched Osmium to \"{}\" ({f0_hz:.1} Hz, {} renders): ruler distance {dist_before:.3} → {dist_after:.3}",
            region.name, fit.renders
        );
        Ok(json!({
            "track_id": track,
            "f0_hz": f0_hz,
            "midi_key": fit.midi_key,
            "renders": fit.renders,
            "distance_before": dist_before,
            "distance_after": dist_after,
            "ruler_passed": fit.ruler_passed,
            "summary": summary,
        }))
    }

    /// `set_keeper` on a kit-sampler slot (M14-5): fold each pad's
    /// sample embedding — looked up in the loaded folder indexes — into
    /// the active taste profile's sound centroid for the slot's track
    /// role (docs/product.md §6.17 "sounds you favor"). `kit:` refs are
    /// bundled buffers, not library files, and skip; an audio id
    /// resolves to its media blob through [`Core::audio_path`];
    /// anything else is looked up as a stored path. A sample no index
    /// holds records nothing — never an error. Sample paths feed the
    /// lookup only and are never stored; the profile saves once at the
    /// end, a failure only warning on stderr (the command already
    /// succeeded — like core's own `taste_warning`).
    fn record_keeper_sounds(&mut self, ok: &DispatchOk) {
        if ok.value["keeper"].is_null() {
            return;
        }
        let Some(slot_id) = ok.value["slot_id"].as_str() else {
            return;
        };
        let project = self.project_for_engine();
        let Some(slot) = project.slots.get(slot_id) else {
            return;
        };
        let Some(track) = project.tracks.iter().find(|t| t.id == slot.track) else {
            return;
        };
        let TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Kit { pads },
                },
        } = &track.kind
        else {
            return;
        };
        let mut recorded = 0usize;
        for pad in pads {
            let path = if pad.sample.starts_with("kit:") {
                None
            } else if project.audio.contains_key(&pad.sample) {
                self.core.audio_path(&pad.sample)
            } else {
                Some(PathBuf::from(&pad.sample))
            };
            let Some(path) = path else { continue };
            if let Some(v) = ml::sample_embedding(&self.ml, &path) {
                self.core
                    .taste_mut()
                    .active_mut()
                    .stats
                    .record_sound(track.role, &v);
                recorded += 1;
            }
        }
        if recorded > 0 {
            if let Err(e) = self.core.taste().save_active() {
                eprintln!(
                    "warning: cannot save the taste profile after set_keeper: {}",
                    e.message
                );
            }
        }
    }

    /// Pull the engine's live transport into the core so `get_transport`
    /// reports the real playhead. `playing` is the intent this dispatcher
    /// last sent (authoritative: the engine never stops by itself, and
    /// the published flag lags a drain behind); the playhead is the
    /// engine's real published position. Returns the synced-in state —
    /// the "before" snapshot the post-command diff compares against —
    /// or `None` when no engine is attached.
    fn sync_transport_from_engine(&mut self) -> Option<TransportState> {
        let link = self.engine.as_ref()?;
        let t = TransportState {
            playing: link.playing,
            // Read first: a cleared switch is then never paired with a
            // playhead from before its landing.
            pending_switch_ticks: link.handle.pending_switch_ticks(),
            playhead_ticks: link.handle.playhead_ticks(),
            // The engine never reports recording state — the core's
            // `start_recording`/`stop_recording` own it and
            // `set_transport` preserves it across this sync.
            recording: None,
        };
        self.core.set_transport(t.clone());
        self.core.set_engine_previewing(link.previewing.clone());
        Some(t)
    }

    /// Pull the engine's per-strip peak tap into the core so
    /// `get_meters` reports real levels. The tap counts buses in the
    /// compiled mixer's order — tracks, returns, master — which is
    /// exactly the strip order `get_meters` reports, so bus index maps
    /// to strip positionally; the core then owns the ids (the engine
    /// only ever sees bus numbers). Reads the project the engine is
    /// actually playing (`preview_moment` included). No-op without an
    /// attached engine — the query then answers at the floor.
    fn sync_meters_from_engine(&mut self) {
        let Some(link) = self.engine.as_ref() else {
            return;
        };
        let project = self.project_for_engine();
        let n = project.tracks.len() + project.returns.len() + 1;
        let mut peaks = Vec::new();
        link.handle.take_meters(n, &mut peaks);
        self.core.set_meters(peaks);
    }

    /// After a successful command, push what changed to the engine: a
    /// `changed:true` result recompiles and swaps the project (retired
    /// projects are collected here, on the control thread), then the
    /// transport diff (synced `before` → now) sends the playhead and
    /// play/stop. Order is project first, then playhead, then play — so
    /// `new_project`/`open_project`/undo (changed plus a transport reset
    /// or an untouched transport) land coherently on a playing engine.
    ///
    /// `set_active_alternative` additionally records its `quantize`
    /// intent in the core (`take_last_switch`): while playing, `"bar"`
    /// and `"beat"` route the swap through the engine's quantized path
    /// so it lands exactly on the next boundary; `"now"` — and any
    /// switch while stopped — stays an immediate `set_project`.
    fn push_to_engine(
        &mut self,
        cmd: &Command,
        ok: &DispatchOk,
        before: Option<TransportState>,
    ) -> Result<(), CoreError> {
        if self.engine.is_none() {
            return Ok(());
        }
        // `preview_moment` is a view command (`changed:false`) but it
        // still swaps what the engine plays — the moment snapshot or,
        // on `preview_moment(null)`, the live project again.
        let push_project = ok.changed || matches!(cmd, Command::PreviewMoment { .. });
        // Consume the switch intent right after the command that
        // recorded it — a stale intent can never leak into an
        // unrelated command's swap.
        let quantum = (push_project && matches!(cmd, Command::SetActiveAlternative { .. }))
            .then(|| self.core.take_last_switch())
            .flatten()
            .and_then(|(_, q)| match q.as_str() {
                "bar" => Some(BAR_TICKS),
                "beat" => Some(u64::from(PPQ)),
                _ => None,
            });
        self.push_engine_inner(
            push_project,
            ok.changed,
            quantum,
            Some(before.unwrap_or_default()),
        )
    }

    /// The plain "the project changed" push — the engine half of a
    /// doc write that never went through a `Command` dispatch: the
    /// stems landing, a join's live-doc swap, a hum/beatbox take
    /// landing. Exactly what `push_to_engine` does for a changed
    /// command, minus the Command-aware bits (no PreviewMoment swap
    /// flag, no quantized alternative switch). No-op without an
    /// attached engine.
    fn push_project_change(&mut self, before: Option<TransportState>) -> Result<(), CoreError> {
        self.push_engine_inner(true, true, None, Some(before.unwrap_or_default()))
    }

    /// `push_to_engine`/`push_project_change`/`push_remote_change`'s
    /// shared work: `push_project` swaps the freshly compiled project
    /// in (through the engine's quantized path at `quantum` ticks
    /// when set and playing), `evict` drops cached decodes the new
    /// project does not reference, and `transport_before` diffs the
    /// transport against — `None` skips the diff entirely (a remote
    /// import burst: remote ops carry no transport state).
    fn push_engine_inner(
        &mut self,
        push_project: bool,
        evict: bool,
        quantum: Option<u64>,
        transport_before: Option<TransportState>,
    ) -> Result<(), CoreError> {
        let Some(sample_rate) = self.engine.as_ref().map(|l| l.sample_rate) else {
            return Ok(());
        };
        if push_project {
            let project = Arc::new(self.compile_for_engine(sample_rate));
            let link = self.engine.as_mut().expect("checked above");
            let sent = match quantum {
                Some(ticks) if link.playing => link
                    .handle
                    .set_project_quantized(Arc::clone(&project), ticks),
                _ => link.handle.set_project(Arc::clone(&project)),
            };
            sent.map_err(engine_busy)?;
            // Record what the engine was actually sent — the previewed
            // moment's snapshot or the live project — only on a landed
            // send; a failed send keeps the engine's truth.
            link.previewing = self.core.preview_id().map(String::from);
            link.last_compiled = Some(project);
            link.handle.collect_garbage();
        }
        if evict {
            // The swap landed, so buffers the new project does not
            // reference are dead weight: voices still holding them
            // retire their `Arc`s through the engine's return ring,
            // and the retired project itself is already collected
            // above — nothing can free on the audio thread.
            self.evict_unused_audio();
        }
        let Some(before) = transport_before else {
            return Ok(());
        };
        let link = self.engine.as_mut().expect("checked above");
        let now = self.core.transport();
        if now.playhead_ticks != before.playhead_ticks {
            link.handle
                .set_playhead(now.playhead_ticks)
                .map_err(engine_busy)?;
        }
        if now.playing != before.playing {
            let sent = if now.playing {
                // A stopped→playing edge starts every strip's meter
                // from silence — peaks parked since the last read are
                // stale and must never be the next playback's first.
                link.drain_meters();
                link.handle.play()
            } else {
                link.handle.stop()
            };
            sent.map_err(engine_busy)?;
            // Record intent only after the send lands: a failed send keeps
            // the old intent so a retry diffs and resends.
            link.playing = now.playing;
        }
        Ok(())
    }

    /// Compiled mixer bus index of a strip id in `project`: tracks in
    /// order, then returns, then master — exactly `compile`'s graph.
    fn live_strip_bus(project: &Project, id: &str) -> Option<u32> {
        if id == "master" {
            return Some((project.tracks.len() + project.returns.len()) as u32);
        }
        if let Some(i) = project.tracks.iter().position(|t| t.id == id) {
            return Some(i as u32);
        }
        project
            .returns
            .iter()
            .position(|r| r.id == id)
            .map(|i| (project.tracks.len() + i) as u32)
    }

    /// `preview_param` only: resolve the core-validated target against
    /// the CURRENT compiled project and queue one fixed-size live-graph
    /// write. This is the low-latency gesture fast path — no recompile,
    /// no document write, no allocation on the audio thread. Targets the
    /// fast path cannot express yet (a send not already compiled,
    /// Pandora/plugin-owned params, non-synth instruments) validate in
    /// the core but become a no-op here; their release commit still lands
    /// through the normal recompile path.
    fn push_live_param(&mut self, cmd: &Command) -> Result<(), CoreError> {
        let Command::PreviewParam { target, value } = cmd else {
            return Ok(());
        };
        let Some(link) = self.engine.as_ref() else {
            return Ok(());
        };
        let project = self.project_for_engine();
        let compiled = link.last_compiled.as_deref();
        let live = match target {
            PreviewParamTarget::TrackVolume { track } => Self::live_strip_bus(&project, track)
                .map(|bus| LiveParam::StripVolume { bus, value: *value }),
            PreviewParamTarget::TrackPan { track } => Self::live_strip_bus(&project, track)
                .map(|bus| LiveParam::StripPan { bus, value: *value }),
            PreviewParamTarget::Send { track, return_id } => (|| {
                let bus = Self::live_strip_bus(&project, track)?;
                let return_bus = Self::live_strip_bus(&project, return_id)?;
                let strip = compiled?.mixer.buses.get(bus as usize)?;
                let send = strip.sends.iter().position(|s| s.bus == return_bus)? as u32;
                Some(LiveParam::Send {
                    bus,
                    send,
                    value: *value,
                })
            })(),
            PreviewParamTarget::EffectParam {
                track,
                effect,
                param,
            } => (|| {
                let bus = Self::live_strip_bus(&project, track)?;
                let strip = compiled?.mixer.buses.get(bus as usize)?;
                let slot = strip.fx.iter().position(|s| s.effect_id == *effect)? as u32;
                let fx = strip.fx.get(slot as usize)?;
                if matches!(fx.kind, EffectKind::Plugin | EffectKind::Pandora) {
                    return None;
                }
                let param = effect_params(fx.kind).iter().position(|d| d.id == param)? as u32;
                Some(LiveParam::EffectParam {
                    bus,
                    slot,
                    param,
                    value: *value,
                })
            })(),
            PreviewParamTarget::InstrumentParam { track, param } => (|| {
                let track_index = project.tracks.iter().position(|t| t.id == *track)? as u32;
                let patch = compiled?
                    .synth_track_patches
                    .get(track_index as usize)
                    .copied()
                    .flatten()?;
                let field = synth_field(param)?;
                Some(LiveParam::SynthParam {
                    patch,
                    field,
                    value: *value,
                })
            })(),
        };
        if let Some(live) = live {
            link.handle.set_live_param(live).map_err(engine_busy)?;
        }
        Ok(())
    }

    /// `preview_sample`/`audition_note` only: after the core validated
    /// the call, resolve the target and build the preview voice's
    /// buffer ON THIS (control) THREAD — file I/O, WAV decode and pad
    /// resolution never touch the audio thread — then queue it through
    /// the control ring. Any other command, or no attached engine, is
    /// a no-op: the command still returned OK, there is just nothing
    /// to play through. Buffers a replaced preview slot still
    /// referenced travel back through the retire ring; the next send's
    /// opportunistic `collect_garbage` frees them here.
    fn push_preview(&mut self, cmd: &Command) -> Result<(), CoreError> {
        let Some(sample_rate) = self.engine.as_ref().map(|l| l.sample_rate) else {
            return Ok(());
        };
        let preview = match cmd {
            Command::PreviewSample {
                sample,
                path,
                gain_db,
            } => {
                let gain_db = gain_db.unwrap_or(0.0);
                match self
                    .core
                    .preview_source(sample.as_deref(), path.as_deref())?
                {
                    PreviewSource::Kit(name) => kit_sample(&name, gain_db),
                    PreviewSource::Wav(path) => {
                        Some(wav_file(&path, gain_db, sample_rate).ok_or_else(|| {
                            CoreError::new(
                                "io",
                                format!(
                                    "cannot preview \"{}\": failed to read or decode the .wav file",
                                    path.display()
                                ),
                            )
                        })?)
                    }
                }
            }
            Command::AuditionNote {
                track,
                key,
                velocity,
            } => {
                let vel = velocity.unwrap_or(DEFAULT_VELOCITY);
                match self.core.audition_target(track, *key)? {
                    AuditionTarget::Pad(pad) => {
                        let audio = self.audio_for(&pad.sample, sample_rate);
                        audition(&pad, vel, sample_rate, audio)
                    }
                    AuditionTarget::Instrument(Instrument::Plugin { .. }) => {
                        self.rack.get(track)?.audition(PluginNote {
                            offset: 0,
                            len: u64::from(sample_rate) / 2,
                            key: *key,
                            vel: vel as f32,
                            gestures: None,
                        });
                        None
                    }
                    AuditionTarget::Instrument(instrument) => {
                        let project = self.core.project();
                        self.load_fonts(&project);
                        let audio = self.instrument_audio(&instrument, sample_rate);
                        audition_instrument(&instrument, *key, vel, sample_rate, audio)
                    }
                }
            }
            _ => None,
        };
        if let Some(preview) = preview {
            let link = self.engine.as_mut().expect("sample_rate checked above");
            link.handle.preview(preview).map_err(engine_busy)?;
            link.handle.collect_garbage();
        }
        Ok(())
    }

    /// The decoded buffer an instrument audition needs — today only a
    /// slicer's `audio` id: the project's `AudioFile` hash looked up
    /// in the decode cache, filled through the same [`Self::engine_audio`]
    /// path a compile uses. `None` for instruments without an
    /// imported-audio source (a synth or kit-ref melodic sampler needs
    /// none) and when the blob is unsynced or undecodable — the
    /// audition then stays silent, like playback.
    fn instrument_audio(
        &mut self,
        instrument: &Instrument,
        sample_rate: u32,
    ) -> Option<Arc<[f32]>> {
        match instrument {
            Instrument::Slicer { audio, .. } => self.audio_for(audio, sample_rate),
            Instrument::Resynth { model } => model
                .attack_audio
                .as_deref()
                .and_then(|id| self.audio_for(id, sample_rate)),
            _ => None,
        }
    }

    /// The decoded buffer of imported audio `id` (a slicer source or an
    /// audio-id pad sample); `None` for a non-audio ref or an
    /// unsynced/undecodable blob.
    fn audio_for(&mut self, audio: &str, sample_rate: u32) -> Option<Arc<[f32]>> {
        let project = self.core.project();
        let file = project.audio.get(audio)?;
        if self.audio_decode_failed.contains(&file.hash) {
            return None;
        }
        let hash = file.hash.clone();
        self.engine_audio(&project, sample_rate).get(&hash).cloned()
    }

    /// `invalid_args` naming the tool and the bad/missing field (serde's
    /// message), quoting the tool's Example line.
    fn bad_args(&self, tool: &ToolDef, e: serde_json::Error) -> CoreError {
        let mut message = format!("invalid args for '{}': {e}", tool.name);
        if !tool.example.is_empty() {
            message.push_str(&format!(". Example: {}", tool.example));
        }
        CoreError::new("invalid_args", message)
    }

    /// The engine-recorder half of `start_recording`/`stop_recording`,
    /// run between the core dispatch and [`push_to_engine`]:
    ///
    /// - `start_recording` allocates the scratch WAV and arms the
    ///   engine capture — BEFORE `push_to_engine` sends `play`, so the
    ///   control ring drains recorder-then-play and the take's first
    ///   captured frame is exactly the playhead at record start.
    /// - `stop_recording` ends the capture at a known rendered frame,
    ///   joins the writer (the WAV is complete), then lands the file
    ///   on every armed track via [`Core::land_recording`] at the
    ///   ENGINE-STAMPED tick — the core's `start_tick` lags a render
    ///   when recording begins mid-playback. The reply gains
    ///   `"landed"` and `"dropped_frames"`, and counts as changed so
    ///   the new clips reach the engine.
    ///
    /// Without an attached engine both commands keep their
    /// document-only behaviour exactly.
    fn drive_recorder(
        &mut self,
        cmd: &Command,
        mut ok: DispatchOk,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        match cmd {
            Command::StartRecording {} => {
                if self.engine.is_none() {
                    return Ok(ok);
                }
                // Defensive: the core already rejects a second
                // recording — an orphaned session still aborts its
                // writer cleanly instead of leaking the thread.
                self.abort_recording();
                let wav = scratch_recording_path();
                // Latency compensation (C-149): the input arrives
                // `latency_offset_ms` late, so the writer discards
                // that many leading captured frames — fixed at arm
                // time, frame-exact (no ms→tick rounding) and never a
                // negative start tick.
                let link = self.engine.as_ref().expect("checked above");
                let skip = (self.core.latency_offset_ms() * f64::from(link.sample_rate) / 1000.0)
                    .round() as u64;
                // The arm's `roll:true` IS the transport start here —
                // the tap drains before it like any other play edge,
                // and before push_to_engine's diff sees `playing`.
                if !link.playing {
                    link.drain_meters();
                }
                let session = link.handle.start_recording(&wav, skip)?;
                self.recording = Some(session);
                Ok(ok)
            }
            Command::StopRecording {} => {
                if self.engine.is_none() {
                    return Ok(ok);
                }
                let Some(recording) = self.recording.take() else {
                    return Ok(ok);
                };
                let report = self
                    .engine
                    .as_ref()
                    .expect("checked above")
                    .handle
                    .stop_recording(recording)?;
                // The engine's stamp is authoritative — the core's
                // `start_tick` is the last published playhead, stale
                // when recording began while already playing.
                let core_start = ok.value["start_tick"].as_u64().unwrap_or(0);
                let land_tick = self.recording_land_tick(report.start_tick.unwrap_or(core_start));
                let tracks: Vec<String> = ok.value["tracks"]
                    .as_array()
                    .map(|ts| {
                        ts.iter()
                            .filter_map(|t| t.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut landed = Vec::with_capacity(tracks.len());
                for track in &tracks {
                    // The same file per track is fine — hashing dedupes
                    // it into one media blob.
                    let r = self
                        .core
                        .land_recording(track, land_tick, &report.path, origin)?;
                    landed.push(json!({
                        "track": track,
                        "clip": r.value["clip"],
                        "take": r.value["take"],
                        "audio": r.value["audio"],
                    }));
                }
                // The scratch WAV is ours — land_recording hashed a
                // copy into the media dir already.
                let _ = std::fs::remove_file(&report.path);
                ok.value["landed"] = json!(landed);
                ok.value["dropped_frames"] = json!(report.dropped_frames);
                // The landed clips must reach the engine: count as
                // changed so push_to_engine swaps the recompiled
                // project in.
                ok.changed |= !landed.is_empty();
                Ok(ok)
            }
            _ => Ok(ok),
        }
    }

    /// The tick a finished take lands at — exactly the engine-stamped
    /// tick of its first captured frame. Latency compensation does NOT
    /// move this tick: `start_recording` already discarded the
    /// offset's worth of leading captured frames at write time (the
    /// input's own lateness), so the file's frame 0 is the input as of
    /// the stamped tick (C-149).
    fn recording_land_tick(&self, engine_start_tick: u64) -> u64 {
        engine_start_tick
    }

    /// Arm a `record_bars` take as a background job — the `record_bars`
    /// half of `hum_to_notes`/`beatbox_to_pattern`. Same checks and arm
    /// order as a `start_recording` dispatch: a user `recording` or a
    /// running capture job is refused (the refusal names the job and
    /// how to end it), no engine is `engine_required` naming
    /// `import_audio`, the latency `skip` matches `start_recording`
    /// (C-149), the arm lands BEFORE the play edge so captured frame 0
    /// is the first rolling frame, and the meters drain before a
    /// stopped→playing edge like any other play. Returns the job id
    /// (`capture-<n>`) at once — [`harvest_capture`](Self::harvest_capture)
    /// owns the landing.
    ///
    /// The transport honestly rolls for the whole take: starting from
    /// stopped goes through the core's own `play` dispatch (exactly
    /// what a `play` command does), so `get_transport` reports
    /// `playing:true` while the take rolls and push_engine_inner's
    /// before/now diff keeps `link.playing` in step — the engine's
    /// `play` send itself drains as a no-op behind the arm's `roll:true`.
    ///
    /// shortcut: nobody polls ⇒ the take still ends — at the next
    /// command or `job_status`, whenever the harvest runs. The UI and
    /// agents poll `job_status`, so in practice the landing rides the
    /// next poll.
    fn arm_capture(
        &mut self,
        kind: CaptureJobKind,
        track: &str,
        key_snap: bool,
        bars: u32,
        origin: &Origin,
        before: Option<TransportState>,
    ) -> Result<String, CoreError> {
        if self.recording.is_some() {
            return Err(CoreError::new(
                "recording_in_progress",
                "a recording is in progress — stop it with stop_recording, then retry the call",
            ));
        }
        if let Some(running) = &self.capture {
            return Err(CoreError::new(
                "recording_in_progress",
                format!(
                    "a record_bars take is already running as \"{}\": poll it with job_status \
                     or end it with cancel_job {{\"job_id\":\"{}\"}} or stop, then retry",
                    running.job_id, running.job_id
                ),
            ));
        }
        let Some(link) = self.engine.as_ref() else {
            return Err(CoreError::new(
                "engine_required",
                format!(
                    "{} with record_bars records from the input, which needs the audio \
                     engine — none is attached. Import the take instead with import_audio \
                     {{\"path\":\"/path/to/take.wav\"}}, then call {} again with \
                     {{\"track\":\"{}\",\"audio\":\"<audio id>\"}}",
                    kind.tool(),
                    kind.tool(),
                    track
                ),
            ));
        };
        // Hum needs Basic Pitch: refuse before the user hums a whole take
        // into a model that isn't there.
        if kind == CaptureJobKind::Hum {
            ml::hum_ready(&self.ml)?;
        }
        let was_playing = link.playing;
        // The engine-published playhead — where the capture rolls from.
        let start_tick = link.handle.playhead_ticks();
        // The tempo the transport plays at — the previewed moment's
        // while preview_moment is active, like every other engine read.
        let bpm = self.project_for_engine().tempo_bpm.max(1.0);
        let sample_rate = link.sample_rate;
        // Same input-latency compensation `start_recording` arms with
        // (C-149): the first `skip` pulled frames never reach the file.
        let skip = (self.core.latency_offset_ms() * f64::from(sample_rate) / 1000.0).round() as u64;
        // Frames in `bars` bars at the project tempo — 4/4: the project
        // model has no time signature yet (the same assumption the
        // spectrogram's bars axis makes).
        let target = (f64::from(bars) * 4.0 * 60.0 / bpm * f64::from(sample_rate)) as u64;
        let wav = scratch_recording_path();
        // A take rolling from stopped starts every strip's meter from
        // silence — the arm's `roll:true` is the real transport start
        // here, so the tap drains BEFORE it like any other play edge.
        if !was_playing {
            link.drain_meters();
        }
        let rec = match link.handle.start_recording(&wav, skip) {
            Ok(rec) => rec,
            Err(e) => {
                let _ = std::fs::remove_file(&wav);
                return Err(e);
            }
        };
        // Arm, then play — a take's dispatch order. The roll inside the
        // arm already started the transport; the core dispatch +
        // diff-send keep `get_transport` and `link.playing` honest
        // (the `play` send itself drains as a no-op).
        if !was_playing {
            if let Err(e) = self.core.dispatch(Command::Play {}, origin.clone()) {
                drop(rec); // aborts honestly — the file still finalizes
                let _ = std::fs::remove_file(&wav);
                return Err(e);
            }
            let edge = before.unwrap_or(TransportState {
                playing: false,
                playhead_ticks: start_tick,
                pending_switch_ticks: None,
                recording: None,
            });
            if let Err(e) = self.push_engine_inner(false, false, None, Some(edge)) {
                drop(rec);
                let _ = std::fs::remove_file(&wav);
                // Hand the core's playing flag back — the take never ran.
                let _ = self.core.dispatch(Command::Stop {}, origin.clone());
                return Err(e);
            }
        }
        self.engine
            .as_ref()
            .expect("engine checked")
            .handle
            .collect_garbage();
        self.next_capture += 1;
        let job_id = format!("capture-{}", self.next_capture);
        // The stalled-output deadline: the expected take length plus
        // slack — a take that cannot make `target` by then dies
        // `engine_busy` at the next harvest instead of rolling forever.
        let expected = Duration::from_secs_f64(target as f64 / f64::from(sample_rate));
        self.capture = Some(CaptureJob {
            phase: CapturePhase::Running,
            recording: Some(rec),
            kind,
            track: track.to_string(),
            key_snap,
            origin: origin.clone(),
            target,
            was_playing,
            start_tick,
            captured: 0,
            deadline: Instant::now() + expected + Duration::from_secs(10),
            bars,
            job_id: job_id.clone(),
            wav,
            result: None,
            error: None,
            complete_seen: false,
        });
        Ok(job_id)
    }

    /// The `record_bars` counterpart of
    /// [`harvest_stem_jobs`](Self::harvest_stem_jobs): run at the top
    /// of every command dispatch and inside `job_status`. Cheap when
    /// no take is running. A take past `target` frames is finished
    /// here — [`finish_capture`](Self::finish_capture) — and counts as
    /// `changed` when its landing commits. A take that missed its
    /// deadline dies `engine_busy` instead of hanging. Landing
    /// failures live in the job's `error` — they never fail the
    /// command being served.
    fn harvest_capture(&mut self, before: Option<TransportState>) -> Result<bool, CoreError> {
        let Some(job) = &self.capture else {
            return Ok(false);
        };
        let captured = job
            .recording
            .as_ref()
            .map(|r| r.captured_frames())
            .unwrap_or(0);
        if captured < job.target {
            if Instant::now() >= job.deadline {
                let message = format!(
                    "the {} record_bars capture stalled: the audio output is not \
                     rendering — check the output device with list_audio_devices, then retry",
                    job.kind.tool()
                );
                self.end_capture(CapturePhase::Error, Some(message), before);
            }
            return Ok(false);
        }
        self.finish_capture(before)
    }

    /// The take-complete half of [`harvest_capture`](Self::harvest_capture):
    /// `captured_frames` reached `target`. `stop_recording` joins the
    /// writer, the transport goes back the way the arm found it, the
    /// scratch WAV trims to exactly `target` frames (the harvest can
    /// run late and the tail must not add notes), the take
    /// transcribes/labels and lands through the stored origin — ONE
    /// commit, one undo step — then the project pushes like the stems
    /// landing. Every failure lands in the job's `error`; the scratch
    /// WAV is removed on success AND on error. Returns whether the
    /// landing happened.
    fn finish_capture(&mut self, before: Option<TransportState>) -> Result<bool, CoreError> {
        let Some(mut job) = self.capture.take() else {
            return Ok(false);
        };
        let result = self.finish_capture_take(&mut job, before);
        // The scratch is dispatcher-owned — gone whichever way the
        // landing went.
        let _ = std::fs::remove_file(&job.wav);
        match result {
            Ok(value) => {
                job.phase = CapturePhase::Done;
                job.result = Some(value);
            }
            Err(e) => {
                job.phase = CapturePhase::Error;
                job.error = Some(e.message);
            }
        }
        let landed = job.phase == CapturePhase::Done;
        self.push_capture_done(job);
        if !landed {
            return Ok(false);
        }
        // The landing wrote the doc outside a Command — push it like
        // the stems landing. The transport was already restored, so
        // the diff baseline is the post-restore core state (no replay
        // of the stop/playhead sends).
        let now = self.core.transport();
        self.push_project_change(Some(now))?;
        Ok(true)
    }

    /// [`finish_capture`](Self::finish_capture)'s fallible body, kept
    /// separate so every error path funnels into the job's `error`.
    /// The transport restore runs BEFORE the (possibly seconds-long)
    /// transcribe so a take that started playback stops the moment it
    /// is complete.
    fn finish_capture_take(
        &mut self,
        job: &mut CaptureJob,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        let rec = job
            .recording
            .take()
            .expect("a running take has its recorder");
        job.captured = rec.captured_frames();
        let stopped = match self.engine.as_ref() {
            Some(link) => link.handle.stop_recording(rec),
            // Dropping `rec` still finalizes the scratch file.
            None => Err(CoreError::new(
                "engine_required",
                "the audio engine went away mid-take — the take cannot be transcribed; retry the call",
            )),
        };
        // Whatever happened, hand the transport back — C-261: only a
        // take that started playback returns to stopped + start_tick.
        let restored = self.restore_capture_transport(job, before);
        stopped.and(restored)?;
        // The harvest can run late — trim the take to exactly `target`
        // frames so the tail never adds notes.
        trim_wav(&job.wav, job.target)?;
        // Re-validate the target: a remove_track mid-take fails here
        // naming the valid tracks, never lands on the wrong one.
        match job.kind {
            CaptureJobKind::Hum => {
                self.core
                    .validate_hum_to_notes(&job.track, None, Some(job.bars))?;
                let notes = ml::hum_to_notes(&self.ml, &job.wav)?;
                let pattern_id =
                    self.core
                        .land_hum(&job.track, &notes, job.key_snap, &job.origin)?;
                Ok(json!({ "pattern_id": pattern_id }))
            }
            CaptureJobKind::Beatbox => {
                self.core
                    .validate_beatbox_to_pattern(&job.track, None, Some(job.bars))?;
                let (hits, labeler) = ml::beatbox_hits(&self.ml, &job.wav)?;
                let pattern_id = self.core.land_beatbox(&job.track, &hits, &job.origin)?;
                Ok(json!({
                    "pattern_id": pattern_id,
                    "hits": hits.len(),
                    "labeler": labeler,
                }))
            }
        }
    }

    /// The core-half of the post-take transport restore — C-261: a
    /// take that rolled from stopped goes back through the core's own
    /// `stop`/`set_playhead` dispatches (not doc history — the landing
    /// stays ONE undo step); a take that was already playing leaves
    /// the transport alone.
    fn restore_capture_core(&mut self, job: &CaptureJob) -> Result<(), CoreError> {
        if job.was_playing {
            return Ok(());
        }
        let origin = job.origin.clone();
        self.core.dispatch(Command::Stop {}, origin.clone())?;
        self.core.dispatch(
            Command::SetPlayhead {
                ticks: job.start_tick,
            },
            origin,
        )?;
        Ok(())
    }

    /// [`restore_capture_core`](Self::restore_capture_core) plus the
    /// engine push: the before/now diff sends the playhead + stop
    /// exactly like a `stop` command's `push_to_engine` does.
    fn restore_capture_transport(
        &mut self,
        job: &CaptureJob,
        before: Option<TransportState>,
    ) -> Result<(), CoreError> {
        if job.was_playing {
            return Ok(());
        }
        self.restore_capture_core(job)?;
        self.push_engine_inner(false, false, None, Some(before.unwrap_or_default()))
    }

    /// End a running take without landing — abort the recorder (the
    /// scratch WAV still finalizes, then is removed), restore the
    /// transport like a finish (best effort: a dead engine must not
    /// keep the end from happening, and the next transport sync
    /// reconciles the core anyway), and park the job with `phase`/
    /// `error` for `job_status`. Used by `cancel_job` (Cancelled), the
    /// harvest's stalled deadline, and project swaps (Error). No-op
    /// when no take is running.
    fn end_capture(
        &mut self,
        phase: CapturePhase,
        error: Option<String>,
        before: Option<TransportState>,
    ) {
        let Some(mut job) = self.capture.take() else {
            return;
        };
        if let Some(rec) = job.recording.take() {
            job.captured = rec.captured_frames();
            drop(rec); // aborts honestly — the file still finalizes
        }
        let _ = std::fs::remove_file(&job.wav);
        let _ = self.restore_capture_transport(&job, before);
        job.phase = phase;
        job.error = error;
        self.push_capture_done(job);
    }

    /// The engine-swap half of ending a take — called by
    /// [`attach_engine`](Self::attach_engine) while the old channel is
    /// being torn down, so there is nothing to push a restore to: the
    /// recorder dies with the old audio thread and the job ends
    /// `error`. The core transport is still handed back when the take
    /// had started playback — attach_engine seeds the new engine from
    /// it right after.
    fn abort_capture(&mut self, error: &str) {
        let Some(mut job) = self.capture.take() else {
            return;
        };
        if let Some(rec) = job.recording.take() {
            job.captured = rec.captured_frames();
            drop(rec);
        }
        let _ = std::fs::remove_file(&job.wav);
        let _ = self.restore_capture_core(&job);
        job.phase = CapturePhase::Error;
        job.error = Some(error.to_string());
        self.push_capture_done(job);
    }

    /// `cancel_job` on a capture id — the caller checked the id is a
    /// capture's. A running take aborts and reports `cancelled` (its
    /// transport goes back like a finish); an ended one reports its
    /// final state — cancelling never undoes a landing (`undo` does).
    fn cancel_capture(
        &mut self,
        job_id: &str,
        before: Option<TransportState>,
    ) -> Result<Value, CoreError> {
        if self.capture.as_ref().is_some_and(|j| j.job_id == job_id) {
            self.end_capture(CapturePhase::Cancelled, None, before);
            return Ok(json!({
                "job_id": job_id,
                "state": "cancelled",
            }));
        }
        let job = self
            .capture_done
            .iter()
            .find(|j| j.job_id == job_id)
            .expect("caller checked the id is a capture's");
        Ok(json!({
            "job_id": job_id,
            "state": job.phase.as_str(),
        }))
    }

    /// `job_status` for a capture id — `None` when the id belongs to
    /// another job table (`split_stems`). An instant snapshot, never
    /// waits on the take: `bars_done` counts whole bars captured
    /// (0..=`bars_total`), `progress` the captured fraction of the
    /// take, `error`/`result` appear once the job ends.
    fn capture_job_status(&self, job_id: &str) -> Option<Value> {
        let job = self.find_capture(job_id)?;
        let captured = match job.phase {
            CapturePhase::Running => job
                .recording
                .as_ref()
                .map(|r| r.captured_frames())
                .unwrap_or(job.captured),
            _ => job.captured,
        };
        let progress = if job.phase == CapturePhase::Done {
            1.0
        } else {
            (captured as f64 / job.target.max(1) as f64).min(1.0)
        };
        let bars_done = (captured.saturating_mul(u64::from(job.bars)) / job.target.max(1))
            .min(u64::from(job.bars)) as u32;
        let mut v = json!({
            "job_id": job_id,
            "kind": job.kind.tool(),
            "state": job.phase.as_str(),
            "progress": progress,
            "bars_done": bars_done,
            "bars_total": job.bars,
        });
        // Live input level since the last poll, so the UI can show a meter
        // and say when it hears nothing.
        if let Some(rec) = job
            .recording
            .as_ref()
            .filter(|_| job.phase == CapturePhase::Running)
        {
            let peak = rec.take_input_peak();
            v["input_peak_db"] = json!(if peak > 0.0 {
                (20.0 * peak.log10()).max(-96.0)
            } else {
                -96.0
            });
        }
        if let Some(error) = &job.error {
            v["error"] = json!(error);
        }
        if let Some(result) = &job.result {
            v["result"] = result.clone();
        }
        Some(v)
    }

    /// The capture job `job_id` names — the running take or a parked
    /// one. `None` → the id is not a capture's (the stems table may
    /// know it).
    fn find_capture(&self, job_id: &str) -> Option<&CaptureJob> {
        if let Some(job) = &self.capture {
            if job.job_id == job_id {
                return Some(job);
            }
        }
        self.capture_done.iter().find(|j| j.job_id == job_id)
    }

    /// Park an ended job in `capture_done`, capped at the last
    /// [`CAPTURE_DONE_CAP`] — `job_status`/`cancel_job` read it.
    fn push_capture_done(&mut self, job: CaptureJob) {
        self.capture_done.push_back(job);
        while self.capture_done.len() > CAPTURE_DONE_CAP {
            self.capture_done.pop_front();
        }
    }

    /// `job_status`/`cancel_job` on an id no job table knows — lists
    /// the valid ids of BOTH kinds (captures + stems), like
    /// `ml::unknown_job` does for stems alone.
    fn unknown_job(&self, job_id: &str) -> CoreError {
        let mut known: Vec<String> = self
            .capture
            .iter()
            .chain(self.capture_done.iter())
            .map(|j| j.job_id.clone())
            .collect();
        known.extend(ml::job_ids(&self.ml));
        let message = if known.is_empty() {
            format!(
                "unknown job \"{job_id}\" — no jobs yet; start one with split_stems or a \
                 record_bars call (hum_to_notes/beatbox_to_pattern), which return a job_id"
            )
        } else {
            format!(
                "unknown job \"{job_id}\". Known job ids: {}",
                known.join(", ")
            )
        };
        CoreError::new("invalid_args", message)
    }

    /// `run_latency_calibration` with an attached engine: measure the
    /// input pipeline's round-trip by capturing the engine's own
    /// click through the installed input, then set the offset through
    /// the same core command a manual `set_latency_offset` uses.
    ///
    /// A running playback is paused for the measurement (music would
    /// swamp the click's onset detection) and resumed afterwards — the
    /// transport ends in the state it started. A user recording in
    /// progress is refused, never clobbered.
    fn run_latency_calibration(&mut self, origin: &Origin) -> Result<Value, CoreError> {
        if self.recording.is_some() {
            return Err(CoreError::new(
                "recording_in_progress",
                "a recording is in progress — stop it with stop_recording, then run_latency_calibration",
            ));
        }
        if let Some(running) = &self.capture {
            return Err(CoreError::new(
                "recording_in_progress",
                format!(
                    "a record_bars take is already running as \"{}\": poll it with job_status or \
                     end it with cancel_job {{\"job_id\":\"{}\"}} or stop, then \
                     run_latency_calibration",
                    running.job_id, running.job_id
                ),
            ));
        }
        let Some(link) = self.engine.as_ref() else {
            return Err(CoreError::new(
                "engine_required",
                "run_latency_calibration needs the audio engine's recorder — no engine is attached",
            ));
        };
        let sample_rate = link.sample_rate;
        let was_playing = link.playing;
        if was_playing {
            link.handle.stop().map_err(engine_busy)?;
        }
        let result = self.calibrate_capture(sample_rate, origin);
        // Whatever happened, hand the transport back the way it was.
        // The resume is a stopped→playing edge too — stale peaks drain
        // like on any other play.
        if was_playing {
            if let Some(link) = self.engine.as_ref() {
                link.drain_meters();
                let _ = link.handle.play();
            }
        }
        result
    }

    /// The capture + measure half of [`run_latency_calibration`]:
    /// arm a capture that fires one impulse through the preview voice
    /// on its first frame (output frame 0 == captured frame 0 — the
    /// click is bundled into the start control so nothing can drain
    /// between them), wait for ~500 ms of input, then find the
    /// click's onset in the captured file.
    fn calibrate_capture(&mut self, sample_rate: u32, origin: &Origin) -> Result<Value, CoreError> {
        /// How much input to capture — covers the full 500 ms offset
        /// range with a little headroom.
        const CAPTURE_MS: f64 = 600.0;
        /// Onset threshold on |sample| — the click is full-scale.
        const ONSET: f32 = 0.5;

        let wav = scratch_recording_path();
        let report = {
            let link = self.engine.as_ref().expect("engine checked");
            let rec = link.handle.start_calibration(&wav, calibration_click())?;
            link.handle.collect_garbage();
            // Wait for enough captured frames; a stalled output fails
            // rather than hanging.
            let target = (f64::from(sample_rate) * CAPTURE_MS / 1000.0) as u64;
            let deadline = Instant::now() + Duration::from_secs(10);
            while rec.captured_frames() < target {
                if Instant::now() >= deadline {
                    drop(rec); // aborts honestly — the file still finalizes
                    let _ = std::fs::remove_file(&wav);
                    return Err(CoreError::new(
                        "engine_busy",
                        "calibration captured nothing for 10 s: the audio output is not rendering — check the output device with list_audio_devices, then retry",
                    ));
                }
                thread::sleep(Duration::from_millis(1));
            }
            link.handle.stop_recording(rec)?
        };

        let samples = decode_mono(&report.path, report.sample_rate).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot read the calibration capture \"{}\": {e}",
                    report.path.display()
                ),
            )
        })?;
        let _ = std::fs::remove_file(&report.path);
        let Some(delay_frames) = samples.iter().position(|s| s.abs() > ONSET) else {
            return Err(CoreError::new(
                "calibration_no_onset",
                "no click came back: check the input device and that the output is looped back into it; set the offset manually with set_latency_offset",
            ));
        };
        let offset_ms = delay_frames as f64 * 1000.0 / f64::from(report.sample_rate);
        if offset_ms > 500.0 {
            return Err(CoreError::new(
                "calibration_no_onset",
                format!(
                    "the measured round trip is {offset_ms:.1} ms, beyond set_latency_offset's 500.0 ms maximum — check the input device and that the output is looped back into it; the offset was left unchanged"
                ),
            ));
        }
        // Same command a manual setting uses — one state, one path.
        self.core
            .dispatch(Command::SetLatencyOffset { ms: offset_ms }, origin.clone())?;
        Ok(json!({
            "offset_ms": offset_ms,
            "delay_frames": delay_frames,
        }))
    }

    /// End a running capture without landing it (engine swap, teardown):
    /// dropping the [`Recording`] aborts its writer — the scratch WAV
    /// still finalizes — and the scratch file is removed.
    fn abort_recording(&mut self) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        let wav = recording.path().to_path_buf();
        drop(recording);
        let _ = std::fs::remove_file(wav);
    }

    /// Graceful teardown — idempotent, and the same body `Drop` runs,
    /// so a host can shut down on a quit signal (src-tauri's
    /// `RunEvent::Exit` hook) and get identical behaviour whether or
    /// not the dispatcher is then dropped. A take's scratch WAV is
    /// dispatcher-owned: the writer still finalizes the file when its
    /// [`Recording`] drops, so teardown mid-take must remove it —
    /// never leave `rdaw-rec-*.wav`. The ml workers are cancelled and
    /// joined too (bounded — see [`ml::shutdown`]): they run
    /// onnxruntime/ureq C code that must not outlive the dispatcher
    /// into process exit.
    pub fn shutdown(&mut self) {
        if let Some(mut job) = self.capture.take() {
            if let Some(rec) = job.recording.take() {
                drop(rec);
            }
            let _ = std::fs::remove_file(&job.wav);
        }
        self.abort_recording();
        ml::shutdown(&self.ml);
    }
}

impl Drop for Dispatcher {
    /// [`Dispatcher::shutdown`] runs on drop too, so explicit and
    /// drop-driven teardown share one path.
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The dispatcher-side half of multiplayer: the command arms
/// `run()` intercepts and the side effects a remote import/blob
/// triggers. State and the lock discipline live in [`crate::net`].
/// `net` feature only: without it `net_stub` answers the five tools
/// `net_unavailable` and nothing else reaches these methods.
#[cfg(feature = "net")]
impl Dispatcher {
    /// `create_invite`: bind lazily, (re)start the hosting session on
    /// the live doc, mint the ticket. Hosting twice on the same doc
    /// just mints another ticket — peers from earlier tickets still
    /// sync (same session, same doc).
    fn net_create_invite(&mut self) -> Result<Value, CoreError> {
        if self.net.joined || self.net.has_pending_join() {
            return Err(CoreError::new(
                "already_joined",
                "this node is joined to another peer's session — leave {} first (the synced \
                 copy stays fully editable), then create_invite",
            ));
        }
        net::require_runtime()?;
        let doc = self.net.doc_adapter()?;
        let store = self.net.blob_store()?;
        net::block_on(self.net.ensure_host())?;
        // (Re)start the hosting session for THIS doc: a project swap
        // tore any earlier one down.
        if self.net.session().is_none() {
            let doc: Arc<dyn rdaw_net::SyncDoc> = doc;
            let session = Arc::new(self.net.host_ref()?.enable_sync(doc));
            session.enable_blobs(store, rdaw_net::MAX_BLOB_BYTES);
            self.net.set_session(session);
            // Store the local presence so every peer that joins from
            // now on gets it on its fresh link.
            self.net.update_presence(&self.core);
        }
        self.net.hosting = true;
        self.net.joined = false;
        let project_id = format!("p{:x}", self.core.peer_id());
        let ticket = self.net.host_ref()?.create_invite(project_id);
        self.kick_blob_fetch();
        Ok(json!({ "ticket": ticket.to_string() }))
    }

    /// `revoke_invites`: rotate the secret — every outstanding ticket
    /// dies and every authenticated peer is dropped.
    fn net_revoke_invites(&mut self) -> Result<Value, CoreError> {
        if !self.net.hosting {
            return Err(CoreError::new(
                "not_hosting",
                "not hosting a session — nothing to revoke. create_invite starts hosting \
                 and returns the ticket peers join with",
            ));
        }
        self.net
            .host_ref()?
            .revoke_invites()
            .map_err(net::net_err)?;
        Ok(json!({ "revoked": true }))
    }

    /// `join`: handshake under this lock, session attach off it — see
    /// net.rs's module docs for the lock discipline. The live project
    /// is replaced by an empty doc only AFTER the handshake succeeds,
    /// so a bad/revoked ticket costs nothing.
    fn net_join(
        &mut self,
        ticket: &str,
        before: Option<TransportState>,
    ) -> Result<DispatchOk, CoreError> {
        let ticket = rdaw_net::Ticket::parse(ticket).map_err(net::net_err)?;
        self.core.check_joinable()?;
        if self.net.hosting {
            return Err(CoreError::new(
                "already_hosting",
                "this node is hosting a session — leave {} first (peers keep their synced \
                 copies), then join",
            ));
        }
        net::require_runtime()?;
        let doc = self.net.doc_adapter()?;
        let store = self.net.blob_store()?;
        // Leave-first: a joined session (or a pending attach) ends
        // before the project is replaced.
        self.net.end_sessions();
        // The handshake never touches the doc — safe under the lock.
        let conn = net::block_on(self.net.connect(&ticket))?;
        let peer = conn.peer().node_id.to_string();
        // Handshake passed and the live project is about to swap for
        // the empty doc — a running take belongs to the outgoing
        // project and can never land, so it ends first like the other
        // project swaps.
        self.end_capture(
            CapturePhase::Error,
            Some(
                "the node joined a session while the take was recording — nothing landed; \
                 retry the call"
                    .to_string(),
            ),
            before.clone(),
        );
        // Handshake passed: now the live project swaps for the empty
        // doc the host's history will fill.
        self.core.reset_for_join()?;
        // The first import burst after this is the join's initial
        // sync — the host's whole history, not "recent edits" (and too
        // big to diff). `flush_remote_followup` consumes the flag when
        // that burst lands; resyncs on the live doc don't need it.
        self.net.join_sync_pending = true;
        let this = self.net.this_weak()?;
        let pending = self.net.stage_join(conn, peer.clone(), doc, store);
        tokio::spawn(net::finish_join(this, pending));
        let ok = DispatchOk {
            value: json!({ "joined": true, "peer": peer, "syncing": true }),
            changed: true,
        };
        // The live project was replaced: recompile into the engine
        // like a changed command.
        self.push_project_change(before)?;
        Ok(ok)
    }

    /// `leave`: end the session — hosting or joined — keeping the
    /// local synced copy.
    fn net_leave(&mut self) -> Result<Value, CoreError> {
        if !self.net.hosting && !self.net.joined && !self.net.has_pending_join() {
            return Err(CoreError::new(
                "not_joined",
                "not in a multiplayer session — nothing to leave. Host with create_invite \
                 or join with join {\"ticket\":\"rdaw1…\"} first",
            ));
        }
        self.net.end_sessions();
        Ok(json!({ "left": true }))
    }

    /// `list_peers`: who is in the session — host session state, served
    /// from `Net` without touching the doc. Direct links report
    /// `connected:true`; peers whose presence the host relayed (a joined
    /// peer links only the host — the star topology — but still sees
    /// every other peer's presence through it) report `connected:false`
    /// with `presence` set, same as a pending join reports
    /// `connected:false` with `presence:null`. Each row's `name` is the
    /// peer's `set_display_name` value from its latest presence (null
    /// until one is seen) and `doc_peer` its Loro doc peer id from the
    /// same presence as decimal text (null until seen — the
    /// `recent_edits[].doc_peer` join key; a string because u64 ids
    /// overflow JSON numbers); `display_name` at the top level is OUR
    /// name from the core, reported whether or not a session is live.
    /// `recent_edits` is the bounded ring of remote-edit records the
    /// coalesced follow-up records per import burst — oldest first —
    /// for the UI's edit highlights.
    fn net_list_peers(&self) -> Result<Value, CoreError> {
        let presence = self.net.session().map(|s| s.presence()).unwrap_or_default();
        // Join key only — presence doc_peer is already canonical
        // decimal text (parse-or-None on receipt); the wire fields
        // carry the string form because u64 overflows JSON numbers.
        let doc_peer_of =
            |p: &rdaw_net::Presence| p.doc_peer.as_deref().and_then(|s| s.parse::<u64>().ok());
        let presence_for = |id: &str| -> Option<&rdaw_net::Presence> {
            presence
                .iter()
                .find(|(pid, _)| pid.to_string() == id)
                .map(|(_, p)| p)
        };
        let mut peers = Vec::new();
        let mut seen = HashSet::new();
        for id in self.net.connected_peers() {
            seen.insert(id.clone());
            let p = presence_for(&id);
            peers.push(json!({
                "peer": id,
                "name": p.and_then(|p| p.name.clone()),
                "doc_peer": p.and_then(|p| p.doc_peer.clone()),
                "connected": true,
                "presence": p
                    .and_then(|p| serde_json::to_value(p).ok())
                    .unwrap_or(Value::Null),
            }));
        }
        // Relayed-only peers: no direct link, presence came via the host.
        let mut relayed: Vec<String> = presence
            .keys()
            .map(|id| id.to_string())
            .filter(|id| !seen.contains(id))
            .collect();
        relayed.sort();
        for id in relayed {
            let p = presence_for(&id);
            peers.push(json!({
                "peer": id,
                "name": p.and_then(|p| p.name.clone()),
                "doc_peer": p.and_then(|p| p.doc_peer.clone()),
                "connected": false,
                "presence": p
                    .and_then(|p| serde_json::to_value(p).ok())
                    .unwrap_or(Value::Null),
            }));
        }
        if let Some(peer) = self.net.pending_peer() {
            peers.push(json!({
                "peer": peer,
                "name": Value::Null,
                "doc_peer": Value::Null,
                "connected": false,
                "presence": Value::Null,
            }));
        }
        // Doc-peer → node-id join key for recent_edits' `peer` field:
        // the FIRST row claiming a doc peer wins (peers can claim any
        // doc peer — cosmetic, never trust).
        let node_for_doc_peer = |doc_peer: u64| -> Option<String> {
            presence
                .iter()
                .find(|(_, p)| doc_peer_of(p) == Some(doc_peer))
                .map(|(id, _)| id.to_string())
        };
        let recent_edits: Vec<Value> = self
            .net
            .remote_edits
            .iter()
            .map(|e| {
                json!({
                    "seq": e.seq,
                    "peer": node_for_doc_peer(e.doc_peer),
                    "doc_peer": e.doc_peer.to_string(),
                    "agent": e.agent,
                    "entities": e.entities,
                })
            })
            .collect();
        Ok(json!({
            "peers": peers,
            "recent_edits": recent_edits,
            "display_name": self.core.display_name(),
            "hosting": self.net.hosting,
            "joined": self.net.joined,
            "following": self.net.following.clone(),
        }))
    }

    /// `follow_peer`: set (or clear) the connected peer this node
    /// mirrors — the watch task applies the peer's `{view, target}`
    /// through the `show` path on every presence change.
    fn net_follow_peer(&mut self, peer: Option<&str>) -> Result<Value, CoreError> {
        if !self.net.hosting && !self.net.joined && !self.net.has_pending_join() {
            return Err(CoreError::new(
                "not_in_session",
                "not in a multiplayer session — create_invite to host or join {\"ticket\":\"rdaw1…\"} first; list_peers then shows the peer ids follow_peer accepts",
            ));
        }
        match peer {
            None => self.net.following = None,
            Some(id) => {
                let connected = self.net.connected_peers();
                if !connected.iter().any(|p| p == id) {
                    let list = if connected.is_empty() {
                        "none yet — wait for list_peers to report connected:true".to_string()
                    } else {
                        connected.join(", ")
                    };
                    return Err(CoreError::new(
                        "invalid_args",
                        format!(
                            "unknown peer \"{id}\" — follow_peer takes a connected peer id from \
                             list_peers → peers[].peer; connected peers: {list}"
                        ),
                    ));
                }
                self.net.following = Some(id.to_string());
                // Mirror whatever the peer last showed right away —
                // the watch applies every later change.
                self.apply_followed_view();
            }
        }
        Ok(json!({ "following": self.net.following.clone() }))
    }

    /// One tick from the session's presence watch (`net::spawn_
    /// presence_watch`): push `peers_changed` to ws clients, drop a
    /// follow target whose link died, and mirror the followed peer's
    /// latest `{view, target}` — never its selection or transport.
    /// Runs under the dispatcher lock; never awaits.
    pub(crate) fn presence_changed(&mut self) {
        let _ = self.peer_events.send(());
        self.apply_followed_view();
    }

    /// The `follow_peer` mirror: while `net.following` names a live
    /// peer, apply its latest presence `{view, target}` locally through
    /// `show` — best-effort: a view or target that fails validation
    /// (an unsynced id, a view a peer invented) is dropped, never
    /// fatal. Following stops by itself when the peer's link is gone.
    fn apply_followed_view(&mut self) {
        let Some(followed) = self.net.following.clone() else {
            return;
        };
        let Some(session) = self.net.session() else {
            self.net.following = None;
            return;
        };
        if !session.peers().iter().any(|p| p.to_string() == followed) {
            self.net.following = None;
            return;
        }
        let Some(presence) = session
            .presence()
            .into_iter()
            .find(|(id, _)| id.to_string() == followed)
            .map(|(_, p)| p)
        else {
            return;
        };
        let origin = self.origin.origin(self.core.peer_id());
        let show = |target: Option<Option<String>>| Command::Show {
            view: presence.view.clone(),
            target,
            range: None,
        };
        // Try the full {view, target} first; a target that has not
        // synced in yet falls back to the view alone.
        if self
            .core
            .dispatch(show(Some(presence.target.clone())), origin.clone())
            .is_err()
        {
            let _ = self.core.dispatch(show(None), origin);
        }
        // The mirrored view is this node's presence now — republish so
        // the session sees where it landed, and nudge ws clients.
        self.net.update_presence(&self.core);
        let _ = self.events.send(());
    }

    /// What the sync adapter does after `import_remote` landed new
    /// ops: the ws `project_changed` nudge now, the engine push and
    /// missing-blob fetch through [`Self::queue_remote_followup`] —
    /// coalesced so an op-import storm cannot convoy this lock with a
    /// full follow-up per frame. Runs on a session task under the
    /// dispatcher lock — never awaits, never panics.
    pub(crate) fn remote_imported(&mut self) {
        let _ = self.events.send(());
        self.queue_remote_followup();
    }

    /// A fetched blob's landing — engine push + client nudge, same as
    /// the import that queued it (through the same coalesced flush).
    pub(crate) fn remote_blob_landed(&mut self) {
        let _ = self.events.send(());
        self.queue_remote_followup();
    }

    /// Marks remote state dirty and ensures ONE spawned task runs
    /// [`Self::flush_remote_followup`] for everything accumulated.
    /// The expensive halves — `push_remote_change` compiles the whole
    /// project for the engine and `kick_blob_fetch` materializes it to
    /// scan hashes — stay out of the per-frame critical section: under
    /// a resync storm the dispatcher lock queue is hundreds deep, and a
    /// heavy body per waiter is what made `call()`s look deadlocked.
    /// The flag is set/cleared only under this lock, so no two flush
    /// tasks can overlap and none is lost while one runs.
    fn queue_remote_followup(&mut self) {
        if self.net.remote_dirty {
            return;
        }
        let spawnable = self.net.this.is_some() && tokio::runtime::Handle::try_current().is_ok();
        if !spawnable {
            // Bare Dispatcher (unit tests, no shared handle/runtime):
            // do the follow-up inline — the caller holds the lock.
            self.flush_remote_followup();
            return;
        }
        self.net.remote_dirty = true;
        let this = self.net.this.clone().expect("spawnable checked");
        tokio::spawn(async move {
            let Some(d) = this.upgrade() else {
                return;
            };
            let mut g = d.lock().await;
            let _h = net::d_hold(&d, "flush_followup");
            g.net.remote_dirty = false;
            g.flush_remote_followup();
        });
    }

    /// The deferred remote-change follow-up: the same engine push a
    /// changed command gets (remote ops never move the transport —
    /// they carry none) and a fetch for every audio blob the project
    /// references but the media dir lacks. Once per burst, never per
    /// frame.
    fn flush_remote_followup(&mut self) {
        // What the burst touched — diffed here (coalesced) against the
        // before-version NetDoc::import_remote captured per frame,
        // never in the per-frame import path. The join's initial sync
        // never reaches this: `join_sync_pending` keeps its frame from
        // arming a "before" at all (no whole-history diff, nothing
        // recorded).
        let mut recorded = 0;
        if let Some(since) = self.net.remote_since.take() {
            for edit in self.core.remote_edits(&since) {
                self.net.record_remote_edit(edit);
                recorded += 1;
            }
        }
        if recorded > 0 {
            // The peers-changed push so ws clients re-query list_peers
            // and pick up the fresh recent_edits rows.
            let _ = self.peer_events.send(());
        }
        let project = self.core.project();
        self.rack.block_foreign(&project);
        if let Err(e) = self.push_remote_change() {
            eprintln!(
                "warning: synced changes could not reach the engine: {}",
                e.message
            );
        }
        self.kick_blob_fetch();
    }

    /// `remote_imported`/`remote_blob_landed`'s engine half —
    /// `push_engine_inner`'s project-swap arm with no transport diff
    /// (remote ops never carry transport state). No-op without an
    /// attached engine.
    fn push_remote_change(&mut self) -> Result<(), CoreError> {
        self.push_engine_inner(true, true, None, None)
    }

    /// Every `project.audio` hash the media dir lacks — the fetch
    /// queue. Content-addressed: entries whose hash is not even hex
    /// (corrupt doc data — untrusted) skip quietly.
    fn missing_blob_hashes(&self) -> Vec<[u8; 32]> {
        let media = self.core.media_dir().to_path_buf();
        let project = self.core.project();
        // SoundFont instruments reference their font blob directly.
        let fonts = project.tracks.iter().filter_map(|t| match &t.kind {
            TrackKind::Instrument {
                instrument: Instrument::SoundFont { font, .. },
            } => Some(font),
            _ => None,
        });
        let mut hashes: Vec<[u8; 32]> = project
            .audio
            .values()
            .map(|f| &f.hash)
            .chain(fonts)
            .filter(|h| !media.join(h).is_file())
            .filter_map(|h| blake3::Hash::from_hex(h).ok().map(|h| *h.as_bytes()))
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes
    }

    /// Starts the missing-blob fetch when a session exists to fetch
    /// through — called after every remote import AND after a session
    /// attaches (the doc rescan covers imports that landed before the
    /// session existed, e.g. the join attach window). Spawned: fetch
    /// awaits, so it can never hold the dispatcher lock. Hashes an
    /// in-flight run already owns stay in `net.blob_inflight` and are
    /// skipped — two runs never loop on the same blob.
    pub(crate) fn kick_blob_fetch(&mut self) {
        let (Some(session), Some(this)) = (self.net.session(), self.net.this.clone()) else {
            return;
        };
        let hashes: Vec<[u8; 32]> = self
            .missing_blob_hashes()
            .into_iter()
            .filter(|h| self.net.blob_inflight.insert(*h))
            .collect();
        if hashes.is_empty() {
            return;
        }
        // Only a Weak goes to the task: the run retries for minutes,
        // and a strong Arc would keep a left/replaced session alive
        // the whole time.
        tokio::spawn(net::fetch_missing(Arc::downgrade(&session), this, hashes));
    }
}

/// A failed control send (full ring → renderer not draining) is
/// through the preview voice on captured frame 0 (the same one-shot
/// shape `preview_sample` uses — public fields, no envelope).
fn calibration_click() -> Preview {
    Preview {
        buffer: Arc::from(&[1.0f32][..]),
        gain: 1.0,
        pan_l: 1.0,
        pan_r: 1.0,
        rate: 1.0,
        start: 0,
        end: 1,
        attack: 0,
        decay: 0,
        sustain: 1.0,
        release: 0,
        cuts: true,
    }
}

/// A unique scratch WAV path for the running take — the system temp
/// dir, a file only this process owns (never a user source).
/// `land_recording` hashes a copy into the media dir, then the scratch
/// is deleted.
fn scratch_recording_path() -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "rdaw-rec-{}-{nanos}-{}.wav",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Cut a finished `record_bars` scratch WAV to exactly `frames`
/// frames — the capture harvest runs on the next dispatch, so a take
/// always over-captures a little and the tail must not add notes to
/// the landing. Decodes with the same `media::decode` the transcribe
/// uses and rewrites as a 32-bit float WAV (the recorder's own
/// format); a file already short enough is left alone.
fn trim_wav(path: &Path, frames: u64) -> Result<(), CoreError> {
    let (rate, channels, mut samples) = media::decode(path).map_err(|e| {
        CoreError::new(
            "io",
            format!("cannot read the recorded take \"{}\": {e}", path.display()),
        )
    })?;
    let keep = frames as usize * usize::from(channels).max(1);
    if samples.len() <= keep {
        return Ok(());
    }
    samples.truncate(keep);
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let write_err = |e: hound::Error| {
        CoreError::new(
            "io",
            format!("cannot trim the recorded take \"{}\": {e}", path.display()),
        )
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(write_err)?;
    for s in &samples {
        w.write_sample(*s).map_err(write_err)?;
    }
    w.finalize().map_err(write_err)
}

/// A clip's exclusive timeline end (`start + len`) — both clip kinds
/// carry the same pair.
fn clip_end(c: &Clip) -> u64 {
    match c {
        Clip::PatternClip { start, len, .. } | Clip::AudioClip { start, len, .. } => start + len,
    }
}

/// The one quantizer WAV exports use: clamp each sample to
/// [-1.0, 1.0], scale to the integer full scale (16-bit → ±32767,
/// 24-bit → ±8388607) and round to nearest — no dither. Interleaved
/// layout is preserved. `pub` so the export tests can run an
/// independent `render_offline` through the exact same quantization
/// and compare WAV bytes bit-for-bit.
pub fn quantize_pcm(samples: &[f32], bit_depth: u16) -> Vec<i32> {
    let scale = if bit_depth == 16 { 32767.0 } else { 8388607.0 };
    samples
        .iter()
        .map(|&s| (s.clamp(-1.0, 1.0) * scale).round() as i32)
        .collect()
}

/// Write interleaved stereo f32 `samples` to `path` as a 16/24-bit
/// integer PCM WAV at `rate` through [`quantize_pcm`]. Missing parent
/// directories are created; errors are `io` naming the file.
fn write_wav(path: &Path, samples: &[f32], rate: u32, bit_depth: u16) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            CoreError::new("io", format!("cannot create \"{}\": {e}", parent.display()))
        })?;
    }
    let io =
        |e: hound::Error| CoreError::new("io", format!("cannot write \"{}\": {e}", path.display()));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: bit_depth,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(io)?;
    match bit_depth {
        16 => {
            for s in quantize_pcm(samples, 16) {
                w.write_sample(s as i16).map_err(io)?;
            }
        }
        _ => {
            for s in quantize_pcm(samples, 24) {
                w.write_sample(s).map_err(io)?;
            }
        }
    }
    w.finalize().map_err(io)
}

/// Encode interleaved stereo f32 `samples` as a 16-bit PCM WAV in memory.
fn encode_wav16(samples: &[f32], rate: u32) -> Result<Vec<u8>, CoreError> {
    let io = |e: hound::Error| CoreError::new("io", format!("cannot encode WAV: {e}"));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = std::io::Cursor::new(Vec::with_capacity(samples.len() * 2 + 44));
    {
        let mut w = hound::WavWriter::new(&mut cursor, spec).map_err(io)?;
        for s in quantize_pcm(samples, 16) {
            w.write_sample(s as i16).map_err(io)?;
        }
        w.finalize().map_err(io)?;
    }
    Ok(cursor.into_inner())
}

/// Write interleaved stereo f32 `samples` to `path` as a CBR MP3 at
/// `rate`/`bitrate_kbps` through LAME (joint stereo, quality ~2 — the
/// frontend's "standard" setting). `bWriteVbrTag` stays on so LAME
/// emits a placeholder first frame while encoding; after the flush,
/// `lame_get_lametag_frame` renders the real Xing/Info tag — which
/// carries the encoder delay and end padding gapless decoders trim —
/// and it is written over that placeholder, so the decoded length
/// matches the rendered length to the sample. Errors are `io` naming
/// the file or the failed stage.
#[cfg(feature = "mp3")]
fn write_mp3(path: &Path, samples: &[f32], rate: u32, bitrate_kbps: u16) -> Result<(), CoreError> {
    use std::num::NonZeroU32;

    use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, Mode, Quality, VbrMode};

    let fail =
        |what: String| CoreError::new("io", format!("cannot write \"{}\": {what}", path.display()));
    let brate = match bitrate_kbps {
        128 => Bitrate::Kbps128,
        160 => Bitrate::Kbps160,
        192 => Bitrate::Kbps192,
        224 => Bitrate::Kbps224,
        256 => Bitrate::Kbps256,
        // `export_mix` validates the set before encoding; any other
        // value defaults to the 320 ceiling rather than erroring here.
        _ => Bitrate::Kbps320,
    };
    let mut builder =
        Builder::new().ok_or_else(|| fail("MP3 encoder allocation failed".to_string()))?;
    builder
        .set_num_channels(2)
        .and_then(|()| builder.set_sample_rate(rate))
        .and_then(|()| builder.set_output_sample_rate(NonZeroU32::new(rate)))
        .and_then(|()| builder.set_brate(brate))
        .and_then(|()| builder.set_vbr_mode(VbrMode::Off))
        .and_then(|()| builder.set_mode(Mode::JointStereo))
        .and_then(|()| builder.set_quality(Quality::NearBest))
        .and_then(|()| builder.set_to_write_vbr_tag(true))
        .map_err(|e| fail(format!("MP3 encoder setup failed: {e:?}")))?;
    let mut encoder = builder
        .build()
        .map_err(|e| fail(format!("MP3 encoder init failed: {e:?}")))?;

    let frames = samples.len() / 2;
    // Capacity sized for the whole input in one call, plus the flush
    // tail LAME can emit (~7200 bytes).
    let mut mp3 = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(frames) + 7200);
    encoder
        .encode_to_vec(InterleavedPcm(samples), &mut mp3)
        .map_err(|e| fail(format!("MP3 encode failed: {e:?}")))?;
    encoder
        .flush_to_vec::<FlushGap>(&mut mp3)
        .map_err(|e| fail(format!("MP3 flush failed: {e:?}")))?;

    // Overwrite the placeholder first frame with the real Xing/Info
    // tag — `lame_tag_size` is 0 when no tag was written, which makes
    // `lame_tag_encode_to_vec` answer None.
    let mut tag = Vec::with_capacity(encoder.lame_tag_size());
    let tag_len = encoder
        .lame_tag_encode_to_vec(&mut tag)
        .map(|n| n.get())
        .filter(|&n| n <= mp3.len())
        .ok_or_else(|| fail("MP3 Xing/Info tag is unavailable".to_string()))?;
    mp3[..tag_len].copy_from_slice(&tag);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            CoreError::new("io", format!("cannot create \"{}\": {e}", parent.display()))
        })?;
    }
    std::fs::write(path, &mp3)
        .map_err(|e| CoreError::new("io", format!("cannot write \"{}\": {e}", path.display())))
}

/// Without the `mp3` feature `export_target` rejects `.mp3` paths
/// before this is reached; the stub keeps the call site compiling.
#[cfg(not(feature = "mp3"))]
fn write_mp3(
    _path: &Path,
    _samples: &[f32],
    _rate: u32,
    _bitrate_kbps: u16,
) -> Result<(), CoreError> {
    Err(CoreError::new(
        "invalid_args",
        "this build has no MP3 encoder; export a .wav path instead".to_string(),
    ))
}

/// `export_mix`'s `peak_db` result: the rendered stereo peak in dBFS
/// at 0.1 precision, `null` for digital silence — the same convention
/// `analyze_features` reports (`DB_FLOOR` and non-finite → null).
fn peak_db_json(stereo: &[f32]) -> Value {
    let peak = rdaw_analysis::peak_db(stereo);
    if peak.is_finite() && peak > rdaw_analysis::DB_FLOOR {
        json!((f64::from(peak) * 10.0).round() / 10.0)
    } else {
        Value::Null
    }
}

/// `export_mix`'s default file name: the project name lowercased to
/// ASCII alnum runs joined by `-` ("Untitled" → "untitled",
/// "My Song!" → "my-song"); "mix" when nothing survives.
fn export_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut pending_dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(c);
            pending_dash = false;
        } else {
            pending_dash = true;
        }
    }
    if slug.is_empty() {
        "mix".to_string()
    } else {
        slug
    }
}

/// A failed control send (full ring → renderer not draining) is
/// retryable, never a panic: the command already committed on the core,
/// so the message just tells the caller to run the same call again.
pub(crate) fn engine_busy(e: ControlSendError) -> CoreError {
    CoreError::new(
        "engine_busy",
        format!("the audio engine did not take the update: {e}. Retry the same call"),
    )
}

/// Append `msg` to a reply's `warning` field (`"; "`-joined), creating
/// it when absent — several non-fatal problems can land on one reply
/// (a reopened input that failed AND a settings file that did not
/// write), and none may overwrite another.
fn warn(value: &mut Value, msg: &str) {
    let joined = match value["warning"].as_str() {
        Some(prev) if !prev.is_empty() => format!("{prev}; {msg}"),
        _ => msg.to_string(),
    };
    value["warning"] = json!(joined);
}

/// Builds the `Core` for `--project <dir>`: opens `<dir>/project.loro` when
/// it exists, otherwise returns a fresh project. Nothing is created on disk
/// here — the dir is only used as `save_project {}`'s fallback target until
/// the first save.
/// Decode an [`rdaw_core::AudioRegion`] to mono `f32` samples at the file's
/// native sample rate, slicing to `region.file_range` when set.
fn decode_audio_region_mono(region: &rdaw_core::AudioRegion) -> Result<(u32, Vec<f32>), CoreError> {
    let (rate, channels, interleaved) = rdaw_core::media::decode(&region.path).map_err(|e| {
        CoreError::new(
            "io_error",
            format!(
                "could not decode \"{}\" ({}): {e}",
                region.name, region.audio_id
            ),
        )
    })?;
    let ch = usize::from(channels.max(1));
    let frames = interleaved.len() / ch;
    let mut mono = Vec::with_capacity(frames);
    let inv_ch = 1.0 / ch as f32;
    for f in 0..frames {
        let mut s = 0.0f32;
        for c in 0..ch {
            s += interleaved[f * ch + c];
        }
        mono.push(s * inv_ch);
    }
    if let Some((start_sec, end_sec)) = region.file_range {
        let lo = ((start_sec * f64::from(rate)).floor().max(0.0) as usize).min(mono.len());
        let hi = ((end_sec * f64::from(rate)).ceil().max(lo as f64) as usize).min(mono.len());
        mono = mono[lo..hi].to_vec();
    }
    Ok((rate, mono))
}

/// Write mono `f32` samples to a unique temporary 32-bit float WAV file.
fn write_temp_mono_wav(
    samples: &[f32],
    rate: u32,
    file_name: &str,
) -> Result<std::path::PathBuf, CoreError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = std::env::temp_dir().join(format!("rdaw-resynth-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .map_err(|e| CoreError::new("io_error", format!("create temp dir failed: {e}")))?;
    let path = dir.join(safe_name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&path, spec)
        .map_err(|e| CoreError::new("io_error", format!("write temp wav failed: {e}")))?;
    for &s in samples {
        let v = if s.is_finite() { s } else { 0.0 };
        w.write_sample(v)
            .map_err(|e| CoreError::new("io_error", format!("write wav sample failed: {e}")))?;
    }
    w.finalize()
        .map_err(|e| CoreError::new("io_error", format!("finalize wav failed: {e}")))?;
    Ok(path)
}

pub fn project_core(dir: &Path) -> Result<Core, CoreError> {
    let mut core = Core::new();
    if dir.join("project.loro").is_file() {
        core.dispatch(
            Command::OpenProject {
                path: dir.to_string_lossy().into_owned(),
            },
            // open_project writes no ops; the origin is unused.
            Origin::User("cli".to_string()),
        )?;
    }
    Ok(core)
}

/// Poll `get_transport` every ~10 ms until `ok` accepts the readout,
/// panicking with `what` and the last readout once `timeout` passes.
/// The engine's published readout lags control-ring commands by a few
/// audio blocks, so tests deadline-poll instead of sleeping a fixed
/// time (flaky under load).
#[cfg(test)]
pub(crate) fn wait_transport(
    d: &mut Dispatcher,
    what: &str,
    timeout: Duration,
    ok: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + timeout;
    let mut last = d.call("get_transport", json!({})).unwrap().value;
    while !ok(&last) {
        assert!(Instant::now() < deadline, "{what}: last transport {last:?}");
        thread::sleep(Duration::from_millis(10));
        last = d.call("get_transport", json!({})).unwrap().value;
    }
    last
}

/// `transcribe_audio`'s tempo check: a warning when the source tempo
/// is more than 3% off the project's, half/double time counting as a
/// match (beat trackers often land an octave off).
fn tempo_warning(source_bpm: f64, project_bpm: f64) -> Option<String> {
    let r = source_bpm / project_bpm.max(1.0);
    let off = [0.5, 1.0, 2.0]
        .iter()
        .map(|m| (r / m - 1.0).abs())
        .fold(f64::MAX, f64::min);
    (off > 0.03).then(|| {
        format!(
            "the source plays at about {source_bpm} BPM but the project is at {project_bpm} BPM, so these notes sit on the wrong grid and drift from the recording. If the recording is the reference, call set_tempo {{\"bpm\":{source_bpm}}} and transcribe again (clip lengths are in ticks, so re-check the audio clip still covers the passage)"
        )
    })
}

/// Gesture values are f32 and widen to f64 on the way to JSON, so a gate
/// of 0.8 reads 0.800000011920929. Print such numbers as the f32 they are.
fn tidy_f32_noise(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            let s = f as f32;
            if f64::from(s) == f {
                if let Some(t) = s
                    .to_string()
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                {
                    *n = t;
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(tidy_f32_noise),
        Value::Object(o) => o.values_mut().for_each(tidy_f32_noise),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn f32_noise_is_tidied_and_real_f64s_kept() {
        let mut v = serde_json::json!({
            "gate": f64::from(0.8_f32),
            "curve": [[0.0, f64::from(0.3_f32)]],
            "bpm": 107.123_456_789,
            "n": 3,
        });
        super::tidy_f32_noise(&mut v);
        assert_eq!(
            v.to_string(),
            r#"{"bpm":107.123456789,"curve":[[0.0,0.3]],"gate":0.8,"n":3}"#
        );
    }

    #[test]
    fn tempo_warning_flags_a_real_mismatch_only() {
        assert!(super::tempo_warning(107.5, 90.0).is_some());
        assert!(super::tempo_warning(91.0, 90.0).is_none());
        assert!(super::tempo_warning(180.0, 90.0).is_none());
        assert!(super::tempo_warning(46.0, 90.0).is_none());
    }

    use rdaw_engine::LoopbackLine;
    use serde_json::json;

    use super::*;

    fn dispatcher() -> Dispatcher {
        Dispatcher::new(Core::new(), None, OriginKind::Agent)
    }

    #[test]
    fn tool_list_matches_every_variant() {
        let tools = tool_list();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "set_tempo",
                "set_key",
                "rename_project",
                "undo",
                "redo",
                "begin_tx",
                "end_tx",
                "new_project",
                "save_project",
                "open_project",
                "list_history",
                "preview_moment",
                "restore_moment",
                "create_branch",
                "switch_branch",
                "list_branches",
                "merge_branch",
                "resolve_conflict",
                "add_track",
                "remove_track",
                "rename_track",
                "set_track_color",
                "set_track_role",
                "move_track",
                "set_track_mute",
                "set_track_solo",
                "set_track_arm",
                "set_track_monitor",
                "create_pattern",
                "add_notes",
                "remove_notes",
                "update_notes",
                "set_performance",
                "set_swing",
                "set_pattern_length",
                "set_row_length",
                "toggle_step",
                "add_pattern_clip",
                "add_audio_clip",
                "move_clips",
                "trim_clip",
                "split_clip",
                "duplicate_clips",
                "duplicate_range",
                "delete_clips",
                "set_clip_muted",
                "set_clip_gain",
                "set_clip_fades",
                "normalize_clips",
                "strip_silence",
                "delete_range",
                "make_slot_unique",
                "add_alternative",
                "set_active_alternative",
                "dice",
                "set_keeper",
                "clean_stack",
                "remove_alternative",
                "set_active_take",
                "add_section",
                "update_section",
                "remove_section",
                "set_energy_points",
                "fill_from_curve",
                "add_pad",
                "update_pad",
                "remove_pad",
                "set_instrument",
                "set_soundfont",
                "set_instrument_param",
                "set_slice_markers",
                "auto_slice",
                "slicer_to_kit",
                "set_track_volume",
                "set_track_pan",
                "set_send",
                "add_return",
                "remove_return",
                "add_effect",
                "remove_effect",
                "move_effect",
                "set_effect_bypass",
                "set_effect_param",
                "set_pandora_code",
                "save_pandora_program",
                "load_pandora_program",
                "delete_pandora_program",
                "add_plugin_effect",
                "set_plugin_instrument",
                "set_plugin_param",
                "open_plugin",
                "allow_plugin",
                "scan_plugins",
                "set_compressor_sidechain",
                "add_automation_lane",
                "set_automation_points",
                "remove_automation_lane",
                "play",
                "stop",
                "start_recording",
                "stop_recording",
                "set_playhead",
                "set_loop",
                "set_metronome",
                "set_audio_device",
                "set_input_device",
                "set_audio_config",
                "set_latency_offset",
                "run_latency_calibration",
                "set_display_name",
                "set_mcp_server",
                "export_mix",
                "import_audio",
                "replace_audio",
                "add_library_folder",
                "remove_library_folder",
                "add_taste_note",
                "edit_taste_note",
                "remove_taste_note",
                "set_active_taste",
                "export_taste",
                "import_taste",
                "download_model",
                "split_stems",
                "resynthesize_note",
                "resynth_instrument",
                "sculpt_resynth",
                "set_resynth_morph_target",
                "match_synth",
                "cancel_job",
                "hum_to_notes",
                "transcribe_audio",
                "beatbox_to_pattern",
                "preview_sample",
                "audition_note",
                "preview_param",
                "add_chat_message",
                "clear_chat",
                "show",
                "select",
                "create_invite",
                "revoke_invites",
                "join",
                "leave",
                "follow_peer",
                "get_context",
                "get_track",
                "get_pattern",
                "get_slot",
                "get_transport",
                "get_meters",
                "list_audio_devices",
                "list_library_folders",
                "list_library_dir",
                "read_midi_file",
                "list_soundfont_presets",
                "get_taste",
                "search_samples",
                "scale_notes",
                "chord_notes",
                "undo_history",
                "get_chat",
                "list_instruments_and_presets",
                "list_param_descriptors",
                "list_effect_kinds",
                "compile_pandora",
                "get_pandora_status",
                "list_pandora_programs",
                "list_plugins",
                "get_plugin",
                "audio_peaks",
                "analyze_audio",
                "render_and_analyze",
                "hear",
                "listen",
                "view_spectrogram",
                "ml_status",
                "job_status",
                "list_peers",
                "get_mcp_server",
                "describe_tool",
            ]
        );
        assert_eq!(tools[0].kind, ToolKind::Command);
        assert_eq!(tools.last().unwrap().kind, ToolKind::Query);
        assert!(tools.iter().all(|t| t.example.contains("\"args\"")));
    }

    #[test]
    fn call_dispatches_and_reports_changes() {
        let mut d = dispatcher();
        let ok = d.call("set_tempo", json!({"bpm": 150})).unwrap();
        assert!(ok.changed);
        let ctx = d.call("get_context", json!({})).unwrap();
        assert!(!ctx.changed);
        assert_eq!(ctx.value["project"]["tempo_bpm"], json!(150.0));
        let undo = d.call("undo", json!({})).unwrap();
        assert_eq!(undo.value["undone"], json!(true));
        let ctx = d.call("get_context", json!({})).unwrap();
        assert_eq!(
            ctx.value["project"]["tempo_bpm"],
            json!(rdaw_core::DEFAULT_TEMPO)
        );
    }

    #[test]
    fn errors_teach_the_fix() {
        let mut d = dispatcher();
        let e = d.call("bogus_tool", json!({})).unwrap_err();
        assert_eq!(e.code, "unknown_tool");
        assert!(e.message.contains("set_tempo"), "{}", e.message);

        let e = d.call("set_tempo", json!({})).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("set_tempo"), "{}", e.message);
        assert!(e.message.contains("bpm"), "{}", e.message);
        assert!(e.message.contains("Example:"), "{}", e.message);

        let e = d.call_tagged("cmd", "get_context", json!({})).unwrap_err();
        assert_eq!(e.code, "bad_tag");
        assert!(e.message.contains("\"query\""), "{}", e.message);
    }

    #[test]
    fn project_dir_opens_saved_snapshot() {
        let dir = tempfile::TempDir::new().unwrap();
        // Fresh core + fallback: save_project {} writes into <dir>.
        let mut d = Dispatcher::new(
            project_core(dir.path()).unwrap(),
            Some(dir.path().to_path_buf()),
            OriginKind::Agent,
        );
        d.call("set_tempo", json!({"bpm": 150})).unwrap();
        assert!(!dir.path().join("project.loro").exists());
        d.call("save_project", json!({})).unwrap();
        assert!(dir.path().join("project.loro").exists());

        // Second run: --project reopens it.
        let mut d2 = Dispatcher::new(
            project_core(dir.path()).unwrap(),
            Some(dir.path().to_path_buf()),
            OriginKind::Agent,
        );
        let ctx = d2.call("get_context", json!({})).unwrap();
        assert_eq!(ctx.value["project"]["tempo_bpm"], json!(150.0));
    }

    fn assert_send<T: Send>() {}

    #[test]
    fn dispatcher_is_send() {
        // src-tauri keeps the Dispatcher in a Mutex shared across threads.
        assert_send::<Dispatcher>();
    }

    /// A dispatcher wired to an engine channel with no output: the
    /// renderer is drained by hand so the controls land on the engine,
    /// then `get_transport` reads back what the engine publishes.
    #[test]
    fn engine_follows_transport_commands() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];

        // play → the engine is playing once it drains the ring, and the
        // playhead moves off 0.
        d.call("play", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(true));
        assert!(
            t.value["playhead_ticks"].as_u64().unwrap() > 0,
            "playhead advanced: {t:?}"
        );

        // set_playhead → the engine re-seeks to the given tick. It is
        // still playing, so the same rendered block carries it a few
        // ticks past 960.
        d.call("set_playhead", json!({"ticks": 960})).unwrap();
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        let playhead = t.value["playhead_ticks"].as_u64().unwrap();
        assert!(playhead >= 960, "engine re-seeked to 960: {t:?}");

        // stop → the engine stops publishing a moving playhead.
        d.call("stop", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(false));
    }

    #[test]
    fn preview_param_is_doc_free_and_reaches_the_engine_ring() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];
        let track = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .expect("track_id")
            .to_string();
        renderer.render(&mut buf, 2);

        let before = d.call("get_context", json!({})).unwrap().value;
        let ok = d
            .call(
                "preview_param",
                json!({
                    "target": {"kind": "track_volume", "track": track},
                    "value": -12.0
                }),
            )
            .unwrap();
        assert!(!ok.changed, "preview is runtime-only: {ok:?}");
        renderer.render(&mut buf, 2);
        let after = d.call("get_context", json!({})).unwrap().value;
        assert_eq!(before, after, "preview wrote the document");
    }

    #[test]
    fn stop_returns_playhead_to_play_start() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];

        // play → stop → play repeats the same passage: stop rewinds the
        // engine to where play began, not where it happened to stop.
        for _ in 0..2 {
            d.call("set_playhead", json!({"ticks": 3840})).unwrap();
            renderer.render(&mut buf, 2);
            d.call("play", json!({})).unwrap();
            for _ in 0..8 {
                renderer.render(&mut buf, 2);
            }
            let t = d.call("get_transport", json!({})).unwrap();
            assert!(t.value["playhead_ticks"].as_u64().unwrap() > 3840, "{t:?}");
            d.call("stop", json!({})).unwrap();
            renderer.render(&mut buf, 2);
            let t = d.call("get_transport", json!({})).unwrap();
            assert_eq!(t.value["playing"], json!(false), "{t:?}");
            assert_eq!(t.value["playhead_ticks"], json!(3840), "{t:?}");
        }
    }

    #[test]
    fn new_project_stops_engine() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];

        d.call("play", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(true));

        // new_project resets the core's transport; the diff must stop
        // the engine and re-seek it to 0.
        d.call("new_project", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(false));
        assert_eq!(t.value["playhead_ticks"], json!(0));
    }

    /// A minimal mono i16 PCM WAV (no hound in this crate's deps):
    /// 44-byte RIFF header + samples.
    fn write_wav16(path: &Path, sample_rate: u32, samples: &[i16]) {
        let data_len = (samples.len() * 2) as u32;
        let mut b = Vec::with_capacity(44 + data_len as usize);
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&sample_rate.to_le_bytes());
        b.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
        b.extend_from_slice(&2u16.to_le_bytes()); // block align
        b.extend_from_slice(&16u16.to_le_bytes()); // bits
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    /// C-105: `import_audio` + `add_audio_clip` through the Dispatcher
    /// must decode the file into the engine's project — the compiled
    /// `EngineProject` renders the clip through the channel's real
    /// `AudioRenderer`.
    #[test]
    fn audio_clip_reaches_engine_render() {
        let dir = tempfile::TempDir::new().unwrap();
        let wav = dir.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 4_800]); // constant 0.5
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);

        let audio_id = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let track_id = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call(
            "add_audio_clip",
            json!({"track": track_id, "audio": audio_id, "start": 0}),
        )
        .unwrap();
        // The dispatch decoded the file into the engine cache.
        assert!(d.cached_audio_buffers() > 0);

        d.call("play", json!({})).unwrap();
        let mut buf = vec![0.0f32; 2 * 2_048];
        renderer.render(&mut buf, 2);
        assert!(
            buf.iter().any(|s| s.abs() > 0.4),
            "the audio clip sounds through the engine: {:?}",
            &buf[..16]
        );
    }

    /// C-121: the decode cache is bounded by the project — after
    /// `new_project` swaps in a project with no audio files, the
    /// imported clip's buffer (and any decode-failure record) leaves
    /// `audio_buffers`; a voice still holding it retires its `Arc`
    /// through the engine's return ring, so the free lands on this
    /// thread.
    #[test]
    fn audio_cache_evicts_unused_buffers_on_new_project() {
        let dir = tempfile::TempDir::new().unwrap();
        let wav = dir.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 4_800]);
        let (handle, _renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);

        let audio_id = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let track_id = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call(
            "add_audio_clip",
            json!({"track": track_id, "audio": audio_id, "start": 0}),
        )
        .unwrap();
        assert!(d.cached_audio_buffers() > 0);

        // The default project carries no audio files: after the swap
        // every decoded buffer — including the imported clip's — is
        // evicted.
        d.call("new_project", json!({})).unwrap();
        assert_eq!(d.cached_audio_buffers(), 0);
    }

    /// Regression: `handle.is_playing()` lags a drain behind, so a
    /// play→stop pair sent before the renderer drains once must not lose
    /// the stop. `playing` follows the intent the dispatcher sent, so
    /// `get_transport` right after `play` already reports it.
    #[test]
    fn play_then_stop_without_drain_stops_engine() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];

        // No render yet: get_transport reports the sent intent.
        d.call("play", json!({})).unwrap();
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(true), "{t:?}");

        // Stop before any drain: the stop must still reach the engine.
        d.call("stop", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        renderer.render(&mut buf, 2);
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(false));
        // The engine really stopped: the published playhead never moved.
        assert_eq!(t.value["playhead_ticks"], json!(0), "{t:?}");
    }

    /// C-189: `get_meters` on a fresh project (one seeded track, the
    /// "Reverb" + "Delay" returns, master — no engine attached) lists
    /// every strip in mixer order, all at the −96 dBFS floor.
    #[test]
    fn get_meters_lists_all_strips_at_floor_when_stopped() {
        let mut d = dispatcher();
        let project = d.core.project();
        let m = d.call("get_meters", json!({})).unwrap().value;
        assert_eq!(m["floor_db"], json!(-96.0));
        let strips = m["strips"].as_array().expect("strips array");
        let expected = [
            (project.tracks[0].id.as_str(), "track"),
            (project.returns[0].id.as_str(), "return"),
            (project.returns[1].id.as_str(), "return"),
            ("master", "master"),
        ];
        assert_eq!(strips.len(), expected.len(), "{m:?}");
        for (s, (id, kind)) in strips.iter().zip(expected) {
            assert_eq!(s["id"], json!(id), "{s:?}");
            assert_eq!(s["kind"], json!(kind), "{s:?}");
            assert_eq!(s["peak_db"], json!([-96.0, -96.0]), "{s:?}");
        }
    }

    /// C-189: with an engine attached and a sounding kick pattern,
    /// `get_meters` pulls the audio thread's real peaks — the track's
    /// strip and the master move, unsent returns stay at the floor.
    #[test]
    fn get_meters_track_and_master_move_while_playing() {
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        let track = d.core.project().tracks[0].id.clone();
        let pattern = d.core.project().patterns.keys().next().unwrap().clone();
        d.call(
            "add_notes",
            json!({"pattern": pattern, "notes": [{"key": 36, "start": 0, "len": 240}]}),
        )
        .unwrap();
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        d.attach_engine(handle, 48_000);

        d.call("play", json!({})).unwrap();
        // A block covering frame 0 — the kick sounds through the real
        // strip graph and the tap accumulates its peak.
        let mut buf = vec![0.0f32; 512 * 2];
        renderer.render(&mut buf, 2);

        let m = d.call("get_meters", json!({})).unwrap().value;
        let strips = m["strips"].as_array().expect("strips array");
        let peak = |i: usize| strips[i]["peak_db"].as_array().unwrap();
        assert_eq!(strips[0]["id"], json!(track));
        assert!(
            peak(0)[0].as_f64().unwrap() > -40.0 && peak(0)[1].as_f64().unwrap() > -40.0,
            "kick track should peak above -40 dBFS: {m:?}"
        );
        for s in &strips[1..3] {
            assert_eq!(s["kind"], json!("return"));
            assert_eq!(s["peak_db"], json!([-96.0, -96.0]), "{s:?}");
        }
        assert_eq!(strips[3]["id"], json!("master"));
        assert!(
            peak(3)[0].as_f64().unwrap() > -40.0 && peak(3)[1].as_f64().unwrap() > -40.0,
            "master should peak above -40 dBFS: {m:?}"
        );
    }

    /// C-189 fix-up: the tap is peak-since-last-read, so peaks nobody
    /// polled while a previous playback ran must never surface as the
    /// next playback's first `get_meters` — the play path drains the
    /// tap before the play control is sent. Regression for the mixer
    /// spec flake "reverb send moves the Reverb return meter".
    #[test]
    fn get_meters_drops_stale_peaks_on_play() {
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        // A kick on the seeded track + a 0 dB send into the Reverb
        // return — the return's bus meters while playing.
        let pattern = d.core.project().patterns.keys().next().unwrap().clone();
        d.call(
            "add_notes",
            json!({"pattern": pattern, "notes": [{"key": 36, "start": 0, "len": 240}]}),
        )
        .unwrap();
        let track = d.core.project().tracks[0].id.clone();
        let reverb = d.core.project().returns[0].id.clone();
        d.call(
            "set_send",
            json!({"track": track, "return_id": reverb, "level_db": 0.0}),
        )
        .unwrap();

        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512 * 2];
        d.call("play", json!({})).unwrap();
        renderer.render(&mut buf, 2);
        // The send really moved the Reverb return — but nobody polled
        // get_meters, so its peak stays parked in the tap.
        d.call("stop", json!({})).unwrap();
        d.call("new_project", json!({})).unwrap();
        d.call("play", json!({})).unwrap();
        renderer.render(&mut buf, 2);

        // First read of the new playback: the fresh project's silent
        // strips — its send-less Reverb return included — must read
        // the floor, not the parked peak.
        let m = d.call("get_meters", json!({})).unwrap().value;
        let strips = m["strips"].as_array().expect("strips array");
        assert_eq!(strips.len(), 4, "{m:?}");
        // The fresh project minted new return ids — same slot, new id.
        assert_eq!(strips[1]["id"], json!(d.core.project().returns[0].id));
        assert_eq!(strips[1]["kind"], json!("return"));
        for s in strips {
            assert_eq!(s["peak_db"], json!([-96.0, -96.0]), "{s:?}");
        }
    }

    /// C-126: `set_active_alternative` with `quantize:"bar"` on a
    /// playing engine takes the quantized path — the renderer carries
    /// a pending swap aimed at the next bar's frame — while
    /// `quantize:"now"` takes the plain immediate swap.
    #[test]
    fn alternative_switch_quantizes_while_playing() {
        let (handle, mut renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        // 120 BPM: one bar is exactly 96 000 frames.
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let mut buf = vec![0.0f32; 512];

        let track = d
            .call("add_track", json!({"kind": "instrument"}))
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let r = d.call("create_pattern", json!({"track": track})).unwrap();
        let slot = r.value["slot_id"].as_str().unwrap().to_string();
        d.call("add_alternative", json!({"slot": slot, "from": "empty"}))
            .unwrap();

        d.call("play", json!({})).unwrap();
        renderer.render(&mut buf, 2);

        // "now": the plain swap — never leaves a pending frame.
        d.call(
            "set_active_alternative",
            json!({"slot": slot, "index": 1, "quantize": "now"}),
        )
        .unwrap();
        renderer.render(&mut buf, 2);
        assert_eq!(
            renderer.pending_switch_frame(),
            None,
            "\"now\" swaps immediately, nothing queued"
        );

        // "bar": the swap queues for the next bar (the playhead sits
        // inside bar 1, so the boundary is the 96 000th frame) and the
        // pending swap clears once the playhead crosses it.
        d.call(
            "set_active_alternative",
            json!({"slot": slot, "index": 0, "quantize": "bar"}),
        )
        .unwrap();
        renderer.render(&mut buf, 2);
        assert_eq!(
            renderer.pending_switch_frame(),
            Some(96_000),
            "\"bar\" queues the swap on the next bar's frame"
        );
        for _ in 0..500 {
            if renderer.pending_switch_frame().is_none() {
                break;
            }
            renderer.render(&mut buf, 2);
        }
        assert_eq!(
            renderer.pending_switch_frame(),
            None,
            "the pending swap landed when the playhead crossed the bar"
        );
    }

    /// C-154: drive the renderer like an output backend until told to
    /// stop — `stop_recording` blocks on the audio thread's ack, so the
    /// tests that call it need a live render thread. Returns the quit
    /// flag and the thread (join hands the renderer back).
    fn spawn_renderer(
        mut renderer: AudioRenderer,
    ) -> (
        Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<AudioRenderer>,
    ) {
        let quit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&quit);
        let join = std::thread::spawn(move || {
            let mut buf = vec![0.0f32; 512];
            while !flag.load(Ordering::Relaxed) {
                renderer.render(&mut buf, 2);
            }
            renderer
        });
        (quit, join)
    }

    /// Poll `get_transport` until the engine's published playhead
    /// passes `tick` (bounded — a stalled engine fails, never hangs).
    fn wait_playhead(d: &mut Dispatcher, tick: u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let t = d.call("get_transport", json!({})).unwrap();
            if t.value["playhead_ticks"].as_u64().unwrap_or(0) >= tick {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "playhead never reached {tick}: {t:?}"
            );
            std::thread::yield_now();
        }
    }

    /// First frame where either stereo channel exceeds `threshold`.
    fn onset_frame(stereo: &[f32], threshold: f32) -> Option<usize> {
        stereo
            .chunks_exact(2)
            .position(|c| c[0].abs() > threshold || c[1].abs() > threshold)
    }

    /// The `AudioClip` fields of `track`'s clip `index` —
    /// `(start, len, take count, active take)` (panics on a wrong
    /// shape — the tests only ever land audio clips).
    fn audio_clip(project: &Project, track: &str, index: usize) -> (u64, u64, usize, usize) {
        let tr = project
            .tracks
            .iter()
            .find(|t| t.id == track)
            .expect("track exists");
        match &tr.clips[index] {
            Clip::AudioClip {
                start,
                len,
                takes,
                active,
                ..
            } => (*start, *len, takes.len(), *active),
            other => panic!("expected an audio clip, got {other:?}"),
        }
    }

    /// An armed audio track plus a fake input (silence with a
    /// full-scale impulse at frame `impulse`) on a dispatcher with a
    /// live engine at 120 BPM — the shared recording-test setup.
    fn armed_track_with_fake_input(d: &mut Dispatcher, impulse: usize) -> String {
        let track = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call("set_track_arm", json!({"track": track, "arm": true}))
            .unwrap();
        // 32 MB of zeros — a free-running render thread cannot reach
        // the end inside a test.
        let mut input = vec![0.0f32; 8_000_000];
        input[impulse] = 1.0;
        d.set_input(InputSource::Buffer(Arc::from(input.as_slice())))
            .unwrap();
        track
    }

    /// C-154 end to end: a fake-input recording lands at the
    /// engine-stamped tick — 120 BPM, playhead at bar 2 (frame
    /// 96 000), impulse at input frame 4 800 → the clip starts at tick
    /// 3 840 and the impulse renders at frame 100 800.
    #[test]
    fn fake_input_recording_lands_at_right_tick() {
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);

        let track = armed_track_with_fake_input(&mut d, 4_800);
        d.call("set_playhead", json!({"ticks": 3840})).unwrap();

        d.call("start_recording", json!({})).unwrap();
        // ≥ 9 600 frames rendered (9 600 / 25 = 384 ticks at 120 BPM).
        wait_playhead(&mut d, 3840 + 384);
        let ok = d.call("stop_recording", json!({})).unwrap();
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        assert_eq!(ok.value["dropped_frames"], json!(0), "{:?}", ok.value);
        let landed = ok.value["landed"].as_array().unwrap();
        assert_eq!(landed.len(), 1, "{:?}", ok.value);
        assert_eq!(landed[0]["track"], json!(track));
        assert_eq!(landed[0]["take"], json!(0));

        // The clip landed exactly at the engine-stamped tick: bar 2.
        let (start, _, takes, active) = audio_clip(&d.core.project(), &track, 0);
        assert_eq!(start, 3_840, "clip starts where recording began");
        assert_eq!((takes, active), (1, 0));

        // Render the project: file frame 4 800 sounds at
        // 96 000 + 4 800 — frame-exact.
        let ep = d.compile_for_engine(48_000);
        let out = rdaw_engine::render_offline(&ep, 48_000, 110_000, 512);
        let onset = onset_frame(&out, 0.5).expect("the impulse sounds");
        assert!(
            (onset as i64 - 100_800).abs() <= 1,
            "impulse onset at {onset}, expected 100 800 ±1"
        );
    }

    /// C-334: an output reopen (`set_audio_config` here) swaps in a
    /// fresh engine channel — the installed recording input must be
    /// re-installed on it, or every later take records silence.
    #[test]
    fn set_audio_config_keeps_the_recording_input() {
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        // Live engine on the silent output at the default 48 kHz.
        d.start_output(|renderer| Output::Null(NullOutput::start(renderer, audio::NULL_BLOCK)));
        let track = armed_track_with_fake_input(&mut d, 4_800);

        // The reopen swaps the engine channel: without the re-install
        // the fake input is gone and the capture below is silence.
        let ok = d
            .call("set_audio_config", json!({"buffer_size": 512}))
            .unwrap();
        assert_eq!(ok.value["buffer_size"], json!(512));

        d.call("start_recording", json!({})).unwrap();
        // ≥ 4 800 frames must render for the impulse to be captured
        // (4 800 / 25 = 192 ticks at 120 BPM).
        wait_playhead(&mut d, 384);
        let ok = d.call("stop_recording", json!({})).unwrap();
        assert_eq!(ok.value["dropped_frames"], json!(0), "{ok:?}");
        let landed = ok.value["landed"].as_array().unwrap();
        assert_eq!(landed.len(), 1, "{ok:?}");
        assert_eq!(landed[0]["track"], json!(track));

        // The take plays back through the project: the impulse must be
        // audible — silence means the input died with the old engine.
        let ep = d.compile_for_engine(48_000);
        let out = rdaw_engine::render_offline(&ep, 48_000, 20_000, 512);
        assert!(
            onset_frame(&out, 0.5).is_some(),
            "the recorded take is silent — the input did not survive the output reopen"
        );
    }

    /// C-154: starting a take while already playing lands at the
    /// ENGINE-stamped tick — the core's `start_tick` is the last
    /// published playhead (stale by up to a block), the clip must
    /// start at or after it and the impulse still aligns frame-exact.
    #[test]
    fn recording_while_playing_stamps_engine_tick() {
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);

        let track = armed_track_with_fake_input(&mut d, 4_800);

        d.call("play", json!({})).unwrap();
        // Let some blocks render so the playhead is genuinely moving.
        wait_playhead(&mut d, 1);
        let ok = d.call("start_recording", json!({})).unwrap();
        let core_start = ok.value["start_tick"].as_u64().unwrap();
        // Capture starts at the engine stamp (≥ core_start, up to a
        // drain delay later) — measure the ≥ 9 600-frame window from
        // the playhead NOW, not from the stale core tick.
        let now = d.call("get_transport", json!({})).unwrap().value["playhead_ticks"]
            .as_u64()
            .unwrap_or(core_start);
        wait_playhead(&mut d, now + 768);
        let ok = d.call("stop_recording", json!({})).unwrap();
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        assert_eq!(ok.value["dropped_frames"], json!(0), "{:?}", ok.value);
        let (clip_start, clip_len, takes, active) = audio_clip(&d.core.project(), &track, 0);
        assert!(
            clip_len > 4_800 / 25,
            "the take must run past input frame 4 800 ({clip_len} ticks)"
        );
        assert_eq!((takes, active), (1, 0));
        assert!(
            clip_start >= core_start,
            "engine-stamped {clip_start} cannot precede the published tick {core_start}"
        );

        // The stamp is the real start: the impulse lands exactly
        // `clip_start`'s frame + 4 800.
        let ep = d.compile_for_engine(48_000);
        let expect = ep.tick_to_frame(clip_start) + 4_800;
        let out = rdaw_engine::render_offline(&ep, 48_000, expect as usize + 10_000, 512);
        let onset = onset_frame(&out, 0.5).expect("the impulse sounds");
        assert!(
            (onset as i64 - expect as i64).abs() <= 1,
            "impulse onset at {onset}, expected {expect} ±1 (clip start {clip_start})"
        );
    }

    /// C-154: recording twice over the same range stacks a second take
    /// on the covering clip — one clip, two takes, the new one active.
    #[test]
    fn record_twice_gives_two_takes() {
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);

        let track = armed_track_with_fake_input(&mut d, 4_800);
        d.call("set_playhead", json!({"ticks": 3840})).unwrap();

        d.call("start_recording", json!({})).unwrap();
        wait_playhead(&mut d, 3840 + 384);
        let ok = d.call("stop_recording", json!({})).unwrap();
        let clip_id = ok.value["landed"][0]["clip"].as_str().unwrap().to_string();

        // Record the same range again — stop + seek back first so the
        // stamp lands on 3 840 exactly (a rolling playhead would stamp
        // a hair late, and a take only stacks when the recording
        // covers the clip's start).
        d.call("stop", json!({})).unwrap();
        d.call("set_playhead", json!({"ticks": 3840})).unwrap();
        // C-257: until the seek drains, the published playhead still
        // reads the first take's end (≥ 4 224), so the wait below would
        // return at once under load and stop an empty, unstamped take.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while d.call("get_transport", json!({})).unwrap().value["playhead_ticks"]
            .as_u64()
            .unwrap_or(u64::MAX)
            >= 3840 + 384
        {
            assert!(std::time::Instant::now() < deadline, "seek never drained");
            std::thread::yield_now();
        }
        d.call("start_recording", json!({})).unwrap();
        wait_playhead(&mut d, 3840 + 384);
        let ok = d.call("stop_recording", json!({})).unwrap();
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        assert_eq!(ok.value["dropped_frames"], json!(0), "{:?}", ok.value);
        assert_eq!(ok.value["landed"][0]["clip"], json!(clip_id));
        assert_eq!(ok.value["landed"][0]["take"], json!(1));

        let project = d.core.project();
        let tr = project.tracks.iter().find(|t| t.id == track).unwrap();
        assert_eq!(tr.clips.len(), 1, "still one clip");
        let (start, _, takes, active) = audio_clip(&project, &track, 0);
        assert_eq!(start, 3_840);
        assert_eq!((takes, active), (2, 1), "two takes, the new one active");
    }

    /// C-149: `run_latency_calibration` measures the fake loopback's
    /// delay — 480 frames = 10 ms at 48 kHz — and sets it through the
    /// same `set_latency_offset` state a manual call uses.
    #[test]
    fn calibration_measures_fake_loopback() {
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.attach_engine(handle, 48_000);
        d.set_input(InputSource::Loopback(LoopbackLine::new(480)))
            .unwrap();
        let (quit, render) = spawn_renderer(renderer);

        let ok = d.call("run_latency_calibration", json!({})).unwrap();
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        let offset = ok.value["offset_ms"].as_f64().unwrap();
        let delay = ok.value["delay_frames"].as_u64().unwrap();
        assert!((offset - 10.0).abs() <= 0.5, "offset {offset} ≈ 10 ms");
        assert!((delay as i64 - 480).abs() <= 24, "delay {delay} ≈ 480");

        // The measured offset went through the same state a manual
        // set_latency_offset writes.
        let devices = d.call("list_audio_devices", json!({})).unwrap();
        assert_eq!(devices.value["latency_offset_ms"], json!(offset));
        // Nothing landed, transport untouched.
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(false));
        assert!(d.core.project().audio.is_empty(), "no clip was recorded");
    }

    /// The shared body of `compensated_loopback_recording_lands_aligned`:
    /// 120 BPM, an audio clip with a single impulse at bar 2 (frame
    /// 96 000) on track A, a 480-frame fake loopback as the input, an
    /// armed track B, play+record from tick 0 past bar 2 — then an
    /// offline render of track B alone. Returns the frame the landed
    /// take's impulse sounds at. With `calibrate` the offset is
    /// measured first; without it the offset stays 0.
    fn loopback_take_onset(calibrate: bool) -> usize {
        const DELAY: u64 = 480;
        /// Impulse clip position: bar 2 = frame 96 000 at 120 BPM.
        const BAR2_TICKS: u64 = 3_840;

        let dir = tempfile::TempDir::new().unwrap();
        let wav = dir.path().join("impulse.wav");
        write_wav16(&wav, 48_000, &[32_767i16]);

        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = dispatcher();
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);

        // Track A: the impulse clip at bar 2.
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let track_a = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call(
            "add_audio_clip",
            json!({"track": track_a, "audio": audio, "start": BAR2_TICKS}),
        )
        .unwrap();

        // The delayed loopback is the recording input.
        d.set_input(InputSource::Loopback(LoopbackLine::new(DELAY)))
            .unwrap();
        if calibrate {
            d.call("run_latency_calibration", json!({})).unwrap();
        }

        // Track B armed; record from tick 0 past bar 2.
        let track_b = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call("set_track_arm", json!({"track": track_b, "arm": true}))
            .unwrap();
        d.call("start_recording", json!({})).unwrap();
        wait_playhead(&mut d, BAR2_TICKS + 768);
        d.call("stop_recording", json!({})).unwrap();
        d.call("stop", json!({})).unwrap();
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        // Render track B alone: the take's impulse must sit on top of
        // where the source impulse plays (frame 96 000) when
        // compensated.
        let mut render = d.core.project();
        for t in &mut render.tracks {
            t.mute = t.id != track_b;
        }
        let audio = d.engine_audio(&render, 48_000);
        let ep = rdaw_engine::compile_with_audio(&render, 48_000, &audio);
        let out = rdaw_engine::render_offline(&ep, 48_000, 110_000, 512);
        onset_frame(&out, 0.5)
            .unwrap_or_else(|| panic!("the landed take has an impulse (calibrate={calibrate})"))
    }

    /// C-149 end to end: a recording of the project's own output
    /// through the delayed loopback lands aligned once the measured
    /// offset compensates — and ~480 frames late without it (the
    /// compensation does something). docs/milestones.md M7 done-when:
    /// "a fake-input recording lands at the right tick after
    /// compensation".
    #[test]
    fn compensated_loopback_recording_lands_aligned() {
        let aligned = loopback_take_onset(true);
        assert!(
            (aligned as i64 - 96_000).abs() <= 48,
            "compensated take's impulse at {aligned}, expected 96 000 ±48"
        );
        let late = loopback_take_onset(false);
        assert!(
            (late as i64 - 96_480).abs() <= 48,
            "uncompensated take's impulse at {late}, expected 96 480 ±48"
        );
    }

    /// C-211: an unknown model name errors listing the manifest
    /// models — validated before anything is spawned.
    #[cfg(feature = "ml")]
    #[test]
    fn download_model_rejects_unknown_names() {
        let mut d = dispatcher();
        let e = d
            .call("download_model", json!({"name": "bogus"}))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("clap"), "{}", e.message);
    }

    /// C-211: with no model on disk, `ml_status` still answers
    /// instantly with the documented shape — the folder sits `idle`.
    /// The dispatcher gets explicit tempdir dirs so nothing touches
    /// the real app-data dirs.
    #[cfg(feature = "ml")]
    #[test]
    fn ml_status_reports_shape_without_model() {
        let tmp = tempfile::TempDir::new().unwrap();
        let samples = tmp.path().join("samples");
        std::fs::create_dir_all(&samples).unwrap();
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        d.call(
            "add_library_folder",
            json!({"path": samples.to_string_lossy()}),
        )
        .unwrap();
        let v = d.call("ml_status", json!({})).unwrap().value;
        assert!(v["runtime_available"].is_boolean(), "{v:?}");
        let models = v["models"].as_array().expect("models array");
        let clap = models
            .iter()
            .find(|m| m["name"] == "clap")
            .expect("a clap entry");
        assert_eq!(clap["ready"], json!(false), "{clap:?}");
        assert_eq!(clap["downloading"], json!(false), "{clap:?}");
        let indexing = v["indexing"].as_array().expect("indexing array");
        assert_eq!(indexing.len(), 1, "{v:?}");
        let canon = samples
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(indexing[0]["folder"], json!(canon));
        assert_eq!(indexing[0]["state"], json!("idle"));
        assert_eq!(indexing[0]["done"], json!(0));
        assert_eq!(indexing[0]["total"], json!(0));
        assert_eq!(indexing[0]["failed"], json!(0));

        // Removing the folder drops its indexing entry.
        d.call("remove_library_folder", json!({"path": canon}))
            .unwrap();
        let v = d.call("ml_status", json!({})).unwrap().value;
        assert_eq!(v["indexing"].as_array().unwrap().len(), 0, "{v:?}");
    }

    /// C-348: dropping the Dispatcher cancels and joins the ML worker
    /// threads — a worker looping on its cancel flag must have exited
    /// by the time `drop` returns. Goes red if `ml::shutdown` is
    /// removed from `Dispatcher::shutdown` (the flag is then never set
    /// and nothing joins the thread).
    #[cfg(feature = "ml")]
    #[test]
    fn dispatcher_drop_joins_ml_workers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        let (_release, finished) = ml::inject_fake_download(&d.ml, "clap", true);

        let t0 = Instant::now();
        drop(d);
        assert!(
            finished.load(Ordering::Relaxed),
            "the fake worker never saw its cancel flag — was ml::shutdown removed from Dispatcher::shutdown?"
        );
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "drop waited {:?} on ML workers",
            t0.elapsed()
        );
    }

    /// C-211 end to end on the real CLAP model (skipped with a warning
    /// when the ONNX runtime or the model files are missing — like
    /// `crates/ml/tests/runtime.rs`): a tempdir library folder holding
    /// the generated kit indexes in the background to `ready` with all
    /// 12 files, while a dispatch during indexing stays instant.
    #[cfg(feature = "ml")]
    #[test]
    fn library_folder_indexes_in_background() {
        if !rdaw_ml::runtime_available() {
            eprintln!(
                "warning: skipping library_folder_indexes_in_background: ONNX Runtime not found, run scripts/fetch-models.sh"
            );
            return;
        }
        if !rdaw_ml::model_ready("clap", &rdaw_ml::models_dir()) {
            eprintln!(
                "warning: clap model not downloaded — run scripts/fetch-models.sh; skipping library_folder_indexes_in_background"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let kit = tmp.path().join("kit");
        rdaw_kit_gen::generate(&kit).expect("kit generated");
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        let canon = kit.canonicalize().unwrap().to_string_lossy().into_owned();
        d.call("add_library_folder", json!({"path": kit.to_string_lossy()}))
            .unwrap();

        // While indexing runs, a dispatch still returns at once.
        let t0 = Instant::now();
        d.call("get_context", json!({})).unwrap();
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "get_context blocked for {:?} during indexing",
            t0.elapsed()
        );

        let deadline = Instant::now() + Duration::from_secs(120);
        let entry = loop {
            let v = d.call("ml_status", json!({})).unwrap().value;
            let e = v["indexing"][0].clone();
            if e["state"] == "ready" || e["state"] == "error" {
                break e;
            }
            assert!(
                Instant::now() < deadline,
                "folder never finished indexing: {v:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(entry["state"], json!("ready"), "{entry:?}");
        assert_eq!(entry["done"], json!(12), "{entry:?}");
        assert_eq!(entry["failed"], json!(0), "{entry:?}");
        assert!(
            d.ml_index(Path::new(&canon)).is_some(),
            "the finished index is kept for search"
        );

        // Removing the folder drops its indexing entry (a running job
        // would be cancelled first).
        d.call("remove_library_folder", json!({"path": canon}))
            .unwrap();
        let v = d.call("ml_status", json!({})).unwrap().value;
        assert_eq!(v["indexing"].as_array().unwrap().len(), 0, "{v:?}");
    }

    /// C-224: a headless built without the `ml` feature still answers
    /// `download_model`/`ml_status` — with the same `engine_required`
    /// code the other host-only tools use, and a message pointing the
    /// agent at `search_samples` mode "name". C-233: `split_stems`/
    /// `cancel_job`/`job_status` answer the same way (split_stems on a
    /// real imported audio, so validation reaches the stub).
    #[cfg(not(feature = "ml"))]
    #[test]
    fn ml_tools_report_feature_disabled() {
        let mut d = dispatcher();
        let dir = tempfile::TempDir::new().unwrap();
        let wav = dir.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 480]);
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        for name in [
            "ml_status",
            "download_model",
            "split_stems",
            "cancel_job",
            "job_status",
        ] {
            let args = match name {
                "download_model" => json!({"name": "clap"}),
                "split_stems" => json!({"audio": audio}),
                "cancel_job" | "job_status" => json!({"job_id": "j1"}),
                _ => json!({}),
            };
            let e = d.call(name, args).unwrap_err();
            assert_eq!(e.code, "engine_required", "{name}: {e:?}");
            assert!(
                e.message.contains("mode \"name\""),
                "{name}: message should name the fallback — {}",
                e.message
            );
        }
    }

    /// C-224: `search_samples` vibe/both on an `ml`-less build answer
    /// the same `engine_required`, never a partial result.
    #[cfg(not(feature = "ml"))]
    #[test]
    fn search_samples_vibe_reports_feature_disabled() {
        let mut d = dispatcher();
        for mode in ["vibe", "both"] {
            let e = d
                .call("search_samples", json!({"query": "kick", "mode": mode}))
                .unwrap_err();
            assert_eq!(e.code, "engine_required", "{mode}: {e:?}");
            assert!(
                e.message.contains("mode \"name\""),
                "{mode}: message should name the fallback — {}",
                e.message
            );
        }
        // Mode "name" still goes to core untouched.
        let v = d
            .call("search_samples", json!({"query": "kick"}))
            .unwrap()
            .value;
        assert!(v["results"].as_array().unwrap().len() >= 2, "{v:?}");
        assert!(v.get("vibe_status").is_none(), "{v:?}");
    }

    /// C-327: a headless built without the `net` feature still answers
    /// the five multiplayer tools — with `net_unavailable` and a
    /// message pointing at a default-features rebuild. The tool list
    /// itself is feature-independent: the calls are understood, the
    /// host just cannot serve them.
    #[cfg(not(feature = "net"))]
    #[test]
    fn net_tools_report_feature_disabled() {
        let mut d = dispatcher();
        for name in [
            "create_invite",
            "revoke_invites",
            "join",
            "leave",
            "list_peers",
            "follow_peer",
        ] {
            let args = match name {
                "join" => json!({"ticket": "rdaw1anything"}),
                "follow_peer" => json!({"peer": "somebody"}),
                _ => json!({}),
            };
            let e = d.call(name, args).unwrap_err();
            assert_eq!(e.code, "net_unavailable", "{name}: {e:?}");
            assert!(
                e.message.contains("default features"),
                "{name}: message should name the fix — {}",
                e.message
            );
        }
    }

    /// C-222: with no CLAP model in a tempdir `models_dir`, vibe and
    /// both error pointing at `download_model {"name":"clap"}` — never
    /// a silent name-mode answer.
    #[cfg(feature = "ml")]
    #[test]
    fn search_samples_vibe_needs_the_model() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        for mode in ["vibe", "both"] {
            let e = d
                .call(
                    "search_samples",
                    json!({"query": "kick drum", "mode": mode}),
                )
                .unwrap_err();
            assert_eq!(e.code, "invalid_args", "{mode}: {e:?}");
            assert!(
                e.message.contains("download_model"),
                "{mode}: message should name the fix — {}",
                e.message
            );
            assert!(
                e.message.contains("\"clap\""),
                "{mode}: message should name the model — {}",
                e.message
            );
        }
        // Mode "name" (and a missing mode) still goes to core
        // untouched: kit kicks rank first, no vibe_status key.
        for args in [
            json!({"query": "kick"}),
            json!({"query": "kick", "mode": "name"}),
        ] {
            let v = d.call("search_samples", args).unwrap().value;
            let results = v["results"].as_array().expect("results array");
            assert!(results.len() >= 2, "{v:?}");
            assert_eq!(results[0]["source"], "kit", "{v:?}");
            assert!(v.get("vibe_status").is_none(), "{v:?}");
        }
        // kind/limit validation is the same as name mode.
        let e = d
            .call(
                "search_samples",
                json!({"query": "kick", "mode": "vibe", "limit": 0}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains("limit"), "{}", e.message);
        let e = d
            .call(
                "search_samples",
                json!({"query": "kick", "mode": "vibe", "kind": "brass"}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains("brass"), "{}", e.message);
    }

    /// C-222 end to end on the real CLAP model (skipped with a warning
    /// when the ONNX runtime or the model files are missing — like
    /// `library_folder_indexes_in_background`): the generated kit
    /// indexes in the background, then vibe "kick drum" ranks the two
    /// kit kicks on top, and "both" leads with the name hits.
    #[cfg(feature = "ml")]
    #[test]
    fn search_samples_vibe_ranks_kicks() {
        if !rdaw_ml::runtime_available() {
            eprintln!(
                "warning: skipping search_samples_vibe_ranks_kicks: ONNX Runtime not found, run scripts/fetch-models.sh"
            );
            return;
        }
        if !rdaw_ml::model_ready("clap", &rdaw_ml::models_dir()) {
            eprintln!(
                "warning: skipping search_samples_vibe_ranks_kicks: clap model not downloaded — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let kit = tmp.path().join("kit");
        rdaw_kit_gen::generate(&kit).expect("kit generated");
        // Non-kick distractors indexed alongside the kit: the same
        // synthesized pad the rdaw-ml clap rank test uses plus a
        // melodic kind-"other" loop, so a non-drum hit can't edge out
        // a kick. `write_wav` takes interleaved stereo — duplicate.
        let stereo =
            |mono: Vec<f32>| -> Vec<f32> { mono.into_iter().flat_map(|s| [s, s]).collect() };
        write_wav(&kit.join("pad.wav"), &stereo(synth_pad()), 48_000, 24).unwrap();
        write_wav(
            &kit.join("other_loop.wav"),
            &stereo(other_loop()),
            48_000,
            24,
        )
        .unwrap();
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        d.call("add_library_folder", json!({"path": kit.to_string_lossy()}))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(120);
        let entry = loop {
            let v = d.call("ml_status", json!({})).unwrap().value;
            let e = v["indexing"][0].clone();
            if e["state"] == "ready" || e["state"] == "error" {
                break e;
            }
            assert!(
                Instant::now() < deadline,
                "folder never finished indexing: {v:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(entry["state"], json!("ready"), "{entry:?}");

        let v = d
            .call(
                "search_samples",
                json!({"query": "kick drum", "mode": "vibe"}),
            )
            .unwrap()
            .value;
        assert_eq!(v["vibe_status"], json!("ready"), "{v:?}");
        let results = v["results"].as_array().expect("results array");
        println!("vibe \"kick drum\" top hits:");
        for hit in results.iter().take(5) {
            println!(
                "  {:.4}  {}  ({})",
                hit["score"].as_f64().unwrap_or(f64::NAN),
                hit["name"].as_str().unwrap_or("?"),
                hit["kind"].as_str().unwrap_or("?")
            );
        }
        for hit in results {
            assert_eq!(hit["source"], "folder", "{hit:?}");
            assert!(hit["score"].is_number(), "{hit:?}");
            assert!(hit["path"].is_string(), "{hit:?}");
        }
        assert!(
            results
                .windows(2)
                .all(|w| { w[0]["score"].as_f64().unwrap() >= w[1]["score"].as_f64().unwrap() }),
            "hits merge sorted by score desc: {v:?}"
        );
        // M11 done-when, end to end: "kick drum" ranks the synthesized
        // kicks above the hats/pads. (CLAP puts the tom — a pitched
        // drum — between the two kicks: kick #1, kick_808 #3, both far
        // above every hat; the same ranking the rdaw-ml clap.rs rank
        // test reports.)
        let pos = |n: &str| {
            results
                .iter()
                .position(|h| h["name"] == n)
                .unwrap_or_else(|| panic!("{n} missing from results: {v:?}"))
        };
        let (kick, kick808) = (pos("kick"), pos("kick_808"));
        assert_eq!(kick, 0, "\"kick drum\" top hit must be the kick: {v:?}");
        assert!(kick808 <= 2, "kick_808 in the top 3 (got {kick808}): {v:?}");
        for other in [
            "hat_closed",
            "hat_open",
            "shaker",
            "crash",
            "pad",
            "other_loop",
        ] {
            let p = pos(other);
            assert!(
                kick < p && kick808 < p,
                "kicks (ranks {kick}, {kick808}) must beat {other} (rank {p}): {v:?}"
            );
        }

        // The `kind` filter narrows vibe hits exactly like name mode:
        // only kick-kind files remain, so the top 2 are kick files.
        let v = d
            .call(
                "search_samples",
                json!({"query": "kick drum", "mode": "vibe", "kind": "kick"}),
            )
            .unwrap()
            .value;
        let results = v["results"].as_array().expect("results array");
        let top2: Vec<&str> = results
            .iter()
            .take(2)
            .map(|h| h["name"].as_str().unwrap_or(""))
            .collect();
        assert!(
            top2.iter().all(|n| n.contains("kick")),
            "kind:kick top 2 must be kick files, got {top2:?}"
        );
        assert!(
            results.iter().all(|h| h["kind"] == "kick"),
            "every hit is kind kick: {v:?}"
        );

        // "both" leads with the name-mode hits (kit kicks match the
        // name "kick" first), then vibe hits, deduped by path.
        let v = d
            .call("search_samples", json!({"query": "kick", "mode": "both"}))
            .unwrap()
            .value;
        assert_eq!(v["vibe_status"], json!("ready"), "{v:?}");
        let results = v["results"].as_array().expect("results array");
        assert_eq!(results[0]["source"], "kit", "{v:?}");
        let paths: Vec<&str> = results.iter().filter_map(|h| h["path"].as_str()).collect();
        let unique: std::collections::HashSet<&str> = paths.iter().copied().collect();
        assert_eq!(paths.len(), unique.len(), "paths must be deduped: {v:?}");
    }

    // -----------------------------------------------------------------
    // C-233: split_stems / cancel_job / job_status through the
    // dispatcher's job table.
    // -----------------------------------------------------------------

    /// Bar 2 in ticks (PPQ 960, 4/4) — where the stems tests clip sits.
    #[cfg(feature = "ml")]
    const BAR2: u64 = 3_840;

    /// A stereo f32 WAV at 44.1 kHz: decaying 55 Hz sine kicks on the
    /// half-second plus a 110 Hz saw bass — enough musical content for
    /// HT-Demucs to separate. `hound` is an `ml` dependency, so this is
    /// ml-only.
    #[cfg(feature = "ml")]
    fn write_wav_stereo_f32(path: &Path, secs: f64) {
        let rate = 44_100u32;
        let frames = (secs * f64::from(rate)) as usize;
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..frames {
            let t = i as f64 / f64::from(rate);
            let beat = t % 0.5;
            let kick = (std::f64::consts::TAU * 55.0 * beat).sin() * (-beat * 14.0).exp() * 0.6;
            let bass = ((t * 110.0) % 1.0 * 2.0 - 1.0) * 0.25;
            let s = (kick + bass) as f32;
            w.write_sample(s).unwrap();
            w.write_sample(s * 0.8).unwrap();
        }
        w.finalize().unwrap();
    }

    /// A sustained pad — the same synth `crates/ml/tests/clap.rs` uses
    /// for its own non-kick distractor: 3 s of three mildly detuned
    /// saws around C3/E3/G3 with a slow attack and a gentle one-pole
    /// low-pass.
    #[cfg(feature = "ml")]
    fn synth_pad() -> Vec<f32> {
        const SR: f32 = 48_000.0;
        let n = (3.0 * SR) as usize;
        // C3/E3/G3 with a few cents of detune.
        let freqs = [130.81 * 0.995, 164.81 * 1.004, 196.00 * 0.997];
        let lp_a = 1.0 - (-std::f32::consts::TAU * 3_000.0 / SR).exp(); // one-pole LP ~3 kHz
        let mut lp_y = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / SR;
                let mut s = 0.0f32;
                for &f in &freqs {
                    let ph = (f * t).fract();
                    s += 2.0 * ph - 1.0;
                }
                s /= freqs.len() as f32;
                lp_y += lp_a * (s - lp_y);
                let attack = (t / 0.8).min(1.0);
                let release = ((3.0 - t) / 0.2).min(1.0);
                lp_y * attack * release * 0.5
            })
            .collect()
    }

    /// A melodic loop of kind "other" for the vibe test's indexed
    /// folder: two bars of a plucked sine arpeggio (Am → F, eighth
    /// notes at 120 BPM) — musical content a "kick drum" query must
    /// still rank below the kit kicks.
    #[cfg(feature = "ml")]
    fn other_loop() -> Vec<f32> {
        const SR: f32 = 48_000.0;
        // A3 C4 E4 A4 | F3 A3 C4 F4, one note per eighth.
        const NOTES: [f32; 8] = [
            220.00, 261.63, 329.63, 440.00, 174.61, 220.00, 261.63, 349.23,
        ];
        let eighth = (0.25 * SR) as usize;
        let n = 2 * NOTES.len() * eighth;
        (0..n)
            .map(|i| {
                let note = NOTES[(i / eighth) % NOTES.len()];
                let t = (i % eighth) as f32 / SR;
                let env = (t / 0.005).min(1.0) * (-t / 0.09).exp();
                0.6 * env * (std::f32::consts::TAU * note * i as f32 / SR).sin()
            })
            .collect()
    }

    /// Whether the htdemucs model + ONNX runtime can actually run —
    /// the stems tests skip with a warning when either is missing
    /// (the same gate the clap tests use).
    #[cfg(feature = "ml")]
    fn htdemucs_ready() -> bool {
        rdaw_ml::runtime_available() && rdaw_ml::model_ready("htdemucs", &rdaw_ml::models_dir())
    }

    /// A dispatcher whose models live in the real app-data dir (the
    /// real htdemucs model) and whose index dir is a tempdir — like
    /// `library_folder_indexes_in_background`.
    #[cfg(feature = "ml")]
    fn stems_dispatcher(tmp: &tempfile::TempDir) -> Dispatcher {
        Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        )
    }

    /// Sorted file names in the project's media dir.
    #[cfg(feature = "ml")]
    fn media_files(d: &Dispatcher) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(d.core.media_dir())
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// C-233 a) end to end on the real HT-Demucs model (skipped with a
    /// warning when the model or the ONNX runtime is missing): an 8 s
    /// stereo clip splits in the background and lands — inside a
    /// `job_status` poll — as four linked audio tracks in ONE undo
    /// step ("Split stems: groove").
    #[cfg(feature = "ml")]
    #[test]
    fn split_stems_lands_four_linked_tracks_in_one_undo() {
        if !htdemucs_ready() {
            eprintln!(
                "warning: skipping split_stems_lands_four_linked_tracks_in_one_undo: htdemucs model or ONNX Runtime missing — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("groove.wav");
        write_wav_stereo_f32(&wav, 8.0);
        let mut d = stems_dispatcher(&tmp);

        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let track = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call(
            "add_audio_clip",
            json!({"track": track, "audio": audio, "start": BAR2}),
        )
        .unwrap();
        let tracks_before = d.core.project().tracks.len();
        let audio_before = d.core.project().audio.len();

        let t0 = Instant::now();
        let job_id = d
            .call("split_stems", json!({"audio": audio}))
            .unwrap()
            .value["job_id"]
            .as_str()
            .unwrap()
            .to_string();
        let deadline = Instant::now() + Duration::from_secs(180);
        let status = loop {
            let v = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            if v["state"] != "running" {
                break v;
            }
            assert!(
                Instant::now() < deadline,
                "split_stems never finished: {v:?}"
            );
            std::thread::sleep(Duration::from_millis(200));
        };
        println!("split_stems: 8 s source split in {:?}", t0.elapsed());
        assert_eq!(status["job_id"], json!(job_id), "{status:?}");
        assert_eq!(status["kind"], json!("split_stems"), "{status:?}");
        assert_eq!(status["state"], json!("done"), "{status:?}");
        assert_eq!(status["progress"], json!(1.0), "{status:?}");
        let landed = status["result"]["tracks"]
            .as_array()
            .expect("result.tracks");
        assert_eq!(landed.len(), 4, "{status:?}");

        // The landing: four audio tracks "<name> <stem>", each with a
        // clip at the source clip's tick and a derived_from audio file.
        let ctx = d.call("get_context", json!({})).unwrap().value;
        let tracks = ctx["project"]["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), tracks_before + 4, "{ctx:?}");
        let audio_map = ctx["project"]["audio"].as_object().unwrap();
        assert_eq!(audio_map.len(), audio_before + 4, "{ctx:?}");
        for st in landed {
            let stem = st["stem"].as_str().unwrap();
            let t = tracks
                .iter()
                .find(|t| t["id"] == st["track_id"])
                .unwrap_or_else(|| panic!("stem track {} missing: {ctx:?}", st["track_id"]));
            assert_eq!(t["name"], json!(format!("groove {stem}")), "{t:?}");
            assert_eq!(t["kind"]["type"], json!("audio"), "{t:?}");
            let clip = &t["clips"][0];
            assert_eq!(
                clip["start"],
                json!(BAR2),
                "stem clip starts where the source clip sits: {clip:?}"
            );
            let af = &audio_map[st["audio_id"].as_str().unwrap()];
            assert_eq!(
                af["derived_from"],
                json!({"audio": audio, "kind": format!("stem:{stem}")}),
                "{af:?}"
            );
        }

        // The whole landing is ONE undo step.
        let h = d.call("undo_history", json!({})).unwrap().value;
        assert!(
            h["undo"][0]["label"]
                .as_str()
                .unwrap_or_default()
                .starts_with("Split stems"),
            "{h:?}"
        );
        d.call("undo", json!({})).unwrap();
        let ctx = d.call("get_context", json!({})).unwrap().value;
        assert_eq!(
            ctx["project"]["tracks"].as_array().unwrap().len(),
            tracks_before,
            "one undo removed every stem track: {ctx:?}"
        );
        assert_eq!(
            ctx["project"]["audio"].as_object().unwrap().len(),
            audio_before,
            "one undo removed every stem audio file: {ctx:?}"
        );
    }

    /// C-233 b) on the real model (skipped like (a)): a 24 s source —
    /// five demucs chunks — cancelled after the first progress reports
    /// `cancelled` at once; the worker drops out at the next chunk and
    /// nothing is left: no tracks, no audio entries, no media blobs,
    /// no temp dir.
    #[cfg(feature = "ml")]
    #[test]
    fn cancel_split_leaves_no_tracks_or_media() {
        if !htdemucs_ready() {
            eprintln!(
                "warning: skipping cancel_split_leaves_no_tracks_or_media: htdemucs model or ONNX Runtime missing — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("long.wav");
        write_wav_stereo_f32(&wav, 24.0);
        let mut d = stems_dispatcher(&tmp);
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let ctx0 = d.call("get_context", json!({})).unwrap().value;
        let media0 = media_files(&d);

        let job_id = d
            .call("split_stems", json!({"audio": audio}))
            .unwrap()
            .value["job_id"]
            .as_str()
            .unwrap()
            .to_string();
        let job_dir = ml::stems_job_dir(&d.ml, &job_id).expect("the running job has a temp dir");

        // Wait until the worker is genuinely into inference (first
        // chunk done) — bounded so a stalled job fails, never hangs.
        let t0 = Instant::now();
        loop {
            let v = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            if v["progress"].as_f64().unwrap_or(0.0) > 0.0 || v["state"] != "running" {
                break;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "the split never made progress: {v:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        println!(
            "cancel_split: first demucs chunk took {:?}; cancelling",
            t0.elapsed()
        );

        let c = d
            .call("cancel_job", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(c["job_id"], json!(job_id), "{c:?}");
        assert_eq!(c["state"], json!("cancelled"), "{c:?}");

        // The worker exits at the next chunk boundary; the state stays
        // cancelled while the temp dir is cleaned up.
        let deadline = Instant::now() + Duration::from_secs(30);
        while job_dir.exists() {
            let v = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            assert_eq!(v["state"], json!("cancelled"), "{v:?}");
            assert!(
                Instant::now() < deadline,
                "the job's temp dir was never cleaned: {}",
                job_dir.display()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        // A few more polls: the folded job stays cancelled forever.
        for _ in 0..5 {
            let v = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            assert_eq!(v["state"], json!("cancelled"), "{v:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("cancel_split: cancelled + cleaned by {:?}", t0.elapsed());
        // Cancelling again is harmless and still reports cancelled —
        // this command dispatch also harvests, so any late worker
        // finish would land (or be voided) before the context check.
        let c = d
            .call("cancel_job", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(c["state"], json!("cancelled"), "{c:?}");

        let ctx = d.call("get_context", json!({})).unwrap().value;
        assert_eq!(
            ctx["project"]["tracks"], ctx0["project"]["tracks"],
            "a cancelled split left tracks behind"
        );
        assert_eq!(
            ctx["project"]["audio"], ctx0["project"]["audio"],
            "a cancelled split left audio entries behind"
        );
        assert_eq!(
            media_files(&d),
            media0,
            "a cancelled split left media blobs behind"
        );
        assert!(!job_dir.exists(), "the job's temp dir is gone");
    }

    /// C-233 c): every failure mode teaches the fix — no model needed
    /// (the tempdir `models_dir` is empty): unknown audio id lists the
    /// valid ids, a bad stem name lists the four stems, unknown job
    /// ids say there are no jobs, and a valid split without the model
    /// names `download_model {"name":"htdemucs"}`.
    #[cfg(feature = "ml")]
    #[test]
    fn split_stems_errors_teach_the_fix() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 4_800]);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Unknown audio id → the valid ids are listed.
        let e = d
            .call("split_stems", json!({"audio": "bogus"}))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains(&audio), "{}", e.message);

        // Bad stem name → the four valid stems are listed.
        let e = d
            .call("split_stems", json!({"audio": audio, "stems": ["cymbals"]}))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        for stem in ["drums", "bass", "other", "vocals"] {
            assert!(e.message.contains(stem), "{}", e.message);
        }

        // Unknown job ids → say there are no jobs (and how to start one).
        let e = d.call("job_status", json!({"job_id": "nope"})).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains("no jobs yet"), "{}", e.message);
        let e = d.call("cancel_job", json!({"job_id": "nope"})).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains("no jobs yet"), "{}", e.message);

        // A valid call without the model → names the download fix.
        let e = d.call("split_stems", json!({"audio": audio})).unwrap_err();
        assert_eq!(e.code, "model_missing", "{e:?}");
        assert!(e.message.contains("download_model"), "{}", e.message);
        assert!(e.message.contains("htdemucs"), "{}", e.message);
    }

    // -----------------------------------------------------------------
    // C-250: hum_to_notes through dispatch — Basic Pitch → land_hum.
    // -----------------------------------------------------------------

    /// The shared "hero 6" fixture, ported exactly from
    /// crates/ml/tests/basic_pitch.rs: 16 C-major "ah" vowel notes
    /// (formant harmonics + vibrato + −50 dBFS noise), note k starting
    /// at 0.5 + 0.5k s and lasting 0.4 s at 44.1 kHz.
    #[cfg(feature = "ml")]
    const HERO6_SR: usize = 44_100;
    /// The fixture's MIDI melody.
    #[cfg(feature = "ml")]
    const HERO6_MIDIS: [u8; 16] = [
        60, 62, 64, 65, 67, 65, 64, 62, 60, 64, 67, 72, 71, 69, 67, 60,
    ];

    /// "ah" formant gain at `freq` — the hero-6 recipe.
    #[cfg(feature = "ml")]
    fn hero6_formant_gain(freq: f32) -> f32 {
        const FORMANTS: [(f32, f32, f32); 3] = [
            (800.0, 80.0, 1.0),
            (1150.0, 90.0, 0.5),
            (2900.0, 120.0, 0.25),
        ];
        FORMANTS
            .iter()
            .map(|&(f, bw, g)| g / (1.0 + ((freq - f) / bw).powi(2)))
            .sum()
    }

    /// One 0.4 s vowel note (before envelope), normalized to peak 0.5.
    #[cfg(feature = "ml")]
    fn hero6_vowel_note(midi: u8) -> Vec<f32> {
        const NOTE_LEN: usize = (HERO6_SR as f64 * 0.4) as usize; // 17640
        const ATTACK: usize = HERO6_SR / 50; // 20 ms
        const RELEASE: usize = (HERO6_SR as f64 * 0.06) as usize; // 60 ms
        let f0 = 440.0f32 * 2f32.powf((f32::from(midi) - 69.0) / 12.0);
        let gains: Vec<f32> = (1..=20)
            .map(|h| hero6_formant_gain(h as f32 * f0))
            .collect();
        let mut phase = [0.0f64; 21];
        let mut note = Vec::with_capacity(NOTE_LEN);
        for n in 0..NOTE_LEN {
            let t = n as f32 / HERO6_SR as f32;
            let ratio = 2f32.powf(15.0 / 1200.0 * (std::f32::consts::TAU * 5.5 * t).sin());
            let mut v = 0.0f32;
            for h in 1..=20usize {
                phase[h] +=
                    f64::from(std::f32::consts::TAU * h as f32 * f0 * ratio / HERO6_SR as f32);
                v += gains[h - 1] * (phase[h] as f32).sin();
            }
            note.push(v);
        }
        let peak = note.iter().fold(0.0f32, |p, &s| p.max(s.abs()));
        if peak > 0.0 {
            for s in &mut note {
                *s *= 0.5 / peak;
            }
        }
        for (n, s) in note.iter_mut().enumerate() {
            let attack = (n as f32 / ATTACK as f32).min(1.0);
            let release = ((NOTE_LEN - n) as f32 / RELEASE as f32).min(1.0);
            *s *= attack.min(release);
        }
        note
    }

    /// The full 9 s take: 16 notes + deterministic xorshift32 noise.
    #[cfg(feature = "ml")]
    fn hero6_synth() -> Vec<f32> {
        let mut out = vec![0.0f32; HERO6_SR * 9];
        for (k, &midi) in HERO6_MIDIS.iter().enumerate() {
            let note = hero6_vowel_note(midi);
            let at = ((0.5 + 0.5 * k as f64) * HERO6_SR as f64) as usize;
            for (i, &s) in note.iter().enumerate() {
                if let Some(d) = out.get_mut(at + i) {
                    *d += s;
                }
            }
        }
        let mut state: u32 = 0x6d2b79f5;
        let amp = 10f32.powf(-50.0 / 20.0);
        for s in out.iter_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *s += ((state as f64 / u32::MAX as f64) as f32 * 2.0 - 1.0) * amp;
        }
        out
    }

    /// The take as a mono 32-bit float WAV (`hound` is an ml dep).
    #[cfg(feature = "ml")]
    fn hero6_wav(path: &Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: HERO6_SR as u32,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in hero6_synth() {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }

    /// Depth of the dispatcher's undo stack.
    #[cfg(feature = "ml")]
    fn undo_depth(d: &mut Dispatcher) -> usize {
        d.call("undo_history", json!({})).unwrap().value["undo"]
            .as_array()
            .unwrap()
            .len()
    }

    /// An instrument track of `preset` with a seeded pattern clip at
    /// tick 0 — the capture-landing tests' setup. Returns
    /// `(track_id, slot_id, seeded_pattern_id)`.
    #[cfg(feature = "ml")]
    fn seed_track(d: &mut Dispatcher, preset: &str) -> (String, String, String) {
        let track = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": preset}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let created = d
            .call("create_pattern", json!({"track": track}))
            .unwrap()
            .value;
        let slot = created["slot_id"].as_str().unwrap().to_string();
        let seeded = created["pattern_id"].as_str().unwrap().to_string();
        d.call(
            "add_pattern_clip",
            json!({"track": track, "pattern": seeded, "start": 0}),
        )
        .unwrap();
        (track, slot, seeded)
    }

    /// Count hero-6 fixture notes `notes` carries: MIDI equal and a
    /// start within a 16th step of expected — note k starts at tick
    /// 960·(k+1) (120 BPM, PPQ 960 — one beat = 960 ticks).
    #[cfg(feature = "ml")]
    fn hero6_matched(notes: &[Value]) -> usize {
        let mut used = vec![false; notes.len()];
        let mut matched = 0usize;
        for (k, &midi) in HERO6_MIDIS.iter().enumerate() {
            let want = 960.0 * (k + 1) as f64;
            let hit = notes.iter().enumerate().find(|(i, n)| {
                !used[*i]
                    && n["key"].as_u64() == Some(u64::from(midi))
                    && (n["start"].as_f64().unwrap_or(f64::NAN) - want).abs() <= 240.0
            });
            if let Some((i, _)) = hit {
                used[i] = true;
                matched += 1;
            }
        }
        matched
    }

    /// The pattern notes of `pattern_id` — `get_pattern`'s notes array.
    #[cfg(feature = "ml")]
    fn pattern_notes(d: &mut Dispatcher, pattern_id: &str) -> Vec<Value> {
        d.call("get_pattern", json!({"pattern": pattern_id}))
            .unwrap()
            .value["pattern"]["notes"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Poll `job_status` every ~10 ms until a capture job leaves
    /// `"running"` (bounded — a take that never ends fails, never
    /// hangs); returns the final reply. The finishing poll is the one
    /// whose harvest lands the take — it can take seconds (the
    /// transcribe runs inside it).
    #[cfg(feature = "ml")]
    fn wait_capture(d: &mut Dispatcher, job_id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let v = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            if v["state"] != json!("running") {
                return v;
            }
            assert!(
                Instant::now() < deadline,
                "capture {job_id} never ended: {v:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The scratch WAV a capture job writes/wrote — this test's OWN
    /// recording path, so checks never scan the shared
    /// `/tmp/rdaw-rec-<pid>-*` namespace (parallel tests share the
    /// pid and made that glob flaky).
    #[cfg(feature = "ml")]
    fn capture_wav(d: &Dispatcher, job_id: &str) -> PathBuf {
        d.find_capture(job_id)
            .unwrap_or_else(|| panic!("no capture job {job_id}"))
            .wav
            .clone()
    }

    /// Assert no `Clip::AudioClip` exists on any track of `project`.
    #[cfg(feature = "ml")]
    fn assert_no_audio_clips(project: &Project) {
        for t in &project.tracks {
            for c in &t.clips {
                assert!(
                    matches!(c, Clip::PatternClip { .. }),
                    "unexpected audio clip on {}: {c:?}",
                    t.id
                );
            }
        }
    }

    /// transcribe_audio end to end on the real Basic Pitch model
    /// (skipped when missing): the hero-6 take on an audio clip at bar
    /// 2, a 2.5–6.5 s range (notes 4..=11) onto a fresh GM piano track.
    /// The new pattern clip lands where that range plays, notes are
    /// measured from the range start, `max_key` filters, and each call
    /// is ONE undo step.
    #[cfg(feature = "ml")]
    #[test]
    fn transcribe_audio_clip_range_lands_where_the_audio_plays() {
        if !rdaw_ml::model_ready("basic-pitch", &rdaw_ml::models_dir())
            || !rdaw_ml::runtime_available()
        {
            eprintln!(
                "warning: skipping transcribe_audio_clip_range_lands_where_the_audio_plays: basic-pitch model or ONNX Runtime missing — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("hero6.wav");
        hero6_wav(&wav);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let audio_track = d.call("add_track", json!({"kind": "audio"})).unwrap().value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let clip = d
            .call(
                "add_audio_clip",
                json!({"track": audio_track, "audio": audio, "start": 3840}),
            )
            .unwrap()
            .value["clip_id"]
            .as_str()
            .unwrap()
            .to_string();
        let piano = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "gm_000"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();

        let undo_before = undo_depth(&mut d);
        let v = d
            .call(
                "transcribe_audio",
                json!({"track": piano, "source": clip, "range": {"start_sec": 2.5, "end_sec": 6.5}}),
            )
            .unwrap()
            .value;
        assert_eq!(undo_depth(&mut d), undo_before + 1, "one undo step");
        let pattern_id = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let notes = pattern_notes(&mut d, &pattern_id);
        assert_eq!(v["notes"].as_u64(), Some(notes.len() as u64), "{v:?}");

        // The new clip starts where 2.5 s of the clip plays: bar 2 +
        // 2.5 s at 120 BPM (1920 ticks/s) = 3840 + 4800.
        let project = d.core().project();
        let tr = project.tracks.iter().find(|t| t.id == piano).unwrap();
        let starts: Vec<u64> = tr
            .clips
            .iter()
            .filter_map(|c| match c {
                Clip::PatternClip { start, .. } => Some(*start),
                _ => None,
            })
            .collect();
        assert_eq!(starts, vec![8640], "{:?}", tr.clips);

        // Notes 4..=11, note k at 960·(k−4) from the range start.
        let mut matched = 0;
        for (i, &midi) in HERO6_MIDIS[4..12].iter().enumerate() {
            let want = 960.0 * i as f64;
            if notes.iter().any(|n| {
                n["key"].as_u64() == Some(u64::from(midi))
                    && (n["start"].as_f64().unwrap() - want).abs() <= 240.0
            }) {
                matched += 1;
            }
        }
        println!("transcribe_audio: matched {matched}/8");
        assert!(matched >= 7, "matched {matched}/8: {notes:?}");

        // max_key keeps only notes at or below E4 (64).
        let v = d
            .call(
                "transcribe_audio",
                json!({"track": piano, "source": audio, "max_key": 64, "quantize": "off"}),
            )
            .unwrap()
            .value;
        let low = pattern_notes(&mut d, v["pattern_id"].as_str().unwrap());
        assert!(!low.is_empty());
        assert!(
            low.iter().all(|n| n["key"].as_u64().unwrap() <= 64),
            "{low:?}"
        );

        // Bad args teach the fix.
        let e = d
            .call(
                "transcribe_audio",
                json!({"track": piano, "source": audio, "quantize": "32nd"}),
            )
            .unwrap_err();
        assert!(e.message.contains("16th_triplet"), "{}", e.message);
        let e = d
            .call(
                "transcribe_audio",
                json!({"track": piano, "source": "nope"}),
            )
            .unwrap_err();
        assert!(e.message.contains(&audio), "{}", e.message);
    }

    /// C-250 a) end to end on the real Basic Pitch model (skipped with
    /// a warning when the model or the ONNX runtime is missing): the
    /// hero-6 vowel take transcribes through dispatch and lands as the
    /// NEW active alternative in the track's slot — ≥ 15/16 notes
    /// right — in ONE undo step that flips the active back.
    #[cfg(feature = "ml")]
    #[test]
    fn hum_to_notes_lands_vowel_take_as_new_alternative() {
        if !rdaw_ml::model_ready("basic-pitch", &rdaw_ml::models_dir())
            || !rdaw_ml::runtime_available()
        {
            eprintln!(
                "warning: skipping hum_to_notes_lands_vowel_take_as_new_alternative: basic-pitch model or ONNX Runtime missing — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("hero6.wav");
        hero6_wav(&wav);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        // The fixture is a 120 BPM C-major melody — the project agrees,
        // so every note lands on the grid and the default key_snap
        // (true) is a no-op on pitch.
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.call("set_key", json!({"root": "C", "scale": "major"}))
            .unwrap();
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (track, slot, seeded) = seed_track(&mut d, "synth_basic");

        let undo_before = undo_depth(&mut d);
        let slot0 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let stack0 = slot0["variants"].as_array().unwrap().len();

        let v = d
            .call("hum_to_notes", json!({"track": track, "audio": audio}))
            .unwrap()
            .value;
        let pattern_id = v["pattern_id"].as_str().expect("pattern_id").to_string();

        // The stack gained exactly one alternative and it is active.
        let slot1 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot1["variants"].as_array().unwrap();
        assert_eq!(variants.len(), stack0 + 1, "{slot1:?}");
        let active = slot1["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(pattern_id),
            "{slot1:?}"
        );

        // ≥ 15/16 of the fixture's notes land with the same MIDI and a
        // start within a 16th step of expected.
        let notes = pattern_notes(&mut d, &pattern_id);
        let matched = hero6_matched(&notes);
        println!("hum_to_notes: matched {matched}/16");
        // key_snap's default (true) kept every landed note in C major.
        for n in &notes {
            let pc = n["key"].as_u64().unwrap() % 12;
            assert!(
                [0, 2, 4, 5, 7, 9, 11].contains(&pc),
                "pitch class {pc} is not in C major: {n:?}"
            );
        }
        assert!(matched >= 15, "matched {matched}/16, need ≥ 15: {notes:?}");

        // ONE undo step — and it restores the previous active
        // alternative.
        assert_eq!(undo_depth(&mut d), undo_before + 1, "one undo step");
        let undone = d.call("undo", json!({})).unwrap().value;
        assert_eq!(undone["undone"], json!(true), "{undone:?}");
        let slot2 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot2["variants"].as_array().unwrap();
        assert_eq!(
            variants.len(),
            stack0,
            "undo dropped the alternative: {slot2:?}"
        );
        let active = slot2["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(seeded),
            "undo restored the previous active: {slot2:?}"
        );
    }

    /// C-251 a) end to end on the real Basic Pitch model (skipped like
    /// the audio-path test when the model or the runtime is missing):
    /// `record_bars` on a fake `Buffer` input — replayed from frame 0
    /// of the capture — runs the engine's recorder while the transport
    /// rolls from the playhead, then the same transcribe + land path
    /// `audio` uses: ≥ 15/16 notes, ONE undo step, and no trace left —
    /// transport stopped, playhead back where it was, no new audio
    /// clip, no scratch file.
    #[cfg(feature = "ml")]
    #[test]
    fn hum_to_notes_record_bars_lands_fake_input_take() {
        if !rdaw_ml::model_ready("basic-pitch", &rdaw_ml::models_dir())
            || !rdaw_ml::runtime_available()
        {
            eprintln!(
                "warning: skipping hum_to_notes_record_bars_lands_fake_input_take: basic-pitch model or ONNX Runtime missing — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("hero6.wav");
        hero6_wav(&wav);
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        // Same 120 BPM C-major agreement as the audio-path test.
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.call("set_key", json!({"root": "C", "scale": "major"}))
            .unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);
        // The fixture decoded at the engine rate, zero-padded past the
        // 5 bars the capture pulls (10 s at 120 BPM — the take is 9 s).
        let mut input = decode_mono(&wav, 48_000).unwrap();
        input.resize(10 * 48_000 + 512, 0.0);
        d.set_input(InputSource::Buffer(Arc::from(input.as_slice())))
            .unwrap();

        let (track, slot, seeded) = seed_track(&mut d, "synth_basic");
        let undo_before = undo_depth(&mut d);
        let slot0 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let stack0 = slot0["variants"].as_array().unwrap().len();
        // The capture rolls from the playhead — bar 2 — and leaves it
        // back exactly there. The arm reads the engine-published
        // playhead, so the locate must publish first (it lands a
        // rendered block behind the control).
        d.call("set_playhead", json!({"ticks": 3_840})).unwrap();
        wait_transport(
            &mut d,
            "the locate did not publish",
            Duration::from_secs(3),
            |t| t["playhead_ticks"] == json!(3_840),
        );
        let audio0 = d.core.project().audio.len();

        // record_bars is a background job now (C-260): the call
        // returns the job id at once and the take lands from a
        // job_status poll.
        let v = d
            .call("hum_to_notes", json!({"track": track, "record_bars": 5}))
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        assert_eq!(v["bars"], json!(5), "{v:?}");
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");
        assert_eq!(st["kind"], json!("hum_to_notes"), "{st:?}");
        let pattern_id = st["result"]["pattern_id"]
            .as_str()
            .expect("pattern_id")
            .to_string();

        // The stack gained exactly one alternative and it is active.
        let slot1 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot1["variants"].as_array().unwrap();
        assert_eq!(variants.len(), stack0 + 1, "{slot1:?}");
        let active = slot1["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(pattern_id),
            "{slot1:?}"
        );

        // Take time 0 is the slot start — the same ≥ 15/16 check as
        // the audio path.
        let notes = pattern_notes(&mut d, &pattern_id);
        let matched = hero6_matched(&notes);
        println!("hum_to_notes record_bars: matched {matched}/16");
        assert!(matched >= 15, "matched {matched}/16, need ≥ 15: {notes:?}");

        // ONE undo step total — the capture's transport moves are not
        // doc history — and it restores the previous active.
        assert_eq!(undo_depth(&mut d), undo_before + 1, "one undo step");
        let undone = d.call("undo", json!({})).unwrap().value;
        assert_eq!(undone["undone"], json!(true), "{undone:?}");
        let slot2 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot2["variants"].as_array().unwrap();
        assert_eq!(
            variants.len(),
            stack0,
            "undo dropped the alternative: {slot2:?}"
        );
        let active = slot2["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(seeded),
            "undo restored the previous active: {slot2:?}"
        );

        // The capture left no trace: transport stopped, playhead back
        // at bar 2, no audio clip on any track, no new audio blob. The
        // stop/restore rides the control ring, so the published
        // readout lags — deadline-poll it.
        wait_transport(
            &mut d,
            "capture left the transport stopped at bar 2",
            Duration::from_secs(3),
            |t| t["playing"] == json!(false) && t["playhead_ticks"] == json!(3_840),
        );
        let project = d.core.project();
        assert_no_audio_clips(&project);
        assert_eq!(project.audio.len(), audio0, "the take landed no blob");

        // The take's own scratch WAV is gone — checked by its path,
        // never by a shared /tmp pattern (parallel tests share the pid).
        let scratch = capture_wav(&d, &job_id);
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-250 b): every failure mode teaches the fix (no model needed —
    /// the tempdir `models_dir` is empty): a kit track lists the
    /// melodic ids, both sources is invalid_args, record_bars with no
    /// engine is engine_required naming import_audio, an unknown audio
    /// id lists the imported ids, and a valid call without basic-pitch
    /// names download_model. Each error leaves project + undo
    /// untouched.
    #[cfg(feature = "ml")]
    #[test]
    fn hum_to_notes_errors_teach_the_fix() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 4_800]);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let kit = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "starter_kit"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let synth = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "synth_basic"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let project0 = d.call("get_context", json!({})).unwrap().value["project"].clone();
        let undo0 = undo_depth(&mut d);

        // A kit track is not melodic — the error lists the melodic ids.
        let e = d
            .call("hum_to_notes", json!({"track": kit, "audio": audio}))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains(&synth), "{}", e.message);

        // audio + record_bars together → invalid_args.
        let e = d
            .call(
                "hum_to_notes",
                json!({"track": synth, "audio": audio, "record_bars": 4}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");

        // record_bars with no engine attached → engine_required; the
        // error says to import instead.
        let e = d
            .call("hum_to_notes", json!({"track": synth, "record_bars": 4}))
            .unwrap_err();
        assert_eq!(e.code, "engine_required", "{e:?}");
        assert!(e.message.contains("import_audio"), "{}", e.message);

        // Unknown audio id → the imported ids are listed.
        let e = d
            .call("hum_to_notes", json!({"track": synth, "audio": "bogus"}))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains(&audio), "{}", e.message);

        // A valid call with an empty models dir → names the download fix.
        let e = d
            .call("hum_to_notes", json!({"track": synth, "audio": audio}))
            .unwrap_err();
        assert_eq!(e.code, "model_missing", "{e:?}");
        assert!(e.message.contains("download_model"), "{}", e.message);
        assert!(e.message.contains("basic-pitch"), "{}", e.message);

        // Every error above left the project and the undo stack
        // untouched.
        let project1 = d.call("get_context", json!({})).unwrap().value["project"].clone();
        assert_eq!(project0, project1, "an error changed the project");
        assert_eq!(undo_depth(&mut d), undo0, "an error pushed an undo step");
    }

    // -----------------------------------------------------------------
    // C-256: beatbox_to_pattern through dispatch — label_hits +
    // CLAP zero-shot → land_beatbox.
    // -----------------------------------------------------------------

    /// The shared beatbox fixture (seed 1) written as a mono 32-bit
    /// float WAV (`hound` is an ml dep); returns the `(onset_sec,
    /// class)` ground truth.
    #[cfg(feature = "ml")]
    fn beatbox_wav(path: &Path) -> Vec<(f64, rdaw_analysis::DrumClass)> {
        let (x, rate, expected) = rdaw_analysis::drums::fixture::beatbox_take(1);
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in x {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        expected
    }

    /// The starter-kit pad key `land_beatbox` maps a class to — its
    /// sample-name lookup on the preset's pads ("kick" → 36, "snare" →
    /// 38, "hat_closed" → 42).
    #[cfg(feature = "ml")]
    fn beatbox_pad_key(class: rdaw_analysis::DrumClass) -> u64 {
        match class {
            rdaw_analysis::DrumClass::Kick => 36,
            rdaw_analysis::DrumClass::Snare => 38,
            rdaw_analysis::DrumClass::Hat => 42,
        }
    }

    /// Import `wav`, add a starter-kit track with a seeded pattern
    /// clip at tick 0 — returns `(audio_id, track_id, slot_id,
    /// seeded_pattern_id)`.
    #[cfg(feature = "ml")]
    fn beatbox_setup(d: &mut Dispatcher, wav: &Path) -> (String, String, String, String) {
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (track, slot, seeded) = seed_track(d, "starter_kit");
        (audio, track, slot, seeded)
    }

    /// Count `expected` hits that landed as a note on the right
    /// starter-kit pad within a 16th step (240 ticks) of their
    /// quantized start — 120 BPM, PPQ 960: seconds → ticks ×1920.
    #[cfg(feature = "ml")]
    fn beatbox_correct(
        d: &mut Dispatcher,
        pattern_id: &str,
        expected: &[(f64, rdaw_analysis::DrumClass)],
    ) -> usize {
        let notes = d
            .call("get_pattern", json!({"pattern": pattern_id}))
            .unwrap()
            .value["pattern"]["notes"]
            .as_array()
            .unwrap()
            .clone();
        let mut used = vec![false; notes.len()];
        let mut correct = 0usize;
        for &(t, want) in expected {
            let want_tick = (t * 1_920.0).round();
            let hit = notes.iter().enumerate().find(|(i, n)| {
                !used[*i]
                    && n["key"].as_u64() == Some(beatbox_pad_key(want))
                    && (n["start"].as_f64().unwrap_or(f64::NAN) - want_tick).abs() <= 240.0
            });
            if let Some((i, _)) = hit {
                used[i] = true;
                correct += 1;
            }
        }
        correct
    }

    /// C-256 a) end to end on the real tool path: the synthesized
    /// beatbox fixture lands through `beatbox_to_pattern` as the NEW
    /// active alternative in the kit track's slot — ≥ 85 % of its 32
    /// hits on the right pad — in ONE undo step that flips the active
    /// back. Runs with or without CLAP; when the model is ready the
    /// reply's labeler must be "clap+spectral".
    #[cfg(feature = "ml")]
    #[test]
    fn beatbox_to_pattern_lands_fixture_as_new_alternative() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("beatbox.wav");
        let expected = beatbox_wav(&wav);
        assert_eq!(expected.len(), 32);
        let clap_ready =
            rdaw_ml::model_ready("clap", &rdaw_ml::models_dir()) && rdaw_ml::runtime_available();
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        // The fixture is eighth notes at 120 BPM — the project agrees,
        // so every hit lands on the 16th grid.
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        let (audio, track, slot, seeded) = beatbox_setup(&mut d, &wav);

        let undo_before = undo_depth(&mut d);
        let slot0 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let stack0 = slot0["variants"].as_array().unwrap().len();

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "audio": audio}),
            )
            .unwrap()
            .value;
        let pattern_id = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let labeler = v["labeler"].as_str().expect("labeler").to_string();
        if clap_ready {
            assert_eq!(labeler, "clap+spectral", "{v:?}");
        }

        // The stack gained exactly one alternative and it is active.
        let slot1 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot1["variants"].as_array().unwrap();
        assert_eq!(variants.len(), stack0 + 1, "{slot1:?}");
        let active = slot1["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(pattern_id),
            "{slot1:?}"
        );

        // ≥ 85 % of the 32 expected hits land on the right pad within
        // a 16th step: hit k is an eighth note starting at 0.5 s, so
        // expected tick = 960·(k+1).
        let correct = beatbox_correct(&mut d, &pattern_id, &expected);
        println!("beatbox_to_pattern: correct {correct}/32 (labeler {labeler})");
        assert!(
            correct * 100 >= 85 * 32,
            "{correct}/32 correct, need ≥ 85% (labeler {labeler})"
        );

        // ONE undo step — and it restores the previous active
        // alternative.
        assert_eq!(undo_depth(&mut d), undo_before + 1, "one undo step");
        let undone = d.call("undo", json!({})).unwrap().value;
        assert_eq!(undone["undone"], json!(true), "{undone:?}");
        let slot2 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot2["variants"].as_array().unwrap();
        assert_eq!(
            variants.len(),
            stack0,
            "undo dropped the alternative: {slot2:?}"
        );
        let active = slot2["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(seeded),
            "undo restored the previous active: {slot2:?}"
        );
    }

    /// C-251 b) end to end through the engine's recorder: `record_bars`
    /// on a fake `Buffer` input — replayed from frame 0 of the capture
    /// — records the fixture while the transport rolls from the
    /// playhead, then runs the same detect + label + land path `audio`
    /// uses: ≥ 85 % of the 32 hits on the right pad, ONE undo step,
    /// and no trace left — transport stopped, playhead back where it
    /// was, no new audio clip, no scratch file. Runs with or without
    /// CLAP (spectral still lands ≥ 85 %).
    #[cfg(feature = "ml")]
    #[test]
    fn beatbox_to_pattern_record_bars_lands_fake_input_take() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("beatbox.wav");
        let expected = beatbox_wav(&wav);
        assert_eq!(expected.len(), 32);
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: rdaw_ml::models_dir(),
                index_dir: tmp.path().join("index"),
            },
        );
        // The fixture is eighth notes at 120 BPM — the project agrees,
        // so every hit lands on the 16th grid.
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        let (quit, render) = spawn_renderer(renderer);
        // The fixture decoded at the engine rate, zero-padded past the
        // 5 bars the capture pulls (10 s at 120 BPM — the take is ~9 s).
        let mut input = decode_mono(&wav, 48_000).unwrap();
        input.resize(10 * 48_000 + 512, 0.0);
        d.set_input(InputSource::Buffer(Arc::from(input.as_slice())))
            .unwrap();

        let (track, slot, seeded) = seed_track(&mut d, "starter_kit");
        let undo_before = undo_depth(&mut d);
        let slot0 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let stack0 = slot0["variants"].as_array().unwrap().len();
        // The capture rolls from the playhead — bar 2 — and leaves it
        // back exactly there. The arm reads the engine-published
        // playhead, so the locate must publish first (it lands a
        // rendered block behind the control).
        d.call("set_playhead", json!({"ticks": 3_840})).unwrap();
        wait_transport(
            &mut d,
            "the locate did not publish",
            Duration::from_secs(3),
            |t| t["playhead_ticks"] == json!(3_840),
        );
        let audio0 = d.core.project().audio.len();

        // record_bars is a background job now (C-260): the call
        // returns the job id at once and the take lands from a
        // job_status poll.
        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 5}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        assert_eq!(v["bars"], json!(5), "{v:?}");
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");
        assert_eq!(st["kind"], json!("beatbox_to_pattern"), "{st:?}");
        let pattern_id = st["result"]["pattern_id"]
            .as_str()
            .expect("pattern_id")
            .to_string();
        let labeler = st["result"]["labeler"]
            .as_str()
            .expect("labeler")
            .to_string();
        assert!(st["result"]["hits"].as_u64().unwrap_or(0) > 0, "{st:?}");

        // The stack gained exactly one alternative and it is active.
        let slot1 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot1["variants"].as_array().unwrap();
        assert_eq!(variants.len(), stack0 + 1, "{slot1:?}");
        let active = slot1["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(pattern_id),
            "{slot1:?}"
        );

        // Take time 0 is the slot start — the same ≥ 85 % check as
        // the audio path.
        let correct = beatbox_correct(&mut d, &pattern_id, &expected);
        println!("beatbox_to_pattern record_bars: correct {correct}/32 (labeler {labeler})");
        assert!(
            correct * 100 >= 85 * 32,
            "{correct}/32 correct, need ≥ 85% (labeler {labeler})"
        );

        // ONE undo step total — the capture's transport moves are not
        // doc history — and it restores the previous active.
        assert_eq!(undo_depth(&mut d), undo_before + 1, "one undo step");
        let undone = d.call("undo", json!({})).unwrap().value;
        assert_eq!(undone["undone"], json!(true), "{undone:?}");
        let slot2 = d.call("get_slot", json!({"slot": slot})).unwrap().value;
        let variants = slot2["variants"].as_array().unwrap();
        assert_eq!(
            variants.len(),
            stack0,
            "undo dropped the alternative: {slot2:?}"
        );
        let active = slot2["active"].as_u64().unwrap() as usize;
        assert_eq!(
            variants[active]["pattern_id"],
            json!(seeded),
            "undo restored the previous active: {slot2:?}"
        );

        // The capture left no trace: transport stopped, playhead back
        // at bar 2, no audio clip on any track, no new audio blob.
        // The published readout lags the control ring — deadline-poll it.
        wait_transport(
            &mut d,
            "capture left the transport stopped at bar 2",
            Duration::from_secs(3),
            |t| t["playing"] == json!(false) && t["playhead_ticks"] == json!(3_840),
        );
        let project = d.core.project();
        assert_no_audio_clips(&project);
        assert_eq!(project.audio.len(), audio0, "the take landed no blob");

        // The take's own scratch WAV is gone — checked by its path,
        // never by a shared /tmp pattern (parallel tests share the pid).
        let scratch = capture_wav(&d, &job_id);
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    // -----------------------------------------------------------------
    // C-260/C-261: record_bars as a dispatcher job. None of these need
    // a model — the beatbox path labels spectrally when CLAP is absent
    // (empty tempdir models_dir) — so they exercise the job machinery,
    // the transport honesty and the endings, not the labeler.
    // -----------------------------------------------------------------

    /// The shared job-test rig: a dispatcher (empty tempdir models_dir
    /// → spectral beatbox, no model), an attached 48 kHz engine whose
    /// renderer the CALLER drives (spawn it with `spawn_renderer` for a
    /// free-running take, or step `render` by hand for deterministic
    /// mid-take checks), the beatbox fixture as the `Buffer` input, and
    /// a seeded starter-kit track at 120 BPM. Returns
    /// `(d, renderer, track, slot)` — `slot` is the track's stack so
    /// "nothing landed" asserts can count its variants.
    #[cfg(feature = "ml")]
    fn capture_rig(tmp: &tempfile::TempDir) -> (Dispatcher, AudioRenderer, String, String) {
        let wav = tmp.path().join("beatbox.wav");
        beatbox_wav(&wav);
        let (handle, renderer) = rdaw_engine::channel(48_000);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        d.attach_engine(handle, 48_000);
        // Padded well past the longest take these tests arm (16 bars ≈
        // 32 s — the Buffer replays from frame 0 each capture).
        let mut input = decode_mono(&wav, 48_000).unwrap();
        input.resize(40 * 48_000 + 512, 0.0);
        d.set_input(InputSource::Buffer(Arc::from(input.as_slice())))
            .unwrap();
        let (track, slot, _seeded) = seed_track(&mut d, "starter_kit");
        (d, renderer, track, slot)
    }

    /// The engine publishes `playhead_ticks` once per rendered block —
    /// a `set_playhead` control only lands there when the renderer
    /// runs, so tests stepping the renderer by hand (or not at all)
    /// prime a few blocks after locating, then assert the readout.
    #[cfg(feature = "ml")]
    fn prime_playhead(d: &mut Dispatcher, renderer: &mut AudioRenderer, ticks: u64) {
        d.call("set_playhead", json!({"ticks": ticks})).unwrap();
        let mut buf = vec![0.0f32; 512];
        for _ in 0..16 {
            renderer.render(&mut buf, 2);
        }
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(
            t["playhead_ticks"],
            json!(ticks),
            "set_playhead did not publish: {t:?}"
        );
    }

    /// A hum take with no Basic Pitch model is refused at arm time (the
    /// user never hums into nothing); the error names the download fix.
    #[cfg(feature = "ml")]
    #[test]
    fn hum_take_without_model_is_refused_before_recording() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, _renderer, _kit, _slot) = capture_rig(&tmp);
        let (synth, _, _) = seed_track(&mut d, "synth_basic");
        let e = d
            .call("hum_to_notes", json!({"track": synth, "record_bars": 2}))
            .unwrap_err();
        assert_eq!(e.code, "model_missing", "{e:?}");
        assert!(e.message.contains("download_model"), "{}", e.message);
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(
            t["playing"],
            json!(false),
            "the refusal rolled the transport: {t:?}"
        );
    }

    /// C-260: the arming call returns `{"job_id","bars"}` well before
    /// the take's length — nothing holds the dispatcher any more.
    /// While the take rolls, `get_transport` honestly says `playing`,
    /// `bars_done` grows, and an unrelated command (`add_track`, no
    /// tempo touch) is served mid-take. The renderer is stepped by
    /// hand for every mid-take check — a free-running take at CPU
    /// speed would be over before the first assert — and the render
    /// thread only starts for the finish (a `stop_recording` inside a
    /// finishing poll needs the live audio thread's ack).
    #[cfg(feature = "ml")]
    #[test]
    fn capture_returns_a_job_at_once_and_reports_bars() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, mut renderer, track, _slot) = capture_rig(&tmp);
        prime_playhead(&mut d, &mut renderer, 3_840);

        // 4 bars at 120 BPM ≈ 8 s of take — the call must come back
        // far sooner.
        let t0 = Instant::now();
        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 4}),
            )
            .unwrap()
            .value;
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "record_bars held the dispatcher: {:?}",
            t0.elapsed()
        );
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        assert_eq!(v["bars"], json!(4), "{v:?}");

        // The transport honestly rolls for the whole take.
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(true), "{t:?}");

        // Job progress is reportable mid-take.
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["kind"], json!("beatbox_to_pattern"), "{st:?}");
        assert_eq!(st["state"], json!("running"), "{st:?}");
        assert_eq!(st["bars_done"], json!(0), "{st:?}");
        assert_eq!(st["bars_total"], json!(4), "{st:?}");

        // An unrelated command is served while the take rolls.
        let other = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "synth_basic"}),
            )
            .unwrap()
            .value;
        assert!(other["track_id"].is_string(), "{other:?}");
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("running"), "{st:?}");

        // bars_done grows as frames land — step the renderer by hand.
        // The hand-stepped total stays well under the 4-bar target
        // (384 k frames), so no poll here can run the finishing
        // harvest: its `stop_recording` ack needs a render this loop
        // is not making. The render thread starts once growth is seen.
        let mut buf = vec![0.0f32; 512];
        let mut rendered = 0u64;
        // Each poll reports the input peak since the last one.
        let mut loudest = -96.0f64;
        loop {
            for _ in 0..64 {
                renderer.render(&mut buf, 2);
            }
            rendered += 64 * 256;
            thread::sleep(Duration::from_millis(10));
            let st = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            loudest = loudest.max(
                st["input_peak_db"]
                    .as_f64()
                    .expect("input_peak_db while running"),
            );
            if st["bars_done"].as_u64().unwrap_or(0) >= 1 {
                break;
            }
            assert!(
                rendered < 300_000,
                "bars_done never grew: {st:?} (rendered {rendered})"
            );
        }

        assert!(
            loudest > -40.0,
            "the beatbox take read as silence: {loudest} dB"
        );

        // Finish on a live render thread, then poll the take out.
        let (quit, render) = spawn_renderer(renderer);
        // The complete take reports `running` with every bar in for one
        // poll (the UI's "turning it into a pattern…") before it lands.
        let processing = loop {
            let st = d
                .call("job_status", json!({"job_id": job_id}))
                .unwrap()
                .value;
            if st["state"] != json!("running") || st["bars_done"] == json!(4) {
                break st;
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(processing["state"], json!("running"), "{processing:?}");
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");
        assert_eq!(st["bars_done"], json!(4), "{st:?}");
        assert_eq!(st["progress"], json!(1.0), "{st:?}");
        assert!(st["result"]["pattern_id"].is_string(), "{st:?}");
        assert!(st["result"]["hits"].as_u64().unwrap_or(0) > 0, "{st:?}");
        assert!(st["result"]["labeler"].is_string(), "{st:?}");

        // Armed from stopped: transport back to stopped at bar 2.
        wait_transport(
            &mut d,
            "capture left the transport stopped at bar 2",
            Duration::from_secs(3),
            |t| t["playing"] == json!(false) && t["playhead_ticks"] == json!(3_840),
        );

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-260: `cancel_job` on a running take aborts it — state
    /// `cancelled`, nothing lands (no stack variant, no undo step),
    /// the transport goes back to stopped at the take's start, and
    /// cancelling the ended job reports its final state again.
    #[cfg(feature = "ml")]
    #[test]
    fn cancel_job_ends_a_take_and_lands_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, mut renderer, track, slot) = capture_rig(&tmp);
        prime_playhead(&mut d, &mut renderer, 3_840);
        let stack0 = d.call("get_slot", json!({"slot": slot})).unwrap().value["variants"]
            .as_array()
            .unwrap()
            .len();
        let undo0 = undo_depth(&mut d);

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 2}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let scratch = capture_wav(&d, &job_id);

        // Roll a little so the cancel's restore provably sends the
        // playhead back (48 blocks ≈ 12 k frames — far under target).
        let mut buf = vec![0.0f32; 512];
        for _ in 0..48 {
            renderer.render(&mut buf, 2);
        }

        let v = d
            .call("cancel_job", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(v["state"], json!("cancelled"), "{v:?}");

        // Cancel again — the ended job reports its final state.
        let v = d
            .call("cancel_job", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(v["state"], json!("cancelled"), "{v:?}");

        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("cancelled"), "{st:?}");
        assert_eq!(st["kind"], json!("beatbox_to_pattern"), "{st:?}");
        assert!(st.get("result").is_none(), "{st:?}");

        // The restore's controls publish on the next blocks.
        for _ in 0..16 {
            renderer.render(&mut buf, 2);
        }

        // Nothing landed: stack and undo are exactly as armed, the
        // transport is back to stopped at the take's start tick.
        let stack1 = d.call("get_slot", json!({"slot": slot})).unwrap().value["variants"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(stack0, stack1, "a cancelled take landed a variant");
        assert_eq!(undo_depth(&mut d), undo0, "a cancelled take pushed undo");
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(false), "{t:?}");
        assert_eq!(t["playhead_ticks"], json!(3_840), "{t:?}");
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");

        // Nothing lands later either — the take is dead.
        for _ in 0..64 {
            renderer.render(&mut buf, 2);
        }
        let stack2 = d.call("get_slot", json!({"slot": slot})).unwrap().value["variants"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(stack0, stack2, "a cancelled take landed late");
    }

    /// C-260: the transport `stop` command ends a running take exactly
    /// like `cancel_job` — state `cancelled`, nothing lands — and stops
    /// the transport the take had started, playhead back at the take's
    /// start tick.
    #[cfg(feature = "ml")]
    #[test]
    fn stop_cancels_a_running_take() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, mut renderer, track, _slot) = capture_rig(&tmp);
        prime_playhead(&mut d, &mut renderer, 3_840);
        let undo0 = undo_depth(&mut d);

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 2}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let scratch = capture_wav(&d, &job_id);
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(true), "{t:?}");

        // Roll a little so the playhead provably moved off the take's
        // start before the stop restores it.
        let mut buf = vec![0.0f32; 512];
        for _ in 0..48 {
            renderer.render(&mut buf, 2);
        }

        d.call("stop", json!({})).unwrap();

        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("cancelled"), "{st:?}");
        assert_eq!(undo_depth(&mut d), undo0, "a stopped take pushed undo");

        // The restore's controls publish on the next blocks.
        for _ in 0..16 {
            renderer.render(&mut buf, 2);
        }
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(false), "{t:?}");
        assert_eq!(t["playhead_ticks"], json!(3_840), "{t:?}");
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");
    }

    /// C-261: a take armed while the transport was already playing
    /// leaves the rolling transport alone when it lands — playing
    /// stays true and the playhead keeps rolling past the take's
    /// start (never snapped back).
    #[cfg(feature = "ml")]
    #[test]
    fn capture_while_playing_leaves_the_playhead_rolling() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, renderer, track, _slot) = capture_rig(&tmp);
        let (quit, render) = spawn_renderer(renderer);
        d.call("set_playhead", json!({"ticks": 3_840})).unwrap();
        d.call("play", json!({})).unwrap();
        // The arm's start_tick is the engine-published playhead — wait
        // for the locate to publish before the take reads it.
        wait_playhead(&mut d, 3_840);
        let start_tick = d.call("get_transport", json!({})).unwrap().value["playhead_ticks"]
            .as_u64()
            .unwrap();

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 1}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");

        // Still playing, playhead past the take's start — a restore to
        // `start_tick` (the old blocking behaviour) would also have
        // sent `stop`, so `playing` alone settles it.
        let t = wait_transport(
            &mut d,
            "the take left the transport rolling",
            Duration::from_secs(3),
            |t| {
                t["playing"] == json!(true)
                    && t["playhead_ticks"].as_u64().unwrap_or(0) > start_tick
            },
        );
        assert_eq!(t["playing"], json!(true), "{t:?}");
        assert!(t["playhead_ticks"].as_u64().unwrap() > start_tick, "{t:?}");

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-261: a take armed while stopped returns the transport to
    /// stopped at the take's start tick once it lands.
    #[cfg(feature = "ml")]
    #[test]
    fn capture_from_stopped_restores_the_playhead() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, renderer, track, _slot) = capture_rig(&tmp);
        let (quit, render) = spawn_renderer(renderer);
        d.call("set_playhead", json!({"ticks": 3_840})).unwrap();
        // The arm's start_tick is the engine-published playhead — wait
        // for the locate to publish before the take reads it (the
        // publish lands a block behind the control).
        wait_transport(
            &mut d,
            "the locate did not publish",
            Duration::from_secs(3),
            |t| t["playhead_ticks"] == json!(3_840),
        );

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 1}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");

        wait_transport(
            &mut d,
            "the take restored stopped at bar 2",
            Duration::from_secs(3),
            |t| t["playing"] == json!(false) && t["playhead_ticks"] == json!(3_840),
        );

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-260: one take at a time — a second `record_bars` and a
    /// `start_recording` are refused `recording_in_progress` naming the
    /// running job and how to end it; `run_latency_calibration` refuses
    /// the same way.
    #[cfg(feature = "ml")]
    #[test]
    fn second_take_and_start_recording_are_refused_while_one_runs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, _renderer, track, _slot) = capture_rig(&tmp);
        let synth = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "synth_basic"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 4}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();

        // A second take — either kind — is refused naming the job and
        // its cancel.
        for call in [
            (
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 2}),
            ),
            ("hum_to_notes", json!({"track": synth, "record_bars": 2})),
        ] {
            let e = d.call(call.0, call.1).unwrap_err();
            assert_eq!(e.code, "recording_in_progress", "{e:?}");
            assert!(e.message.contains(&job_id), "{}", e.message);
            assert!(e.message.contains("cancel_job"), "{}", e.message);
        }

        // start_recording and the calibration refuse the same way.
        let e = d.call("start_recording", json!({})).unwrap_err();
        assert_eq!(e.code, "recording_in_progress", "{e:?}");
        assert!(e.message.contains(&job_id), "{}", e.message);
        let e = d.call("run_latency_calibration", json!({})).unwrap_err();
        assert_eq!(e.code, "recording_in_progress", "{e:?}");
        assert!(e.message.contains(&job_id), "{}", e.message);

        // The running take is still the same job afterwards.
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("running"), "{st:?}");
        d.call("cancel_job", json!({"job_id": job_id})).unwrap();
    }

    /// C-260: swapping the project (`new_project`) or the engine
    /// (`attach_engine`, what `set_audio_device`/`set_audio_config`
    /// ride) ends a running take with `error` — it can never land into
    /// the wrong project or engine.
    #[cfg(feature = "ml")]
    #[test]
    fn project_or_engine_swap_ends_the_take() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, _renderer, track, _slot) = capture_rig(&tmp);

        // Project swap: the take ends error before it can land into
        // the outgoing project.
        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 4}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let scratch = capture_wav(&d, &job_id);
        d.call("new_project", json!({})).unwrap();
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("error"), "{st:?}");
        assert!(st["error"].as_str().unwrap().contains("retry"), "{st:?}");
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");
        // The take had started playback — the restore handed it back.
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(false), "{t:?}");

        // Engine swap: same ending.
        let (track, _slot, _seeded) = seed_track(&mut d, "starter_kit");
        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 4}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let scratch = capture_wav(&d, &job_id);
        let (handle2, _renderer2) = rdaw_engine::channel(48_000);
        d.attach_engine(handle2, 48_000);
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("error"), "{st:?}");
        assert!(st["error"].as_str().unwrap().contains("retry"), "{st:?}");
        assert!(!scratch.exists(), "scratch WAV left behind: {scratch:?}");
        let t = d.call("get_transport", json!({})).unwrap().value;
        assert_eq!(t["playing"], json!(false), "{t:?}");
    }

    /// C-260: the harvest runs on the next dispatch — a take always
    /// over-captures a little before `stop_recording` lands, so the
    /// scratch WAV is trimmed to exactly `bars` bars and the tail can
    /// never add notes to the landing.
    #[cfg(feature = "ml")]
    #[test]
    fn late_harvest_trims_the_take() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, renderer, track, _slot) = capture_rig(&tmp);
        let (quit, render) = spawn_renderer(renderer);

        // One bar at 120 BPM = 2.0 s — the fixture's hits continue well
        // past it (0.5 s spacing), so the over-captured tail is full of
        // hits a missing trim would land past tick 3840.
        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 1}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        // Let the take run well past its bar before anyone polls.
        thread::sleep(Duration::from_millis(500));
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");

        let pattern_id = st["result"]["pattern_id"].as_str().unwrap();
        let notes = pattern_notes(&mut d, pattern_id);
        assert!(!notes.is_empty(), "the take landed no notes: {st:?}");
        for n in &notes {
            assert!(
                n["start"].as_u64().unwrap() <= 3_840,
                "a tail hit landed past bar 1: {n:?}"
            );
        }

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-260 FIX 1: a `play` arriving on the very call whose harvest
    /// lands a finished take must still reach the engine. The harvest's
    /// restore stopped the engine; if the served command diffs against
    /// the pre-harvest `before` (playing==playing → nothing sent), the
    /// next sync flips `playing` back to false and the Play is lost.
    /// Nobody polls `job_status` here — the take's own frame counter
    /// (read in-module, no dispatch) proves it crossed `target` first.
    #[cfg(feature = "ml")]
    #[test]
    fn play_on_the_call_that_harvests_a_take_still_plays() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, renderer, track, _slot) = capture_rig(&tmp);
        let (quit, render) = spawn_renderer(renderer);
        d.call("set_playhead", json!({"ticks": 3_840})).unwrap();
        wait_transport(
            &mut d,
            "the locate did not publish",
            Duration::from_secs(3),
            |t| t["playhead_ticks"] == json!(3_840),
        );

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "record_bars": 1}),
            )
            .unwrap()
            .value;
        let job_id = v["job_id"].as_str().expect("job_id").to_string();
        let start_tick = d.call("get_transport", json!({})).unwrap().value["playhead_ticks"]
            .as_u64()
            .unwrap();

        // Let the take cross its target WITHOUT any dispatch — a poll
        // would run the harvest early and this test needs the `play`
        // call itself to be the harvesting call.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let done = d.capture.as_ref().is_some_and(|j| {
                j.recording
                    .as_ref()
                    .is_some_and(|r| r.captured_frames() >= j.target)
            });
            if done {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the take never reached its target"
            );
            thread::sleep(Duration::from_millis(5));
        }

        // The call that harvests the take: the restore inside stops the
        // engine, then Play must still be sent.
        d.call("play", json!({})).unwrap();

        // The take's job parked `done` through that same call...
        let st = d
            .call("job_status", json!({"job_id": job_id}))
            .unwrap()
            .value;
        assert_eq!(st["state"], json!("done"), "{st:?}");

        // ...and the engine is really rolling again — playing stays
        // true and the playhead advances past the take's start (the
        // post-restore position), not just the core's intent flag.
        let t = wait_transport(
            &mut d,
            "play on the harvesting call was lost",
            Duration::from_secs(3),
            |t| {
                t["playing"] == json!(true)
                    && t["playhead_ticks"].as_u64().unwrap_or(0) > start_tick
            },
        );
        assert_eq!(t["playing"], json!(true), "{t:?}");
        assert!(t["playhead_ticks"].as_u64().unwrap() > start_tick, "{t:?}");

        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");
    }

    /// C-260: the scratch WAV is removed on EVERY exit path — cancel,
    /// `stop`, a project swap, a finished take, and a dispatcher drop
    /// mid-take — checked by each take's own path (parallel tests
    /// share the pid; a /tmp glob was flaky).
    #[cfg(feature = "ml")]
    #[test]
    fn every_exit_path_removes_the_scratch_wav() {
        fn arm(d: &mut Dispatcher, track: &str) -> (String, PathBuf) {
            let v = d
                .call(
                    "beatbox_to_pattern",
                    json!({"track": track, "record_bars": 4}),
                )
                .unwrap()
                .value;
            let job_id = v["job_id"].as_str().expect("job_id").to_string();
            let wav = capture_wav(d, &job_id);
            (job_id, wav)
        }
        fn assert_gone(wav: &PathBuf) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while wav.exists() {
                assert!(
                    Instant::now() < deadline,
                    "scratch WAV left behind: {wav:?}"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }

        let tmp = tempfile::TempDir::new().unwrap();
        let (mut d, renderer, track, _slot) = capture_rig(&tmp);

        // cancel_job.
        let (job_id, wav) = arm(&mut d, &track);
        d.call("cancel_job", json!({"job_id": job_id})).unwrap();
        assert_gone(&wav);

        // transport stop.
        let (_job_id, wav) = arm(&mut d, &track);
        d.call("stop", json!({})).unwrap();
        assert_gone(&wav);

        // project swap.
        let (_job_id, wav) = arm(&mut d, &track);
        d.call("new_project", json!({})).unwrap();
        assert_gone(&wav);

        // A finished take (reseed the kit track on the new project).
        let (track, _slot, _seeded) = seed_track(&mut d, "starter_kit");
        let (job_id, wav) = arm(&mut d, &track);
        let (quit, render) = spawn_renderer(renderer);
        let st = wait_capture(&mut d, &job_id);
        assert_eq!(st["state"], json!("done"), "{st:?}");
        assert_gone(&wav);
        quit.store(true, Ordering::Relaxed);
        render.join().expect("render thread");

        // A dispatcher dropped mid-take.
        let (mut d2, _renderer2, track2, _slot2) = capture_rig(&tmp);
        let (_job_id, wav) = arm(&mut d2, &track2);
        drop(d2);
        assert_gone(&wav);
    }

    /// C-256 b): every failure mode teaches the fix (no model needed —
    /// the tempdir `models_dir` is empty): a synth track lists the kit
    /// ids, both sources is invalid_args, record_bars with no engine is
    /// engine_required naming import_audio, and an unknown audio id
    /// lists the imported ids. Each error leaves project + undo
    /// untouched.
    #[cfg(feature = "ml")]
    #[test]
    fn beatbox_to_pattern_errors_teach_the_fix() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("tone.wav");
        write_wav16(&wav, 48_000, &vec![16_384i16; 4_800]);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        let audio = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let kit = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "starter_kit"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let synth = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "synth_basic"}),
            )
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        let project0 = d.call("get_context", json!({})).unwrap().value["project"].clone();
        let undo0 = undo_depth(&mut d);

        // A synth track is not a kit — the error lists the kit ids.
        let e = d
            .call(
                "beatbox_to_pattern",
                json!({"track": synth, "audio": audio}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains(&kit), "{}", e.message);

        // audio + record_bars together → invalid_args.
        let e = d
            .call(
                "beatbox_to_pattern",
                json!({"track": kit, "audio": audio, "record_bars": 4}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");

        // record_bars with no engine attached → engine_required; the
        // error says to import instead.
        let e = d
            .call(
                "beatbox_to_pattern",
                json!({"track": kit, "record_bars": 4}),
            )
            .unwrap_err();
        assert_eq!(e.code, "engine_required", "{e:?}");
        assert!(e.message.contains("import_audio"), "{}", e.message);
        assert!(e.message.contains("beatbox_to_pattern"), "{}", e.message);

        // Unknown audio id → the imported ids are listed.
        let e = d
            .call(
                "beatbox_to_pattern",
                json!({"track": kit, "audio": "bogus"}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");
        assert!(e.message.contains(&audio), "{}", e.message);

        // Every error above left the project and the undo stack
        // untouched.
        let project1 = d.call("get_context", json!({})).unwrap().value["project"].clone();
        assert_eq!(project0, project1, "an error changed the project");
        assert_eq!(undo_depth(&mut d), undo0, "an error pushed an undo step");
    }

    /// C-256 c): the spectral-only path — a dispatcher whose
    /// `models_dir` is an empty tempdir (no CLAP, so no zero-shot
    /// pass) still lands the fixture with labeler "spectral" and
    /// ≥ 85 % of hits on the right pad.
    #[cfg(feature = "ml")]
    #[test]
    fn beatbox_to_pattern_spectral_only_still_lands() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("beatbox.wav");
        let expected = beatbox_wav(&wav);
        assert_eq!(expected.len(), 32);
        let mut d = Dispatcher::new_ml(
            Core::new(),
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );
        d.call("set_tempo", json!({"bpm": 120})).unwrap();
        let (audio, track, _, _) = beatbox_setup(&mut d, &wav);

        let v = d
            .call(
                "beatbox_to_pattern",
                json!({"track": track, "audio": audio}),
            )
            .unwrap()
            .value;
        assert_eq!(v["labeler"], json!("spectral"), "{v:?}");
        let pattern_id = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let correct = beatbox_correct(&mut d, &pattern_id, &expected);
        println!("beatbox_to_pattern: correct {correct}/32 (labeler spectral)");
        assert!(
            correct * 100 >= 85 * 32,
            "{correct}/32 correct, need ≥ 85% (labeler spectral)"
        );
    }

    /// M14-5: `import_taste` → `set_active_taste` → `get_taste` through
    /// the agent tool surface against a file-backed store — and a
    /// fresh dispatcher on the same dir sees the persisted active
    /// profile (docs/milestones.md M14 "Import → active → the agent's
    /// get_taste returns it").
    #[test]
    fn import_taste_set_active_get_taste_via_agent_tools() {
        let tmp = tempfile::TempDir::new().unwrap();
        let taste_dir = tmp.path().join("taste");
        // The eval fixture is a real .taste: name "Eval taste", 2 notes.
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../evals/fixtures/taste/fixture.taste");
        let new_dispatcher = |taste: PathBuf| {
            let mut core = Core::new();
            core.set_taste_dir(taste).expect("set_taste_dir");
            Dispatcher::new_ml(
                core,
                None,
                OriginKind::Agent,
                ml::MlDirs {
                    models_dir: tmp.path().join("models"),
                    index_dir: tmp.path().join("index"),
                },
            )
        };
        let mut d = new_dispatcher(taste_dir.clone());

        // All three tools are on the agent tool list the MCP/ws
        // transports serve.
        for name in ["import_taste", "set_active_taste", "get_taste"] {
            assert!(
                d.tools().iter().any(|t| t.name == name),
                "agent tool list must contain {name}"
            );
        }

        let v = d
            .call("import_taste", json!({"path": fixture.to_string_lossy()}))
            .unwrap()
            .value;
        let profile_id = v["profile_id"].as_str().expect("profile_id").to_string();
        assert_eq!(v["name"], json!("Eval taste"));

        d.call("set_active_taste", json!({"profile_id": profile_id}))
            .unwrap();

        let t = d.call("get_taste", json!({})).unwrap().value;
        assert_eq!(t["active"]["id"], json!(profile_id));
        assert_eq!(t["active"]["name"], json!("Eval taste"));
        assert_eq!(
            t["active"]["notes"],
            json!(["likes hats at ~60% velocity", "swing around 0.6"])
        );

        // Persisted: a second dispatcher on the same dir opens the
        // same active profile.
        let mut d2 = new_dispatcher(taste_dir);
        let t2 = d2.call("get_taste", json!({})).unwrap().value;
        assert_eq!(t2["active"]["id"], json!(profile_id));
        assert_eq!(t2["active"]["name"], json!("Eval taste"));
    }

    /// M14-5 (ml): keeping a kit slot folds the pad samples' indexed
    /// embeddings into the track role's sound centroid. Paths feed the
    /// lookup only — `get_taste` and the exported `.taste` carry no
    /// path string.
    #[cfg(feature = "ml")]
    #[test]
    fn keep_kit_pattern_records_sound_centroid() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut core = Core::new_empty();
        core.set_taste_dir(tmp.path().join("taste")).unwrap();
        let mut d = Dispatcher::new_ml(
            core,
            None,
            OriginKind::Agent,
            ml::MlDirs {
                models_dir: tmp.path().join("models"),
                index_dir: tmp.path().join("index"),
            },
        );

        // A wav imported into the project becomes a kit pad's sample
        // via the slicer → kit conversion — the command path that
        // writes audio-id pad samples.
        let wav = tmp.path().join("fav_kick.wav");
        write_wav16(&wav, 48_000, &vec![8_000i16; 4_800]);
        let audio_id = d
            .call("import_audio", json!({"path": wav.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let track = d
            .call("add_track", json!({"kind": "instrument"}))
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();
        d.call(
            "set_instrument",
            json!({"track": track, "preset": "slicer", "audio": audio_id}),
        )
        .unwrap();
        d.call("slicer_to_kit", json!({"track": track})).unwrap();
        d.call("set_track_role", json!({"track": track, "role": "drums"}))
            .unwrap();
        let slot = d
            .call("create_pattern", json!({"track": track}))
            .unwrap()
            .value["slot_id"]
            .as_str()
            .unwrap()
            .to_string();

        // The index that "knows" the pad's sample: keyed by the media
        // dir — the lookup only needs the path → vector map, so the
        // blob's folder stands in for the library folder.
        let blob = d.core.audio_path(&audio_id).expect("blob on disk");
        let rel = blob
            .strip_prefix(d.core.media_dir())
            .expect("blob under the media dir")
            .to_path_buf();
        let mut emb = [0.0f32; rdaw_ml::EMBED_DIM];
        emb[0] = 0.75;
        ml::inject_index(
            &d.ml,
            d.core.media_dir().to_path_buf(),
            rdaw_ml::FolderIndex::from_embeddings(vec![(rel, emb)]),
        );

        let ok = d
            .call("set_keeper", json!({"slot": slot, "index": 0}))
            .unwrap();
        assert_eq!(ok.value["keeper"], json!(0));

        let t = d.call("get_taste", json!({})).unwrap().value;
        let n = t["active"]["stats"]["sound_centroids"]["drums"]["n"]
            .as_u64()
            .unwrap_or(0);
        assert!(n >= 1, "the kept kit's samples must record: {t:?}");

        // No path leaks into get_taste or an exported .taste file.
        let t_str = serde_json::to_string(&t).unwrap();
        let tmp_str = tmp.path().to_string_lossy().into_owned();
        assert!(!t_str.contains(&tmp_str), "{t_str}");
        assert!(!t_str.contains(".wav"), "{t_str}");
        let out = tmp.path().join("out.taste");
        d.call("export_taste", json!({"path": out.to_string_lossy()}))
            .unwrap();
        let file = std::fs::read_to_string(&out).unwrap();
        for leak in [&tmp_str, ".wav", "fav_kick"] {
            assert!(!file.contains(leak), "export leaks {leak:?}:\n{file}");
        }
    }

    #[test]
    fn resynthesize_note_lands_in_one_undo_and_errors_teach_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let wav_path = tmp.path().join("piano_c4.wav");
        let sr = 48_000u32;
        let f0 = 261.6256f64;
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: sr,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&wav_path, spec).unwrap();
            for i in 0..(sr / 2) {
                let t = i as f64 / f64::from(sr);
                let mut s = 0.0;
                for k in 1..=6 {
                    let kf = k as f64;
                    let amp = 0.45 / kf;
                    let tau = 0.45 / (1.0 + 0.2 * (kf - 1.0));
                    s += amp * (-t / tau).exp() * (2.0 * std::f64::consts::PI * kf * f0 * t).sin();
                }
                w.write_sample(s as f32).unwrap();
            }
            w.finalize().unwrap();
        }
        let orig_bytes = std::fs::read(&wav_path).unwrap();

        let mut d = Dispatcher::new(Core::new(), None, OriginKind::User);
        let imp = d
            .call("import_audio", json!({"path": wav_path.to_string_lossy()}))
            .unwrap()
            .value;
        let audio_id = imp["audio_id"].as_str().unwrap().to_string();
        let tr = d
            .call("add_track", json!({"kind": "audio", "name": "Piano"}))
            .unwrap()
            .value;
        let track_id = tr["track_id"].as_str().unwrap().to_string();
        let clip = d
            .call(
                "add_audio_clip",
                json!({"track": track_id, "audio": audio_id, "start": 0}),
            )
            .unwrap()
            .value;
        let clip_id = clip["clip_id"].as_str().unwrap().to_string();
        let tracks_before = d.core.project().tracks.len();

        let res = d
            .call("resynthesize_note", json!({"audio": clip_id}))
            .unwrap();
        assert!(res.changed);
        let v = res.value;
        assert!(v["audio_id"].as_str().is_some(), "{v:?}");
        assert!(v["track_id"].as_str().is_some(), "{v:?}");
        let measured_f0 = v["f0_hz"].as_f64().unwrap();
        assert!((measured_f0 - f0).abs() < 2.0, "f0_hz={measured_f0}");
        assert!(v["partials"].as_u64().unwrap() >= 6, "{v:?}");
        assert_eq!(v["ruler"]["passed"], json!(true), "{v:?}");
        assert!(v["summary"].as_str().unwrap().contains("piano_c4"));

        // New track named "Resynth: piano_c4" landed and source file untouched.
        let proj = d.core.project();
        assert_eq!(proj.tracks.len(), tracks_before + 1);
        assert_eq!(proj.tracks.last().unwrap().name, "Resynth: piano_c4");
        assert_eq!(std::fs::read(&wav_path).unwrap(), orig_bytes);

        // One undo removes the resynth track.
        d.call("undo", json!({})).unwrap();
        assert_eq!(d.core.project().tracks.len(), tracks_before);

        // Errors teach the fix: unknown audio id lists valid ids.
        let err = d
            .call("resynthesize_note", json!({"audio": "bogus"}))
            .unwrap_err();
        assert!(err.message.contains(&audio_id), "{}", err.message);

        // Silent audio explains why pitch detection failed.
        let silent_path = tmp.path().join("silent.wav");
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: sr,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&silent_path, spec).unwrap();
            for _ in 0..(sr / 2) {
                w.write_sample(0.0f32).unwrap();
            }
            w.finalize().unwrap();
        }
        let s_id = d
            .call(
                "import_audio",
                json!({"path": silent_path.to_string_lossy()}),
            )
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let err = d
            .call("resynthesize_note", json!({"audio": s_id}))
            .unwrap_err();
        assert!(
            err.message.contains("pitch") && err.message.contains("range"),
            "{}",
            err.message
        );
    }

    #[test]
    fn resynth_instrument_lands_in_one_undo_and_auditions() {
        let tmp = tempfile::tempdir().unwrap();
        let wav_path = tmp.path().join("harp_c4.wav");
        let sr = 48_000u32;
        let f0 = 261.6256f64;
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: sr,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&wav_path, spec).unwrap();
            for i in 0..(sr / 2) {
                let t = i as f64 / f64::from(sr);
                let mut s = 0.0;
                for k in 1..=6 {
                    let kf = k as f64;
                    s += (0.4 / kf)
                        * (-t / 0.4).exp()
                        * (2.0 * std::f64::consts::PI * kf * f0 * t).sin();
                }
                w.write_sample(s as f32).unwrap();
            }
            w.finalize().unwrap();
        }
        let orig_bytes = std::fs::read(&wav_path).unwrap();

        let mut d = Dispatcher::new(Core::new(), None, OriginKind::User);
        let audio_id = d
            .call("import_audio", json!({"path": wav_path.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let tracks_before = d.core.project().tracks.len();

        let res = d
            .call("resynth_instrument", json!({"audio": audio_id}))
            .unwrap();
        assert!(res.changed);
        let v = res.value;
        let track_id = v["track_id"].as_str().unwrap().to_string();
        assert!(v["attack_audio_id"].as_str().is_some(), "{v:?}");
        assert!(v["pattern_id"].as_str().is_some(), "{v:?}");
        assert_eq!(v["root_key"], json!(60), "{v:?}");
        assert_eq!(std::fs::read(&wav_path).unwrap(), orig_bytes);

        // Auditioning a transposed key (G4 = 67) succeeds.
        d.call(
            "audition_note",
            json!({"track": track_id, "key": 67, "vel": 0.8}),
        )
        .unwrap();

        // One undo removes the new instrument track.
        d.call("undo", json!({})).unwrap();
        assert_eq!(d.core.project().tracks.len(), tracks_before);

        // Bad audio id lists valid ids.
        let err = d
            .call("resynth_instrument", json!({"audio": "nope"}))
            .unwrap_err();
        assert!(err.message.contains(&audio_id), "{}", err.message);
    }

    #[test]
    fn sculpt_resynth_and_morph_undo_in_one_step_and_errors_teach_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let make_wav = |name: &str, f0: f64| {
            let path = tmp.path().join(name);
            let sr = 48_000u32;
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: sr,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for i in 0..(sr / 2) {
                let t = i as f64 / f64::from(sr);
                let s = 0.4 * (-t / 0.35).exp() * (2.0 * std::f64::consts::PI * f0 * t).sin()
                    + 0.2 * (-t / 0.25).exp() * (2.0 * std::f64::consts::PI * 2.0 * f0 * t).sin();
                w.write_sample(s as f32).unwrap();
            }
            w.finalize().unwrap();
            path
        };
        let wav_a = make_wav("note_a.wav", 261.6256);
        let wav_b = make_wav("note_b.wav", 329.6276);
        let bytes_b = std::fs::read(&wav_b).unwrap();

        let mut d = Dispatcher::new(Core::new(), None, OriginKind::User);
        let aid_a = d
            .call("import_audio", json!({"path": wav_a.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();
        let aid_b = d
            .call("import_audio", json!({"path": wav_b.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();

        let track_id = d
            .call("resynth_instrument", json!({"audio": aid_a}))
            .unwrap()
            .value["track_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Sculpt brightness + decay + partial gain + freeze in ONE undo step.
        let s = d
            .call(
                "sculpt_resynth",
                json!({
                    "track": track_id,
                    "brightness": 6.0,
                    "decay_stretch": 2.0,
                    "freeze_sec": 0.1,
                    "partial_gains": [{"index": 0, "gain": 2.0}]
                }),
            )
            .unwrap();
        assert!(s.changed);
        assert_eq!(s.value["brightness"], json!(6.0));
        assert_eq!(s.value["decay_stretch"], json!(2.0));

        // Undo reverts all sculpted fields in ONE step.
        d.call("undo", json!({})).unwrap();
        let proj = d.core.project();
        let tr = proj.tracks.iter().find(|t| t.id == track_id).unwrap();
        let TrackKind::Instrument {
            instrument: Instrument::Resynth { model },
        } = &tr.kind
        else {
            panic!("expected resynth");
        };
        assert_eq!(model.brightness, 0.0);
        assert_eq!(model.decay_stretch, 1.0);
        assert!(model.freeze_sec.is_none());
        assert_eq!(model.partials[0].gain, 1.0);

        // Set morph target lands in ONE undo step and leaves source untouched.
        let m = d
            .call(
                "set_resynth_morph_target",
                json!({"track": track_id, "audio": aid_b, "amount": 0.6}),
            )
            .unwrap();
        assert!(m.changed);
        assert_eq!(m.value["target_name"], json!("note_b"));
        assert_eq!(std::fs::read(&wav_b).unwrap(), bytes_b);

        d.call("undo", json!({})).unwrap();
        let proj = d.core.project();
        let tr = proj.tracks.iter().find(|t| t.id == track_id).unwrap();
        let TrackKind::Instrument {
            instrument: Instrument::Resynth { model },
        } = &tr.kind
        else {
            panic!("expected resynth");
        };
        assert!(model.morph_target.is_none());

        // Errors teach the fix: out-of-range brightness names range; bad index names count.
        let err = d
            .call(
                "sculpt_resynth",
                json!({"track": track_id, "brightness": 99.0}),
            )
            .unwrap_err();
        assert!(
            err.message.contains("-12") && err.message.contains("12"),
            "{}",
            err.message
        );

        let err = d
            .call(
                "sculpt_resynth",
                json!({"track": track_id, "partial_gains": [{"index": 999, "gain": 1.0}]}),
            )
            .unwrap_err();
        assert!(err.message.contains("partials"), "{}", err.message);
    }

    #[test]
    fn match_synth_beats_first_guess_by_2x_and_undoes_in_one_step() {
        let tmp = tempfile::tempdir().unwrap();
        let sr = 48_000u32;

        // Render a target note directly from Osmium with known distinctive params
        // (square wave, low resonant filter, fast pluck decay).
        let mut d = Dispatcher::new(Core::new(), None, OriginKind::User);
        let tr = d
            .call(
                "add_track",
                json!({"kind": "instrument", "instrument_preset": "osmium", "name": "Osmium"}),
            )
            .unwrap()
            .value;
        let track_id = tr["track_id"].as_str().unwrap().to_string();
        let base_params = d.core.validate_osmium_track(&track_id).unwrap();

        let mut truth_params = base_params.clone();
        truth_params.insert("wave".to_string(), 2.0); // square
        truth_params.insert("cutoff_hz".to_string(), 500.0);
        truth_params.insert("resonance".to_string(), 0.6);
        truth_params.insert("filter_env_oct".to_string(), 3.0);
        truth_params.insert("filt_decay_ms".to_string(), 110.0);
        truth_params.insert("filt_sustain".to_string(), 0.1);
        truth_params.insert("amp_decay_ms".to_string(), 160.0);
        truth_params.insert("amp_sustain".to_string(), 0.15);
        truth_params.insert("os_osc2_level".to_string(), 0.0);
        truth_params.insert("os_sub_level".to_string(), 0.35);
        truth_params.insert("os_drift".to_string(), 0.0);
        truth_params.insert("os_spread".to_string(), 0.0);

        let target_samples =
            crate::match_synth::render_osmium_note(&truth_params, 60, 0.0, (sr / 2) as usize, sr);
        let wav_path = tmp.path().join("osmium_target.wav");
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: sr,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&wav_path, spec).unwrap();
            for &s in &target_samples {
                w.write_sample(s).unwrap();
            }
            w.finalize().unwrap();
        }
        let orig_bytes = std::fs::read(&wav_path).unwrap();

        let audio_id = d
            .call("import_audio", json!({"path": wav_path.to_string_lossy()}))
            .unwrap()
            .value["audio_id"]
            .as_str()
            .unwrap()
            .to_string();

        let res = d
            .call(
                "match_synth",
                json!({"track": track_id, "target": audio_id, "max_renders": 64, "seed": 42}),
            )
            .unwrap();
        assert!(res.changed);
        let v = res.value;
        let before = v["distance_before"].as_f64().unwrap();
        let after = v["distance_after"].as_f64().unwrap();
        assert_eq!(v["ruler_passed"], json!(true), "{v:?}");
        assert!(v["renders"].as_u64().unwrap() <= 64, "{v:?}");
        assert!(
            before >= 2.0 * after,
            "expected match_synth distance_after ({after:.3}) <= 0.5x distance_before ({before:.3})"
        );
        assert_eq!(std::fs::read(&wav_path).unwrap(), orig_bytes);

        // One undo restores all Osmium params back to default.
        d.call("undo", json!({})).unwrap();
        let restored = d.core.validate_osmium_track(&track_id).unwrap();
        assert_eq!(restored, base_params);

        // Non-Osmium track error tells the user/LLM how to load Osmium.
        let drums_id = d.core.project().tracks[0].id.clone();
        let err = d
            .call(
                "match_synth",
                json!({"track": drums_id, "target": audio_id}),
            )
            .unwrap_err();
        assert!(err.message.contains("osmium"), "{}", err.message);
    }
}
