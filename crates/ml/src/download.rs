//! Download model files with progress, cancellation, and SHA-256 verify.
//!
//! Files stream to `<target>.part` and are renamed to the final path only
//! after the hash matches, so a file at its final path is always verified.
//! Partial files are never resumed or used.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

/// The ureq agent's socket bounds for model downloads — one struct so
/// tests can shrink them. `per_read` restarts on every socket read, so
/// a slow 460 MB download is fine; only a read that stalls trips it.
/// Deliberately no `timeout_global`, `timeout_per_call` or
/// `timeout_recv_body` — a whole-request/whole-body cap would kill a
/// healthy long fetch.
#[derive(Debug, Clone, Copy)]
pub struct DownloadTimeouts {
    /// Per-socket-read bound: how long one `read` may block before the
    /// request errors. Restarted on every read, so it bounds a stall,
    /// never a slow stream.
    pub per_read: Duration,
    /// TCP connect bound (includes the proxy's own connect).
    pub connect: Duration,
    /// DNS resolve bound.
    pub resolve: Duration,
    /// Bound on waiting for the response headers once the request is
    /// sent — catches a server that accepts and never answers.
    pub recv_response: Duration,
}

impl Default for DownloadTimeouts {
    fn default() -> Self {
        DownloadTimeouts {
            per_read: Duration::from_secs(30),
            connect: Duration::from_secs(15),
            resolve: Duration::from_secs(15),
            recv_response: Duration::from_secs(30),
        }
    }
}

/// A ureq agent bounded by `t` (see [`DownloadTimeouts`]).
pub fn download_agent(t: DownloadTimeouts) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_per_read(Some(t.per_read))
            .timeout_connect(Some(t.connect))
            .timeout_resolve(Some(t.resolve))
            .timeout_recv_response(Some(t.recv_response))
            .build(),
    )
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
    let agent = download_agent(DownloadTimeouts::default());
    let mut open = |file: &ModelFile| open_url(&agent, file);
    download_files(model(name)?, dir, &mut open, progress, cancel)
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

fn open_url(agent: &ureq::Agent, file: &ModelFile) -> Result<Box<dyn Read>, MlError> {
    let response = agent.get(&file.url).call().map_err(|e| MlError::Download {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    /// A TCP listener that accepts every connection and then says
    /// nothing — the stalled server a download (and therefore the app
    /// quit that waits on it) must not hang on. Returns its base URL.
    fn silent_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // Keep the accepted socket open forever without ever
                // answering — `forget` leaks it rather than closing.
                std::mem::forget(stream);
            }
        });
        format!("http://{addr}")
    }

    /// A one-file manifest model pointing at `base` — `download_files`
    /// takes `Model`/`ModelFile` values, so the test's URL needs no
    /// real CDN.
    fn stall_model(base: &str) -> Model {
        Model {
            name: "stall".to_string(),
            description: "test".to_string(),
            license: "test".to_string(),
            homepage: "test".to_string(),
            kind: String::new(),
            credit: String::new(),
            files: vec![ModelFile {
                path: "a.bin".to_string(),
                url: format!("{base}/a.bin"),
                sha256: "0".repeat(64),
                size: 4,
            }],
        }
    }

    /// A listener that answers each request with a proper response
    /// head (Content-Length bigger than what follows) and a few body
    /// bytes, then stalls mid-body forever.
    fn mid_body_stall_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\
                      Connection: close\r\n\r\nSOME",
                );
                // Hold the socket open without another byte.
                std::mem::forget(stream);
            }
        });
        format!("http://{addr}")
    }

    /// C-348: a server that accepts the connection and never answers
    /// must fail the download inside the agent's timeouts — never hang
    /// (a hanging download worker would hold the app quit hostage).
    /// The bound is injected small so the test stays fast.
    #[test]
    fn stalled_server_download_errors_within_timeout() {
        let base = silent_server();
        let tmp = tempfile::TempDir::new().unwrap();
        let agent = download_agent(DownloadTimeouts {
            per_read: Duration::from_millis(500),
            connect: Duration::from_secs(5),
            resolve: Duration::from_secs(5),
            recv_response: Duration::from_millis(500),
        });
        let mut open = |file: &ModelFile| open_url(&agent, file);
        let mut progress = |_: Progress| {};
        let cancel = AtomicBool::new(false);

        let t0 = Instant::now();
        let result = download_files(
            &stall_model(&base),
            tmp.path(),
            &mut open,
            &mut progress,
            &cancel,
        );
        let elapsed = t0.elapsed();
        assert!(
            result.is_err(),
            "a server that never answers must error, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "download waited {elapsed:?} on a stalled server"
        );
    }

    /// C-348 follow-up: headers plus a few body bytes, then a mid-body
    /// stall — `timeout_recv_response` cannot see it (the head already
    /// arrived), only `timeout_per_read` catches the stuck `read`.
    /// `recv_response` is set long here on purpose: without
    /// `timeout_per_read` in [`download_agent`] this test hangs until
    /// the harness kills it — it goes red.
    #[test]
    fn mid_body_stall_errors_within_per_read() {
        let base = mid_body_stall_server();
        let tmp = tempfile::TempDir::new().unwrap();
        let agent = download_agent(DownloadTimeouts {
            per_read: Duration::from_millis(300),
            connect: Duration::from_secs(5),
            resolve: Duration::from_secs(5),
            recv_response: Duration::from_secs(60),
        });
        let mut open = |file: &ModelFile| open_url(&agent, file);
        let mut progress = |_: Progress| {};
        let cancel = AtomicBool::new(false);

        let t0 = Instant::now();
        let result = download_files(
            &stall_model(&base),
            tmp.path(),
            &mut open,
            &mut progress,
            &cancel,
        );
        let elapsed = t0.elapsed();
        assert!(
            result.is_err(),
            "a mid-body stall must error, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "download waited {elapsed:?} on a mid-body stall — is timeout_per_read set?"
        );
    }
}
