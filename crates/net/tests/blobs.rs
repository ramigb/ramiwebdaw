//! C-276: audio blobs travel by BLAKE3 hash over the authenticated
//! connection — verified on arrival, capped, audio-only. Two in-process
//! peers (real endpoints, real `Core`s behind `SyncDoc`, real temp dirs
//! behind `BlobStore`) on localhost; everything is `local_only`, no
//! traffic leaves the machine.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rdaw_core::{Command, Core, Origin};
use rdaw_net::{
    BlobStore, DocFuture, Host, HostOptions, SyncDoc, SyncSession, Ticket, MAX_BLOB_BYTES,
};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(40);

fn local() -> HostOptions {
    HostOptions { local_only: true }
}

fn user() -> Origin {
    Origin::User("blob-test".to_string())
}

/// Polls `f` until true or the deadline passes — sync is async, so tests
/// never sleep a fixed time hoping state landed.
async fn until(what: &str, deadline: Duration, f: impl Fn() -> bool) {
    let end = Instant::now() + deadline;
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A `blake3` hash as the 64-char hex `import_audio` names blobs on disk.
fn hex_of(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

/// The production-shaped `BlobStore`: a dir of `<blake3 hex>` files —
/// the same layout `Core::media_dir` uses. `accept` runs the real audio
/// probe (`rdaw_core::media::probe`) before the rename, which is what
/// keeps non-audio bytes out. `canned` lets a test rig what `open`
/// serves on the wire — wrong bytes or a wrong declared length — while
/// `has`/`temp_path`/`accept` keep working normally.
struct TestStore {
    dir: PathBuf,
    tmp_seq: AtomicU64,
    canned: Mutex<Option<(Vec<u8>, u64)>>,
}

impl TestStore {
    fn new(dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.to_path_buf(),
            tmp_seq: AtomicU64::new(0),
            canned: Mutex::new(None),
        })
    }

    fn path(&self, hash: &[u8; 32]) -> PathBuf {
        self.dir.join(hex_of(hash))
    }

    /// Writes `bytes` into the store under its content hash, like
    /// `import_audio`'s copy step. Returns the hash.
    fn add(&self, bytes: &[u8]) -> [u8; 32] {
        let hash = *blake3::hash(bytes).as_bytes();
        std::fs::write(self.path(&hash), bytes).unwrap();
        hash
    }

    /// `open` will serve `bytes` while declaring `declared` on the wire —
    /// the forgeries the corruption/oversize tests need.
    fn set_canned(&self, bytes: Vec<u8>, declared: u64) {
        *self.canned.lock().unwrap() = Some((bytes, declared));
    }

    fn clear_canned(&self) {
        *self.canned.lock().unwrap() = None;
    }

    /// Everything under the store dir — blobs and in-flight temp files.
    fn entries(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    }
}

impl BlobStore for TestStore {
    fn open(&self, hash: &[u8; 32]) -> Option<(Box<dyn Read + Send>, u64)> {
        if let Some((bytes, declared)) = self.canned.lock().unwrap().as_ref() {
            return Some((Box::new(Cursor::new(bytes.clone())), *declared));
        }
        let file = std::fs::File::open(self.path(hash)).ok()?;
        let len = file.metadata().ok()?.len();
        Some((Box::new(file), len))
    }

    fn has(&self, hash: &[u8; 32]) -> bool {
        self.path(hash).is_file()
    }

    fn temp_path(&self, hash: &[u8; 32]) -> PathBuf {
        let n = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!(".tmp-{}-{n}", hex_of(hash)))
    }

    fn accept(&self, hash: &[u8; 32], tmp: &Path) -> Result<(), String> {
        rdaw_core::media::probe(tmp)?;
        std::fs::rename(tmp, self.path(hash))
            .map_err(|e| format!("cannot move the verified blob into place: {e}"))
    }
}

/// A real tiny WAV written by the test: 64 samples of 16-bit mono PCM at
/// 8 kHz — valid RIFF/WAVE bytes `media::probe` accepts.
fn tiny_wav() -> Vec<u8> {
    const N: u32 = 64;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + N * 2).to_le_bytes());
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes()); // byte rate
    b.extend_from_slice(&2u16.to_le_bytes()); // block align
    b.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(N * 2).to_le_bytes());
    for i in 0..N {
        b.extend_from_slice(&((i as i16) * 200).to_le_bytes());
    }
    b
}

/// The test-side `SyncDoc`: a real `Core`, the same wiring the sync
/// tests and headless use — rdaw-net itself stays independent of
/// rdaw-core.
struct CoreDoc(Mutex<Core>);

impl SyncDoc for CoreDoc {
    fn version(&self) -> DocFuture<'_, Vec<u8>> {
        Box::pin(async move { self.0.lock().unwrap().version() })
    }

    fn export_updates<'a>(&'a self, since: &'a [u8]) -> DocFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .export_updates(since)
                .map_err(|e| e.to_string())
        })
    }

    fn import_remote<'a>(&'a self, bytes: &'a [u8]) -> DocFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .import_remote(bytes)
                .map_err(|e| e.to_string())
        })
    }
}

type SharedDoc = Arc<CoreDoc>;

fn shared(core: Core) -> (SharedDoc, Arc<dyn SyncDoc>) {
    let doc = Arc::new(CoreDoc(Mutex::new(core)));
    let sync_doc: Arc<dyn SyncDoc> = doc.clone();
    (doc, sync_doc)
}

fn project_json(doc: &SharedDoc) -> Value {
    let guard = doc.0.lock().unwrap();
    serde_json::to_value(guard.project()).unwrap()
}

/// One peer: its own bound endpoint, doc, session, and blob store.
struct Peer {
    /// Never read — held so the endpoint and its links stay alive for
    /// the test's duration.
    #[allow(dead_code)]
    host: Host,
    doc: SharedDoc,
    session: Arc<SyncSession>,
    store: Arc<TestStore>,
}

/// The host peer: project `core`, sync + blobs enabled, invite created —
/// blobs before the ticket so peers that join find the acceptor up.
async fn host_peer(core: Core, project: &str, store: Arc<TestStore>, cap: u64) -> (Peer, Ticket) {
    let host = Host::bind(local()).await.unwrap();
    let (doc, sync_doc) = shared(core);
    let session = Arc::new(host.enable_sync(sync_doc));
    session.enable_blobs(store.clone(), cap);
    let ticket = host.create_invite(project);
    (
        Peer {
            host,
            doc,
            session,
            store,
        },
        ticket,
    )
}

/// A joining peer: connects by ticket, then enables blobs — covering the
/// link that already exists, which is also the path a caller takes when
/// wiring a store onto a running session.
async fn join_peer(ticket: &Ticket, core: Core, store: Arc<TestStore>, cap: u64) -> Peer {
    let host = Host::bind(local()).await.unwrap();
    let (doc, sync_doc) = shared(core);
    let session = Arc::new(
        SyncSession::connect(&host, ticket, sync_doc)
            .await
            .expect("join by ticket"),
    );
    session.enable_blobs(store.clone(), cap);
    Peer {
        host,
        doc,
        session,
        store,
    }
}

#[tokio::test]
async fn missing_audio_transfers_and_verifies() {
    tokio::time::timeout(TIMEOUT, async {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let store_a = TestStore::new(dir_a.path());
        let store_b = TestStore::new(dir_b.path());
        let wav = tiny_wav();
        let hash = store_a.add(&wav);

        let (_a, ticket) = host_peer(Core::new(), "proj-blobs", store_a, MAX_BLOB_BYTES).await;
        let b = join_peer(&ticket, Core::new_empty(), store_b, MAX_BLOB_BYTES).await;

        b.session.fetch_blob(hash).await.expect("blob fetch");

        // The landed file is byte-identical and sits under its hash name.
        let got = std::fs::read(b.store.path(&hash)).unwrap();
        assert_eq!(got, wav, "transferred bytes differ");
        assert_eq!(blake3::hash(&got).as_bytes(), &hash, "content hash");
        assert_eq!(b.session.stats().fetched_blobs, 1);

        // A second fetch is a no-op — the store already has the blob.
        b.session.fetch_blob(hash).await.unwrap();
        assert_eq!(b.session.stats().fetched_blobs, 1, "no re-transfer");
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn corrupt_blob_dropped() {
    tokio::time::timeout(TIMEOUT, async {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let store_a = TestStore::new(dir_a.path());
        let store_b = TestStore::new(dir_b.path());
        let wav = tiny_wav();
        let hash = *blake3::hash(&wav).as_bytes();

        // A serves bytes that are NOT the requested blob (same length —
        // a pure hash mismatch at verify time).
        let mut wrong = wav.clone();
        wrong[44] ^= 0xff;
        store_a.set_canned(wrong, wav.len() as u64);

        let (a, ticket) =
            host_peer(Core::new(), "proj-corrupt", store_a.clone(), MAX_BLOB_BYTES).await;
        let b = join_peer(&ticket, Core::new_empty(), store_b, MAX_BLOB_BYTES).await;

        let err = b.session.fetch_blob(hash).await.unwrap_err();
        assert_eq!(err.code, "blob_corrupt", "{err:?}");
        assert!(err.message.contains("re-import"), "{}", err.message);
        assert_eq!(b.session.stats().dropped_blobs, 1);
        assert!(
            !b.store.path(&hash).exists() && b.store.entries().is_empty(),
            "nothing may be stored — blob or temp file"
        );

        // The connection stays usable after a bad blob: an honest
        // transfer over the same link lands the real bytes.
        store_a.clear_canned();
        store_a.add(&wav);
        b.session.fetch_blob(hash).await.expect("honest re-fetch");
        assert_eq!(std::fs::read(b.store.path(&hash)).unwrap(), wav);

        // And doc sync still converges afterwards.
        until("initial doc sync", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
        })
        .await;
        a.doc
            .0
            .lock()
            .unwrap()
            .dispatch(Command::SetTempo { bpm: 97.0 }, user())
            .unwrap();
        a.session.notify_local_change().await;
        until("edit after bad blob syncs", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
                && b.doc.0.lock().unwrap().project().tempo_bpm == 97.0
        })
        .await;
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn oversize_blob_dropped() {
    tokio::time::timeout(TIMEOUT, async {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let store_a = TestStore::new(dir_a.path());
        let store_b = TestStore::new(dir_b.path());
        let wav = tiny_wav();
        let hash = *blake3::hash(&wav).as_bytes();
        // A small cap tests the 2 GB rule without gigabytes.
        let cap = wav.len() as u64 + 1000;

        let (_a, ticket) = host_peer(Core::new(), "proj-oversize", store_a.clone(), cap).await;
        let b = join_peer(&ticket, Core::new_empty(), store_b, cap).await;

        // 1) Declared size over the cap: refused before a byte is read.
        store_a.set_canned(wav.clone(), cap + 1);
        let err = b.session.fetch_blob(hash).await.unwrap_err();
        assert_eq!(err.code, "blob_too_large", "{err:?}");
        assert!(
            b.store.entries().is_empty(),
            "nothing read or stored for an over-cap blob"
        );

        // 2) The peer sends MORE bytes than the declared size: dropped.
        let mut padded = wav.clone();
        padded.extend_from_slice(&[0xaa; 32]);
        store_a.set_canned(padded, wav.len() as u64);
        let err = b.session.fetch_blob(hash).await.unwrap_err();
        assert_eq!(err.code, "blob_corrupt", "{err:?}");
        assert!(
            b.store.entries().is_empty(),
            "nothing stored for an overrun blob"
        );
        assert_eq!(b.session.stats().dropped_blobs, 2);
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn non_audio_blob_rejected() {
    tokio::time::timeout(TIMEOUT, async {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let store_a = TestStore::new(dir_a.path());
        let store_b = TestStore::new(dir_b.path());
        // Correct hash, correct bytes — the bytes are just not audio, so
        // the store's probe must refuse them at `accept`.
        let text = b"this is not audio, it is a poem about a kick drum".to_vec();
        let hash = *blake3::hash(&text).as_bytes();
        store_a.set_canned(text.clone(), text.len() as u64);

        let (_a, ticket) = host_peer(Core::new(), "proj-nonaudio", store_a, MAX_BLOB_BYTES).await;
        let b = join_peer(&ticket, Core::new_empty(), store_b, MAX_BLOB_BYTES).await;

        let err = b.session.fetch_blob(hash).await.unwrap_err();
        assert_eq!(err.code, "blob_not_audio", "{err:?}");
        assert!(err.message.contains("re-import"), "{}", err.message);
        assert!(b.store.entries().is_empty(), "non-audio must not land");
        assert_eq!(b.session.stats().dropped_blobs, 1);
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn missing_blob_reports_missing() {
    tokio::time::timeout(TIMEOUT, async {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let store_a = TestStore::new(dir_a.path());
        let store_b = TestStore::new(dir_b.path());
        let hash = *blake3::hash(b"blob nobody has").as_bytes();

        let (_a, ticket) = host_peer(Core::new(), "proj-missing", store_a, MAX_BLOB_BYTES).await;
        let b = join_peer(&ticket, Core::new_empty(), store_b, MAX_BLOB_BYTES).await;

        let err = b.session.fetch_blob(hash).await.unwrap_err();
        assert_eq!(err.code, "blob_missing", "{err:?}");
        assert!(err.message.contains("re-import"), "{}", err.message);
        assert_eq!(b.session.stats().dropped_blobs, 1);
        assert!(b.store.entries().is_empty());
    })
    .await
    .expect("test timed out");
}
