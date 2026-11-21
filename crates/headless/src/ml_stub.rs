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

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rdaw_core::CoreError;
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

fn feature_missing() -> CoreError {
    CoreError::new(
        "engine_required",
        "this rdaw-headless was built without local AI (the `ml` feature); \
         download_model/ml_status are unavailable — use search_samples with mode \"name\"",
    )
}
