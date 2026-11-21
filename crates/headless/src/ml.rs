//! Host-side ML state behind `download_model` and `ml_status`.
//!
//! Model downloads and per-folder embedding indexes run on worker
//! threads; the dispatcher only ever reads or writes the shared
//! [`MlState`] under a short mutex hold — it never decodes, embeds or
//! downloads itself, so a dispatch never blocks on a job. Workers
//! report through the [`rdaw_ml::IndexJob`]/[`rdaw_ml::Progress`]
//! channels the `rdaw-ml` API already provides, not through this
//! mutex, so the lock is only ever contended by quick snapshot writes.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rdaw_core::CoreError;
use rdaw_engine::decode_mono;
use rdaw_ml::{
    index_file_for, model_ready, spawn_index, Clap, Embedder, FolderIndex, IndexJob, IndexProgress,
    MlError, EMBED_DIM,
};
use serde_json::{json, Value};

/// CLAP embeds mono 48 kHz audio (see [`Clap::embed_audio`]).
const EMBED_RATE: u32 = 48_000;
/// The model whose readiness gates library-folder indexing.
const INDEX_MODEL: &str = "clap";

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
    /// The last failure, kept until the next attempt clears it.
    error: Option<String>,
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
    Arc::new(Mutex::new(MlState {
        models_dir: dirs.models_dir,
        index_dir: dirs.index_dir,
        folders: Vec::new(),
        downloads: HashMap::new(),
        indexing: BTreeMap::new(),
        indexes: HashMap::new(),
    }))
}

fn lock(state: &Arc<Mutex<MlState>>) -> std::sync::MutexGuard<'_, MlState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// `download_model`: validate the name (an unknown one errors listing
/// the manifest models), report `{"status":"ready"}` when every file
/// is already on disk and verified, else start the fetch on a worker
/// thread and return `{"status":"downloading"}` at once — a call made
/// while that fetch runs reports the same, never spawning a second
/// one. When the fetch lands, indexing kicks off for the current
/// library folders.
pub(crate) fn download_model(state: &Arc<Mutex<MlState>>, name: &str) -> Result<Value, CoreError> {
    let model = rdaw_ml::model(name).map_err(|e| CoreError::new("invalid_args", e.to_string()))?;
    let mut s = lock(state);
    let dir = s.models_dir.clone();
    if model_ready(&model.name, &dir) {
        return Ok(json!({ "status": "ready" }));
    }
    let entry = s.downloads.entry(model.name.clone()).or_default();
    if entry.running {
        return Ok(json!({ "status": "downloading" }));
    }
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
    std::thread::spawn(move || {
        let progress_state = Arc::clone(&worker_state);
        let progress_name = worker_name.clone();
        let mut progress = move |p: rdaw_ml::Progress| {
            let mut s = progress_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = s.downloads.get_mut(&progress_name) {
                d.bytes_done = p.bytes_done;
                d.bytes_total = p.bytes_total;
            }
        };
        let result = rdaw_ml::download_model(&worker_name, &worker_dir, &mut progress, &cancel);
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
        }
    });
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

/// The finished index for `folder` (matched by canonical path) —
/// `search_samples`' vibe mode reads these.
pub(crate) fn folder_index(state: &Arc<Mutex<MlState>>, folder: &Path) -> Option<Arc<FolderIndex>> {
    let canon = folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    lock(state).indexes().get(&canon).cloned()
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
            ClapEmbedder::new(models_dir.join(INDEX_MODEL)),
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
/// folder.
struct ClapEmbedder {
    /// The `clap` model dir (`<models_dir>/clap`).
    dir: PathBuf,
    clap: Option<Clap>,
}

impl ClapEmbedder {
    fn new(dir: PathBuf) -> Self {
        ClapEmbedder { dir, clap: None }
    }
}

impl Embedder for ClapEmbedder {
    fn embed(&mut self, path: &Path) -> Result<[f32; EMBED_DIM], MlError> {
        if self.clap.is_none() {
            self.clap = Some(Clap::load(&self.dir)?);
        }
        let mono =
            decode_mono(path, EMBED_RATE).map_err(|message| MlError::InvalidInput { message })?;
        // shortcut: CLAP only sees the first 10 s, but decode is still
        // full-file — upgrade to a bounded decode for long files.
        let first = &mono[..mono.len().min(10 * EMBED_RATE as usize)];
        self.clap.as_mut().expect("loaded above").embed_audio(first)
    }
}
