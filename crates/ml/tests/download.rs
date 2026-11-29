//! Offline tests for the model downloader: verify, cancel, skip, and the
//! embedded manifest.

use std::cell::Cell;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use rdaw_ml::{download_files, model, models, MlError, Model, ModelFile, Progress};
use sha2::{Digest, Sha256};

fn sha256(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn file_entry(path: &str, data: &[u8], correct_hash: bool) -> ModelFile {
    ModelFile {
        path: path.to_string(),
        url: format!("https://example.invalid/{path}"),
        sha256: if correct_hash {
            sha256(data)
        } else {
            "0".repeat(64)
        },
        size: data.len() as u64,
    }
}

fn fake_model(files: Vec<ModelFile>) -> Model {
    Model {
        name: "fake".to_string(),
        description: "test fixture".to_string(),
        license: "MIT".to_string(),
        homepage: "https://example.invalid".to_string(),
        kind: String::new(),
        credit: String::new(),
        files,
    }
}

fn part_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

#[test]
fn bad_hash_rejected_and_no_final_file() {
    let tmp = tempfile::tempdir().unwrap();
    let data = b"not the real weights".to_vec();
    let m = fake_model(vec![file_entry("weights.onnx", &data, false)]);

    let mut open = |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
        Ok(Box::new(io::Cursor::new(data.clone())))
    };
    let mut progress = |_p: Progress| {};
    let cancel = AtomicBool::new(false);

    let err = download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap_err();
    assert!(err.to_string().contains("hash mismatch"), "got: {err}");

    let target = tmp.path().join("fake/weights.onnx");
    assert!(!target.exists(), "final path must not exist");
    assert!(!part_path(&target).exists(), ".part must be deleted");
}

#[test]
fn good_file_verified_and_renamed() {
    let tmp = tempfile::tempdir().unwrap();
    let data = vec![0xABu8; 150_000]; // > 64 KiB, exercises chunked loop
    let m = fake_model(vec![file_entry("sub/dir/model.onnx", &data, true)]);

    let mut open = |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
        Ok(Box::new(io::Cursor::new(data.clone())))
    };
    let mut last = None;
    let mut progress = |p: Progress| {
        last = Some((p.bytes_done, p.bytes_total));
    };
    let cancel = AtomicBool::new(false);

    let dir = download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap();
    assert_eq!(dir, tmp.path().join("fake"));

    let target = dir.join("sub/dir/model.onnx");
    assert_eq!(fs::read(&target).unwrap(), data);
    assert!(!part_path(&target).exists(), ".part must be renamed away");

    let (done, total) = last.expect("progress never called");
    assert_eq!((done, total), (150_000, 150_000));
}

#[test]
fn cancel_leaves_no_partial() {
    let tmp = tempfile::tempdir().unwrap();
    let data = vec![7u8; 200 * 1024];
    let m = fake_model(vec![file_entry("big.onnx", &data, true)]);

    let mut open = |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
        Ok(Box::new(io::Cursor::new(data.clone())))
    };
    let cancel = AtomicBool::new(false);
    let mut progress = |p: Progress| {
        if p.bytes_done > 0 {
            cancel.store(true, Ordering::Relaxed);
        }
    };

    let err = download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap_err();
    assert!(matches!(err, MlError::Cancelled), "got: {err}");

    let target = tmp.path().join("fake/big.onnx");
    assert!(!target.exists(), "final path must not exist");
    assert!(!part_path(&target).exists(), ".part must be deleted");
}

#[test]
fn existing_verified_file_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let data = b"verified weights".to_vec();
    let m = fake_model(vec![file_entry("weights.onnx", &data, true)]);
    let cancel = AtomicBool::new(false);

    {
        let mut open = |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
            Ok(Box::new(io::Cursor::new(data.clone())))
        };
        let mut progress = |_p: Progress| {};
        download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap();
    }
    assert!(tmp.path().join("fake/weights.onnx").is_file());

    // Second call: file verifies, so `open` must never run.
    let mut opens = 0u32;
    let mut open = |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
        opens += 1;
        Ok(Box::new(io::empty()))
    };
    let mut progress = |_p: Progress| {};
    download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap();
    assert_eq!(opens, 0, "verified file must be skipped without opening");
}

/// A response reader that counts the bytes the download actually
/// consumed, so the oversized test can prove the stream is cut off
/// instead of drained.
struct Counted {
    inner: io::Cursor<Vec<u8>>,
    read: Rc<Cell<u64>>,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

#[test]
fn download_caps_oversized_file() {
    let tmp = tempfile::tempdir().unwrap();
    const SIZE: usize = 150_000;
    const CHUNK: usize = 64 * 1024;
    // The manifest pins `size` bytes but the server streams more.
    let data = vec![0xCDu8; SIZE + 10_000];
    let mut entry = file_entry("weights.onnx", &data[..SIZE], false);
    entry.size = SIZE as u64;
    let m = fake_model(vec![entry]);

    let read = Rc::new(Cell::new(0u64));
    let mut open = {
        let read = Rc::clone(&read);
        let data = data.clone();
        move |_f: &ModelFile| -> Result<Box<dyn Read>, MlError> {
            Ok(Box::new(Counted {
                inner: io::Cursor::new(data.clone()),
                read: Rc::clone(&read),
            }))
        }
    };
    let mut progress = |_p: Progress| {};
    let cancel = AtomicBool::new(false);

    let err = download_files(&m, tmp.path(), &mut open, &mut progress, &cancel).unwrap_err();
    assert!(
        matches!(err, MlError::FileTooLarge { expected_bytes, .. } if expected_bytes == SIZE as u64),
        "got: {err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("150000"),
        "error must name the expected size: {msg}"
    );
    assert!(
        msg.contains("download_model"),
        "error must name the fix: {msg}"
    );

    let target = tmp.path().join("fake/weights.onnx");
    assert!(!target.exists(), "final path must not exist");
    assert!(!part_path(&target).exists(), ".part must be deleted");

    // At most the declared size plus one read chunk left the reader.
    let consumed = read.get();
    assert!(
        consumed > SIZE as u64 && consumed <= SIZE as u64 + CHUNK as u64,
        "expected the stream cut at ~size + one chunk, consumed {consumed}"
    );
}

#[test]
fn manifest_has_clap() {
    assert!(models().iter().any(|m| m.name == "clap"));

    let clap = model("clap").unwrap();
    assert_eq!(clap.files.len(), 7);
    for f in &clap.files {
        assert_eq!(f.sha256.len(), 64, "{}: sha256 length", f.path);
        assert!(
            f.sha256.chars().all(|c| c.is_ascii_hexdigit()),
            "{}: sha256 not hex",
            f.path
        );
    }

    let err = model("no-such-model").unwrap_err().to_string();
    assert!(err.contains("clap"), "error must list valid names: {err}");
}
