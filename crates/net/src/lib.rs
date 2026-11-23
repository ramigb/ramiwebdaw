//! RamiWebDAW networking: an iroh endpoint speaking ALPN `rdaw/sync/1`,
//! invite tickets, a shared-secret handshake with revoke, and Loro op sync.
//!
//! The host binds a [`Host`], hands peers a [`Ticket`] from
//! [`Host::create_invite`], and peers join with [`connect`] or
//! [`Host::connect`]. `revoke_invites` rotates the secret: every outstanding
//! ticket dies and every peer that joined under the old secret is dropped.
//!
//! Wire protocol: QUIC connections carry length-prefixed postcard frames
//! (u32 LE length, max 64 MiB). The first frame on the first bi stream must
//! be a hello `{secret, project_id}`; the host replies accept or reject.
//! After `Accepted` the hello stream carries the sync protocol — [`Frame::Version`]
//! announcements answered by [`Frame::Updates`] deltas — driven by
//! [`SyncSession`] over a caller-supplied [`SyncDoc`] (`rdaw_core::Core` or
//! the headless wrapper).
//!
//! Audio blobs travel on the same authenticated connection, never on the
//! session stream: [`SyncSession::fetch_blob`] opens a NEW bi stream,
//! sends [`Frame::BlobWant`] with the 32-byte BLAKE3 hash, and the peer
//! answers [`Frame::BlobMissing`] or [`Frame::BlobHeader`] followed by the
//! raw bytes — unframed, in chunks, so a multi-gigabyte blob never sits
//! in memory. The receiver streams the body through a hasher into a temp
//! file inside the caller-supplied [`BlobStore`]'s own filesystem,
//! verifies the received count and hash, and hands the file to
//! `BlobStore::accept` — which probes it as audio and renames it into
//! place. Oversize, short, corrupt, or non-audio blobs delete the temp
//! file and bump `SyncStats::dropped_blobs`; the wire carries only
//! hashes, so a peer can never choose a local path.
//!
//! Undecodable or oversized frames drop the connection; `Updates` that
//! fail to merge are counted and ignored — peer input is untrusted and
//! must never panic the host.

mod blob;
mod endpoint;
mod presence;
mod sync;
mod ticket;

use std::fmt;

pub use blob::{BlobStore, MAX_BLOB_BYTES};
pub use endpoint::{connect, Frame, Host, HostOptions, PeerConn, PeerInfo};
pub use presence::{Presence, MAX_PRESENCE_BYTES, MAX_PRESENCE_NAME, MAX_PRESENCE_SELECTION};
pub use sync::{DocFuture, SyncDoc, SyncSession, SyncStats};
pub use ticket::Ticket;

/// QUIC ALPN for the RamiWebDAW sync protocol.
pub const ALPN: &[u8] = b"rdaw/sync/1";

/// A networking failure. `message` always says what was wrong and how to fix
/// the call so an LLM (or a human) can retry without guessing.
#[derive(Debug, Clone, PartialEq)]
pub struct NetError {
    /// Stable machine-readable code, e.g. `"invalid_ticket"`,
    /// `"invite_revoked"`, `"wrong_project"`, `"connect"`, `"timeout"`,
    /// `"io"`, `"protocol"`.
    pub code: String,
    /// Human/LLM-readable explanation + how to fix it.
    pub message: String,
}

impl NetError {
    /// Builds an error with a stable `code` and an LLM-facing `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NetError {}
