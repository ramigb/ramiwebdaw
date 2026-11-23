//! Multiplayer state behind the [`Dispatcher`]: an optional rdaw-net
//! `Host` + `SyncSession`, the [`SyncDoc`] adapter that funnels every
//! doc access through the shared dispatcher lock, and the media-dir
//! [`BlobStore`].
//!
//! Concurrency, in three moves:
//! - Every doc access (`version`/`export_updates`/`import_remote`)
//!   happens under the dispatcher lock — serialized with dispatch,
//!   which is required because Loro import/export commits any pending
//!   transaction and a remote op mid-command would split it in two.
//! - `import_remote`'s side effects (engine push, `project_changed`,
//!   missing-blob fetch) run while that same lock is held — they never
//!   await and never lock the session's doc mutex, so the order is
//!   always dispatcher → doc, never the reverse.
//! - `notify_local_change` and the join session's attach run OFF the
//!   dispatcher lock (spawned): the session's `sync_pass` locks the
//!   doc adapter, which locks the dispatcher — doing it under the
//!   dispatcher lock would self-deadlock.
//!
//! The iroh endpoint binds lazily on the first `create_invite`/`join`
//! — never at startup (local-first: no network until the user invites
//! or joins). The dispatch-side half (command arms, remote-import
//! effects) lives in dispatch.rs next to the fields it touches.

use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use rdaw_core::CoreError;
use rdaw_net::{
    BlobStore, Host, HostOptions, NetError, PeerConn, SyncDoc, SyncSession, Ticket, MAX_BLOB_BYTES,
};
use tokio::runtime::RuntimeFlavor;
use tokio::sync::Mutex;

use crate::dispatch::Dispatcher;

/// The dispatcher's multiplayer half: an optional rdaw-net [`Host`]
/// (bound lazily — the iroh endpoint never exists before the first
/// `create_invite`/`join`), the sync session on the live doc, and a
/// join still attaching. All doc access goes through the [`NetDoc`]
/// adapter — never a second handle on the Loro doc.
#[derive(Default)]
pub(crate) struct Net {
    /// `--net-local-only` / tests: bind 127.0.0.1, no relays or
    /// address lookup. Checked at bind time only.
    pub(crate) local_only: bool,
    /// The bound endpoint — `None` until the first network command.
    host: Option<Host>,
    /// The live sync session (hosting or joined); `SyncSession::drop`
    /// aborts its tasks and closes its links.
    session: Option<Arc<SyncSession>>,
    /// A join whose handshake passed, still attaching off-lock —
    /// `list_peers` reports it as `connected:false`. `(peer, generation)`.
    pending_join: Option<(String, u64)>,
    /// Weak back-ref the doc adapter and blob store reach the core
    /// through — set by [`Dispatcher::attach_net`].
    pub(crate) this: Option<Weak<Mutex<Dispatcher>>>,
    /// The shared SyncDoc adapter — built lazily, reused by every
    /// session this `Net` ever runs (the adapter always forwards to
    /// the CURRENT core).
    doc: Option<Arc<StdMutex<NetDoc>>>,
    /// The shared BlobStore — same lazy/forever shape as `doc` (the
    /// media dir moves with the project; the store re-reads it per
    /// call).
    store: Option<Arc<MediaStore>>,
    /// `create_invite` ran and the session is still live.
    pub(crate) hosting: bool,
    /// `join` finished handshake + attach.
    pub(crate) joined: bool,
    /// Bumped by every teardown — a pending attach whose generation
    /// went stale drops its session instead of installing it.
    generation: u64,
}

impl Net {
    /// The bound endpoint, created on first use — the iroh socket
    /// never binds at startup, only when networking is asked for.
    pub(crate) async fn ensure_host(&mut self) -> Result<(), NetError> {
        if self.host.is_none() {
            self.host = Some(
                Host::bind(HostOptions {
                    local_only: self.local_only,
                })
                .await?,
            );
        }
        Ok(())
    }

    /// Binds lazily, then runs the invite handshake — one async call so
    /// `join`'s `block_on` never mixes CoreError/NetError results.
    pub(crate) async fn connect(&mut self, ticket: &Ticket) -> Result<PeerConn, NetError> {
        self.ensure_host().await?;
        self.host
            .as_ref()
            .expect("ensure_host bound the endpoint")
            .connect(ticket)
            .await
    }

    /// The bound endpoint — `not_hosting` when `create_invite` has not
    /// run yet.
    pub(crate) fn host_ref(&self) -> Result<&Host, CoreError> {
        self.host.as_ref().ok_or_else(|| {
            CoreError::new(
                "not_hosting",
                "not hosting a session — create_invite starts one and returns the ticket peers join with",
            )
        })
    }

    /// The shared doc adapter, built lazily — needs `attach_net` to
    /// have run (both transports do it; a test's bare `Dispatcher::new`
    /// must call it too).
    pub(crate) fn doc_adapter(&mut self) -> Result<Arc<StdMutex<NetDoc>>, CoreError> {
        if let Some(doc) = &self.doc {
            return Ok(doc.clone());
        }
        let doc = Arc::new(StdMutex::new(NetDoc {
            this: self.this_weak()?,
        }));
        self.doc = Some(doc.clone());
        Ok(doc)
    }

    /// The shared blob store over the project's media dir.
    pub(crate) fn blob_store(&mut self) -> Result<Arc<MediaStore>, CoreError> {
        if let Some(store) = &self.store {
            return Ok(store.clone());
        }
        let store = Arc::new(MediaStore {
            this: self.this_weak()?,
            tmp_seq: AtomicU64::new(0),
        });
        self.store = Some(store.clone());
        Ok(store)
    }

    pub(crate) fn this_weak(&self) -> Result<Weak<Mutex<Dispatcher>>, CoreError> {
        self.this.clone().ok_or_else(|| {
            CoreError::new(
                "net_unattached",
                "this dispatcher is not attached to a shared handle — the websocket and MCP \
                 transports attach it automatically (attach_net); a host constructing a \
                 Dispatcher directly must wrap it in Arc<Mutex<…>> and call attach_net first",
            )
        })
    }

    /// `true` while a join handshake passed but its session is still
    /// attaching off-lock — joins/creates/leave must not interleave
    /// with it.
    pub(crate) fn has_pending_join(&self) -> bool {
        self.pending_join.is_some()
    }

    /// A pending attach's peer id — `list_peers` reports it
    /// `connected:false`.
    pub(crate) fn pending_peer(&self) -> Option<&str> {
        self.pending_join.as_ref().map(|(peer, _)| peer.as_str())
    }

    /// The live session's connected peer ids (`session.peers`), or
    /// none — `list_peers` reads this without touching the doc.
    pub(crate) fn connected_peers(&self) -> Vec<String> {
        self.session
            .as_ref()
            .map(|s| s.peers().iter().map(|id| id.to_string()).collect())
            .unwrap_or_default()
    }

    /// The live session, for `fetch_blob`/`notify_local_change`
    /// kick-offs in dispatch.rs.
    pub(crate) fn session(&self) -> Option<Arc<SyncSession>> {
        self.session.clone()
    }

    /// Installs a session built by the dispatch half (host enable_sync
    /// or a finished join attach).
    pub(crate) fn set_session(&mut self, session: Arc<SyncSession>) {
        self.session = Some(session);
    }

    /// Drops every sync link — `leave`, and the "leave first" of every
    /// project swap (new/open/join). The local doc is untouched: every
    /// peer keeps a full synced copy. The generation bump also kills a
    /// join still attaching. Outstanding tickets die with the session:
    /// they admitted peers to THIS doc.
    pub(crate) fn end_sessions(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending_join = None;
        self.session = None;
        self.hosting = false;
        self.joined = false;
        if let Some(host) = &self.host {
            let _ = host.revoke_invites();
        }
    }

    /// Pushes a `changed:true` dispatch's new ops to every peer — the
    /// spawn is REQUIRED: `sync_pass` locks the doc adapter, which
    /// locks the dispatcher — calling it while the caller still holds
    /// the dispatcher lock would self-deadlock. The spawned task waits
    /// the lock out and then exports the latest version (not just this
    /// commit), so ordering never matters. Off a runtime the session's
    /// periodic pass is the backstop.
    pub(crate) fn notify_changed(&self, changed: bool) {
        if !changed {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move { session.notify_local_change() });
        }
    }

    /// Parks a handshake-complete join for [`finish_join`] (spawned by
    /// the caller): `pending_join` lets `list_peers` report it, and the
    /// generation stamp lets a later teardown kill it. The attach MUST
    /// run off the dispatcher lock — `SyncSession::over`'s first act is
    /// a `Version` exchange through the adapter, which locks the
    /// dispatcher; running it while holding the lock self-deadlocks.
    pub(crate) fn stage_join(
        &mut self,
        conn: PeerConn,
        peer: String,
        doc: Arc<StdMutex<NetDoc>>,
        store: Arc<MediaStore>,
    ) -> PendingJoin {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.pending_join = Some((peer, generation));
        PendingJoin {
            conn,
            doc,
            store,
            generation,
        }
    }
}

/// A join whose invite handshake finished, handed to the spawned
/// [`finish_join`] — the session attach reads the doc (version
/// exchange) and must not run under the dispatcher lock.
pub(crate) struct PendingJoin {
    conn: PeerConn,
    doc: Arc<StdMutex<NetDoc>>,
    store: Arc<MediaStore>,
    generation: u64,
}

/// `join`'s off-lock half: wire the authenticated link into a
/// `SyncSession` (its `attach` immediately exchanges versions through
/// the doc adapter — the reason this is a spawned task), enable blob
/// fetch/serve, then install it — unless a leave/project swap bumped
/// the generation while it attached, in which case the session dies
/// with the link.
pub(crate) async fn finish_join(this: Weak<Mutex<Dispatcher>>, pending: PendingJoin) {
    let PendingJoin {
        conn,
        doc,
        store,
        generation,
    } = pending;
    let sync_doc: Arc<StdMutex<dyn SyncDoc>> = doc;
    let session = Arc::new(SyncSession::over(conn, sync_doc));
    session.enable_blobs(store, MAX_BLOB_BYTES);
    let Some(d) = this.upgrade() else {
        return;
    };
    let mut g = d.lock().await;
    // A leave/project swap bumped the generation while the session
    // attached — drop it rather than resurrecting a dead link.
    if g.net.generation != generation {
        return;
    }
    g.net.pending_join = None;
    g.net.session = Some(session);
    g.net.joined = true;
    g.net.hosting = false;
    // Audio the imported history references that this machine lacks
    // starts flowing now that a session exists to fetch it through.
    g.kick_blob_fetch();
}

/// Multi-thread runtime proof for the network paths — `block_in_place`
/// requires it, so commands refuse early (before any state changes)
/// when the host is not `rdaw-headless`'s runtime.
pub(crate) fn require_runtime() -> Result<(), CoreError> {
    match tokio::runtime::Handle::try_current() {
        Ok(h) if matches!(h.runtime_flavor(), RuntimeFlavor::MultiThread) => Ok(()),
        _ => Err(CoreError::new(
            "engine_required",
            "multiplayer needs the running host's multi-threaded tokio runtime — it is served \
             by `rdaw-headless --ws` / `--mcp-stdio` (the transports route it). This call ran \
             outside that runtime — retry through the running host's tool surface",
        )),
    }
}

/// Runs `fut` to completion inside the host's multi_thread runtime
/// while a dispatch holds the dispatcher lock — `block_in_place` moves
/// this worker's queue off so session tasks still get cores, and
/// `block_on` drives the future on this thread. Only ever used for
/// calls that never touch the document (endpoint bind, the invite
/// handshake): the doc adapter locks the dispatcher itself — a
/// doc-awaiting future here would self-deadlock.
pub(crate) fn block_on<T>(fut: impl Future<Output = Result<T, NetError>>) -> Result<T, CoreError> {
    require_runtime()?;
    let h = tokio::runtime::Handle::current();
    tokio::task::block_in_place(|| h.block_on(fut)).map_err(net_err)
}

/// NetError → CoreError, preserving the stable wire code —
/// `invalid_ticket`, `invite_revoked`, `wrong_project`, `connect`,
/// `timeout` reach the caller unchanged.
pub(crate) fn net_err(e: NetError) -> CoreError {
    CoreError::new(e.code, e.message)
}

/// Runs `f` under the shared dispatcher lock — the one funnel every
/// doc/media sync access uses. On the multi_thread runtime the session
/// tasks run on, `blocking_lock` must sit inside `block_in_place`; off
/// a runtime it blocks directly. `None` when the host is gone (or on a
/// runtime flavor net refuses to bind on) — the caller treats it as a
/// dead link.
fn with_dispatcher<R>(
    this: &Weak<Mutex<Dispatcher>>,
    f: impl FnOnce(&mut Dispatcher) -> R,
) -> Option<R> {
    let d = this.upgrade()?;
    let mut g = match tokio::runtime::Handle::try_current() {
        Ok(h) if matches!(h.runtime_flavor(), RuntimeFlavor::MultiThread) => {
            tokio::task::block_in_place(|| d.blocking_lock())
        }
        // current_thread: net refuses to bind here (require_runtime),
        // and neither blocking primitive is legal on this flavor.
        Ok(_) => return None,
        Err(_) => d.blocking_lock(),
    };
    Some(f(&mut g))
}

/// The [`SyncDoc`] rdaw-net drives: every version/export/import goes
/// through the shared dispatcher lock — Loro import/export commits any
/// pending transaction, so a remote op can never interleave with a
/// dispatch and split one command into two commits.
pub(crate) struct NetDoc {
    this: Weak<Mutex<Dispatcher>>,
}

impl SyncDoc for NetDoc {
    fn version(&self) -> Vec<u8> {
        with_dispatcher(&self.this, |g| g.core().version()).unwrap_or_default()
    }

    fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, String> {
        with_dispatcher(&self.this, |g| {
            g.core().export_updates(since).map_err(|e| e.to_string())
        })
        .unwrap_or_else(|| Err("the host is gone".to_string()))
    }

    fn import_remote(&mut self, bytes: &[u8]) -> Result<bool, String> {
        with_dispatcher(&self.this, |g| match g.core_mut().import_remote(bytes) {
            Err(e) => Err(e.to_string()),
            Ok(changed) => {
                if changed {
                    // Engine push + client nudge + missing-blob queue —
                    // still under the dispatcher lock (never awaits,
                    // never locks the session's doc mutex).
                    g.remote_imported();
                }
                Ok(changed)
            }
        })
        .unwrap_or_else(|| Err("the host is gone".to_string()))
    }
}

/// A 32-byte BLAKE3 hash as the 64-char lowercase hex the media dir
/// names blobs — the ONLY path component a peer's request ever maps to.
fn hex(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

/// The [`BlobStore`] over the project's media dir: every path is
/// derived ONLY from the requested hash (lowercase hex joined to the
/// live media dir — read under the dispatcher lock since it moves with
/// save/open/join) — a peer can never pick a local path. `accept`
/// probes the received bytes as audio (`rdaw_core::media::probe`, the
/// same check `import_audio` runs) before renaming into place;
/// verified-but-not-audio blobs die in the temp file.
pub(crate) struct MediaStore {
    this: Weak<Mutex<Dispatcher>>,
    tmp_seq: AtomicU64,
}

impl MediaStore {
    /// The live media dir — moves with save_project/open_project/join,
    /// so it is read fresh under the dispatcher lock each call.
    fn media_dir(&self) -> Option<PathBuf> {
        with_dispatcher(&self.this, |g| g.core().media_dir().to_path_buf())
    }

    /// `<media_dir>/<hex>` — the only path a blob hash ever maps to.
    fn path(&self, hash: &[u8; 32]) -> Option<PathBuf> {
        self.media_dir().map(|d| d.join(hex(hash)))
    }
}

impl BlobStore for MediaStore {
    fn open(&self, hash: &[u8; 32]) -> Option<(Box<dyn Read + Send>, u64)> {
        let path = self.path(hash)?;
        let file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some((Box::new(file), len))
    }

    fn has(&self, hash: &[u8; 32]) -> bool {
        self.path(hash).is_some_and(|p| p.is_file())
    }

    fn temp_path(&self, hash: &[u8; 32]) -> PathBuf {
        // Inside the media dir (same volume → accept's rename is
        // atomic) and named so it can never collide with a blob name
        // (64-hex) or another in-flight fetch. The `.part-` prefix
        // keeps it out of the blob scan.
        let n = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        let name = format!(".part-{}-{n}", hex(hash));
        match self.media_dir() {
            Some(dir) => {
                // The core creates the media dir lazily (a fresh or
                // just-joined project has none yet) — fetch_from
                // writes this temp file before `accept` can create
                // anything, so the dir must exist now.
                let _ = std::fs::create_dir_all(&dir);
                dir.join(name)
            }
            None => std::env::temp_dir().join(name),
        }
    }

    fn accept(&self, hash: &[u8; 32], tmp: &Path) -> Result<(), String> {
        rdaw_core::media::probe(tmp)?;
        let Some(dst) = self.path(hash) else {
            return Err("the host is gone".to_string());
        };
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create the media dir: {e}"))?;
        }
        std::fs::rename(tmp, &dst)
            .map_err(|e| format!("cannot move the verified blob into place: {e}"))
    }
}

/// Pulls each missing blob through [`SyncSession::fetch_blob`]; every
/// landed blob recompiles the project into the engine and nudges ws
/// clients — the same side effects the import that queued it had.
/// Spawned, never under the dispatcher lock (fetch_blob awaits).
pub(crate) async fn fetch_missing(
    session: Arc<SyncSession>,
    this: Weak<Mutex<Dispatcher>>,
    hashes: Vec<[u8; 32]>,
) {
    for hash in hashes {
        match session.fetch_blob(hash).await {
            Ok(()) => {
                let Some(d) = this.upgrade() else {
                    return;
                };
                let mut g = d.lock().await;
                g.remote_blob_landed();
            }
            Err(e) => {
                // Untrusted peer failure — logged, never fatal: the
                // next import's scan retries anything still missing.
                eprintln!(
                    "warning: cannot fetch synced blob {}: {} — {}",
                    hex(&hash),
                    e.code,
                    e.message
                );
            }
        }
    }
}
