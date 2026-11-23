//! Ephemeral presence: the live view, selection, play state and
//! display name each peer broadcasts over the session links. Presence
//! is never written into the Loro document — it lives only in
//! [`SyncSession`](crate::SyncSession)'s peer map and dies with the
//! link that carried it (architecture.md §7).
//!
//! On the wire a presence is this struct serialized to JSON inside a
//! [`Frame::Presence`](crate::Frame::Presence) payload — capped at
//! [`MAX_PRESENCE_BYTES`] bytes and [`MAX_PRESENCE_SELECTION`] selection
//! ids. Both bounds are enforced by [`Presence::parse`] on receipt; the
//! sender side truncates instead of erroring so a huge local selection
//! still publishes. Only entity ids and the sender's own display name
//! ever travel here — never paths or file names.

use serde::{Deserialize, Serialize};

use crate::NetError;

/// Byte cap for one JSON presence payload inside a `Frame::Presence` —
/// oversized payloads are dropped on receipt (counted like malformed ops,
/// never a panic and never a disconnect).
pub const MAX_PRESENCE_BYTES: usize = 4096;
/// Selection-id cap — a presence claiming more is dropped on receipt;
/// `SyncSession::set_local_presence` truncates locally instead.
pub const MAX_PRESENCE_SELECTION: usize = 256;
/// Display-name cap in Unicode scalar values — a longer name in an
/// incoming presence is sanitized (truncated), never an error; the
/// sender side applies the same bound. Matches the limit
/// `set_display_name` enforces (`rdaw_core::MAX_DISPLAY_NAME_CHARS`).
pub const MAX_PRESENCE_NAME: usize = 32;

/// One peer's live view state — the payload of a `Frame::Presence`.
///
/// Every field is idents, flags and the display name: `view` is one of
/// the `show` view names, `target`/`selection` are entity ids (tracks,
/// patterns, slots, notes), `name` is the peer's `set_display_name`
/// label. Fields default on parse so a payload from a different build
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
    /// The peer's display name (`set_display_name`, ≤
    /// [`MAX_PRESENCE_NAME`] chars) — the "Sam" behind "Sam's agent"
    /// labels. `None` until the peer sets one.
    #[serde(default)]
    pub name: Option<String>,
    /// The sender's Loro doc peer id as decimal text (u64) — the join
    /// key `list_peers` uses to attribute `recent_edits` rows to this
    /// node. Cosmetic only, never used for trust: a peer can claim any
    /// doc peer. `None` until the peer's presence carries it or when
    /// the value did not parse as a u64.
    #[serde(default)]
    pub doc_peer: Option<String>,
}

impl Presence {
    /// Serialize to the `Frame::Presence` payload bytes (JSON).
    /// Serialization of plain strings/bools cannot fail.
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("presence serialization cannot fail")
    }

    /// Untrusted-input cleanup for a display name — applied by
    /// [`Presence::parse`] on receipt and by
    /// `SyncSession::set_local_presence` on send: strip control
    /// characters, trim, truncate to [`MAX_PRESENCE_NAME`] chars; an
    /// empty result becomes `None`. Never fails — a bad name is
    /// sanitized, never a reason to drop the whole presence.
    pub(crate) fn sanitize_name(name: &mut Option<String>) {
        *name = name.take().and_then(|n| {
            let cleaned: String = n.chars().filter(|c| !c.is_control()).collect();
            let truncated: String = cleaned.trim().chars().take(MAX_PRESENCE_NAME).collect();
            (!truncated.is_empty()).then_some(truncated)
        });
    }

    /// Untrusted-input cleanup for `doc_peer` — applied by
    /// [`Presence::parse`] on receipt and by
    /// `SyncSession::set_local_presence` on send: keep the value only
    /// when it parses as a u64, normalized to canonical decimal text;
    /// anything else becomes `None`. Never fails — a bad doc peer is
    /// dropped from the payload, never a reason to drop the presence.
    pub(crate) fn sanitize_doc_peer(doc_peer: &mut Option<String>) {
        *doc_peer = doc_peer
            .take()
            .and_then(|s| s.trim().parse::<u64>().ok().map(|v| v.to_string()));
    }

    /// Parse and validate a `Frame::Presence` payload — untrusted peer
    /// input: over [`MAX_PRESENCE_BYTES`], non-JSON, or a selection over
    /// [`MAX_PRESENCE_SELECTION`] is `Err`, and the caller drops and
    /// counts it (never panics, never kills the link). A bad `name`
    /// is sanitized in place ([`MAX_PRESENCE_NAME`] cap, no control
    /// characters), not an error.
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
        let mut presence: Presence = serde_json::from_slice(bytes).map_err(|e| {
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
        Self::sanitize_name(&mut presence.name);
        Self::sanitize_doc_peer(&mut presence.doc_peer);
        Ok(presence)
    }
}
