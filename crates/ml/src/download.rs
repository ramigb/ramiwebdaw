//! Download model files with progress, cancellation, and SHA-256 verify.
//!
//! Files stream to `<target>.part` and are renamed to the final path only
//! after the hash matches, so a file at its final path is always verified.
//! Partial files are never resumed or used.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::manifest::{model, Model, ModelFile};
use crate::MlError;

const CHUNK: usize = 64 * 1024;

/// Progress reported by [`download_model`]/[`download_files`].
#[derive(Debug, Clone)]
pub struct Progress {
    /// Manifest-relative path of the file currently being processed.
    pub file: String,
    /// Bytes done so far across the whole model (all files combined).
    pub bytes_done: u64,
    /// Total bytes: sum of the manifest `size` fields.
    pub bytes_total: u64,
}

/// Download every file of the named model into `dir/<name>/`.
///
/// `dir` is the models root (see [`crate::models_dir`]). `progress` is called
/// after every chunk and once per finished file; `cancel` is checked between
/// chunks — setting it aborts with [`MlError::Cancelled`] and deletes the
/// `.part` file. Returns the model dir `dir/<name>`.
pub fn download_model(
    name: &str,
    dir: &Path,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<PathBuf, MlError> {
    download_files(model(name)?, dir, &mut open_url, progress, cancel)
}

/// Path to a model's directory if it is fully downloaded, else an error that
/// says how to fetch it.
pub fn model_path(name: &str, dir: &Path) -> Result<PathBuf, MlError> {
    model(name)?;
    if model_ready(name, dir) {
        Ok(dir.join(name))
    } else {
        Err(MlError::ModelNotDownloaded {
            name: name.to_string(),
        })
    }
}

/// True when every file of `name` exists under `dir/<name>/` with the
/// manifest size. Cheap on purpose — this is polled often (tool dispatch,
/// UI status) and files at their final path were already SHA-256-verified
/// at download time, so a size check is enough here.
///
/// shortcut: the check is size-only, so a same-size corrupted file still
/// reports ready — that failure surfaces at session load instead and is
/// recorded into `ml_status` → `models[].error` (see
/// `crates/headless/src/ml.rs`). If that proves too late, the upgrade is
/// to verify each file's SHA-256 once per process on first session load
/// — never a hash per call here.
pub fn model_ready(name: &str, dir: &Path) -> bool {
    let Ok(m) = model(name) else {
        return false;
    };
    m.files.iter().all(|f| {
        fs::metadata(dir.join(&m.name).join(&f.path))
            .map(|md| md.len() == f.size)
            .unwrap_or(false)
    })
}

/// Byte-stream factory for [`download_files`]: given a manifest file entry,
/// return something to read its bytes from (network, memory, …).
pub type FileOpener<'a> = dyn FnMut(&ModelFile) -> Result<Box<dyn Read>, MlError> + 'a;

/// The injectable core of [`download_model`]: downloads `model`'s files into
/// `dir/<model.name>/`, getting each file's byte stream from `open`. Exposed
/// so tests can run fully offline; callers should use `download_model`.
pub fn download_files(
    model: &Model,
    dir: &Path,
    open: &mut FileOpener<'_>,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<PathBuf, MlError> {
    let model_dir = dir.join(&model.name);
    let bytes_total: u64 = model.files.iter().map(|f| f.size).sum();
    let mut bytes_done = 0u64;

    for file in &model.files {
        if cancel.load(Ordering::Relaxed) {
            return Err(MlError::Cancelled);
        }

        let target = model_dir.join(&file.path);
        // ".part" is appended to the whole file name: "config.json.part".
        let mut part_os = target.clone().into_os_string();
        part_os.push(".part");
        let part = PathBuf::from(part_os);

        if target.is_file() {
            match hash_file(&target) {
                // Already downloaded and verified: skip without calling `open`.
                Ok(hash) if hash == file.sha256 => {
                    bytes_done += file.size;
                    emit(progress, &file.path, bytes_done, bytes_total);
                    continue;
                }
                // A file at the final path that fails verify is untrusted.
                Ok(_) | Err(_) => {
                    let _ = fs::remove_file(&target);
                }
            }
        }
        // Stale partials are never resumed or used.
        let _ = fs::remove_file(&part);

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| MlError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let mut reader = open(file)?;
        let mut out = File::create(&part).map_err(|source| MlError::Io {
            path: part.clone(),
            source,
        })?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK];
        let mut file_bytes = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(MlError::Cancelled);
            }
            let n = match reader.read(&mut buf) {
                Ok(n) => n,
                Err(source) => {
                    drop(out);
                    let _ = fs::remove_file(&part);
                    return Err(MlError::Io {
                        path: target.clone(),
                        source,
                    });
                }
            };
            if n == 0 {
                break;
            }
            file_bytes += n as u64;
            // A server sending more than the manifest size is cut off
            // before the excess is written or hashed — `bytes_done`
            // keeps counting only bytes actually written.
            if file_bytes > file.size {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(MlError::FileTooLarge {
                    path: file.path.clone(),
                    expected_bytes: file.size,
                    received_bytes: file_bytes,
                });
            }
            hasher.update(&buf[..n]);
            if let Err(source) = out.write_all(&buf[..n]) {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(MlError::Io {
                    path: part.clone(),
                    source,
                });
            }
            bytes_done += n as u64;
            emit(progress, &file.path, bytes_done, bytes_total);
        }
        drop(out);

        let actual = hex(&hasher.finalize());
        if actual != file.sha256 {
            let _ = fs::remove_file(&part);
            return Err(MlError::HashMismatch {
                path: file.path.clone(),
                expected: file.sha256.clone(),
                actual,
            });
        }
        // Atomic: the final path only ever contains a verified file.
        fs::rename(&part, &target).map_err(|source| MlError::Io {
            path: target.clone(),
            source,
        })?;
    }

    Ok(model_dir)
}

fn open_url(file: &ModelFile) -> Result<Box<dyn Read>, MlError> {
    let response = ureq::get(&file.url).call().map_err(|e| MlError::Download {
        path: file.path.clone(),
        url: file.url.clone(),
        message: e.to_string(),
    })?;
    Ok(Box::new(response.into_body().into_reader()))
}

fn emit(progress: &mut dyn FnMut(Progress), file: &str, bytes_done: u64, bytes_total: u64) {
    progress(Progress {
        file: file.to_string(),
        bytes_done,
        bytes_total,
    });
}

fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buf[..n]);
    }
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}
