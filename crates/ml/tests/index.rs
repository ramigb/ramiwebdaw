//! Offline tests for the per-folder embedding index: search speed, cache
//! reuse, cancel safety, corrupt-file recovery, and never writing into the
//! user's sample folder. Uses a `FakeEmbedder` that derives a deterministic
//! normalized vector from the file bytes — no ONNX needed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rdaw_ml::{spawn_index, Embedder, FolderIndex, IndexProgress, MlError, EMBED_DIM};

/// Deterministic xorshift64* PRNG — avoids a `rand` dev-dependency.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / (1u64 << 24) as f32
    }
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    for x in v.iter_mut() {
        *x /= n;
    }
}

/// Deterministic vector for byte content: FNV-1a seeds a xorshift stream.
fn vec_from_bytes(bytes: &[u8]) -> [f32; EMBED_DIM] {
    let mut seed = 0xcbf29ce484222325u64 ^ (bytes.len() as u64);
    for &b in bytes {
        seed = (seed ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    let mut rng = Rng(seed | 1);
    let mut v = [0.0f32; EMBED_DIM];
    for x in &mut v {
        *x = rng.next_f32() * 2.0 - 1.0;
    }
    normalize(&mut v);
    v
}

/// Counts `embed` calls; rejects files whose content is `b"unembeddable"`.
struct FakeEmbedder {
    calls: usize,
}

impl Embedder for FakeEmbedder {
    fn embed(&mut self, path: &Path) -> Result<[f32; EMBED_DIM], MlError> {
        self.calls += 1;
        let bytes = fs::read(path).map_err(|source| MlError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if bytes == b"unembeddable" {
            return Err(MlError::InvalidInput {
                message: "fake embedder rejects this file".to_string(),
            });
        }
        Ok(vec_from_bytes(&bytes))
    }
}

fn write_file(folder: &Path, rel: &str, bytes: &[u8]) {
    let p = folder.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

/// Sorted relative paths of everything under `folder` (files and dirs).
fn folder_listing(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            out.push(path.strip_prefix(folder).unwrap().to_path_buf());
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

fn part_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Five small "audio" files (plus one non-audio file) under `folder`.
fn make_library(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    write_file(folder, "kick.wav", b"kick-one");
    write_file(folder, "snare.WAV", b"snare-one"); // uppercase ext
    write_file(folder, "hats/hat.flac", b"hat-one"); // subdirectory
    write_file(folder, "pad.mp3", b"pad-one");
    write_file(folder, "bass.aiff", b"bass-one");
    write_file(folder, "notes.txt", b"not audio"); // ignored
}

#[test]
fn index_search_10k_under_100ms() {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let mut items = Vec::with_capacity(10_000);
    for i in 0..10_000usize {
        let mut v = [0.0f32; EMBED_DIM];
        for x in &mut v {
            *x = rng.next_f32() * 2.0 - 1.0;
        }
        normalize(&mut v);
        items.push((PathBuf::from(format!("sample_{i:05}.wav")), v));
    }
    let query = items[4242].1;
    let index = FolderIndex::from_embeddings(items);

    let start = Instant::now();
    let hits = index.search(&query, 20);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    println!("search over 10_000 embeddings took {ms:.2} ms");

    assert!(ms < 100.0, "search took {ms:.2} ms, expected < 100 ms");
    assert_eq!(hits.len(), 20);
    assert_eq!(
        hits[0].0,
        PathBuf::from("sample_04242.wav"),
        "the entry equal to the query must be the top hit"
    );
    assert!((hits[0].1 - 1.0).abs() < 1e-4, "self-score: {}", hits[0].1);
    for w in hits.windows(2) {
        assert!(w[0].1 >= w[1].1, "hits must be sorted descending");
    }
}

#[test]
fn index_reuses_cache_on_unchanged_files() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);

    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};

    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 5, "first build embeds every audio file");
    assert_eq!(index.len(), 5);
    assert!(index_file.is_file());

    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 0, "unchanged files must reuse cached embeddings");
    assert_eq!(index.len(), 5);

    fs::write(folder.join("hats/hat.flac"), b"hat-two").unwrap(); // changed
    write_file(&folder, "new.ogg", b"new-one"); // added
    fs::remove_file(folder.join("pad.mp3")).unwrap(); // removed

    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 2, "only the changed + added files should embed");
    assert_eq!(index.len(), 5);
    assert!(
        !index.paths().any(|p| p == Path::new("pad.mp3")),
        "removed file must drop out of the index"
    );
    assert!(index.paths().any(|p| p == Path::new("new.ogg")));
}

#[test]
fn index_cancel_keeps_old_file() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);

    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};
    let mut emb = FakeEmbedder { calls: 0 };
    FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    let old_bytes = fs::read(&index_file).unwrap();

    // Change the library so a completed build would produce a different file.
    fs::write(folder.join("kick.wav"), b"kick-two").unwrap();

    let cancel = AtomicBool::new(false);
    let mut emb = FakeEmbedder { calls: 0 };
    let mut progress = |p: IndexProgress| {
        if p.done >= 2 {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let err =
        FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap_err();
    assert!(matches!(err, MlError::Cancelled), "got: {err}");
    assert_eq!(
        fs::read(&index_file).unwrap(),
        old_bytes,
        "cancel must leave the old index file untouched"
    );
    assert!(
        !part_path(&index_file).exists(),
        "cancel must leave no .part file"
    );
}

#[test]
fn index_corrupt_file_rebuilds() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);

    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};
    let mut emb = FakeEmbedder { calls: 0 };
    FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();

    // Garbage bytes where a valid index used to be.
    fs::write(&index_file, b"\x00garbage, not an index file\x01\x02").unwrap();
    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 5, "corrupt index must re-embed everything");
    assert_eq!(index.len(), 5);

    // Truncated valid file: also treated as empty, never a panic.
    let valid = fs::read(&index_file).unwrap();
    fs::write(&index_file, &valid[..valid.len() / 2]).unwrap();
    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 5, "truncated index must re-embed everything");
    assert_eq!(index.len(), 5);

    // `open` on corrupt data yields an empty index, not an error.
    fs::write(&index_file, b"junk").unwrap();
    assert!(FolderIndex::open(&index_file).is_empty());
}

#[test]
fn index_never_writes_into_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);

    let before = folder_listing(&folder);
    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};
    let mut emb = FakeEmbedder { calls: 0 };
    FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(
        folder_listing(&folder),
        before,
        "index build must not write into the sample folder"
    );
}

#[test]
fn index_failed_files_counted_not_fatal() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);
    write_file(&folder, "broken.wav", b"unembeddable");

    let cancel = AtomicBool::new(false);
    let mut last = IndexProgress::default();
    let mut progress = |p: IndexProgress| last = p.clone();
    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 6);
    assert_eq!(index.len(), 5, "the failed file is skipped");
    assert_eq!(last.failed, 1);
    assert_eq!(last.done, 6);
    assert_eq!(last.total, 6);
    assert!(!index.paths().any(|p| p == Path::new("broken.wav")));
}

#[test]
fn index_spawn_builds_in_background() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);

    let mut job = spawn_index(folder, index_file.clone(), FakeEmbedder { calls: 0 });
    let index = job.join().unwrap();
    assert_eq!(index.len(), 5);
    let p = job.progress();
    assert_eq!(p.done, 5);
    assert_eq!(p.total, 5);
}

/// A restart over an unchanged library must not re-read the files: an
/// unreadable file with a matching size + mtime keeps its cached vector.
#[cfg(unix)]
#[test]
fn index_unchanged_stamp_skips_reading() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("index").join("samples.ridx");
    make_library(&folder);
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let kick = folder.join("kick.wav");
    fs::File::options()
        .write(true)
        .open(&kick)
        .unwrap()
        .set_modified(past)
        .unwrap();

    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};
    let mut emb = FakeEmbedder { calls: 0 };
    FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();

    fs::set_permissions(&kick, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&kick).is_ok() {
        return; // running as root: permissions can't make it unreadable
    }
    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    fs::set_permissions(&kick, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(emb.calls, 0);
    assert!(
        index.paths().any(|p| p == Path::new("kick.wav")),
        "kick must be reused from its stamp"
    );
}

/// An index written by the v1 format (no stamps) still loads, so the
/// upgrade never re-embeds a whole library.
#[test]
fn index_v1_file_still_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("samples");
    let index_file = tmp.path().join("samples.ridx");
    fs::create_dir_all(&folder).unwrap();
    write_file(&folder, "kick.wav", b"kick-one");
    let mut v1 = Vec::new();
    v1.extend_from_slice(b"RdAwIDX\0");
    v1.extend_from_slice(&1u32.to_le_bytes());
    v1.extend_from_slice(&1u32.to_le_bytes());
    v1.extend_from_slice(&8u32.to_le_bytes());
    v1.extend_from_slice(b"kick.wav");
    v1.extend_from_slice(blake3::hash(b"kick-one").as_bytes());
    for x in vec_from_bytes(b"kick-one") {
        v1.extend_from_slice(&half::f16::from_f32(x).to_bits().to_le_bytes());
    }
    fs::write(&index_file, v1).unwrap();

    let cancel = AtomicBool::new(false);
    let mut progress = |_p: IndexProgress| {};
    let mut emb = FakeEmbedder { calls: 0 };
    let index = FolderIndex::build(&folder, &index_file, &mut emb, &mut progress, &cancel).unwrap();
    assert_eq!(emb.calls, 0, "a v1 entry with the same hash must be reused");
    assert_eq!(index.len(), 1);
}
