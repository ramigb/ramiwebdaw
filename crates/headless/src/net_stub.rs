//! `crate::net` for builds without the `net` feature.
//!
//! `rdaw-net` (the iroh endpoint, Loro op exchange, blob fetch/serve)
//! pulls in iroh → ring — a build that needs a Windows toolchain
//! (lib.exe) the WSL `x86_64-pc-windows-msvc` type check lacks, so that
//! check compiles `rdaw-headless --no-default-features`. This stub
//! keeps `crate::net`'s surface so `dispatch` needs no `cfg` at the
//! call sites, exactly like `ml_stub`: `Net` carries the fields the
//! transports set (`attach_net`, `set_net_local_only`) plus the no-ops
//! every dispatch runs (`notify_changed`, `end_sessions`), while the
//! six multiplayer tools (`create_invite`/`revoke_invites`/`join`/
//! `leave`/`list_peers`/`follow_peer`) answer `net_unavailable`. The
//! `net`-only `Dispatcher` methods and adapters (`remote_imported`,
//! `kick_blob_fetch`, `NetDoc`, `MediaStore`, …) stay
//! `#[cfg(feature = "net")]` — nothing else calls them.

use std::sync::Weak;

use rdaw_core::{Core, CoreError, DispatchOk, TransportState};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::dispatch::Dispatcher;

/// The dispatcher's multiplayer half without `net`: no endpoint, no
/// session, no doc/blob adapters — only the pieces dispatch and the
/// transports touch unconditionally. Same field names as `net::Net`'s
/// `pub(crate)` surface so `attach_net`/`set_net_local_only` keep one
/// signature across feature sets.
#[derive(Default)]
pub(crate) struct Net {
    /// Never set without multiplayer.
    pub(crate) remote_dirty: bool,
    /// `--net-local-only` — accepted, never read: nothing ever binds.
    #[allow(dead_code)]
    pub(crate) local_only: bool,
    /// The shared-dispatcher back-reference `attach_net` stores —
    /// never read: no session or blob fetch can exist to use it.
    #[allow(dead_code)]
    pub(crate) this: Option<Weak<Mutex<Dispatcher>>>,
}

impl Net {
    /// No session can exist without `net` — never anything to push to
    /// peers.
    pub(crate) fn notify_changed(&self, _changed: bool) {}

    /// No session can exist without `net` — never anything to tear
    /// down on a project swap.
    pub(crate) fn end_sessions(&mut self) {}

    /// No session can exist without `net` — presence never publishes.
    pub(crate) fn update_presence(&self, _core: &Core) {}

    /// No blob store without `net` — nothing to publish a media dir to.
    pub(crate) fn sync_media_dir(&mut self, _dir: &std::path::Path) {}
}

/// No-op twin of `net::d_hold_at` (the holder-tag recorder — nothing
/// to record when no session can exist).
pub(crate) struct DHold;
pub(crate) fn d_hold_at(_id: usize, _tag: impl Into<String>) -> DHold {
    DHold
}

/// The six multiplayer tools without `net`: every call is understood
/// (the tool list is feature-independent — the wire schema never
/// changes) but this host cannot serve it, so each answers
/// `net_unavailable` like `ml_stub`'s `engine_required`. Method names
/// and signatures match dispatch.rs's `#[cfg(feature = "net")]` halves
/// so the `run()` arms stay cfg-free.
impl Dispatcher {
    /// `create_invite` without `net` — see [`unavailable`].
    pub(crate) fn net_create_invite(&mut self) -> Result<Value, CoreError> {
        Err(unavailable())
    }

    /// `revoke_invites` without `net` — see [`unavailable`].
    pub(crate) fn net_revoke_invites(&mut self) -> Result<Value, CoreError> {
        Err(unavailable())
    }

    /// `join` without `net` — see [`unavailable`].
    pub(crate) fn net_join(
        &mut self,
        _ticket: &str,
        _before: Option<TransportState>,
    ) -> Result<DispatchOk, CoreError> {
        Err(unavailable())
    }

    /// `leave` without `net` — see [`unavailable`].
    pub(crate) fn net_leave(&mut self) -> Result<Value, CoreError> {
        Err(unavailable())
    }

    /// `list_peers` without `net` — see [`unavailable`].
    pub(crate) fn net_list_peers(&self) -> Result<Value, CoreError> {
        Err(unavailable())
    }

    /// `follow_peer` without `net` — see [`unavailable`].
    pub(crate) fn net_follow_peer(&mut self, _peer: Option<&str>) -> Result<Value, CoreError> {
        Err(unavailable())
    }
}

fn unavailable() -> CoreError {
    CoreError::new(
        "net_unavailable",
        "this rdaw-headless was built without multiplayer (the `net` feature); \
         create_invite/join/leave/revoke_invites/list_peers/follow_peer are unavailable — \
         rebuild with default features to enable them",
    )
}
