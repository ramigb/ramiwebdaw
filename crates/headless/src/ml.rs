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
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rdaw_core::core::sample_kind;
use rdaw_core::CoreError;
use rdaw_engine::decode_mono_prefix;
use rdaw_ml::{
    index_file_for, model_ready, spawn_index, Clap, Embedder, FolderIndex, IndexJob, IndexProgress,
    MlError, EMBED_DIM, MAX_SAMPLES,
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
    /// The cached CLAP text session vibe queries embed through —
    /// behind its own mutex, never inside the [`MlState`] lock, so a
    /// session load or an embedding can't stall `ml_status`.
    text: Arc<TextClap>,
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
    }));
    // A model already on disk warms its text session in the background
    // so the first vibe query doesn't eat the session load.
    if model_ready(INDEX_MODEL, &dirs.models_dir) {
        std::thread::spawn(move || text.warm());
    }
    state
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
            // A fresh CLAP also unblocks vibe queries — warm the
            // cached text session off-thread so the first search
            // doesn't eat the session load.
            if worker_name == INDEX_MODEL {
                preload_text(&worker_state);
            }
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
/// folder. `Clap::load_audio` so an index job never pays for the
/// unused ~126 MB text encoder.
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
            self.clap = Some(Clap::load_audio(&self.dir)?);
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
/// waits out the in-flight load under the same mutex).
fn preload_text(state: &Arc<Mutex<MlState>>) {
    let text = { lock(state).text.clone() };
    std::thread::spawn(move || text.warm());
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
    /// model files, unavailable ONNX runtime) are swallowed — the next
    /// `embed`/`warm` retries and reports the real error.
    fn warm(&self) {
        let mut guard = self.clap.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Clap::load_text(&self.dir).ok();
        }
    }

    /// Embeds `text`, loading the session on first use.
    fn embed(&self, text: &str) -> Result<[f32; EMBED_DIM], MlError> {
        let mut guard = self.clap.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Clap::load_text(&self.dir)?);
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
    let q = text.embed(query).map_err(|e| vibe_embed_error(mode, e))?;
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
}
