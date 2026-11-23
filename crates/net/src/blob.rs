//! Content-addressed audio blobs on the authenticated `rdaw/sync/1`
//! connection.
//!
//! Missing audio travels by BLAKE3 hash, never by path: the fetcher
//! opens a NEW bi stream on the connection the invite hello already
//! authenticated — the session stream keeps carrying
//! `Version`/`Updates`, so a transfer never blocks op sync — sends one
//! [`Frame::BlobWant`] frame, and the peer answers [`Frame::BlobMissing`]
//! or [`Frame::BlobHeader`] followed by the raw bytes, unframed and in
//! chunks, so a 2 GiB blob never lives in memory.
//!
//! The receiver refuses a declared size over its `max_blob_bytes` cap
//! (production: [`MAX_BLOB_BYTES`]; tests set it small) before reading a
//! byte, streams the body through a BLAKE3 hasher into a temp file inside
//! the [`BlobStore`]'s own filesystem, and hands it to
//! [`BlobStore::accept`] only when the received count and the hash match
//! — `accept` probes it as audio and renames it into place. Every
//! failure deletes the temp file, counts a dropped blob, and leaves the
//! connection usable. Only streams on a connection that passed the hello
//! are served: the acceptor task spawns when a link is attached to a
//! sync session, never before.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream};

use crate::endpoint::{decode_frame, encode, read_frame, write_frame, Frame};
use crate::NetError;

/// Largest blob a fetch accepts: 2 GiB — the same per-file cap
/// `rdaw_core::media` enforces on import (docs/architecture.md §7).
pub const MAX_BLOB_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Bytes of blob body moved per read/write — a bounded buffer, never a
/// whole-blob `Vec`.
const BLOB_CHUNK: usize = 256 * 1024;

/// How long `fetch_blob` waits for a peer's `BlobMissing`/`BlobHeader`
/// answer before giving up on that peer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// The content-addressed audio store rdaw-net serves from and fetches
/// into — the host implements it (rdaw-core's `<media_dir>/<blake3 hex>`
/// layout maps onto this 1:1) so rdaw-net stays free of rdaw-core and
/// never sees a file path: the wire carries only 32-byte BLAKE3 hashes
/// and the store derives every location itself. Peer-triggered calls
/// are untrusted: return `Err`/`None`, never panic.
pub trait BlobStore: Send + Sync {
    /// Opens blob `hash` for serving — a reader at offset 0 and the byte
    /// length the wire header will declare. `None` when the store does
    /// not have the blob (the peer is answered `BlobMissing`).
    fn open(&self, hash: &[u8; 32]) -> Option<(Box<dyn Read + Send>, u64)>;

    /// Whether the store already holds `hash` — `fetch_blob` skips the
    /// peer round-trip when it does.
    fn has(&self, hash: &[u8; 32]) -> bool;

    /// A scratch path inside the store's own filesystem the receiver
    /// streams an incoming blob into — same volume as the final location
    /// so [`BlobStore::accept`] can move it into place with a rename.
    /// Each call must return a path that collides with neither a live
    /// blob nor another in-flight fetch.
    fn temp_path(&self, hash: &[u8; 32]) -> PathBuf;

    /// Validates the fully-received temp file — the production impl
    /// probes it as audio — and moves it into place as `hash`. `Err`
    /// rejects the blob: the receiver deletes `tmp` and reports
    /// `blob_not_audio` to the caller.
    fn accept(&self, hash: &[u8; 32], tmp: &Path) -> Result<(), String>;
}

/// What [`crate::SyncSession::enable_blobs`] registers: the store plus
/// the declared-size cap a test can shrink.
#[derive(Clone)]
pub(crate) struct BlobConfig {
    pub(crate) store: Arc<dyn BlobStore>,
    pub(crate) max_blob_bytes: u64,
}

/// A blob's BLAKE3 hash as the 64-char lowercase hex `import_audio`
/// names it in the media dir — used in error messages only; it is
/// never a path component rdaw-net builds.
fn blob_hex(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

/// The serving half: one task per authenticated connection answering
/// inbound blob streams. Spawned when a peer attaches to a session that
/// has blobs enabled — after the hello, so unauthenticated peers can
/// never reach the store. Returns when the connection dies.
pub(crate) fn spawn_acceptor(
    conn: &Connection,
    store: Arc<dyn BlobStore>,
) -> tokio::task::JoinHandle<()> {
    let conn = conn.clone();
    tokio::spawn(async move {
        while let Ok((send, recv)) = conn.accept_bi().await {
            let store = store.clone();
            tokio::spawn(async move { serve(&store, send, recv).await });
        }
    })
}

/// Answers one inbound blob stream: `BlobWant` → `BlobMissing` or
/// `BlobHeader` + raw bytes to EOF. Peer input is untrusted — a bad or
/// unanswerable request just drops the stream, never the connection.
async fn serve(store: &Arc<dyn BlobStore>, mut send: SendStream, mut recv: RecvStream) {
    let Ok(bytes) = read_frame(&mut recv).await else {
        return;
    };
    let Ok(Frame::BlobWant { hash }) = decode_frame::<Frame>(&bytes) else {
        return;
    };
    match store.open(&hash) {
        None => {
            let _ = write_frame(&mut send, &encode(&Frame::BlobMissing)).await;
        }
        Some((mut reader, size)) => {
            if write_frame(&mut send, &encode(&Frame::BlobHeader { size }))
                .await
                .is_err()
            {
                return;
            }
            // Stream the whole reader to EOF — a compliant store yields
            // exactly `size` bytes; a longer reader reaches the wire too
            // so the receiver's overrun check can drop the transfer.
            let mut buf = vec![0u8; BLOB_CHUNK];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if send.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        }
    }
    let _ = send.finish();
}

/// Fetches blob `hash` over `conn`: `BlobWant` on a fresh bi stream,
/// then the verified, capped, audio-only receive. Every failure deletes
/// the temp file and returns a coded `NetError` — never a panic, and
/// the connection stays usable for the next stream.
pub(crate) async fn fetch_from(
    conn: &Connection,
    cfg: &BlobConfig,
    hash: [u8; 32],
) -> Result<(), NetError> {
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| {
        NetError::new(
            "io",
            format!("cannot open a blob stream to the peer: {e} — the link may be down; retry when the peer is connected"),
        )
    })?;
    write_frame(&mut send, &encode(&Frame::BlobWant { hash })).await?;
    let _ = send.finish();

    let reply = tokio::time::timeout(REPLY_TIMEOUT, read_frame(&mut recv))
        .await
        .map_err(|_| {
            NetError::new(
                "timeout",
                format!(
                    "peer did not answer the request for blob {} within {REPLY_TIMEOUT:?} — \
                     is blob sync enabled on that peer (enable_blobs)?",
                    blob_hex(&hash)
                ),
            )
        })??;

    let size = match decode_frame::<Frame>(&reply)? {
        Frame::BlobMissing => {
            return Err(NetError::new(
                "blob_missing",
                format!(
                    "the peer does not have blob {} — try another connected peer, or \
                     ask the peer to re-import the file so its hash lands in its media dir",
                    blob_hex(&hash)
                ),
            ));
        }
        Frame::BlobHeader { size } => size,
        _ => {
            return Err(NetError::new(
                "protocol",
                "peer answered a blob request with an out-of-place frame — \
                 is it running the same rdaw-net version?",
            ));
        }
    };

    if size > cfg.max_blob_bytes {
        return Err(NetError::new(
            "blob_too_large",
            format!(
                "peer offers blob {} at {size} bytes — over the {}-byte cap \
                 (audio blobs are limited to {MAX_BLOB_BYTES} bytes / 2 GiB by the protocol, so this \
                 file cannot sync). Ask the peer to re-import a smaller export",
                blob_hex(&hash),
                cfg.max_blob_bytes
            ),
        ));
    }

    let tmp = cfg.store.temp_path(&hash);
    // Cleans up on every failure path below; `file` is dropped before
    // `remove_file`/`accept` so the path is free to rename or delete
    // (Windows cannot rename an open file).
    let mut file = std::fs::File::create(&tmp).map_err(|e| {
        NetError::new(
            "io",
            format!(
                "cannot create the blob temp file \"{}\": {e}",
                tmp.display()
            ),
        )
    })?;

    let mut hasher = blake3::Hasher::new();
    let mut received = 0u64;
    let mut buf = vec![0u8; BLOB_CHUNK];
    let mut outcome: Result<(), NetError> = Ok(());
    while received < size {
        match recv.read(&mut buf).await {
            Ok(Some(n)) => {
                received += n as u64;
                if received > size {
                    outcome = Err(NetError::new(
                        "blob_corrupt",
                        format!(
                            "peer sent more bytes than the {size} it declared for blob \
                             {} — dropped; retry fetch_blob, and if it repeats ask the \
                             peer to re-import the file",
                            blob_hex(&hash)
                        ),
                    ));
                    break;
                }
                hasher.update(&buf[..n]);
                if let Err(e) = file.write_all(&buf[..n]) {
                    outcome = Err(NetError::new(
                        "io",
                        format!("cannot write the blob temp file: {e}"),
                    ));
                    break;
                }
            }
            // The stream ended: a clean EOF after exactly `size` bytes is
            // fine, anything less is a short read — checked below.
            Ok(None) => break,
            Err(e) => {
                outcome = Err(NetError::new(
                    "io",
                    format!("the blob stream failed mid-transfer: {e} — retry fetch_blob"),
                ));
                break;
            }
        }
    }
    // Exactly `size` arrived but the peer kept writing: one more read
    // decides clean-FIN vs overrun (the server always finishes the
    // stream, so this never blocks on a compliant peer).
    if outcome.is_ok() && received == size {
        match recv.read(&mut buf).await {
            Ok(Some(_)) => {
                outcome = Err(NetError::new(
                    "blob_corrupt",
                    format!(
                        "peer sent more bytes than the {size} it declared for blob \
                         {} — dropped; retry fetch_blob, and if it repeats ask the \
                         peer to re-import the file",
                        blob_hex(&hash)
                    ),
                ));
            }
            Ok(None) => {}
            Err(e) => {
                outcome = Err(NetError::new(
                    "io",
                    format!("the blob stream failed mid-transfer: {e} — retry fetch_blob"),
                ));
            }
        }
    }
    if outcome.is_ok() && received != size {
        outcome = Err(NetError::new(
            "blob_corrupt",
            format!(
                "the blob stream ended after {received} of the {size} declared bytes \
                 for blob {} — dropped; retry fetch_blob, and if it repeats ask the \
                 peer to re-import the file",
                blob_hex(&hash)
            ),
        ));
    }
    if outcome.is_ok() {
        let digest = hasher.finalize();
        if digest.as_bytes() != &hash {
            outcome = Err(NetError::new(
                "blob_corrupt",
                format!(
                    "the received bytes hash to {}, not the requested {} — the blob \
                     was dropped as corrupt; ask the peer to re-import the file",
                    digest.to_hex(),
                    blob_hex(&hash)
                ),
            ));
        }
    }
    drop(file);
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = cfg.store.accept(&hash, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(NetError::new(
            "blob_not_audio",
            format!(
                "blob {} was rejected by the audio store: {e} — the bytes verified but \
                 are not importable audio; ask the peer to re-import the file",
                blob_hex(&hash)
            ),
        ));
    }
    Ok(())
}
