//! ONNX Runtime session loading. Runs on worker threads — the audio thread
//! must never touch this.
//!
//! On Linux, ONNX Runtime is loaded from a shared library at runtime (ort
//! `load-dynamic`) instead of being linked statically — the prebuilt static
//! archive `ort` downloads needs glibc >= 2.38, which excludes e.g. Ubuntu
//! 20.04. Windows/macOS link `ort`'s prebuilt statically. On Linux the dylib
//! is resolved in this order: `ORT_DYLIB_PATH` →
//! `<data dir>/ramiwebdaw/onnxruntime/<dylib name>` → the OS default search
//! (`libonnxruntime.so` / `onnxruntime.dll` / `libonnxruntime.dylib`, which
//! also finds copies next to the executable, e.g. via ort's `copy-dylibs`).

use std::path::Path;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::Session;

use crate::MlError;

static ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

fn environment() -> Result<&'static Environment, MlError> {
    ENV.get_or_init(build_environment)
        .as_ref()
        .map_err(|e| MlError::RuntimeUnavailable { message: e.clone() })
}

fn build_environment() -> Result<Environment, String> {
    #[cfg(target_os = "linux")]
    let builder = match onnxruntime_dylib() {
        Some(path) => ort::init_from(&path).map_err(|e| {
            format!(
                "failed to load ONNX Runtime dylib at {}: {e}",
                path.display()
            )
        })?,
        // Let `ort` resolve it itself: ORT_DYLIB_PATH, then the plain dylib
        // name through the OS loader (executable dir, library path).
        None => ort::init(),
    };
    #[cfg(not(target_os = "linux"))]
    let builder = ort::init();

    // `ort` panics (not Err) when no ONNX Runtime dylib can be loaded; turn
    // that into an actionable error.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder.build()))
        .map_err(|_| {
            "no ONNX Runtime library found. Set ORT_DYLIB_PATH or install libonnxruntime under <data dir>/ramiwebdaw/onnxruntime/"
                .to_string()
        })?
        .map_err(|e| e.to_string())
}

/// Conventional dylib location, if present: `$ORT_DYLIB_PATH`, else
/// `<data dir>/ramiwebdaw/onnxruntime/libonnxruntime.so` (or `.dll`/`.dylib`).
/// `None` lets `ort` resolve the plain library name itself.
#[cfg(target_os = "linux")]
fn onnxruntime_dylib() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = format!(
        "{}onnxruntime{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let candidate = crate::models_dir()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("onnxruntime")
        .join(name);
    candidate.is_file().then_some(candidate)
}

/// Whether an ONNX Runtime library loaded successfully on this machine.
/// Cached after the first call; `false` means ML features are unavailable —
/// install the runtime with `scripts/fetch-models.sh` or set `ORT_DYLIB_PATH`.
pub fn runtime_available() -> bool {
    environment().is_ok()
}

/// Open an ONNX Runtime session for the model file at `path`.
///
/// Uses the CPU execution provider; when the `directml` Cargo feature is
/// enabled, DirectML is tried first with CPU as fallback. Intra-op threads
/// are capped at 2. Building a session loads weights and compiles the graph,
/// which is expensive — call this from a worker thread, never the audio
/// thread.
pub fn session(path: &Path) -> Result<Session, MlError> {
    if !path.is_file() {
        return Err(MlError::ModelFileMissing {
            path: path.to_path_buf(),
        });
    }
    let env = environment()?;
    let mut builder = Session::builder(env)
        .map_err(|e| MlError::Ort(e.to_string()))?
        .with_intra_threads(2)
        .map_err(|e| MlError::Ort(e.to_string()))?;

    #[cfg(feature = "directml")]
    let eps = [
        ort::ep::DirectML::default().build(),
        ort::ep::CPU::default().build(),
    ];
    #[cfg(not(feature = "directml"))]
    let eps = [ort::ep::CPU::default().build()];
    builder = builder
        .with_execution_providers(eps)
        .map_err(|e| MlError::Ort(e.to_string()))?;

    builder
        .commit_from_file(path)
        .map_err(|e| MlError::Ort(e.to_string()))
}
