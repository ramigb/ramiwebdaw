//! Invite tickets: everything a peer needs to dial the host, as one
//! paste-able `rdaw1…` line of text.

use std::fmt;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};

use crate::NetError;

/// Every invite renders as `"rdaw1"` + base64url(postcard(Ticket)).
pub const TICKET_PREFIX: &str = "rdaw1";

const PARSE_HINT: &str =
    "paste the whole text from create_invite — it is one line starting with \"rdaw1\"";

/// An invite to join a hosted project: the host's address, which project the
/// invite admits to, and the shared secret that proves the holder was
/// invited. Render with `ticket.to_string()`; hand the text to the peer's
/// `join`. `Ticket::parse` reverses it.
///
/// The secret is a capability — anyone holding the text can join until the
/// host calls `revoke_invites`, which rotates the secret and kills every
/// outstanding ticket.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    /// Host iroh address: node id plus relay URL and/or direct socket addrs.
    pub node: EndpointAddr,
    /// Which project this invite admits the peer to.
    pub project_id: String,
    /// Shared invite secret, presented in the hello frame. Compared in
    /// constant time on the host; never logged.
    pub secret: [u8; 32],
}

impl Ticket {
    /// Parses `rdaw1…` text back into a ticket. `Err` messages name the
    /// expected shape so the caller can fix the paste, not guess.
    pub fn parse(text: &str) -> Result<Ticket, NetError> {
        let text = text.trim();
        let Some(body) = text.strip_prefix(TICKET_PREFIX) else {
            return Err(NetError::new(
                "invalid_ticket",
                format!("ticket must start with \"{TICKET_PREFIX}\": {PARSE_HINT}"),
            ));
        };
        let bytes = URL_SAFE_NO_PAD.decode(body).map_err(|e| {
            NetError::new(
                "invalid_ticket",
                format!("ticket is not valid base64url ({e}): {PARSE_HINT}"),
            )
        })?;
        postcard::from_bytes(&bytes).map_err(|e| {
            NetError::new(
                "invalid_ticket",
                format!("ticket is truncated or corrupt ({e}): {PARSE_HINT}"),
            )
        })
    }
}

// The secret is a credential — redact it in Debug so tickets can be logged.
impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket")
            .field("node", &self.node)
            .field("project_id", &self.project_id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl fmt::Display for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = postcard::to_allocvec(self).expect("ticket serialization cannot fail");
        write!(f, "{TICKET_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }
}
