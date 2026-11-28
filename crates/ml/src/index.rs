//! Per-folder embedding index for vibe search.
//!
//! A [`FolderIndex`] maps each audio file under a sample-library folder (by
//! path relative to the folder) to an L2-normalized [`EMBED_DIM`]-dim
//! embedding, cached on disk as f16 keyed by the file's blake3 content
//! hash. Rebuilds reuse cached embeddings for unchanged files, so a
//! re-index only embeds new or edited samples.
//!
//! Decoding and embedding are injected through [`Embedder`] — this crate
//! does not decode audio — so index builds are testable without ONNX. The
//! index file lives under [`index_dir()`] (the app data dir), never inside
//! the user's sample folder.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use half::f16;

use crate::{cosine, data_dir, MlError, EMBED_DIM};

/// Index file magic (8 bytes): `RdAwIDX` + NUL.
const MAGIC: &[u8; 8] = b"RdAwIDX\0";
/// On-disk format version; bump when the entry layout changes.
const FORMAT_VERSION: u32 = 2;
/// Longest relative path accepted on load; longer marks the file corrupt.
const MAX_PATH_LEN: usize = 4096;
const CHUNK: usize = 64 * 1024;
/// Audio extensions the index walks (matched case-insensitively).
const AUDIO_EXTENSIONS: [&str; 6] = ["wav", "mp3", "flac", "ogg", "aif", "aiff"];

/// Pluggable audio → embedding step for [`FolderIndex::build`].
///
/// `rdaw-ml` deliberately does not decode audio and has no dependency on
/// `rdaw-engine`: callers inject decode + CLAP behind this trait (e.g.
/// `engine::decode_mono(path, 48000)` then `Clap::embed_audio`), so index
/// builds run without ONNX or decoders. Implementations should return an
/// L2-normalized vector — non-finite output is skipped as a failed file.
pub trait Embedder {
    /// Computes the [`EMBED_DIM`]-dim embedding for the audio file at
    /// `path` (absolute path on disk). Return [`MlError`] when the file
    /// cannot be decoded or embedded; the build skips it and counts it in
    /// [`IndexProgress::failed`].
    fn embed(&mut self, path: &Path) -> Result<[f32; EMBED_DIM], MlError>;
}

/// Progress reported by [`FolderIndex::build`] once per discovered file,
/// and snapshotted by [`IndexJob::progress`].
#[derive(Debug, Clone, Default)]
pub struct IndexProgress {
    /// Files processed so far (succeeded + failed). Reaches `total` when
    /// the build finishes.
    pub done: usize,
    /// Audio files discovered under the folder.
    pub total: usize,
    /// Files skipped because hashing or the embedder failed.
    pub failed: usize,
    /// Folder-relative path of the file just processed.
    pub current: PathBuf,
}

/// Directory where folder index files live: `$RDAW_INDEX_DIR` if set, else
/// `<data dir>/ramiwebdaw/index` — a sibling of [`crate::models_dir`]
/// (`%APPDATA%\ramiwebdaw\index` on Windows,
/// `$XDG_DATA_HOME/ramiwebdaw/index` elsewhere). Indexes are a machine-local
/// cache and are never written into the indexed sample folders.
pub fn index_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RDAW_INDEX_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    data_dir().join("index")
}

/// Index file path for a library `folder`: `index_dir()/<blake3 of the
/// canonical folder path>.ridx`. The canonical path is used when it can be
/// resolved so `folder` aliases (symlinks, `.` components) share one index.
pub fn index_file_for(folder: &Path) -> PathBuf {
    let canonical = folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    let name = blake3::hash(canonical.to_string_lossy().as_bytes()).to_hex();
    index_dir().join(format!("{name}.ridx"))
}

/// One indexed file: folder-relative path + blake3 content hash. Its
/// embedding is the `EMBED_DIM` slice at the same index in
/// `FolderIndex::vectors`.
#[derive(Debug)]
struct IndexEntry {
    path: PathBuf,
    hash: [u8; 32],
    /// (size, mtime in ns since the epoch); (0, 0) = unknown (v1 file).
    stamp: (u64, u64),
}

/// A file's (size, mtime ns); mtime 0 when the OS can't say.
fn file_stamp(meta: &fs::Metadata) -> (u64, u64) {
    (meta.len(), mtime_ns(meta.modified().ok()))
}

fn mtime_ns(t: Option<std::time::SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Embeddings for every supported audio file under one library folder.
///
/// Vectors live in a single contiguous `n × EMBED_DIM` buffer so
/// [`FolderIndex::search`] is one sequential scan.
#[derive(Debug, Default)]
pub struct FolderIndex {
    entries: Vec<IndexEntry>,
    vectors: Vec<f32>,
}

impl FolderIndex {
    /// Builds (or refreshes) the index of `folder`, persisting it at
    /// `index_file`.
    ///
    /// Walks `folder` recursively for `.wav/.mp3/.flac/.ogg/.aif/.aiff`
    /// (case-insensitive, sorted for determinism), hashes each file with
    /// blake3, and reuses the cached embedding from an existing
    /// `index_file` when the hash is unchanged — so unchanged files never
    /// reach `embedder`. A file whose size + mtime match the cached entry
    /// (and predate the old index) is not even re-read. A file the embedder fails on is skipped and
    /// counted in [`IndexProgress::failed`], not fatal; removed files drop
    /// out.
    ///
    /// On success the index is written to `<index_file>.part` and
    /// atomically renamed over `index_file`; on cancel or error the old
    /// file is left exactly as it was and no `.part` remains. `cancel` is
    /// checked between files — set it to abort with [`MlError::Cancelled`].
    /// `progress` runs on the calling thread once per file. A missing or
    /// corrupt `index_file` is treated as an empty cache (full rebuild),
    /// never an error.
    ///
    /// Errors: `folder` not a directory → [`MlError::InvalidInput`];
    /// unreadable folder/index path → [`MlError::Io`].
    pub fn build(
        folder: &Path,
        index_file: &Path,
        embedder: &mut dyn Embedder,
        progress: &mut dyn FnMut(IndexProgress),
        cancel: &AtomicBool,
    ) -> Result<FolderIndex, MlError> {
        let files = collect_audio_files(folder)?;
        let old = Self::open(index_file);
        // A stamp is only trusted for files last changed before the old
        // index was written (git's "racy" rule): a same-size rewrite inside
        // one mtime tick would otherwise look unchanged.
        let saved_at = mtime_ns(fs::metadata(index_file).and_then(|m| m.modified()).ok());
        let old_by_path: HashMap<&Path, usize> = old
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.as_path(), i))
            .collect();

        let total = files.len();
        let mut failed = 0usize;
        let mut entries = Vec::with_capacity(total);
        let mut vectors = Vec::with_capacity(total * EMBED_DIM);

        for (i, (abs, rel)) in files.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(MlError::Cancelled);
            }
            let stamp = fs::metadata(abs).map(|m| file_stamp(&m)).unwrap_or((0, 0));
            let cached = old_by_path
                .get(rel.as_path())
                .map(|&i| (i, &old.entries[i]));
            // Unchanged size + mtime: reuse without reading the file, so a
            // restart over a big library is a quick stat pass, not a re-read.
            let quick =
                cached.filter(|(_, e)| e.stamp == stamp && stamp.1 != 0 && stamp.1 < saved_at);
            let outcome = if let Some((i, e)) = quick {
                Some((e.hash, old.vector(i)))
            } else {
                hash_file(abs).ok().and_then(|hash| {
                    if let Some((i, e)) = cached {
                        if e.hash == hash {
                            return Some((hash, old.vector(i)));
                        }
                    }
                    embedder
                        .embed(abs)
                        .ok()
                        .filter(|v| v.iter().all(|x| x.is_finite()))
                        .map(|v| (hash, v))
                })
            };
            match outcome {
                Some((hash, vec)) => {
                    entries.push(IndexEntry {
                        path: rel.clone(),
                        hash,
                        stamp,
                    });
                    vectors.extend_from_slice(&vec);
                }
                None => failed += 1,
            }
            progress(IndexProgress {
                done: i + 1,
                total,
                failed,
                current: rel.clone(),
            });
        }

        let index = FolderIndex { entries, vectors };
        index.save(index_file)?;
        Ok(index)
    }

    /// Loads a previously saved index from `index_file`. A missing, short,
    /// corrupt, or foreign-format file yields an empty index (never an
    /// error, never a panic): callers treat it as "not built yet" and
    /// rebuild.
    pub fn open(index_file: &Path) -> FolderIndex {
        fs::read(index_file)
            .ok()
            .and_then(|data| Self::parse(&data))
            .unwrap_or_default()
    }

    /// Cosine-similarity search: returns up to `k` `(relative path, score)`
    /// pairs sorted by descending score. `query` should be L2-normalized
    /// (e.g. from `Clap::embed_text`); stored vectors are normalized too,
    /// so the dot product is cosine similarity in [-1, 1]. An empty index
    /// returns an empty vec.
    pub fn search(&self, query: &[f32; EMBED_DIM], k: usize) -> Vec<(PathBuf, f32)> {
        // shortcut: brute-force O(n·512) scan, fine to ~100k samples; upgrade to an ANN index (e.g. HNSW) past that.
        let mut scored: Vec<(usize, f32)> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, _)| (i, cosine(query, self.vector_ref(i))))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(k);
        scored
            .into_iter()
            .map(|(i, s)| (self.entries[i].path.clone(), s))
            .collect()
    }

    /// Number of indexed files.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the index has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Folder-relative paths of all indexed files, in stored (sorted)
    /// order.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries.iter().map(|e| e.path.as_path())
    }

    /// The stored embedding for the folder-relative `path` — exact
    /// match, `None` when the file isn't in this index. Callers with an
    /// absolute sample path strip the indexed folder's prefix first.
    pub fn embedding_of(&self, path: &Path) -> Option<[f32; EMBED_DIM]> {
        let i = self.entries.iter().position(|e| e.path == path)?;
        Some(self.vector(i))
    }

    /// Test constructor: builds an in-memory index from `(relative path,
    /// embedding)` pairs with zeroed content hashes. Not for production
    /// use — nothing is persisted and cache reuse never matches.
    #[doc(hidden)]
    pub fn from_embeddings(items: Vec<(PathBuf, [f32; EMBED_DIM])>) -> FolderIndex {
        let mut entries = Vec::with_capacity(items.len());
        let mut vectors = Vec::with_capacity(items.len() * EMBED_DIM);
        for (path, vec) in items {
            entries.push(IndexEntry {
                path,
                hash: [0; 32],
                stamp: (0, 0),
            });
            vectors.extend_from_slice(&vec);
        }
        FolderIndex { entries, vectors }
    }

    fn vector(&self, i: usize) -> [f32; EMBED_DIM] {
        *self.vector_ref(i)
    }

    fn vector_ref(&self, i: usize) -> &[f32; EMBED_DIM] {
        self.vectors[i * EMBED_DIM..(i + 1) * EMBED_DIM]
            .try_into()
            .expect("vectors is n × EMBED_DIM")
    }

    /// Serializes to `<index_file>.part` and atomically renames over
    /// `index_file`. On any write error the `.part` is removed and the old
    /// file is untouched.
    fn save(&self, index_file: &Path) -> Result<(), MlError> {
        if let Some(parent) = index_file.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| MlError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        let mut buf = Vec::with_capacity(16 + self.entries.len() * (4 + 256 + 32 + EMBED_DIM * 2));
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        buf.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (entry, vec) in self
            .entries
            .iter()
            .zip(self.vectors.chunks_exact(EMBED_DIM))
        {
            // Paths are stored UTF-8; a non-UTF-8 name serializes lossy and
            // simply won't match on reload (re-embedded, never corrupt).
            let path = entry.path.to_string_lossy();
            buf.extend_from_slice(&(path.len() as u32).to_le_bytes());
            buf.extend_from_slice(path.as_bytes());
            buf.extend_from_slice(&entry.hash);
            buf.extend_from_slice(&entry.stamp.0.to_le_bytes());
            buf.extend_from_slice(&entry.stamp.1.to_le_bytes());
            for &x in vec {
                buf.extend_from_slice(&f16::from_f32(x).to_bits().to_le_bytes());
            }
        }

        let mut part_os = index_file.as_os_str().to_os_string();
        part_os.push(".part");
        let part = PathBuf::from(part_os);
        let result = (|| -> std::io::Result<()> {
            File::create(&part)?.write_all(&buf)?;
            fs::rename(&part, index_file)
        })();
        result.map_err(|source| {
            let _ = fs::remove_file(&part);
            MlError::Io {
                path: index_file.to_path_buf(),
                source,
            }
        })
    }

    /// Parses the on-disk format. Returns `None` on any anomaly — the file
    /// is untrusted, so corrupt, truncated, or foreign bytes become an
    /// empty index rather than an error or a panic.
    fn parse(data: &[u8]) -> Option<FolderIndex> {
        if data.len() < 16 || &data[..8] != MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(data[8..12].try_into().ok()?);
        // v1 has no stamps: still read, so an upgrade never re-embeds.
        if version != 1 && version != FORMAT_VERSION {
            return None;
        }
        let stamp_len = if version >= 2 { 16 } else { 0 };
        let count = u32::from_le_bytes(data[12..16].try_into().ok()?) as usize;
        // Each entry is ≥ 4+32+1024 bytes on disk; cap preallocation by the
        // file size so a corrupt huge `count` can't trigger a giant alloc.
        let max_entries = data.len() / 1060 + 1;
        let mut entries = Vec::with_capacity(count.min(max_entries));
        let mut vectors = Vec::with_capacity(count.min(max_entries) * EMBED_DIM);
        let mut off = 16usize;
        for _ in 0..count {
            if off + 4 > data.len() {
                return None;
            }
            let plen = u32::from_le_bytes(data[off..off + 4].try_into().ok()?) as usize;
            off += 4;
            if plen == 0
                || plen > MAX_PATH_LEN
                || off + plen + 32 + stamp_len + EMBED_DIM * 2 > data.len()
            {
                return None;
            }
            let path_str = std::str::from_utf8(&data[off..off + plen]).ok()?;
            let path = PathBuf::from(path_str);
            // An index only ever holds folder-relative paths; absolute or
            // escaping paths mean the file is foreign or tampered with.
            let escapes = path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)));
            if escapes {
                return None;
            }
            off += plen;
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&data[off..off + 32]);
            off += 32;
            let mut stamp = (0, 0);
            if stamp_len > 0 {
                stamp.0 = u64::from_le_bytes(data[off..off + 8].try_into().ok()?);
                stamp.1 = u64::from_le_bytes(data[off + 8..off + 16].try_into().ok()?);
                off += 16;
            }
            let base = vectors.len();
            for d in 0..EMBED_DIM {
                let bits = u16::from_le_bytes(data[off + 2 * d..off + 2 * d + 2].try_into().ok()?);
                vectors.push(f16::from_bits(bits).to_f32());
            }
            off += EMBED_DIM * 2;
            if !vectors[base..].iter().all(|x| x.is_finite()) {
                return None;
            }
            entries.push(IndexEntry { path, hash, stamp });
        }
        // Trailing bytes mean the file isn't one of ours.
        if off != data.len() {
            return None;
        }
        Some(FolderIndex { entries, vectors })
    }
}

/// Runs [`FolderIndex::build`] on a background thread.
///
/// Returns an [`IndexJob`] whose [`IndexJob::progress`] gives the latest
/// [`IndexProgress`] snapshot, [`IndexJob::cancel`] aborts the build (the
/// on-disk index is left as it was), and [`IndexJob::join`] waits for the
/// result. `embedder` is moved onto the worker thread.
pub fn spawn_index<E>(folder: PathBuf, index_file: PathBuf, mut embedder: E) -> IndexJob
where
    E: Embedder + Send + 'static,
{
    let progress = Arc::new(Mutex::new(IndexProgress::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (worker_progress, worker_cancel) = (Arc::clone(&progress), Arc::clone(&cancel));
    let handle = std::thread::spawn(move || {
        let mut on_progress = |p: IndexProgress| {
            *worker_progress.lock().unwrap_or_else(|e| e.into_inner()) = p;
        };
        FolderIndex::build(
            &folder,
            &index_file,
            &mut embedder,
            &mut on_progress,
            &worker_cancel,
        )
    });
    IndexJob {
        progress,
        cancel,
        handle: Some(handle),
    }
}

/// Handle to a background index build started by [`spawn_index`].
pub struct IndexJob {
    progress: Arc<Mutex<IndexProgress>>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<FolderIndex, MlError>>>,
}

impl IndexJob {
    /// Latest progress snapshot (all zeros until the first file is
    /// processed).
    pub fn progress(&self) -> IndexProgress {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Signals the build to stop; it returns [`MlError::Cancelled`] at the
    /// next file boundary and leaves the on-disk index untouched.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Whether the worker thread has finished (success or failure).
    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| h.is_finished())
    }

    /// Waits for the build and returns its result. A worker panic becomes
    /// an [`MlError::Index`] instead of propagating. Calling `join` twice
    /// returns [`MlError::Index`] for the second call.
    pub fn join(&mut self) -> Result<FolderIndex, MlError> {
        let Some(handle) = self.handle.take() else {
            return Err(MlError::Index {
                message: "index job was already joined".to_string(),
            });
        };
        handle.join().unwrap_or_else(|_| {
            Err(MlError::Index {
                message: "index worker thread panicked; retry the index build".to_string(),
            })
        })
    }
}

/// Recursively collects `(absolute, folder-relative)` paths of supported
/// audio files under `folder`, sorted by relative path for determinism.
/// Unreadable subdirectories are skipped; an unreadable root is an error.
fn collect_audio_files(folder: &Path) -> Result<Vec<(PathBuf, PathBuf)>, MlError> {
    if !folder.is_dir() {
        return Err(MlError::InvalidInput {
            message: format!(
                "index folder {} is not an existing directory: pass the path to a sample-library folder",
                folder.display()
            ),
        });
    }
    let mut files = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(source) if dir == folder => {
                return Err(MlError::Io {
                    path: dir.clone(),
                    source,
                })
            }
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let path = entry.path();
            match entry.file_type() {
                // Directory symlinks are not followed (loop-safe); file
                // symlinks resolve via `path.is_file()` below.
                Ok(ft) if ft.is_dir() => stack.push(path),
                _ => {
                    if is_audio_file(&path) && path.is_file() {
                        let rel = path.strip_prefix(folder).unwrap_or(&path).to_path_buf();
                        files.push((path, rel));
                    }
                }
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(files)
}

fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .map(|ext| {
            let ext = ext.to_string_lossy();
            AUDIO_EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e))
        })
        .unwrap_or(false)
}

/// Streams a file through blake3; I/O errors propagate to the caller.
fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut f = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(*hasher.finalize().as_bytes());
        }
        hasher.update(&buf[..n]);
    }
}
