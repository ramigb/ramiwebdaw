//! Ephemeral presence: the live view, selection and play state each peer
//! broadcasts over the session links. Presence is never written into the
//! Loro document — it lives only in [`SyncSession`](crate::SyncSession)'s
//! peer map and dies with the link that carried it (architecture.md §7).
//!
//! On the wire a presence is this struct serialized to JSON inside a
//! [`Frame::Presence`](crate::Frame::Presence) payload — capped at
//! [`MAX_PRESENCE_BYTES`] bytes and [`MAX_PRESENCE_SELECTION`] selection
//! ids. Both bounds are enforced by [`Presence::parse`] on receipt; the
//! sender side truncates instead of erroring so a huge local selection
//! still publishes. Only entity ids ever travel here — never paths, file
//! names, or peer names.

use serde::{Deserialize, Serialize};

use crate::NetError;

/// Byte cap for one JSON presence payload inside a `Frame::Presence` —
/// oversized payloads are dropped on receipt (counted like malformed ops,
/// never a panic and never a disconnect).
pub const MAX_PRESENCE_BYTES: usize = 4096;
/// Selection-id cap — a presence claiming more is dropped on receipt;
/// `SyncSession::set_local_presence` truncates locally instead.
pub const MAX_PRESENCE_SELECTION: usize = 256;

/// One peer's live view state — the payload of a `Frame::Presence`.
///
/// Every field is idents and flags: `view` is one of the `show` view
/// names, `target`/`selection` are entity ids (tracks, patterns, slots,
/// notes). Fields default on parse so a payload from a different build
/// version still lands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    /// The peer's focused view: `"playlist"`, `"steps"`, `"piano"` or
    /// `"mixer"`.
    pub view: String,
    /// The pattern or track id the view targets, if any.
    #[serde(default)]
    pub target: Option<String>,
    /// The peer's selected entity ids (≤ [`MAX_PRESENCE_SELECTION`]).
    #[serde(default)]
    pub selection: Vec<String>,
    /// Whether the peer's transport is rolling.
    #[serde(default)]
    pub playing: bool,
    /// Whether the peer has an agent-origin `begin_tx` group open —
    /// the "agent is editing" badge.
    #[serde(default)]
    pub agent_busy: bool,
}

impl Presence {
    /// Serialize to the `Frame::Presence` payload bytes (JSON).
    /// Serialization of plain strings/bools cannot fail.
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("presence serialization cannot fail")
    }

    /// Parse and validate a `Frame::Presence` payload — untrusted peer
    /// input: over [`MAX_PRESENCE_BYTES`], non-JSON, or a selection over
    /// [`MAX_PRESENCE_SELECTION`] is `Err`, and the caller drops and
    /// counts it (never panics, never kills the link).
    pub fn parse(bytes: &[u8]) -> Result<Presence, NetError> {
        if bytes.len() > MAX_PRESENCE_BYTES {
            return Err(NetError::new(
                "protocol",
                format!(
                    "presence payload is {} bytes; the cap is {MAX_PRESENCE_BYTES} — dropped",
                    bytes.len()
                ),
            ));
        }
        let presence: Presence = serde_json::from_slice(bytes).map_err(|e| {
            NetError::new(
                "protocol",
                format!("presence payload is not valid JSON: {e} — dropped"),
            )
        })?;
        if presence.selection.len() > MAX_PRESENCE_SELECTION {
            return Err(NetError::new(
                "protocol",
                format!(
                    "presence selection has {} ids; the cap is {MAX_PRESENCE_SELECTION} — dropped",
                    presence.selection.len()
                ),
            ));
        }
        Ok(presence)
    }
}
