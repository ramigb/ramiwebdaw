//! RamiWebDAW networking: an iroh endpoint speaking ALPN `rdaw/sync/1`,
//! invite tickets, and a shared-secret handshake with revoke.
//!
//! The host binds a [`Host`], hands peers a [`Ticket`] from
//! [`Host::create_invite`], and peers join with [`connect`] or
//! [`Host::connect`]. `revoke_invites` rotates the secret: every outstanding
//! ticket dies and every peer that joined under the old secret is dropped.
//!
//! Wire protocol: QUIC connections carry length-prefixed postcard frames
//! (u32 LE length, max 64 MiB). The first frame on the first bi stream must
//! be a hello `{secret, project_id}`; the host replies accept or reject.
//! Undecodable or oversized frames drop the connection — peer input is
//! untrusted and must never panic the host.

mod endpoint;
mod ticket;

use std::fmt;

pub use endpoint::{connect, Host, HostOptions, PeerConn, PeerInfo};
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
