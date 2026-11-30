//! `crate::ml` for builds without the `ml` feature.
//!
//! `rdaw-ml` (model downloads, CLAP embeddings, index jobs) pulls in
//! ring/ureq/ort — C builds that need a Windows toolchain the WSL
//! `x86_64-pc-windows-msvc` type check lacks, so that check compiles
//! `rdaw-headless --no-default-features`. This stub keeps the same
//! functions as `ml.rs` so `dispatch` needs no `cfg` at the call
//! sites: `download_model`/`ml_status` report the missing feature like
//! the other host-only tools' `engine_required` errors, and
//! `sync_folders` is a no-op. `Dispatcher::ml_index` names
//! `rdaw_ml::FolderIndex` and stays `#[cfg(feature = "ml")]`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rdaw_core::{BeatHit, CoreError, HumNote, Origin, StemSplit, StemTrack};
use serde_json::Value;

/// Same fields as `ml::MlDirs` so `Dispatcher::new`/`new_ml` keep one
/// signature across feature sets; without `ml` nothing reads them.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub(crate) struct MlDirs {
    /// Models root — unused without `ml`.
    pub models_dir: PathBuf,
    /// Index root — unused without `ml`.
    pub index_dir: PathBuf,
}

/// Marker — with no `ml` feature there are no downloads or index jobs.
pub(crate) struct MlState;

/// See `ml::shared`.
pub(crate) fn shared(_dirs: MlDirs) -> Arc<Mutex<MlState>> {
    Arc::new(Mutex::new(MlState))
}

/// No background workers exist without `ml` — nothing to join.
pub(crate) fn shutdown(_state: &Arc<Mutex<MlState>>) {}

/// `download_model` without `ml`: the call is understood but this host
/// cannot serve it — answered like the other host-only tools' errors.
pub(crate) fn download_model(
    _state: &Arc<Mutex<MlState>>,
    _name: &str,
) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// `ml_status` without `ml`: same answer as `download_model`.
pub(crate) fn status(_state: &Arc<Mutex<MlState>>) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// No folder index jobs exist without `ml` — nothing to reconcile.
pub(crate) fn sync_folders(_state: &Arc<Mutex<MlState>>, _folders: &[String]) {}

/// Without `ml` there is no index to rescan.
pub(crate) fn rescan_folder(_state: &Arc<Mutex<MlState>>, _folder: &str) {}

/// No indexes exist without `ml` — a pad sample lookup never finds an
/// embedding. Same signature as `ml::sample_embedding`.
pub(crate) fn sample_embedding(_state: &Arc<Mutex<MlState>>, _sample: &Path) -> Option<Vec<f32>> {
    None
}

/// `search_samples` vibe/both without `ml`: the call is understood but
/// this host cannot serve it — same answer as `download_model`.
pub(crate) fn search_samples(
    _state: &Arc<Mutex<MlState>>,
    _query: &str,
    _mode: &str,
    _kind: Option<&str>,
    _limit: Option<u64>,
    _name_mode: Value,
) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// `split_stems` without `ml`: the call is understood (validation ran)
/// but this host cannot serve it — same answer as `download_model`.
pub(crate) fn split_stems(
    _state: &Arc<Mutex<MlState>>,
    _split: StemSplit,
    _origin: Origin,
) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// `cancel_job` without `ml`: no job table exists — same answer.
pub(crate) fn cancel_job(_state: &Arc<Mutex<MlState>>, _job_id: &str) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// `job_status` without `ml`: no job table exists — same answer.
pub(crate) fn job_status(_state: &Arc<Mutex<MlState>>, _job_id: &str) -> Result<Value, CoreError> {
    Err(feature_missing())
}

/// No jobs exist without `ml` — the dispatcher's unknown-id error
/// lists only its own capture ids.
pub(crate) fn job_ids(_state: &Arc<Mutex<MlState>>) -> Vec<String> {
    Vec::new()
}

/// See `ml::StemsLanding`. No stems job can exist without `ml`, so
/// `stems_take_ready` always returns empty and this is never built —
/// the fields only exist so `dispatch`'s harvest compiles unchanged.
#[allow(dead_code)]
pub(crate) struct StemsLanding {
    /// Unused without `ml`.
    pub(crate) job_id: String,
    /// Unused without `ml`.
    pub(crate) source_audio: String,
    /// Unused without `ml`.
    pub(crate) origin: Origin,
    /// Unused without `ml`.
    pub(crate) at: Option<u64>,
    /// Unused without `ml`.
    pub(crate) stems: Vec<(String, PathBuf)>,
    /// Unused without `ml`.
    pub(crate) dir: PathBuf,
}

/// No stems jobs exist without `ml` — nothing is ever ready to land.
pub(crate) fn stems_take_ready(_state: &Arc<Mutex<MlState>>) -> Vec<StemsLanding> {
    Vec::new()
}

/// Unreachable without `ml` — kept so `dispatch` needs no cfg.
pub(crate) fn stems_landed(_state: &Arc<Mutex<MlState>>, _job_id: &str, _tracks: Vec<StemTrack>) {}

/// Unreachable without `ml` — kept so `dispatch` needs no cfg.
pub(crate) fn stems_land_failed(_state: &Arc<Mutex<MlState>>, _job_id: &str, _message: String) {}

/// `hum_to_notes` without `ml`: the call is understood (validation
/// ran) but this host cannot transcribe — same answer as `split_stems`.
pub(crate) fn hum_to_notes(
    _state: &Arc<Mutex<MlState>>,
    _source_path: &Path,
) -> Result<Vec<HumNote>, CoreError> {
    Err(feature_missing())
}

/// `hum_ready` without `ml`: same answer as `hum_to_notes`.
pub(crate) fn hum_ready(_state: &Arc<Mutex<MlState>>) -> Result<(), CoreError> {
    Err(feature_missing())
}

/// `transcribe_mono` without `ml`: same answer as `hum_to_notes`.
pub(crate) fn transcribe_mono(
    _state: &Arc<Mutex<MlState>>,
    _mono: &[f32],
    _rate: u32,
) -> Result<Vec<HumNote>, CoreError> {
    Err(feature_missing())
}

/// `beatbox_hits` without `ml`: the call is understood (validation
/// ran) but this host cannot label hits — same answer as
/// `hum_to_notes`.
pub(crate) fn beatbox_hits(
    _state: &Arc<Mutex<MlState>>,
    _source_path: &Path,
) -> Result<(Vec<BeatHit>, String), CoreError> {
    Err(feature_missing())
}

fn feature_missing() -> CoreError {
    CoreError::new(
        "engine_required",
        "this rdaw-headless was built without local AI (the `ml` feature); \
         download_model/ml_status/split_stems/cancel_job/job_status/hum_to_notes/transcribe_audio/beatbox_to_pattern \
         are unavailable — use search_samples with mode \"name\"",
    )
}
