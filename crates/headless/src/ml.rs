//! Host-side ML state behind `download_model` and `ml_status`.
//!
//! Model downloads and per-folder embedding indexes run on worker
//! threads; the dispatcher only ever reads or writes the shared
//! [`MlState`] under a short mutex hold — it never decodes, embeds or
//! downloads itself, so a dispatch never blocks on a job. Workers
//! report through the [`rdaw_ml::IndexJob`]/[`rdaw_ml::Progress`]
//! channels the `rdaw-ml` API already provides, not through this
//! mutex, so the lock is only ever contended by quick snapshot writes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rdaw_analysis::{label_hits, DrumClass};
use rdaw_core::core::sample_kind;
use rdaw_core::{media, BeatHit, BeatLabel, CoreError, HumNote, Origin, StemSplit, StemTrack};
use rdaw_engine::decode_mono_prefix;
use rdaw_ml::{
    index_file_for, model_ready, resample_linear, spawn_index, BasicPitch, Clap, Demucs,
    DrumPrompts, Embedder, FolderIndex, IndexJob, IndexProgress, MlError, TranscribeOptions,
    CLAP_DRUM_MARGIN, DEMUCS_SR, EMBED_DIM, MAX_SAMPLES, STEMS,
};
use serde_json::{json, Value};

/// CLAP embeds mono 48 kHz audio (see [`Clap::embed_audio`]).
const EMBED_RATE: u32 = 48_000;
/// The model only ever sees its first [`MAX_SAMPLES`] of a 48 kHz
/// clip, so indexing decodes that window and no more — a long
/// recording can't allocate its whole length.
const CLAP_WINDOW_SECS: f64 = MAX_SAMPLES as f64 / EMBED_RATE as f64;
/// The model whose readiness gates library-folder indexing.
const INDEX_MODEL: &str = "clap";
/// `search_samples`' default result cap — mirrors core's
/// `SEARCH_DEFAULT_LIMIT` (the name-mode pass the dispatcher runs
/// first already range-checked the caller's `limit`).
const SEARCH_DEFAULT_LIMIT: u64 = 50;

/// Where [`MlState`] looks for models and writes index files —
/// injectable so tests can point both at tempdirs instead of the real
/// app-data dirs (`rdaw_ml::models_dir()` / `rdaw_ml::index_dir()`).
#[derive(Debug, Clone)]
pub(crate) struct MlDirs {
    /// Models root (`<dir>/<model>/…`), like `rdaw_ml::models_dir()`.
    pub models_dir: PathBuf,
    /// Index root (`<dir>/<hash>.ridx`), like `rdaw_ml::index_dir()`.
    pub index_dir: PathBuf,
}

impl Default for MlDirs {
    fn default() -> Self {
        MlDirs {
            models_dir: rdaw_ml::models_dir(),
            index_dir: rdaw_ml::index_dir(),
        }
    }
}

/// Progress of one model download, as `ml_status` → `models[]` reports.
#[derive(Debug, Default)]
struct DownloadState {
    /// A worker thread is fetching files right now.
    running: bool,
    bytes_done: u64,
    bytes_total: u64,
    /// The last failure for this model — download or session load
    /// (see [`note_load_error`]) — kept until the next attempt or a
    /// successful load clears it.
    error: Option<String>,
    /// The worker thread + its stop flag — [`shutdown`] cancels and
    /// joins it so nothing fetches during teardown.
    handle: Option<JoinHandle<()>>,
    cancel: Option<Arc<AtomicBool>>,
}

/// A folder's index lifecycle, as `ml_status` → `indexing[].state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderState {
    /// No job yet — the model or runtime is missing.
    Idle,
    /// A `spawn_index` worker is building the index.
    Indexing,
    /// The build finished; the index is in [`MlState::indexes`].
    Ready,
    /// The build failed; `error` says why.
    Error,
    /// The build was cancelled mid-run.
    Cancelled,
}

impl FolderState {
    fn as_str(self) -> &'static str {
        match self {
            FolderState::Idle => "idle",
            FolderState::Indexing => "indexing",
            FolderState::Ready => "ready",
            FolderState::Error => "error",
            FolderState::Cancelled => "cancelled",
        }
    }
}

/// One library folder's index job + last-reported status.
struct FolderEntry {
    state: FolderState,
    /// The running worker; `None` once harvested or never started.
    job: Option<IndexJob>,
    /// Last progress snapshot — kept after the job is joined so a
    /// `ready`/`error` folder still reports its final counts.
    progress: IndexProgress,
    error: Option<String>,
}

/// Shared ML state: downloads, per-folder index jobs, and the finished
/// indexes (vibe search, C-222, reads [`MlState::indexes`]).
///
/// Locking discipline: hold the mutex only to copy or update fields —
/// never across a decode, embed, download or blocking join. Every
/// caller of [`harvest`] joins only `is_finished` jobs, which return
/// at once.
pub(crate) struct MlState {
    models_dir: PathBuf,
    index_dir: PathBuf,
    /// Canonical library folders, mirrored from the core after every
    /// add/remove (and at dispatcher creation) so a finishing download
    /// can kick indexing without a dispatch.
    folders: Vec<PathBuf>,
    /// Per-model download progress, by manifest name.
    downloads: HashMap<String, DownloadState>,
    /// Per-folder index state, by canonical folder path.
    indexing: BTreeMap<PathBuf, FolderEntry>,
    /// Finished indexes by canonical folder path — the corpus
    /// `search_samples`' vibe mode (C-222) scans.
    indexes: HashMap<PathBuf, Arc<FolderIndex>>,
    /// The cached CLAP text session vibe queries embed through —
    /// behind its own mutex, never inside the [`MlState`] lock, so a
    /// session load or an embedding can't stall `ml_status`.
    text: Arc<TextClap>,
    /// `split_stems` background jobs by `job_id`. At most one is ever
    /// [`JobPhase::Running`] — a second call while one runs is an
    /// error naming it.
    jobs: BTreeMap<String, StemsJob>,
    /// Monotonic counter behind `job_id` = `stems-<n>`.
    next_stems: u64,
    /// The cached HT-Demucs session, behind its own mutex — the
    /// worker takes it out for exclusive use during inference and
    /// puts it back, so a ~1 s graph compile never happens on the
    /// dispatch thread and repeat splits reuse it.
    demucs: Arc<Mutex<Option<Demucs>>>,
    /// The cached Basic Pitch session `hum_to_notes` transcribes
    /// through — same discipline as [`MlState::demucs`]: taken out
    /// under a short lock, transcribed unlocked, handed back.
    basic_pitch: Arc<Mutex<Option<BasicPitch>>>,
    /// The cached full CLAP session + embedded drum prompts
    /// `beatbox_hits` scores through — same discipline as
    /// [`MlState::basic_pitch`]: taken out under a short lock, used
    /// unlocked, handed back.
    clap_drums: Arc<Mutex<Option<ClapDrums>>>,
    /// The warm-thread handles `shared`/`preload_text` spawn — kept so
    /// [`shutdown`] can join them: a detached thread still loading an
    /// ONNX session when the process exits is a C++ teardown race
    /// (SIGSEGV/SIGBUS on quit or test exit).
    warm: Vec<JoinHandle<()>>,
    /// `true` once [`shutdown`] ran — `maybe_spawn`/`preload_text`
    /// refuse to start one more worker mid-teardown.
    closing: bool,
}

impl MlState {
    /// The finished folder indexes — `None` for folders still idle,
    /// indexing, failed or removed.
    pub(crate) fn indexes(&self) -> &HashMap<PathBuf, Arc<FolderIndex>> {
        &self.indexes
    }
}

/// The shared state the [`crate::dispatch::Dispatcher`] holds.
pub(crate) fn shared(dirs: MlDirs) -> Arc<Mutex<MlState>> {
    let text = Arc::new(TextClap::new(&dirs.models_dir));
    let state = Arc::new(Mutex::new(MlState {
        models_dir: dirs.models_dir.clone(),
        index_dir: dirs.index_dir.clone(),
        folders: Vec::new(),
        downloads: HashMap::new(),
        indexing: BTreeMap::new(),
        indexes: HashMap::new(),
        text: Arc::clone(&text),
        jobs: BTreeMap::new(),
        next_stems: 0,
        demucs: Arc::new(Mutex::new(None)),
        basic_pitch: Arc::new(Mutex::new(None)),
        clap_drums: Arc::new(Mutex::new(None)),
        warm: Vec::new(),
        closing: false,
    }));
    // A model already on disk warms its text session in the background
    // so the first vibe query doesn't eat the session load. The handle
    // is kept: [`shutdown`] joins it so the load can't outlive the
    // dispatcher into process exit.
    if model_ready(INDEX_MODEL, &dirs.models_dir) {
        let warmer = Arc::clone(&state);
        let join = std::thread::spawn(move || text.warm(&warmer));
        lock(&state).warm.push(join);
    }
    state
}

fn lock(state: &Arc<Mutex<MlState>>) -> std::sync::MutexGuard<'_, MlState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long [`shutdown`] waits for all ML workers in total before
/// giving up on the stragglers — long enough for a cancel-flagged
/// worker to reach its next boundary, short enough that a real app
/// quit is never held hostage (C-348). The app-quit path wraps this
/// in a larger outer bound (8 s — see `host::QUIT_SHUTDOWN_BOUND`) so
/// the lock acquisition never races the joins. A worker that ignores
/// its flag is left running: at quit the exiting process reclaims it,
/// in a test it's the caller's to release. Tests pass a smaller bound
/// to [`shutdown_bounded`].
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Dispatcher teardown ([`crate::dispatch::Dispatcher`]'s `Drop` and
/// `shutdown`, and the app quit hook):
/// every worker this module spawns runs C/C++ code (onnxruntime,
/// ureq/rustls) that must not still be live when the process exits —
/// a detached load racing static destructors is a SIGSEGV/SIGBUS on
/// quit. Sets `closing` so `maybe_spawn`/`preload_text` launch nothing
/// new, cancels every worker that takes a flag, then joins all of
/// them — bounded by [`SHUTDOWN_TIMEOUT`], never longer. Loops the
/// collect+join because a finishing download can have queued one last
/// warm/index worker in the previous round.
///
/// The state lock is only ever held to collect handles — workers take
/// it briefly for progress/outcome writes, so joins here can't
/// deadlock against them. Worker finishes are bounded: warm is a
/// session load, index/stems stop at the next file/chunk boundary,
/// and downloads check the flag per chunk — a stuck read returns an
/// error within the agent's `timeout_per_read`
/// (`crates/ml/src/download.rs`). Even so, a worker may outlive the
/// bound (a 30 s read timeout far exceeds the 5 s quit budget): then
/// this logs one line and returns — it never panics and never waits
/// past the deadline.
pub(crate) fn shutdown(state: &Arc<Mutex<MlState>>) {
    shutdown_bounded(state, SHUTDOWN_TIMEOUT);
}

/// [`shutdown`] with an explicit bound — tests inject a shorter one
/// instead of waiting out [`SHUTDOWN_TIMEOUT`].
fn shutdown_bounded(state: &Arc<Mutex<MlState>>, bound: Duration) {
    let deadline = Instant::now() + bound;
    loop {
        let (handles, index_jobs) = {
            let mut s = lock(state);
            s.closing = true;
            let mut handles: Vec<JoinHandle<()>> = std::mem::take(&mut s.warm);
            for d in s.downloads.values_mut() {
                if let Some(c) = &d.cancel {
                    c.store(true, Ordering::Relaxed);
                }
                if let Some(h) = d.handle.take() {
                    handles.push(h);
                }
            }
            for j in s.jobs.values_mut() {
                j.cancel.store(true, Ordering::Relaxed);
                if let Some(h) = j.handle.take() {
                    handles.push(h);
                }
            }
            // Cancel every index job BEFORE the first join — a worker
            // only sees its flag at a file boundary, so signalling them
            // all up front keeps the wait one boundary, not one per
            // folder.
            let index_jobs: Vec<IndexJob> = s
                .indexing
                .values_mut()
                .filter_map(|e| {
                    if let Some(job) = &e.job {
                        job.cancel();
                    }
                    e.job.take()
                })
                .collect();
            (handles, index_jobs)
        };
        if handles.is_empty() && index_jobs.is_empty() {
            return;
        }
        let mut still_running = join_within(handles, deadline).len();
        still_running += join_index_within(index_jobs, deadline).len();
        if still_running > 0 {
            eprintln!(
                "rdaw ml shutdown: {still_running} worker(s) still running after the {bound:?} bound — left running"
            );
            return;
        }
    }
}

/// Join each handle the moment it reports finished — an `is_finished`
/// join returns at once — polling the rest until `deadline`. Returns
/// the handles still running then; dropping a `JoinHandle` only
/// detaches its thread, so a caller giving up hangs on nothing.
fn join_within(handles: Vec<JoinHandle<()>>, deadline: Instant) -> Vec<JoinHandle<()>> {
    let mut pending = handles;
    loop {
        let mut left = Vec::new();
        for h in pending {
            if h.is_finished() {
                let _ = h.join();
            } else {
                left.push(h);
            }
        }
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        pending = left;
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// [`join_within`] for index jobs — `IndexJob::join` blocks, so it is
/// called only once `is_finished` says the wait is over. Leftovers are
/// returned and dropped: `IndexJob` has no `Drop` that joins, so
/// dropping it just detaches the worker thread (no `mem::forget`
/// needed).
fn join_index_within(jobs: Vec<IndexJob>, deadline: Instant) -> Vec<IndexJob> {
    let mut pending = jobs;
    loop {
        let mut left = Vec::new();
        for mut j in pending {
            if j.is_finished() {
                let _ = j.join();
            } else {
                left.push(j);
            }
        }
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        pending = left;
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Test-only: register a fake "download" worker under `name` so the
/// real collect+cancel+join path has something to tear down. With
/// `honour_cancel` the worker exits when shutdown sets its flag; with
/// `false` it ignores that flag and only exits once the returned
/// `release` flag is set — the bounded-shutdown test releases it after
/// asserting shutdown gave up on time. Returns `(release, finished)`;
/// `finished` is set by the worker on its way out.
#[cfg(test)]
pub(crate) fn inject_fake_download(
    state: &Arc<Mutex<MlState>>,
    name: &str,
    honour_cancel: bool,
) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (c, r, f) = (
        Arc::clone(&cancel),
        Arc::clone(&release),
        Arc::clone(&finished),
    );
    let handle = std::thread::spawn(move || {
        loop {
            if (honour_cancel && c.load(Ordering::Relaxed)) || r.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        f.store(true, Ordering::Relaxed);
    });
    lock(state).downloads.insert(
        name.to_string(),
        DownloadState {
            running: true,
            handle: Some(handle),
            cancel: Some(cancel),
            ..DownloadState::default()
        },
    );
    (release, finished)
}

/// Record a model *load* failure where `ml_status` → `models[].error`
/// reports the model's last failure: the `downloads` entry doubles as
/// the last-error slot — a load error means the on-disk files are
/// untrusted (e.g. a same-size corrupted file that `model_ready`'s
/// size check can't catch) and the fix is the same as for a failed
/// download, so the message names `download_model`. Called only from
/// load sites (never under the [`MlState`] lock itself); the lock is
/// held for the map write only.
fn note_load_error(state: &Arc<Mutex<MlState>>, name: &str, e: &MlError) {
    // A missing/unusable ONNX Runtime is an environment problem, not
    // corrupt model files — its own message already explains the fix,
    // and recording "re-run download_model" here would send callers
    // refetching ~460 MB for nothing.
    if matches!(e, MlError::RuntimeUnavailable { .. }) {
        return;
    }
    let mut s = lock(state);
    s.downloads.entry(name.to_string()).or_default().error = Some(format!(
        "the \"{name}\" model files failed to load: {e} — they may be corrupt or incomplete; re-run download_model {{\"name\":\"{name}\"}} to replace them"
    ));
}

/// Clear a recorded failure after a model load succeeded — the files
/// on disk proved good, so an earlier download or load error is stale.
fn clear_load_error(state: &Arc<Mutex<MlState>>, name: &str) {
    let mut s = lock(state);
    if let Some(d) = s.downloads.get_mut(name) {
        d.error = None;
    }
}

/// What `download_model` answers without starting a fetch: an in-flight
/// one is "downloading"; size-complete files are "ready" unless a load
/// error was recorded (same-size corruption) — then `None`, refetch.
fn settled_status(s: &MlState, name: &str, dir: &Path) -> Option<&'static str> {
    let d = s.downloads.get(name);
    if d.is_some_and(|d| d.running) {
        return Some("downloading");
    }
    (model_ready(name, dir) && d.is_none_or(|d| d.error.is_none())).then_some("ready")
}

/// `download_model`: validate the name (an unknown one errors listing
/// the manifest models). An in-flight fetch reports
/// `{"status":"downloading"}` — never spawning a second one. Otherwise
/// report `{"status":"ready"}` when every file is already on disk and
/// verified *and no failure is recorded* for the model: a recorded
/// download or session-load error means the files are untrusted (e.g.
/// a same-size corrupted file `model_ready`'s size check can't see),
/// so the fetch runs — it re-hashes each file and refetches only the
/// bad ones, which costs nothing for valid files. When the fetch
/// lands, indexing kicks off for the current library folders.
pub(crate) fn download_model(state: &Arc<Mutex<MlState>>, name: &str) -> Result<Value, CoreError> {
    let model = rdaw_ml::model(name).map_err(|e| CoreError::new("invalid_args", e.to_string()))?;
    let mut s = lock(state);
    // Once shutdown started, no new worker may launch — a fetch begun
    // mid-teardown would race the collect+join and outlive it.
    if s.closing {
        return Err(CoreError::new("closing", "the app is closing".to_string()));
    }
    let dir = s.models_dir.clone();
    if let Some(status) = settled_status(&s, &model.name, &dir) {
        return Ok(json!({ "status": status }));
    }
    let entry = s.downloads.entry(model.name.clone()).or_default();
    entry.running = true;
    entry.bytes_done = 0;
    // Pre-fill the manifest total so `ml_status` reports real bytes
    // before the first progress callback lands.
    entry.bytes_total = model.files.iter().map(|f| f.size).sum();
    entry.error = None;

    let cancel = Arc::new(AtomicBool::new(false));
    let worker_state = Arc::clone(state);
    let worker_dir = dir;
    let worker_name = model.name.clone();
    let worker_cancel = Arc::clone(&cancel);
    let handle = std::thread::spawn(move || {
        let progress_state = Arc::clone(&worker_state);
        let progress_name = worker_name.clone();
        let mut progress = move |p: rdaw_ml::Progress| {
            let mut s = progress_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = s.downloads.get_mut(&progress_name) {
                d.bytes_done = p.bytes_done;
                d.bytes_total = p.bytes_total;
            }
        };
        let result =
            rdaw_ml::download_model(&worker_name, &worker_dir, &mut progress, &worker_cancel);
        {
            let mut s = worker_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = s.downloads.get_mut(&worker_name) {
                d.running = false;
                d.error = result.as_ref().err().map(|e| e.to_string());
            }
        }
        // A fresh model landing unblocks every pending folder index —
        // kick without waiting for the next dispatch.
        if result.is_ok() {
            maybe_spawn(&worker_state);
            // A fresh CLAP also unblocks vibe queries — warm the
            // cached text session off-thread so the first search
            // doesn't eat the session load.
            if worker_name == INDEX_MODEL {
                preload_text(&worker_state);
            }
        }
    });
    // Kept so `shutdown` can cancel + join — a fetching worker must
    // not outlive the dispatcher into process exit.
    entry.handle = Some(handle);
    entry.cancel = Some(cancel);
    Ok(json!({ "status": "downloading" }))
}

/// `ml_status`: an instant snapshot — the runtime flag, one entry per
/// manifest model, one entry per library folder. Finished jobs are
/// harvested first so the report is current; running ones contribute
/// their live progress. Never waits on anything. `Result` so the
/// `ml_stub` fallback can share the signature (it always errs).
pub(crate) fn status(state: &Arc<Mutex<MlState>>) -> Result<Value, CoreError> {
    // OnceLock'd after the first call; kept out of the mutex so a slow
    // one-time dylib load never stalls another lock holder.
    let runtime_available = rdaw_ml::runtime_available();
    let mut s = lock(state);
    harvest(&mut s);
    let models: Vec<Value> = rdaw_ml::models()
        .iter()
        .map(|m| {
            let d = s.downloads.get(&m.name);
            let mut v = json!({
                "name": m.name,
                "ready": model_ready(&m.name, &s.models_dir),
                "downloading": d.is_some_and(|d| d.running),
                "bytes_done": d.map_or(0, |d| d.bytes_done),
                "bytes_total": d.map_or(0, |d| d.bytes_total),
            });
            if let Some(error) = d.and_then(|d| d.error.as_ref()) {
                v["error"] = json!(error);
            }
            v
        })
        .collect();
    let indexing: Vec<Value> = s
        .folders
        .iter()
        .map(|folder| {
            let mut v = match s.indexing.get(folder) {
                Some(e) => {
                    // A running job reports its live snapshot; a
                    // harvested one keeps the final counts it ended on.
                    let progress = e
                        .job
                        .as_ref()
                        .map_or_else(|| e.progress.clone(), IndexJob::progress);
                    json!({
                        "folder": folder,
                        "state": e.state.as_str(),
                        "done": progress.done,
                        "total": progress.total,
                        "failed": progress.failed,
                    })
                }
                None => json!({
                    "folder": folder,
                    "state": FolderState::Idle.as_str(),
                    "done": 0,
                    "total": 0,
                    "failed": 0,
                }),
            };
            if let Some(error) = s.indexing.get(folder).and_then(|e| e.error.as_ref()) {
                v["error"] = json!(error);
            }
            v
        })
        .collect();
    Ok(json!({
        "runtime_available": runtime_available,
        "models": models,
        "indexing": indexing,
    }))
}

/// Mirror the core's library folders into the shared state and
/// reconcile jobs: entries (and cached indexes) for removed folders
/// are dropped — a running job is cancelled first — and one job is
/// spawned per new folder once the CLAP model is ready. Called after
/// `add_library_folder`/`remove_library_folder` commits and at
/// dispatcher creation; cheap enough to run on every `ml_status`.
pub(crate) fn sync_folders(state: &Arc<Mutex<MlState>>, folders: &[String]) {
    {
        let mut s = lock(state);
        s.folders = folders.iter().map(PathBuf::from).collect();
        drop_removed(&mut s);
        harvest(&mut s);
    }
    maybe_spawn(state);
}

/// `add_library_folder` on a folder already in the library: forget its
/// finished job so the next [`sync_folders`] re-indexes it (new files show
/// in vibe search; unchanged files reuse their cached embeddings). The old
/// index keeps serving searches until the new one lands. A running job, or
/// a folder with no job yet, is left alone.
pub(crate) fn rescan_folder(state: &Arc<Mutex<MlState>>, folder: &str) {
    let Ok(canon) = Path::new(folder).canonicalize() else {
        return;
    };
    let mut s = lock(state);
    harvest(&mut s);
    if s.indexing.get(&canon).is_some_and(|e| e.job.is_none()) {
        s.indexing.remove(&canon);
    }
}

/// The finished index for `folder` (matched by canonical path) —
/// `search_samples`' vibe mode reads these.
pub(crate) fn folder_index(state: &Arc<Mutex<MlState>>, folder: &Path) -> Option<Arc<FolderIndex>> {
    let canon = folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    lock(state).indexes().get(&canon).cloned()
}

/// `set_keeper`'s taste hook (C-268): the embedding a loaded folder
/// index stored for the pad sample file at `sample`. An absolute path
/// matches by stripping an indexed folder's prefix; a relative path
/// matches the index entries verbatim. `None` when no loaded index
/// holds the file — never an error. The path feeds the lookup only;
/// nothing of it is stored.
pub(crate) fn sample_embedding(state: &Arc<Mutex<MlState>>, sample: &Path) -> Option<Vec<f32>> {
    let s = lock(state);
    for (folder, index) in s.indexes() {
        let rel = if sample.is_absolute() {
            sample.strip_prefix(folder).ok()
        } else {
            Some(sample)
        };
        if let Some(v) = rel.and_then(|r| index.embedding_of(r)) {
            return Some(v.to_vec());
        }
    }
    None
}

/// Test seam (C-268): drops a ready index into [`MlState::indexes`]
/// without running a build — dispatcher tests inject
/// `FolderIndex::from_embeddings` corpora this way.
#[cfg(test)]
pub(crate) fn inject_index(state: &Arc<Mutex<MlState>>, folder: PathBuf, index: FolderIndex) {
    lock(state).indexes.insert(folder, Arc::new(index));
}

/// Cancel + drop entries (and their finished indexes) whose folder is
/// no longer in the library. Caller holds the lock. Cancelling is
/// best-effort: the worker stops at the next file boundary and its
/// on-disk index stays as it was.
fn drop_removed(s: &mut MlState) {
    let removed: Vec<PathBuf> = s
        .indexing
        .keys()
        .filter(|f| !s.folders.contains(f))
        .cloned()
        .collect();
    for folder in removed {
        if let Some(mut entry) = s.indexing.remove(&folder) {
            if let Some(job) = entry.job.take() {
                job.cancel();
            }
        }
        s.indexes.remove(&folder);
    }
}

/// Join finished index jobs and fold the outcome into the entry:
/// `ready` + the index into [`MlState::indexes`], `cancelled`, or
/// `error`. Only `is_finished` jobs are joined, so this never blocks.
/// Caller holds the lock.
fn harvest(s: &mut MlState) {
    let finished: Vec<PathBuf> = s
        .indexing
        .iter()
        .filter(|(_, e)| e.job.as_ref().is_some_and(IndexJob::is_finished))
        .map(|(f, _)| f.clone())
        .collect();
    for folder in finished {
        let Some(entry) = s.indexing.get_mut(&folder) else {
            continue;
        };
        let Some(mut job) = entry.job.take() else {
            continue;
        };
        let result = job.join();
        entry.progress = job.progress();
        match result {
            Ok(index) => {
                entry.state = FolderState::Ready;
                entry.error = None;
                s.indexes.insert(folder.clone(), Arc::new(index));
            }
            Err(MlError::Cancelled) => {
                entry.state = FolderState::Cancelled;
            }
            Err(e) => {
                entry.state = FolderState::Error;
                entry.error = Some(e.to_string());
            }
        }
    }
}

/// Spawn one index job per library folder that has none — when the
/// CLAP model files are all on disk and the ONNX runtime loads.
/// Two-phase so the (one-time, possibly slow) runtime check never
/// happens under the mutex. The download worker calls this when a
/// model lands so indexing starts without waiting for a dispatch.
fn maybe_spawn(state: &Arc<Mutex<MlState>>) {
    let (pending, models_dir, index_dir) = {
        let s = lock(state);
        if s.closing {
            return;
        }
        (
            s.folders
                .iter()
                .filter(|f| !s.indexing.contains_key(*f))
                .cloned()
                .collect::<Vec<_>>(),
            s.models_dir.clone(),
            s.index_dir.clone(),
        )
    };
    if pending.is_empty() || !model_ready(INDEX_MODEL, &models_dir) {
        return;
    }
    if !rdaw_ml::runtime_available() {
        return;
    }
    let mut s = lock(state);
    if s.closing {
        return;
    }
    for folder in pending {
        // Re-check under the lock: a racing sync may have removed the
        // folder (or spawned its job) since the first pass.
        if !s.folders.contains(&folder) || s.indexing.contains_key(&folder) {
            continue;
        }
        let index_file = index_file_in(&index_dir, &folder);
        let job = spawn_index(
            folder.clone(),
            index_file,
            ClapEmbedder::new(models_dir.join(INDEX_MODEL), Arc::clone(state)),
        );
        s.indexing.insert(
            folder,
            FolderEntry {
                state: FolderState::Indexing,
                job: Some(job),
                progress: IndexProgress::default(),
                error: None,
            },
        );
    }
}

/// The index file for `folder` under `index_dir`, using `rdaw-ml`'s
/// naming (`<blake3 of the canonical folder path>.ridx`) — identical
/// to [`index_file_for`] when `index_dir` is the default one.
fn index_file_in(index_dir: &Path, folder: &Path) -> PathBuf {
    index_dir.join(index_file_for(folder).file_name().unwrap_or_default())
}

/// Decodes audio files and embeds them with CLAP for
/// [`spawn_index`]'s [`Embedder`]. The `Clap` session loads lazily on
/// the job thread's first file — session setup compiles the ONNX
/// graphs and is expensive — then is reused for the rest of the
/// folder. `Clap::load_audio` so an index job never pays for the
/// unused ~126 MB text encoder.
struct ClapEmbedder {
    /// The `clap` model dir (`<models_dir>/clap`).
    dir: PathBuf,
    clap: Option<Clap>,
    /// Shared state so a load failure reaches `ml_status` →
    /// `models[].error`, not only the folder's `indexing[].error`.
    state: Arc<Mutex<MlState>>,
}

impl ClapEmbedder {
    fn new(dir: PathBuf, state: Arc<Mutex<MlState>>) -> Self {
        ClapEmbedder {
            dir,
            clap: None,
            state,
        }
    }
}

impl Embedder for ClapEmbedder {
    fn embed(&mut self, path: &Path) -> Result<[f32; EMBED_DIM], MlError> {
        if self.clap.is_none() {
            match Clap::load_audio(&self.dir) {
                Ok(clap) => {
                    self.clap = Some(clap);
                    clear_load_error(&self.state, INDEX_MODEL);
                }
                Err(e) => {
                    note_load_error(&self.state, INDEX_MODEL, &e);
                    return Err(e);
                }
            }
        }
        let mono = decode_mono_prefix(path, EMBED_RATE, CLAP_WINDOW_SECS)
            .map_err(|message| MlError::InvalidInput { message })?;
        self.clap.as_mut().expect("loaded above").embed_audio(&mono)
    }
}

// ---------------------------------------------------------------------------
// search_samples vibe/both (C-222): CLAP text query → cosine over the
// ready folder indexes, merged with core's name-mode results.
// ---------------------------------------------------------------------------

/// Warm the cached CLAP text session on a background thread so the
/// first vibe query usually finds it loaded (a query arriving sooner
/// waits out the in-flight load under the same mutex). The handle is
/// kept for [`shutdown`]; nothing spawns once it is closing.
fn preload_text(state: &Arc<Mutex<MlState>>) {
    let mut s = lock(state);
    if s.closing {
        return;
    }
    let text = s.text.clone();
    let warmer = Arc::clone(state);
    let join = std::thread::spawn(move || text.warm(&warmer));
    s.warm.push(join);
}

/// The lazily-loaded CLAP text session shared by `search_samples`
/// vibe queries. Lives behind its own mutex — deliberately OUTSIDE
/// the [`MlState`] lock — so a seconds-long first session compile or
/// an embedding never stalls `ml_status` (and a second loader just
/// waits out the in-flight one rather than compiling twice).
struct TextClap {
    /// The `clap` model dir (`<models_dir>/clap`).
    dir: PathBuf,
    /// `None` until first load; a failed load stays `None` so the next
    /// call retries.
    clap: Mutex<Option<Clap>>,
}

impl TextClap {
    fn new(models_dir: &Path) -> Self {
        TextClap {
            dir: models_dir.join(INDEX_MODEL),
            clap: Mutex::new(None),
        }
    }

    /// Loads the text session if it isn't loaded yet; errors (missing
    /// model files, unavailable ONNX runtime, corrupt bytes) leave the
    /// cache empty — the next `embed`/`warm` retries and reports the
    /// real error — and are recorded for `ml_status` → `models[].error`.
    fn warm(&self, state: &Arc<Mutex<MlState>>) {
        let mut guard = self.clap.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            match Clap::load_text(&self.dir) {
                Ok(clap) => {
                    *guard = Some(clap);
                    clear_load_error(state, INDEX_MODEL);
                }
                Err(e) => note_load_error(state, INDEX_MODEL, &e),
            }
        }
    }

    /// Embeds `text`, loading the session on first use. A load failure
    /// is recorded for `ml_status` → `models[].error` before propagating.
    fn embed(&self, text: &str, state: &Arc<Mutex<MlState>>) -> Result<[f32; EMBED_DIM], MlError> {
        let mut guard = self.clap.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            match Clap::load_text(&self.dir) {
                Ok(clap) => {
                    *guard = Some(clap);
                    clear_load_error(state, INDEX_MODEL);
                }
                Err(e) => {
                    note_load_error(state, INDEX_MODEL, &e);
                    return Err(e);
                }
            }
        }
        guard.as_mut().expect("loaded above").embed_text(text)
    }
}

/// `search_samples` modes `"vibe"`/`"both"`: embed `query` with the
/// cached CLAP text session and rank every ready folder index by
/// cosine similarity. `name_mode` is the core's name-mode reply — its
/// arg validation (query/kind/limit) already ran with identical
/// errors, and its `results` lead the `"both"` merge. Answers an
/// LLM-fixable error when the model or the ONNX runtime is missing;
/// `"both"` never silently degrades to name hits.
pub(crate) fn search_samples(
    state: &Arc<Mutex<MlState>>,
    query: &str,
    mode: &str,
    kind: Option<&str>,
    limit: Option<u64>,
    name_mode: Value,
) -> Result<Value, CoreError> {
    let (indexes, status, text, models_dir) = {
        let mut s = lock(state);
        harvest(&mut s);
        (
            s.indexes.clone(),
            vibe_status(&s),
            Arc::clone(&s.text),
            s.models_dir.clone(),
        )
    };
    if !model_ready(INDEX_MODEL, &models_dir) || !rdaw_ml::runtime_available() {
        return Err(vibe_model_missing(mode));
    }
    let q = text
        .embed(query, state)
        .map_err(|e| vibe_embed_error(mode, e))?;
    let limit = limit.unwrap_or(SEARCH_DEFAULT_LIMIT) as usize;
    let hits = vibe_hits(&indexes, &q, kind);
    let vibe_reply = |results: Vec<Value>, total: usize| {
        json!({
            "results": results,
            "total": total,
            "vibe_status": status,
        })
    };
    match mode {
        "both" => {
            let (results, total) = merge_both(name_results(&name_mode), &hits, limit);
            Ok(vibe_reply(results, total))
        }
        _ => {
            let total = hits.len();
            let results: Vec<Value> = hits.iter().take(limit).map(VibeHit::to_json).collect();
            Ok(vibe_reply(results, total))
        }
    }
}

/// The `"vibe_status"` wire value: `"indexing"` while any library
/// folder's job still runs (results cover what is ready so far),
/// `"ready"` when every folder has a harvested index, else `"idle"` —
/// no folders, jobs never spawned, or every job failed/cancelled.
/// Caller holds the lock.
fn vibe_status(s: &MlState) -> &'static str {
    if s.folders.is_empty() {
        return "idle";
    }
    if s.folders.iter().any(|f| {
        s.indexing
            .get(f)
            .is_some_and(|e| e.state == FolderState::Indexing)
    }) {
        return "indexing";
    }
    if s.folders.iter().all(|f| s.indexes.contains_key(f)) {
        return "ready";
    }
    "idle"
}

/// One vibe hit, pre-JSON: everything the wire shape needs plus the
/// `path` the `"both"` merge dedupes on.
struct VibeHit {
    name: String,
    kind: &'static str,
    path: String,
    score: f32,
}

impl VibeHit {
    /// The folder-hit `results[]` shape plus the cosine `score`.
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "source": "folder",
            "kind": self.kind,
            "path": self.path,
            "score": self.score,
        })
    }
}

/// Every kind-filtered hit across `indexes` for `q`, merged by score
/// desc (ties by path, so the merge is deterministic across HashMap
/// order). The full list — callers take `total` from its length before
/// truncating to `limit`. `name` is the file stem and `kind` is core's
/// name-mode guess, so the `kind` filter matches name mode exactly.
fn vibe_hits(
    indexes: &HashMap<PathBuf, Arc<FolderIndex>>,
    q: &[f32; EMBED_DIM],
    kind: Option<&str>,
) -> Vec<VibeHit> {
    let mut hits: Vec<VibeHit> = Vec::new();
    for (folder, index) in indexes {
        for (rel, score) in index.search(q, index.len()) {
            let name = rel
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let k = sample_kind(&name);
            if kind.is_some_and(|f| f != k) {
                continue;
            }
            hits.push(VibeHit {
                name,
                kind: k,
                // Same spelling name mode produces: the library-folder
                // string joined with the walk's relative path, so
                // "both" dedupes on exact-equal paths.
                path: folder.join(&rel).to_string_lossy().into_owned(),
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
    });
    hits
}

/// The `results` array out of a core `search_samples` reply (an array
/// by contract; a malformed reply degrades to an empty list, never a
/// panic).
fn name_results(name_mode: &Value) -> Vec<Value> {
    name_mode["results"].as_array().cloned().unwrap_or_default()
}

/// Mode `"both"`: `name_results` first, then each vibe hit whose
/// `path` is not already listed (kit hits carry no `path` and never
/// dedupe). `total` counts the merged list before `limit` truncates
/// it.
fn merge_both(name_results: Vec<Value>, hits: &[VibeHit], limit: usize) -> (Vec<Value>, usize) {
    let mut seen: HashSet<String> = name_results
        .iter()
        .filter_map(|h| h["path"].as_str().map(str::to_string))
        .collect();
    let mut results = name_results;
    for hit in hits {
        if seen.insert(hit.path.clone()) {
            results.push(hit.to_json());
        }
    }
    let total = results.len();
    results.truncate(limit);
    (results, total)
}

/// What both vibe modes answer when the CLAP model or the ONNX runtime
/// is missing: an `invalid_args` naming the fix (`download_model`,
/// watch `ml_status`) and the always-available fallback (`"name"`).
/// `"both"` errors the same — never silently degrades.
fn vibe_model_missing(mode: &str) -> CoreError {
    CoreError::new(
        "invalid_args",
        format!(
            "mode \"{mode}\" needs the local CLAP model, which is not ready on this machine: \
             call download_model {{\"name\":\"clap\"}} and watch ml_status until the model is \
             ready, or use mode \"name\""
        ),
    )
}

/// An [`MlError`] from query embedding as a tool error:
/// `ModelNotDownloaded` (e.g. the files vanished between the readiness
/// check and the load) is the same fix as the missing-model gate;
/// anything else passes its own message through.
fn vibe_embed_error(mode: &str, e: MlError) -> CoreError {
    match e {
        MlError::ModelNotDownloaded { .. } => vibe_model_missing(mode),
        _ => CoreError::new(
            "invalid_args",
            format!("mode \"{mode}\" failed to embed the query: {e}"),
        ),
    }
}

// ---------------------------------------------------------------------------
// split_stems / cancel_job / job_status (C-233): one background job at a
// time — decode → resample to 44.1 kHz → HT-Demucs → per-stem stereo
// float WAVs in a temp dir. The dispatcher's harvest is the only place
// stems ever become tracks (one commit = one undo step); a cancelled or
// failed job leaves nothing behind.
// ---------------------------------------------------------------------------

/// The model `split_stems` separates with.
const STEMS_MODEL: &str = "htdemucs";

/// Where a `split_stems` job is — `job_status`/`cancel_job` → `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobPhase {
    /// The worker is decoding/separating/writing — or it finished but
    /// its outcome has not been folded yet (indistinguishable to the
    /// caller until [`stems_take_ready`] runs at the next dispatch).
    Running,
    /// The stems landed as tracks; `tracks` holds `result.tracks`.
    Done,
    /// `cancel_job` ran, or the worker saw the cancel flag.
    Cancelled,
    /// The worker failed or `add_stem_tracks` rejected the result.
    Error,
}

impl JobPhase {
    fn as_str(self) -> &'static str {
        match self {
            JobPhase::Running => "running",
            JobPhase::Done => "done",
            JobPhase::Cancelled => "cancelled",
            JobPhase::Error => "error",
        }
    }
}

/// One `split_stems` background job.
struct StemsJob {
    /// What `job_status`/`cancel_job` report as `state`.
    phase: JobPhase,
    /// The worker thread — kept only to spot a worker that exited
    /// without writing an outcome (a panic); never joined.
    handle: Option<JoinHandle<()>>,
    /// The 0..1 fraction the demucs chunk loop publishes (f32 bits).
    progress: Arc<AtomicU32>,
    /// `cancel_job`'s stop flag — the demucs loop polls it between
    /// chunks, the harvest double-checks it.
    cancel: Arc<AtomicBool>,
    /// What the worker produced on exit; `None` while it runs.
    outcome: Option<StemsOutcome>,
    /// The temp dir of `<stem>.wav` files — deleted the moment the
    /// outcome is folded (landed, cancelled or failed).
    dir: PathBuf,
    /// The audio id the stems derive from and the origin the landing
    /// commit is tagged with — `add_stem_tracks`' other two arguments.
    source_audio: String,
    origin: Origin,
    /// Where a partial split's clips land (`add_stem_tracks`' `at`).
    at: Option<u64>,
    /// `add_stem_tracks`' result once `phase` is Done — `job_status`
    /// reports it as `result.tracks`.
    tracks: Option<Vec<StemTrack>>,
    /// The failure message once `phase` is Error.
    error: Option<String>,
}

/// What a stems worker reports on exit. On Cancelled/Failed the worker
/// already deleted the temp dir; on Split it leaves it for the landing.
enum StemsOutcome {
    /// `(stem name, wav path)` pairs in model order — exactly
    /// `add_stem_tracks`' `stems` argument.
    Split(Vec<(String, PathBuf)>),
    /// The cancel flag was seen.
    Cancelled,
    /// Decode, session load, inference or WAV write failed.
    Failed(String),
}

/// A finished split [`stems_take_ready`] hands the dispatcher to land —
/// everything `add_stem_tracks` needs plus the temp dir to delete once
/// the landing is done, whichever way it goes.
pub(crate) struct StemsLanding {
    /// The `job_id` `job_status` reports under.
    pub(crate) job_id: String,
    /// The source audio id — `add_stem_tracks`' first argument.
    pub(crate) source_audio: String,
    /// The origin the landing commit is tagged with.
    pub(crate) origin: Origin,
    /// `add_stem_tracks`' `at`: where a partial split's clips land.
    pub(crate) at: Option<u64>,
    /// `(stem, wav path)` pairs — `add_stem_tracks`' `stems` argument.
    pub(crate) stems: Vec<(String, PathBuf)>,
    /// The job's temp dir — deleted after the landing attempt.
    pub(crate) dir: PathBuf,
}

/// `split_stems`: [`Core::validate_split_stems`](rdaw_core::Core::validate_split_stems)
/// already ran — `source_path` is the blob on disk and `stems` is the
/// picked subset in model order. When the htdemucs model or the ONNX
/// runtime is missing the error names the fix; while another split
/// runs it names that job. Otherwise the worker thread is spawned and
/// `{"job_id":"stems-<n>"}` returns at once — poll `job_status`.
pub(crate) fn split_stems(
    state: &Arc<Mutex<MlState>>,
    split: StemSplit,
    origin: Origin,
) -> Result<Value, CoreError> {
    let StemSplit {
        path: source_path,
        audio: source_audio,
        stems,
        file_range,
        at,
    } = split;
    // Two-phase like maybe_spawn: the (one-time, possibly slow)
    // runtime check never happens under the mutex.
    let models_dir = { lock(state).models_dir.clone() };
    if !model_ready(STEMS_MODEL, &models_dir) || !rdaw_ml::runtime_available() {
        return Err(stems_model_missing());
    }
    let mut s = lock(state);
    // Once shutdown started, no new worker may launch — same gate as
    // `download_model`.
    if s.closing {
        return Err(CoreError::new("closing", "the app is closing".to_string()));
    }
    if let Some((running, _)) = s.jobs.iter().find(|(_, j)| j.phase == JobPhase::Running) {
        return Err(CoreError::new(
            "job_busy",
            format!(
                "a stem split is already running as \"{running}\": poll it with job_status \
                 or stop it with cancel_job {{\"job_id\":\"{running}\"}}, then retry split_stems",
            ),
        ));
    }
    s.next_stems += 1;
    let job_id = format!("stems-{}", s.next_stems);
    // The nanos suffix keeps the dir unique: job ids are per-
    // dispatcher, and parallel test dispatchers in one process mint
    // the same "stems-1" — a shared dir would let one job's cancel
    // cleanup delete another job's files.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("rdaw-stems-{job_id}-{nanos}"));
    let progress = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = {
        let state = Arc::clone(state);
        let job_id = job_id.clone();
        let dir = dir.clone();
        let model_dir = models_dir.join(STEMS_MODEL);
        let demucs = Arc::clone(&s.demucs);
        let progress = Arc::clone(&progress);
        let cancel = Arc::clone(&cancel);
        std::thread::spawn(move || {
            let outcome = stems_work(
                &source_path,
                file_range,
                &stems,
                &dir,
                &model_dir,
                &demucs,
                &progress,
                &cancel,
                &state,
            );
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(j) = s.jobs.get_mut(&job_id) {
                j.outcome = Some(outcome);
            }
        })
    };
    s.jobs.insert(
        job_id.clone(),
        StemsJob {
            phase: JobPhase::Running,
            handle: Some(handle),
            progress,
            cancel,
            outcome: None,
            dir,
            source_audio,
            origin,
            at,
            tracks: None,
            error: None,
        },
    );
    Ok(json!({ "job_id": job_id }))
}

/// `cancel_job`: a running job gets its stop flag and reports
/// `"cancelled"` at once — the worker drops out at the next demucs
/// chunk boundary and its temp dir goes with the outcome. A job that
/// already ended reports its final state instead (cancelling never
/// removes landed tracks — `undo` does). Unknown ids error listing
/// the known jobs.
pub(crate) fn cancel_job(state: &Arc<Mutex<MlState>>, job_id: &str) -> Result<Value, CoreError> {
    let mut s = lock(state);
    let Some(job) = s.jobs.get_mut(job_id) else {
        return Err(unknown_job(&s, job_id));
    };
    if job.phase == JobPhase::Running {
        job.cancel.store(true, Ordering::Relaxed);
        job.phase = JobPhase::Cancelled;
    }
    Ok(json!({
        "job_id": job_id,
        "state": job.phase.as_str(),
    }))
}

/// `job_status`: an instant snapshot — never waits on the worker.
/// `{"job_id","kind":"split_stems","state","progress","error"?,"result"?}`
/// per the command contract; `result.tracks` appears once the harvest
/// landed the stems (Done), `error` once it failed.
pub(crate) fn job_status(state: &Arc<Mutex<MlState>>, job_id: &str) -> Result<Value, CoreError> {
    let s = lock(state);
    let Some(job) = s.jobs.get(job_id) else {
        return Err(unknown_job(&s, job_id));
    };
    let progress = match job.phase {
        JobPhase::Done => 1.0,
        _ => f32::from_bits(job.progress.load(Ordering::Relaxed)),
    };
    let mut v = json!({
        "job_id": job_id,
        "kind": "split_stems",
        "state": job.phase.as_str(),
        "progress": progress,
    });
    if let Some(error) = &job.error {
        v["error"] = json!(error);
    }
    if let Some(tracks) = &job.tracks {
        v["result"] = json!({ "tracks": tracks });
    }
    Ok(v)
}

/// Fold finished stems workers into their job entries — the half of
/// the harvest that needs no core. A worker that was cancelled or
/// failed, a worker that died without an outcome (a panic), and a
/// finished worker whose output `cancel_job` already voided are all
/// folded here and never produce a landing. Each surviving job comes
/// back as a [`StemsLanding`] — its phase stays Running until
/// [`stems_landed`]/[`stems_land_failed`] reports how the landing went.
pub(crate) fn stems_take_ready(state: &Arc<Mutex<MlState>>) -> Vec<StemsLanding> {
    let mut s = lock(state);
    let mut landings = Vec::new();
    for (job_id, job) in s.jobs.iter_mut() {
        if job.phase == JobPhase::Cancelled {
            // The worker finished after cancel_job voided it: drop
            // whatever it produced — a late finisher is never landed.
            if let Some(StemsOutcome::Split(_)) = job.outcome.take() {
                let _ = std::fs::remove_dir_all(&job.dir);
            }
            if job.outcome.is_none() && job.handle.is_some() {
                continue;
            }
            job.handle = None;
            continue;
        }
        if job.phase != JobPhase::Running {
            continue;
        }
        let Some(outcome) = job.outcome.take() else {
            // Still waiting on the worker — unless it died without
            // writing an outcome (a panic): an error, never a hang.
            if job.handle.as_ref().is_none_or(|h| h.is_finished()) {
                job.phase = JobPhase::Error;
                job.error = Some(
                    "the split worker exited without a result — retry split_stems".to_string(),
                );
                job.handle = None;
            }
            continue;
        };
        job.handle = None;
        match outcome {
            // cancel_job set the flag between the worker's last chunk
            // check and its outcome write: never landed.
            StemsOutcome::Split(_) if job.cancel.load(Ordering::Relaxed) => {
                let _ = std::fs::remove_dir_all(&job.dir);
                job.phase = JobPhase::Cancelled;
            }
            StemsOutcome::Split(stems) => landings.push(StemsLanding {
                job_id: job_id.clone(),
                source_audio: job.source_audio.clone(),
                origin: job.origin.clone(),
                at: job.at,
                stems,
                dir: job.dir.clone(),
            }),
            StemsOutcome::Cancelled => job.phase = JobPhase::Cancelled,
            StemsOutcome::Failed(message) => {
                job.phase = JobPhase::Error;
                job.error = Some(message);
            }
        }
    }
    landings
}

/// The harvest's success half: `add_stem_tracks` returned the landed
/// [`StemTrack`]s — stored so `job_status` reports `result.tracks`.
pub(crate) fn stems_landed(state: &Arc<Mutex<MlState>>, job_id: &str, tracks: Vec<StemTrack>) {
    let mut s = lock(state);
    if let Some(j) = s.jobs.get_mut(job_id) {
        j.phase = JobPhase::Done;
        j.tracks = Some(tracks);
    }
}

/// The harvest's failure half: `add_stem_tracks` rejected the result —
/// the doc was left untouched and the job reports the message.
pub(crate) fn stems_land_failed(state: &Arc<Mutex<MlState>>, job_id: &str, message: String) {
    let mut s = lock(state);
    if let Some(j) = s.jobs.get_mut(job_id) {
        j.phase = JobPhase::Error;
        j.error = Some(message);
    }
}

/// The stems worker's body: decode → deinterleave to stereo → resample
/// to [`DEMUCS_SR`] → `Demucs::separate` → write only the requested
/// stems as 32-bit float stereo WAVs into `dir`. Every failure lands
/// in the returned [`StemsOutcome`] — nothing panics; on
/// Cancelled/Failed the temp dir is already deleted. A `Demucs::load`
/// failure is also recorded for `ml_status` → `models[].error`.
#[allow(clippy::too_many_arguments)]
fn stems_work(
    source_path: &Path,
    file_range: Option<(f64, f64)>,
    stems: &[String],
    dir: &Path,
    model_dir: &Path,
    demucs_cache: &Mutex<Option<Demucs>>,
    progress: &AtomicU32,
    cancel: &AtomicBool,
    state: &Arc<Mutex<MlState>>,
) -> StemsOutcome {
    let (rate, channels, interleaved) = match media::decode(source_path) {
        Ok(v) => v,
        Err(e) => {
            return StemsOutcome::Failed(format!(
                "cannot decode \"{}\": {e}",
                source_path.display()
            ));
        }
    };
    // Planar stereo: mono duplicates onto both channels, anything past
    // the first two channels is dropped.
    let ch = usize::from(channels).max(1);
    // A partial split: only the frames in `file_range` (seconds).
    let interleaved = match file_range {
        Some((s, e)) => {
            let frames = interleaved.len() / ch;
            let at = |sec: f64| ((sec * f64::from(rate)).round().max(0.0) as usize).min(frames);
            let (lo, hi) = (at(s), at(e).max(at(s)));
            if lo == hi {
                return StemsOutcome::Failed(format!(
                    "the range {s:.3}..{e:.3} s holds no audio in \"{}\" — pass a range inside the file",
                    source_path.display()
                ));
            }
            interleaved[lo * ch..hi * ch].to_vec()
        }
        None => interleaved,
    };
    let mut left = Vec::with_capacity(interleaved.len() / ch);
    let mut right = Vec::with_capacity(interleaved.len() / ch);
    for frame in interleaved.chunks_exact(ch) {
        left.push(frame[0]);
        right.push(if ch == 1 { frame[0] } else { frame[1] });
    }
    if rate != DEMUCS_SR {
        left = resample_linear(&left, rate, DEMUCS_SR);
        right = resample_linear(&right, rate, DEMUCS_SR);
    }
    if cancel.load(Ordering::Relaxed) {
        return StemsOutcome::Cancelled;
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        return StemsOutcome::Failed(format!(
            "cannot create the stems temp dir \"{}\": {e}",
            dir.display()
        ));
    }
    // Take the cached session (never loaded under the lock); a cold
    // cache pays the ~1 s graph compile here on the worker thread. A
    // load failure means the on-disk model is untrusted — record it so
    // `ml_status` → `models[].error` names the download_model fix.
    let mut demucs = {
        let mut cache = demucs_cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.take() {
            Some(d) => d,
            None => {
                let loaded = Demucs::load(model_dir);
                drop(cache);
                match loaded {
                    Ok(d) => {
                        clear_load_error(state, STEMS_MODEL);
                        d
                    }
                    Err(e) => {
                        note_load_error(state, STEMS_MODEL, &e);
                        let _ = std::fs::remove_dir_all(dir);
                        return StemsOutcome::Failed(e.to_string());
                    }
                }
            }
        }
    };
    let separated = demucs.separate(
        &left,
        &right,
        &mut |p| progress.store(p.to_bits(), Ordering::Relaxed),
        cancel,
    );
    // The session outlives the job — hand it back for the next split.
    {
        let mut cache = demucs_cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.is_none() {
            *cache = Some(demucs);
        }
    }
    let stems_out = match separated {
        Ok(s) => s,
        Err(MlError::Cancelled) => {
            let _ = std::fs::remove_dir_all(dir);
            return StemsOutcome::Cancelled;
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(dir);
            return StemsOutcome::Failed(e.to_string());
        }
    };
    let mut files = Vec::with_capacity(stems.len());
    for stem in stems {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_dir_all(dir);
            return StemsOutcome::Cancelled;
        }
        let Some(i) = STEMS.iter().position(|s| s == stem) else {
            // validate_split_stems filters stem names — unreachable in
            // practice, but a job errors rather than panicking.
            let _ = std::fs::remove_dir_all(dir);
            return StemsOutcome::Failed(format!(
                "stem \"{stem}\" is not a model stem — a bug in stem validation"
            ));
        };
        let path = dir.join(format!("{stem}.wav"));
        if let Err(e) = write_stem_wav(&path, &stems_out[i]) {
            let _ = std::fs::remove_dir_all(dir);
            return StemsOutcome::Failed(e);
        }
        files.push((stem.clone(), path));
    }
    progress.store(1.0f32.to_bits(), Ordering::Relaxed);
    StemsOutcome::Split(files)
}

/// One stem as a 32-bit float stereo 44.1 kHz WAV — interleaved L/R —
/// ready for `add_stem_tracks`' probe/hash/copy.
fn write_stem_wav(path: &Path, channels: &[Vec<f32>; 2]) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: DEMUCS_SR,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)
        .map_err(|e| format!("cannot create \"{}\": {e}", path.display()))?;
    let n = channels[0].len().min(channels[1].len());
    for i in 0..n {
        for c in channels.iter() {
            w.write_sample(c[i])
                .map_err(|e| format!("cannot write \"{}\": {e}", path.display()))?;
        }
    }
    w.finalize()
        .map_err(|e| format!("cannot finalize \"{}\": {e}", path.display()))
}

/// The `model_missing` answer for `split_stems` when htdemucs or the
/// ONNX runtime is not ready — names the fix exactly.
fn stems_model_missing() -> CoreError {
    CoreError::new(
        "model_missing",
        "split_stems needs the local HT-Demucs model and the ONNX Runtime, which are not ready \
         on this machine: call download_model {\"name\":\"htdemucs\"}, poll ml_status until the \
         model is ready, then retry split_stems",
    )
}

/// Test-only: the temp dir a job's stems are written into — the
/// cancel test asserts it is cleaned up.
#[cfg(test)]
pub(crate) fn stems_job_dir(state: &Arc<Mutex<MlState>>, job_id: &str) -> Option<PathBuf> {
    lock(state).jobs.get(job_id).map(|j| j.dir.clone())
}

/// The known job ids — `dispatch` lists them (alongside its own
/// capture job ids) when `job_status`/`cancel_job` gets an id no
/// table knows.
pub(crate) fn job_ids(state: &Arc<Mutex<MlState>>) -> Vec<String> {
    lock(state).jobs.keys().cloned().collect()
}

/// `invalid_args` for `job_status`/`cancel_job` on an unknown job id —
/// lists the known jobs, or how to start one. Caller holds the lock.
fn unknown_job(s: &MlState, job_id: &str) -> CoreError {
    let known = s
        .jobs
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let message = if known.is_empty() {
        format!(
            "unknown job \"{job_id}\" — no jobs yet; start one with split_stems (it returns a job_id)"
        )
    } else {
        format!("unknown job \"{job_id}\". Known job ids: {known}")
    };
    CoreError::new("invalid_args", message)
}

// ---------------------------------------------------------------------------
// hum_to_notes (C-250): Basic Pitch transcription of an imported take,
// synchronous on the dispatch thread — hum takes are seconds long and
// there is no job to poll. The detected notes go to Core::land_hum,
// which quantizes/snaps them and lands the pattern in one commit.
// ---------------------------------------------------------------------------

/// The model `hum_to_notes` transcribes with.
const HUM_MODEL: &str = "basic-pitch";

/// `hum_to_notes` on a `CaptureSource::Audio` path:
/// [`Core::validate_hum_to_notes`](rdaw_core::Core::validate_hum_to_notes)
/// already ran — `source_path` is the blob on disk. The file decodes,
/// mixes down to mono at its native rate (the model resamples) and
/// transcribes through the cached Basic Pitch session. Returns the
/// detected notes as [`HumNote`]s (seconds from the take's start) for
/// [`Core::land_hum`](rdaw_core::Core::land_hum). A missing
/// model/runtime names the `download_model` fix; an undecodable file
/// names it and says to import a wav/mp3/flac.
pub(crate) fn hum_to_notes(
    state: &Arc<Mutex<MlState>>,
    source_path: &Path,
) -> Result<Vec<HumNote>, CoreError> {
    // Model check first (never under the mutex), like split_stems.
    let models_dir = { lock(state).models_dir.clone() };
    if !model_ready(HUM_MODEL, &models_dir) || !rdaw_ml::runtime_available() {
        return Err(hum_model_missing());
    }
    let (rate, channels, interleaved) = media::decode(source_path).map_err(|e| {
        CoreError::new(
            "invalid_args",
            format!(
                "cannot decode \"{}\": {e} — hum_to_notes needs an imported wav/mp3/flac; import one with import_audio and pass its audio id",
                source_path.display()
            ),
        )
    })?;
    // Mono mixdown: a straight channel average.
    let ch = usize::from(channels).max(1);
    let mono: Vec<f32> = interleaved
        .chunks_exact(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect();
    transcribe_mono(state, &mono, rate)
}

/// Basic Pitch over mono samples at `rate` (any rate — the model
/// resamples) through the cached session: the shared half of
/// `hum_to_notes` and `transcribe_audio` (whose core already decoded
/// and sliced the source). Same model-missing / load-error answers.
pub(crate) fn transcribe_mono(
    state: &Arc<Mutex<MlState>>,
    mono: &[f32],
    rate: u32,
) -> Result<Vec<HumNote>, CoreError> {
    let (models_dir, cache) = {
        let s = lock(state);
        (s.models_dir.clone(), Arc::clone(&s.basic_pitch))
    };
    if !model_ready(HUM_MODEL, &models_dir) || !rdaw_ml::runtime_available() {
        return Err(hum_model_missing());
    }
    // Take the cached session (never loaded under the lock); a cold
    // cache pays the ~1 s graph compile here on the dispatch thread. A
    // load failure means the on-disk model is untrusted — record it so
    // `ml_status` → `models[].error` names the download_model fix.
    let mut bp = {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.take() {
            Some(bp) => bp,
            None => {
                let loaded = BasicPitch::load(&models_dir.join(HUM_MODEL));
                drop(cache);
                match loaded {
                    Ok(bp) => {
                        clear_load_error(state, HUM_MODEL);
                        bp
                    }
                    Err(e) => {
                        note_load_error(state, HUM_MODEL, &e);
                        return Err(hum_ml_error(e));
                    }
                }
            }
        }
    };
    let cancel = AtomicBool::new(false);
    let events = bp.transcribe(
        mono,
        rate,
        &TranscribeOptions::default(),
        &mut |_| {},
        &cancel,
    );
    // The session outlives the call — hand it back for the next take.
    {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.is_none() {
            *cache = Some(bp);
        }
    }
    let events = events.map_err(hum_ml_error)?;
    Ok(events
        .into_iter()
        .map(|e| HumNote {
            start_sec: e.start_s,
            end_sec: e.end_s,
            midi: e.midi,
            velocity: e.amplitude,
        })
        .collect())
}

/// `Ok` when Basic Pitch and the ONNX runtime are ready — the arm-time
/// gate for a `hum_to_notes` `record_bars` take.
pub(crate) fn hum_ready(state: &Arc<Mutex<MlState>>) -> Result<(), CoreError> {
    let models_dir = { lock(state).models_dir.clone() };
    if !model_ready(HUM_MODEL, &models_dir) || !rdaw_ml::runtime_available() {
        return Err(hum_model_missing());
    }
    Ok(())
}

/// The `model_missing` answer for `hum_to_notes` when basic-pitch or
/// the ONNX runtime is not ready — names the fix exactly.
fn hum_model_missing() -> CoreError {
    CoreError::new(
        "model_missing",
        "hum_to_notes/transcribe_audio need the local Basic Pitch model and the ONNX Runtime, which are not ready \
         on this machine: call download_model {\"name\":\"basic-pitch\"}, poll ml_status until the \
         model is ready, then retry",
    )
}

/// An [`MlError`] from `hum_to_notes` as a tool error:
/// `ModelNotDownloaded` (e.g. the files vanished between the readiness
/// gate and the load) is the same fix as the gate; anything else is
/// `ml_error` carrying the model's own message.
fn hum_ml_error(e: MlError) -> CoreError {
    match e {
        MlError::ModelNotDownloaded { .. } => hum_model_missing(),
        other => CoreError::new("ml_error", other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// beatbox_to_pattern (C-256): onset detection + hit labeling of an
// imported take, synchronous on the dispatch thread like hum_to_notes.
// Every hit gets a spectral label from `rdaw_analysis::label_hits`;
// when the CLAP model and the ONNX runtime are present, a hit whose
// CLAP zero-shot scores are confident (top beats runner-up by
// [`CLAP_DRUM_MARGIN`]) takes the CLAP label instead. The returned
// labeler string always says which ran — spectral-only is a result,
// never an error and never silent.
// ---------------------------------------------------------------------------

/// The per-hit audio window CLAP embeds, in seconds at the take's
/// native rate — the same 0.5 s window the rdaw-ml drums test scores.
const HIT_WINDOW_SEC: f64 = 0.5;

/// `beatbox_to_pattern` on a `CaptureSource::Audio` path:
/// [`Core::validate_beatbox_to_pattern`](rdaw_core::Core::validate_beatbox_to_pattern)
/// already ran — `source_path` is the blob on disk. The file decodes,
/// mixes down to mono and [`label_hits`] finds + spectrally labels
/// every hit. When `clap` is ready a hit whose CLAP zero-shot margin
/// clears [`CLAP_DRUM_MARGIN`] takes the CLAP label instead —
/// [`MlState::clap_drums`] caches the full [`Clap`] session (both
/// towers, [`DrumPrompts`] needs the text tower) like
/// [`MlState::basic_pitch`]. A missing model/runtime just means
/// `"spectral"`; a CLAP load or score failure falls back to spectral
/// for the whole take and says so (`"spectral (clap failed: …)"`).
/// Returns the hits (seconds from the take's start) for
/// [`Core::land_beatbox`](rdaw_core::Core::land_beatbox) plus the
/// labeler string the reply reports. An undecodable file is
/// `invalid_args` naming it.
pub(crate) fn beatbox_hits(
    state: &Arc<Mutex<MlState>>,
    source_path: &Path,
) -> Result<(Vec<BeatHit>, String), CoreError> {
    // Two-phase like split_stems: the (one-time, possibly slow)
    // runtime check never happens under the mutex.
    let (models_dir, cache) = {
        let s = lock(state);
        (s.models_dir.clone(), Arc::clone(&s.clap_drums))
    };
    let (rate, channels, interleaved) = media::decode(source_path).map_err(|e| {
        CoreError::new(
            "invalid_args",
            format!(
                "cannot decode \"{}\": {e} — beatbox_to_pattern needs an imported wav/mp3/flac; import one with import_audio and pass its audio id",
                source_path.display()
            ),
        )
    })?;
    // Mono mixdown: a straight channel average.
    let ch = usize::from(channels).max(1);
    let mono: Vec<f32> = interleaved
        .chunks_exact(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect();
    let detected = label_hits(&mono, rate, 0.5);

    let spectral = || detected.iter().map(|&(_, c, _)| c).collect();
    let (classes, labeler): (Vec<DrumClass>, String) =
        if model_ready(INDEX_MODEL, &models_dir) && rdaw_ml::runtime_available() {
            match clap_classes(&mono, rate, &detected, &models_dir, &cache, state) {
                Ok(classes) => (classes, "clap+spectral".to_string()),
                Err(e) => (spectral(), format!("spectral (clap failed: {e})")),
            }
        } else {
            (spectral(), "spectral".to_string())
        };
    let hits = detected
        .iter()
        .zip(classes)
        .map(|(&(t, _, v), class)| BeatHit {
            time_sec: t,
            label: beat_label(class),
            velocity: v,
        })
        .collect();
    Ok((hits, labeler))
}

/// The CLAP session + embedded drum prompts [`MlState::clap_drums`]
/// caches — `Clap::load` (both towers) because [`DrumPrompts`] embeds
/// the text prompts once per session.
struct ClapDrums {
    clap: Clap,
    prompts: DrumPrompts,
}

/// CLAP zero-shot labels for `detected`: each hit's [`HIT_WINDOW_SEC`]
/// window resamples to [`EMBED_RATE`], scores against the cached
/// prompts, and the argmax wins only by [`CLAP_DRUM_MARGIN`] — else the
/// spectral label stands. The session is taken out of `cache` under a
/// short lock, scored unlocked and handed back (a mid-take score
/// error still returns it); a cold cache loads here on the dispatch
/// thread like `hum_to_notes`' Basic Pitch, and a load failure is
/// recorded for `ml_status` → `models[].error`.
fn clap_classes(
    mono: &[f32],
    rate: u32,
    detected: &[(f64, DrumClass, f32)],
    models_dir: &Path,
    cache: &Mutex<Option<ClapDrums>>,
    state: &Arc<Mutex<MlState>>,
) -> Result<Vec<DrumClass>, MlError> {
    /// Score order of [`rdaw_ml::DRUM_PROMPTS`] — `[kick, snare, hat]`.
    const CLASSES: [DrumClass; 3] = [DrumClass::Kick, DrumClass::Snare, DrumClass::Hat];
    let mut drums = {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.take() {
            Some(d) => d,
            None => {
                let loaded = (|| -> Result<ClapDrums, MlError> {
                    let mut clap = Clap::load(&models_dir.join(INDEX_MODEL))?;
                    let prompts = DrumPrompts::new(&mut clap)?;
                    Ok(ClapDrums { clap, prompts })
                })();
                drop(cache);
                match loaded {
                    Ok(d) => {
                        clear_load_error(state, INDEX_MODEL);
                        d
                    }
                    Err(e) => {
                        note_load_error(state, INDEX_MODEL, &e);
                        return Err(e);
                    }
                }
            }
        }
    };
    let mut out = Vec::with_capacity(detected.len());
    let mut err = None;
    for &(t, spectral_label, _) in detected {
        let s0 = (t.max(0.0) * f64::from(rate)) as usize;
        let s1 = (s0 + (f64::from(rate) * HIT_WINDOW_SEC) as usize).min(mono.len());
        let window = if s0 < s1 { &mono[s0..s1] } else { &[][..] };
        let hit_48k = resample_linear(window, rate, EMBED_RATE);
        match drums.prompts.scores(&mut drums.clap, &hit_48k) {
            Ok(scores) => {
                let mut order = [0usize, 1, 2];
                order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
                out.push(if scores[order[0]] - scores[order[1]] >= CLAP_DRUM_MARGIN {
                    CLASSES[order[0]]
                } else {
                    spectral_label
                });
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    // The session outlives the call — hand it back for the next take.
    {
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.is_none() {
            *cache = Some(drums);
        }
    }
    match err {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// [`DrumClass`] → the core's [`BeatLabel`] — the same three families.
fn beat_label(class: DrumClass) -> BeatLabel {
    match class {
        DrumClass::Kick => BeatLabel::Kick,
        DrumClass::Snare => BeatLabel::Snare,
        DrumClass::Hat => BeatLabel::Hat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One-hot embedding vectors so `query_at(0)` scores each entry by
    /// its dim-0 coordinate.
    fn emb(v: f32) -> [f32; EMBED_DIM] {
        let mut e = [0.0f32; EMBED_DIM];
        e[0] = v;
        e
    }

    fn query() -> [f32; EMBED_DIM] {
        emb(1.0)
    }

    fn index(items: &[(&str, f32)]) -> Arc<FolderIndex> {
        Arc::new(FolderIndex::from_embeddings(
            items
                .iter()
                .map(|(p, v)| (PathBuf::from(p), emb(*v)))
                .collect(),
        ))
    }

    /// C-222: the merge over fake indexes — multi-folder score order,
    /// kind filter, name/kind/path/score wire shape, and `"both"`
    /// dedupe/limit/total — all without ONNX.
    #[test]
    fn vibe_merge_score_kind_dedupe_limit() {
        let mut indexes = HashMap::new();
        indexes.insert(
            PathBuf::from("/a"),
            index(&[
                ("kick_a.wav", 0.9),
                // Higher score than the kicks but filtered out by kind.
                ("hat_a.wav", 0.99),
                ("snare_a.wav", 0.5),
            ]),
        );
        indexes.insert(
            PathBuf::from("/b"),
            index(&[("kick_b.wav", 0.95), ("perc_b.wav", 0.1)]),
        );
        let q = query();

        // Merged across folders by score desc; kind filter applied.
        let hits = vibe_hits(&indexes, &q, Some("kick"));
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["kick_b", "kick_a"]);
        let hits = vibe_hits(&indexes, &q, None);
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["hat_a", "kick_b", "kick_a", "snare_a", "perc_b"]);
        assert!(
            hits.windows(2).all(|w| w[0].score >= w[1].score),
            "sorted by score desc"
        );

        // The wire shape: folder hit + score.
        let j = hits[1].to_json();
        assert_eq!(j["name"], "kick_b");
        assert_eq!(j["source"], "folder");
        assert_eq!(j["kind"], "kick");
        assert_eq!(j["path"], "/b/kick_b.wav");
        assert!((j["score"].as_f64().unwrap() - 0.95).abs() < 1e-6, "{j:?}");

        // "both": name results first, vibe hits deduped by path,
        // total counted before limit.
        let name_results = vec![
            json!({"name":"kick","source":"kit","kind":"kick","sample":"kit:kick"}),
            json!({"name":"kick_a","source":"folder","kind":"kick","path":"/a/kick_a.wav"}),
        ];
        let (results, total) = merge_both(name_results.clone(), &hits, 50);
        assert_eq!(total, 6, "2 name + 5 vibe − 1 deduped");
        let names: Vec<&str> = results
            .iter()
            .map(|h| h["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["kick", "kick_a", "hat_a", "kick_b", "snare_a", "perc_b"]
        );
        assert!(
            results[1].get("score").is_none(),
            "name hits keep their shape — no score"
        );
        assert!(results[3]["score"].is_number(), "vibe hits score");

        // limit cuts the list, never the total.
        let (results, total) = merge_both(name_results, &hits, 3);
        assert_eq!(total, 6);
        assert_eq!(results.len(), 3);
    }

    /// C-222: `vibe_status` — idle with no folders or no jobs, indexing
    /// while any folder builds, ready when every folder has an index.
    #[test]
    fn vibe_status_tracks_folder_jobs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(MlDirs {
            models_dir: tmp.path().join("models"),
            index_dir: tmp.path().join("index"),
        });
        let (fa, fb) = (PathBuf::from("/a"), PathBuf::from("/b"));
        let mut s = lock(&state);
        assert_eq!(vibe_status(&s), "idle", "no folders");
        s.folders = vec![fa.clone(), fb.clone()];
        assert_eq!(vibe_status(&s), "idle", "jobs never spawned");
        s.indexes.insert(fa.clone(), index(&[]));
        assert_eq!(vibe_status(&s), "idle", "/b has no job — not ready");
        s.indexing.insert(
            fb.clone(),
            FolderEntry {
                state: FolderState::Indexing,
                job: None,
                progress: IndexProgress::default(),
                error: None,
            },
        );
        assert_eq!(vibe_status(&s), "indexing");
        s.indexing.get_mut(&fb).unwrap().state = FolderState::Ready;
        s.indexes.insert(fb.clone(), index(&[]));
        assert_eq!(vibe_status(&s), "ready");
    }

    // -----------------------------------------------------------------
    // C-228: a model file that exists at its manifest size but holds
    // garbage must surface in `ml_status` → `models[].error` with the
    // `download_model` fix — from every load path, never a panic or a
    // poisoned lock.
    // -----------------------------------------------------------------

    /// A fake model dir whose files all exist at their manifest size
    /// but contain zeros — `model_ready`'s size check passes while the
    /// ONNX loader must fail. `set_len` keeps the ~460 MB of sparse
    /// zeros effectively free.
    fn corrupt_model_dir(models_root: &Path, name: &str) -> PathBuf {
        let m = rdaw_ml::model(name).unwrap();
        let dir = models_root.join(name);
        for f in &m.files {
            let p = dir.join(&f.path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::File::create(&p).unwrap().set_len(f.size).unwrap();
        }
        dir
    }

    /// The `models[]` entry for `name` in an `ml_status` snapshot.
    fn model_entry(state: &Arc<Mutex<MlState>>, name: &str) -> Value {
        let v = status(state).unwrap();
        v["models"]
            .as_array()
            .expect("models array")
            .iter()
            .find(|m| m["name"] == name)
            .unwrap_or_else(|| panic!("no models[] entry for {name}: {v:?}"))
            .clone()
    }

    /// The `models[].error` string for `name`, `None` when absent.
    fn model_error(state: &Arc<Mutex<MlState>>, name: &str) -> Option<String> {
        model_entry(state, name)["error"]
            .as_str()
            .map(str::to_string)
    }

    /// Re-adding a folder forgets its finished job (so the next sync
    /// re-indexes it) but leaves a running one and the old index alone.
    #[test]
    fn rescan_folder_forgets_only_a_finished_job() {
        let tmp = tempfile::tempdir().unwrap();
        let state = shared(dirs(&tmp));
        let folder = tmp.path().canonicalize().unwrap();
        let entry = |st| FolderEntry {
            state: st,
            job: None,
            progress: IndexProgress::default(),
            error: None,
        };
        {
            let mut s = lock(&state);
            s.indexing.insert(folder.clone(), entry(FolderState::Ready));
            s.indexes
                .insert(folder.clone(), index(&[("kick.wav", 1.0)]));
        }
        rescan_folder(&state, tmp.path().to_str().unwrap());
        let s = lock(&state);
        assert!(!s.indexing.contains_key(&folder));
        assert!(s.indexes.contains_key(&folder), "old index keeps serving");
        drop(s);
        // A missing path is a quiet no-op.
        rescan_folder(&state, "/definitely/not/here");
    }

    fn dirs(tmp: &tempfile::TempDir) -> MlDirs {
        MlDirs {
            models_dir: tmp.path().join("models"),
            index_dir: tmp.path().join("index"),
        }
    }

    /// A short mono 44.1 kHz WAV `media::decode` accepts — the input a
    /// stems/hum path needs before it ever reaches the model loader.
    fn write_test_wav(path: &Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 44_100,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..4_410 {
            w.write_sample((i as f32 / 4_410.0) * 0.1).unwrap();
        }
        w.finalize().unwrap();
    }

    /// The direct record/clear pair behind every load site's error
    /// reporting — fully offline.
    #[test]
    fn model_load_error_reaches_ml_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(dirs(&tmp));
        assert!(model_entry(&state, "clap").get("error").is_none());

        note_load_error(&state, "clap", &MlError::Ort("garbage bytes".to_string()));
        let error = model_error(&state, "clap").expect("models[].error");
        assert!(error.contains("download_model"), "{error}");
        assert!(error.contains("clap"), "{error}");

        // A later successful load/download clears the stale record.
        clear_load_error(&state, "clap");
        assert!(model_entry(&state, "clap").get("error").is_none());
    }

    /// The recording contract for a corrupt-file load failure: with the
    /// ONNX runtime present the load fails inside `ort` ([`MlError::Ort`])
    /// and `ml_status` → `models[].error` names the fix; without it the
    /// load fails earlier as [`MlError::RuntimeUnavailable`], an
    /// environment problem that must NOT be recorded as a model error.
    /// Used by every corrupt-load test so each runs in both worlds.
    fn assert_load_error_recorded(state: &Arc<Mutex<MlState>>, name: &str, err: &MlError) {
        assert!(!matches!(err, MlError::ModelNotDownloaded { .. }), "{err}");
        if rdaw_ml::runtime_available() {
            assert!(
                matches!(err, MlError::Ort(_)),
                "corrupt file + runtime should fail in ort, got {err}"
            );
            let error = model_error(state, name).expect("models[].error");
            assert!(error.contains("download_model"), "{error}");
        } else {
            assert!(
                matches!(err, MlError::RuntimeUnavailable { .. }),
                "no runtime should fail as RuntimeUnavailable, got {err}"
            );
            assert!(model_error(state, name).is_none());
        }
    }

    /// `ClapEmbedder` (index jobs, `Clap::load_audio`): a garbage
    /// audio_model_quantized.onnx errors and never panics or poisons a
    /// lock — the error reaches `ml_status` when the runtime is present.
    #[test]
    fn clap_audio_load_error_reaches_ml_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = corrupt_model_dir(&tmp.path().join("models"), "clap");
        let state = shared(dirs(&tmp));

        let mut embedder = ClapEmbedder::new(dir, Arc::clone(&state));
        let err = embedder.embed(Path::new("anything.wav")).unwrap_err();
        assert_load_error_recorded(&state, "clap", &err);
    }

    /// `TextClap` (vibe queries, `Clap::load_text`): same corrupt-model
    /// path through the cached text session.
    #[test]
    fn clap_text_load_error_reaches_ml_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let models_dir = tmp.path().join("models");
        corrupt_model_dir(&models_dir, "clap");
        let state = shared(dirs(&tmp));
        let text = { lock(&state).text.clone() };

        let err = text.embed("kick drum", &state).unwrap_err();
        assert_load_error_recorded(&state, "clap", &err);
    }

    /// `clap_classes` (beatbox labeling, `Clap::load` both towers):
    /// the third clap load path — same corrupt-model assertions.
    #[test]
    fn clap_drums_load_error_reaches_ml_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let models_dir = tmp.path().join("models");
        corrupt_model_dir(&models_dir, "clap");
        let state = shared(dirs(&tmp));
        let cache = Mutex::new(None);

        let err =
            clap_classes(&[0.0f32; 96], 48_000, &[], &models_dir, &cache, &state).unwrap_err();
        assert_load_error_recorded(&state, "clap", &err);
    }

    /// `stems_work` (split_stems, `Demucs::load`): garbage htdemucs.onnx
    /// after a real decode → `StemsOutcome::Failed`; with a runtime the
    /// `models[].error` names the fix, without one nothing is recorded.
    #[test]
    fn demucs_load_error_reaches_ml_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let model_dir = corrupt_model_dir(&tmp.path().join("models"), "htdemucs");
        let state = shared(dirs(&tmp));
        let wav = tmp.path().join("mix.wav");
        write_test_wav(&wav);
        let stems_dir = tmp.path().join("stems-out");

        let outcome = stems_work(
            &wav,
            None,
            &["drums".to_string()],
            &stems_dir,
            &model_dir,
            &Mutex::new(None),
            &AtomicU32::new(0),
            &AtomicBool::new(false),
            &state,
        );
        let err = match outcome {
            StemsOutcome::Failed(e) => e,
            StemsOutcome::Split(_) => panic!("garbage model must fail, got a split"),
            StemsOutcome::Cancelled => panic!("garbage model must fail, got a cancel"),
        };
        if rdaw_ml::runtime_available() {
            let error = model_error(&state, "htdemucs").expect("models[].error");
            assert!(error.contains("download_model"), "{error}");
        } else {
            assert!(
                model_error(&state, "htdemucs").is_none(),
                "no runtime must not record a model error: {err}"
            );
        }
    }

    /// A missing/unusable ONNX Runtime is an environment problem, not
    /// corrupt model files — `note_load_error` must leave
    /// `models[].error` empty for it instead of pointing at a ~460 MB
    /// refetch. Genuine load failures still record. Fully offline.
    #[test]
    fn runtime_missing_is_not_recorded_as_model_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(dirs(&tmp));

        note_load_error(
            &state,
            "clap",
            &MlError::RuntimeUnavailable {
                message: "no ONNX Runtime library found".to_string(),
            },
        );
        assert!(model_error(&state, "clap").is_none());

        note_load_error(&state, "clap", &MlError::Ort("bad protobuf".to_string()));
        let error = model_error(&state, "clap").expect("models[].error");
        assert!(error.contains("download_model"), "{error}");
    }

    /// The fix the recorded error names must actually work: a
    /// ready-looking but corrupt dir (files exist at manifest size)
    /// plus a recorded load error must NOT answer `{"status":"ready"}`
    /// — `download_model` starts the fetch, which re-hashes each file
    /// and refetches only the bad ones. Asserts only the synchronous
    /// return: the spawned worker hits the real network, so its
    /// outcome is environment-dependent and not asserted. Basic Pitch
    /// is used as the smallest manifest model (~230 KB).
    #[test]
    fn download_model_refetches_after_load_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let models_root = tmp.path().join("models");
        corrupt_model_dir(&models_root, "basic-pitch");
        let state = shared(dirs(&tmp));

        // Clean state + size-ready dir → "ready", no fetch.
        assert!(model_ready("basic-pitch", &models_root));
        let status = || settled_status(&lock(&state), "basic-pitch", &models_root);
        assert_eq!(status(), Some("ready"));

        // A recorded load error makes the same dir untrusted → fetch.
        // (Offline: only the decision is tested, no worker spawned.)
        note_load_error(&state, "basic-pitch", &MlError::Ort("corrupt".to_string()));
        assert_eq!(status(), None);
        // A fetch in flight is reported, never a second one.
        lock(&state)
            .downloads
            .get_mut("basic-pitch")
            .unwrap()
            .running = true;
        assert_eq!(status(), Some("downloading"));
    }

    /// `hum_to_notes` end to end (`BasicPitch::load`): a sparse
    /// right-size garbage `nmp.onnx` passes `model_ready`, the load
    /// fails, the tool call returns `ml_error` and `ml_status` names
    /// the fix. Needs the ONNX runtime to reach the loader.
    #[test]
    fn basic_pitch_load_error_reaches_ml_status() {
        if !rdaw_ml::runtime_available() {
            eprintln!(
                "warning: skipping basic_pitch_load_error_reaches_ml_status: ONNX Runtime not found — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        corrupt_model_dir(&tmp.path().join("models"), "basic-pitch");
        let state = shared(dirs(&tmp));
        let wav = tmp.path().join("hum.wav");
        write_test_wav(&wav);

        let e = hum_to_notes(&state, &wav).unwrap_err();
        assert_eq!(e.code, "ml_error", "{e:?}");

        let error = model_error(&state, "basic-pitch").expect("models[].error");
        assert!(error.contains("download_model"), "{error}");
    }

    /// `search_samples` vibe end to end: right-size garbage clap files
    /// pass `model_ready`, the text-session load fails, the tool call
    /// errors and `ml_status` names the fix. Needs the ONNX runtime.
    #[test]
    fn vibe_search_corrupt_clap_reaches_ml_status() {
        if !rdaw_ml::runtime_available() {
            eprintln!(
                "warning: skipping vibe_search_corrupt_clap_reaches_ml_status: ONNX Runtime not found — run scripts/fetch-models.sh"
            );
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        corrupt_model_dir(&tmp.path().join("models"), "clap");
        let state = shared(dirs(&tmp));

        let e = search_samples(
            &state,
            "kick drum",
            "vibe",
            None,
            None,
            json!({"results": []}),
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{e:?}");

        let error = model_error(&state, "clap").expect("models[].error");
        assert!(error.contains("download_model"), "{error}");
    }

    // -----------------------------------------------------------------
    // C-348: shutdown is bounded — a worker that never sees its cancel
    // flag cannot hold the teardown (and with it the app quit) hostage.
    // -----------------------------------------------------------------

    /// A worker honouring cancel is cancelled and joined — the path
    /// the dispatcher's Drop exercises end-to-end in dispatch.rs's
    /// `dispatcher_drop_joins_ml_workers`.
    #[test]
    fn shutdown_cancels_and_joins_worker() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(dirs(&tmp));
        let (_release, finished) = inject_fake_download(&state, "clap", true);

        let t0 = Instant::now();
        shutdown(&state);
        assert!(
            finished.load(Ordering::Relaxed),
            "a worker honouring cancel must have exited — was shutdown's collect+join removed?"
        );
        assert!(
            t0.elapsed() < SHUTDOWN_TIMEOUT,
            "join took {:?}",
            t0.elapsed()
        );
    }

    /// A worker that ignores its cancel flag: shutdown must still
    /// return inside the (injected, small) bound — it logs one line
    /// and leaves the thread running instead of joining forever.
    #[test]
    fn shutdown_bounded_gives_up_on_worker_ignoring_cancel() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(dirs(&tmp));
        let (release, finished) = inject_fake_download(&state, "clap", false);
        let bound = Duration::from_millis(250);

        let t0 = Instant::now();
        shutdown_bounded(&state, bound);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "shutdown waited {elapsed:?} on a worker that ignores cancel"
        );
        assert!(
            !finished.load(Ordering::Relaxed),
            "the stubborn worker should still be running"
        );
        // Let the thread out so it doesn't spin for the rest of the
        // test run — shutdown already detached its handle.
        release.store(true, Ordering::Relaxed);
    }

    /// Once `closing` is set (shutdown ran), no new worker may start:
    /// `download_model` answers a plain tool error instead of spawning
    /// a fetch that would race the teardown. `split_stems` carries the
    /// same gate.
    #[test]
    fn closing_refuses_new_download() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = shared(dirs(&tmp));
        lock(&state).closing = true;
        let e = download_model(&state, "clap").unwrap_err();
        assert_eq!(e.code, "closing", "{e:?}");
        assert!(e.message.contains("the app is closing"), "{e:?}");
    }
}
