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

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use rdaw_core::{Core, CoreError, RemoteEdit};
use rdaw_net::{
    BlobStore, DocFuture, Host, HostOptions, NetError, PeerConn, Presence, SyncDoc, SyncSession,
    Ticket, MAX_BLOB_BYTES,
};
use tokio::runtime::RuntimeFlavor;
use tokio::sync::{watch, Mutex};

use crate::dispatch::Dispatcher;

/// The bounded ring of remote-edit records `list_peers` serves as
/// `recent_edits` — one row per remote doc peer + agent flag per
/// flushed import burst, newest evicting oldest.
pub(crate) const REMOTE_EDITS_MAX: usize = 32;

/// One `recent_edits` row — a [`RemoteEdit`] plus the monotonic seq
/// the UI tracks to spot a new burst.
#[derive(Debug, Clone)]
pub(crate) struct RemoteEditRecord {
    /// Ring sequence — strictly increasing within a session.
    pub(crate) seq: u64,
    /// The authoring Loro doc peer id (matches a peer row's
    /// `doc_peer` — iroh node ids live in `peer`).
    pub(crate) doc_peer: u64,
    /// `agent:<peer>` origin (`agent:true`) vs `user:` — the "Sam's
    /// agent" label input.
    pub(crate) agent: bool,
    /// Entity ids the burst touched (deduped, ≤ 64).
    pub(crate) entities: Vec<String>,
}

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
    doc: Option<Arc<NetDoc>>,
    /// The shared BlobStore — same lazy/forever shape as `doc` (the
    /// media dir moves with the project; the store re-reads it per
    /// call through `media_rx`, never the dispatcher lock).
    store: Option<Arc<MediaStore>>,
    /// The live media dir, republished by the dispatcher after every
    /// command (it moves with save/open/join). `MediaStore` reads the
    /// receiver — a leaf watch channel — so blob serving/fetching never
    /// waits on the dispatcher lock from a session task. `None` until
    /// the first publish.
    media_tx: Option<watch::Sender<Option<PathBuf>>>,
    /// `create_invite` ran and the session is still live.
    pub(crate) hosting: bool,
    /// `join` finished handshake + attach.
    pub(crate) joined: bool,
    /// `follow_peer`'s target — the connected peer id this node
    /// mirrors; cleared by `end_sessions` and when the peer's link
    /// drops (the presence watch notices).
    pub(crate) following: Option<String>,
    /// Bumped by every teardown — a pending attach whose generation
    /// went stale drops its session instead of installing it.
    generation: u64,
    /// `remote_imported`/`remote_blob_landed` coalescing flag: while
    /// set, a spawned flush task owns the expensive follow-up (engine
    /// recompile + missing-blob scan) so each imported frame pays a
    /// nudge under the dispatcher lock, not a full follow-up.
    pub(crate) remote_dirty: bool,
    /// The doc version captured before the first import of an
    /// unflushed burst — `remote_edits`' "since" for
    /// `flush_remote_followup`. `None` when no burst is pending.
    pub(crate) remote_since: Option<Vec<u8>>,
    /// `join` swapped in the placeholder doc but its initial sync has
    /// not landed yet: the first changed import IS that sync (the
    /// host's whole history — delivered as one `Updates` frame), so
    /// `import_remote` never arms `remote_since` for it and clears the
    /// flag there. Resyncs on a live doc don't need it — their diffs
    /// only cover ops new to this doc.
    pub(crate) join_sync_pending: bool,
    /// The bounded ring of remote-edit records `list_peers` serves as
    /// `recent_edits` — filled by `flush_remote_followup`, cleared by
    /// `end_sessions` (new/open/join/leave all route through it).
    pub(crate) remote_edits: VecDeque<RemoteEditRecord>,
    /// The seq stamped on the next pushed record — restarts on
    /// session teardown.
    remote_edit_seq: u64,
    /// Blob hashes an in-flight `fetch_missing` run owns —
    /// `kick_blob_fetch` skips them so two runs never loop on the same
    /// hash; each run frees its marks when it ends.
    pub(crate) blob_inflight: HashSet<[u8; 32]>,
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
    pub(crate) fn doc_adapter(&mut self) -> Result<Arc<NetDoc>, CoreError> {
        if let Some(doc) = &self.doc {
            return Ok(doc.clone());
        }
        let doc = Arc::new(NetDoc {
            this: self.this_weak()?,
        });
        self.doc = Some(doc.clone());
        Ok(doc)
    }

    /// The shared blob store over the project's media dir.
    pub(crate) fn blob_store(&mut self) -> Result<Arc<MediaStore>, CoreError> {
        if let Some(store) = &self.store {
            return Ok(store.clone());
        }
        let media_rx = self.media_tx().subscribe();
        let store = Arc::new(MediaStore {
            media_rx,
            tmp_seq: AtomicU64::new(0),
        });
        self.store = Some(store.clone());
        Ok(store)
    }

    /// The media-dir broadcaster — the store's receiver half means blob
    /// tasks never wait on the dispatcher for the current dir.
    fn media_tx(&mut self) -> &watch::Sender<Option<PathBuf>> {
        self.media_tx.get_or_insert_with(|| watch::channel(None).0)
    }

    /// Republishes the media dir when it moved — runs where
    /// `update_presence` does (end of every dispatch), so `MediaStore`
    /// sees a save/open/join's new dir without ever taking this lock.
    pub(crate) fn sync_media_dir(&mut self, dir: &Path) {
        self.media_tx().send_if_modified(|d| {
            if d.as_deref() == Some(dir) {
                false
            } else {
                *d = Some(dir.to_path_buf());
                true
            }
        });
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
    /// or a finished join attach) and starts its presence watch task —
    /// guarded on a live runtime + attached dispatcher so a bare
    /// `Dispatcher::new` in a sync test still works.
    pub(crate) fn set_session(&mut self, session: Arc<SyncSession>) {
        if tokio::runtime::Handle::try_current().is_ok() {
            if let Some(this) = self.this.clone() {
                spawn_presence_watch(&session, this);
            }
        }
        self.session = Some(session);
    }

    /// Recomputes the local presence from core runtime state — view,
    /// target, selection, transport, an open agent `begin_tx` — and
    /// pushes it to the session. Cheap: `set_local_presence` no-ops
    /// when the value is unchanged, so this runs after every command
    /// dispatch (show/select/play/stop/begin_tx/end_tx/new_project and
    /// everything else) rather than on a hand-picked list.
    pub(crate) fn update_presence(&self, core: &Core) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let view = core.view();
        session.set_local_presence(Presence {
            view: view.view.clone(),
            target: view.target.clone(),
            selection: view.selection.clone(),
            playing: core.transport().playing,
            agent_busy: core.agent_busy(),
            name: core.display_name().map(str::to_owned),
            // The live doc's peer id — moves with new/open/join, so
            // peers' rows always carry the doc peer their edits sign.
            doc_peer: Some(core.peer_id().to_string()),
        });
    }

    /// Pushes a remote-edit record into the bounded ring (oldest
    /// evicted past [`REMOTE_EDITS_MAX`]) — `list_peers` →
    /// `recent_edits` reads it oldest-first.
    pub(crate) fn record_remote_edit(&mut self, edit: RemoteEdit) {
        self.remote_edit_seq = self.remote_edit_seq.wrapping_add(1);
        if self.remote_edits.len() == REMOTE_EDITS_MAX {
            self.remote_edits.pop_front();
        }
        self.remote_edits.push_back(RemoteEditRecord {
            seq: self.remote_edit_seq,
            doc_peer: edit.doc_peer,
            agent: edit.agent,
            entities: edit.entities,
        });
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
        self.following = None;
        // The next doc (or no doc) owes the UI a blank slate — a
        // project swap's early remote history is not "recent edits".
        self.remote_edits.clear();
        self.remote_edit_seq = 0;
        self.remote_since = None;
        self.join_sync_pending = false;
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
            h.spawn(async move { session.notify_local_change().await });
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
        doc: Arc<NetDoc>,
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
    doc: Arc<NetDoc>,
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
    let sync_doc: Arc<dyn SyncDoc> = doc;
    let session = Arc::new(SyncSession::over(conn, sync_doc).await);
    session.enable_blobs(store, MAX_BLOB_BYTES);
    let Some(d) = this.upgrade() else {
        return;
    };
    let mut g = d.lock().await;
    let _h = d_hold(&d, "finish_join");
    // A leave/project swap bumped the generation while the session
    // attached — drop it rather than resurrecting a dead link.
    if g.net.generation != generation {
        return;
    }
    g.net.pending_join = None;
    g.net.set_session(session);
    g.net.joined = true;
    g.net.hosting = false;
    // Publish this node's presence on the fresh host link — the host
    // stamps and relays it so the rest of the session sees it too.
    g.net.update_presence(g.core());
    // The join swapped the project — the media dir moved too, and the
    // blob store must see it without ever taking this lock.
    let media_dir = g.core().media_dir().to_path_buf();
    g.net.sync_media_dir(&media_dir);
    // Audio the imported history references that this machine lacks
    // starts flowing now that a session exists to fetch it through.
    g.kick_blob_fetch();
}

/// The session's presence watch: every peers/presence tick locks the
/// dispatcher and runs [`Dispatcher::presence_changed`] — the
/// `peers_changed` ws push and the `follow_peer` view mirror. The task
/// holds no session handle, so it dies with the session (its watch
/// sender drops and `changed()` errs).
pub(crate) fn spawn_presence_watch(session: &Arc<SyncSession>, this: Weak<Mutex<Dispatcher>>) {
    let mut rx = session.presence_changes();
    tokio::spawn(async move {
        loop {
            if rx.changed().await.is_err() {
                return;
            }
            let Some(d) = this.upgrade() else {
                return;
            };
            let mut g = d.lock().await;
            let _h = d_hold(&d, "presence_watch");
            g.presence_changed();
        }
    });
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

// Deadlock diagnostics behind the test helper's 30 s `d.lock()` bound
// (crates/headless/tests/net.rs): every dispatcher-lock acquisition
// records a tag so a wedged holder is NAMED in the panic instead of a
// silent 120 s external timeout. Cost is one HashMap insert/remove per
// acquisition — nothing per frame.
static D_HOLD: std::sync::LazyLock<
    StdMutex<std::collections::HashMap<usize, (String, std::time::Instant)>>,
> = std::sync::LazyLock::new(|| StdMutex::new(std::collections::HashMap::new()));

pub(crate) struct DHold(usize);
impl Drop for DHold {
    fn drop(&mut self) {
        D_HOLD
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}
pub(crate) fn d_hold_at(id: usize, tag: impl Into<String>) -> DHold {
    D_HOLD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, (tag.into(), std::time::Instant::now()));
    DHold(id)
}
pub(crate) fn d_hold(d: &Mutex<Dispatcher>, tag: impl Into<String>) -> DHold {
    d_hold_at(d as *const Mutex<Dispatcher> as usize, tag)
}
#[doc(hidden)]
pub fn d_holder_snapshot(d: &Mutex<Dispatcher>) -> String {
    let id = d as *const Mutex<Dispatcher> as usize;
    let m = D_HOLD.lock().unwrap_or_else(|e| e.into_inner());
    match m.get(&id) {
        Some((tag, t)) => format!("{tag} (held {:?})", t.elapsed()),
        None => "none".into(),
    }
}

/// The [`SyncDoc`] rdaw-net drives: every version/export/import awaits
/// the shared dispatcher lock — Loro import/export commits any pending
/// transaction, so a remote op can never interleave with a dispatch and
/// split one command into two commits. The lock is taken ASYNC inside
/// each future: a session task waiting on this dispatcher is a normal
/// schedulable `lock().await` — parking a thread on it instead
/// (`block_in_place` + `blocking_lock`) convoyed the wait queue with
/// migrated workers until a queued holder's wake starved past every
/// bound (the C-280 hang).
pub(crate) struct NetDoc {
    this: Weak<Mutex<Dispatcher>>,
}

impl SyncDoc for NetDoc {
    fn version(&self) -> DocFuture<'_, Vec<u8>> {
        Box::pin(async move {
            let Some(d) = self.this.upgrade() else {
                return Vec::new();
            };
            let g = d.lock().await;
            let _h = d_hold(&d, "netdoc::version");
            g.core().version()
        })
    }

    fn export_updates<'a>(&'a self, since: &'a [u8]) -> DocFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            let Some(d) = self.this.upgrade() else {
                return Err("the host is gone".to_string());
            };
            let g = d.lock().await;
            let _h = d_hold(&d, "netdoc::export");
            g.core().export_updates(since).map_err(|e| e.to_string())
        })
    }

    /// One dispatcher locking for the whole sync pass — the default
    /// loops would pay a `lock().await` per peer.
    fn export_updates_many<'a>(
        &'a self,
        sinces: &'a [Vec<u8>],
    ) -> DocFuture<'a, Vec<Result<Vec<u8>, String>>> {
        Box::pin(async move {
            let Some(d) = self.this.upgrade() else {
                return sinces
                    .iter()
                    .map(|_| Err("the host is gone".to_string()))
                    .collect();
            };
            let g = d.lock().await;
            let _h = d_hold(&d, "netdoc::export_many");
            sinces
                .iter()
                .map(|s| g.core().export_updates(s).map_err(|e| e.to_string()))
                .collect()
        })
    }

    fn import_remote<'a>(&'a self, bytes: &'a [u8]) -> DocFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let Some(d) = self.this.upgrade() else {
                return Err("the host is gone".to_string());
            };
            let mut g = d.lock().await;
            let _h = d_hold(&d, "netdoc::import");
            // The burst's "before" — captured once per unflushed burst
            // (a version-vector encode is cheap) so the coalesced
            // flush_remote_followup can name which entities the merged
            // ops touched. Kept while dirty so a resync storm still
            // diffs from the burst's true start. Never armed while the
            // join's initial sync is outstanding — that frame brings
            // the placeholder doc the host's whole history, which must
            // neither flash as edits nor pay a full-history diff.
            let pending = g.net.join_sync_pending;
            let armed = if pending {
                false
            } else if g.net.remote_since.is_none() {
                g.net.remote_since = Some(g.core().version());
                true
            } else {
                false
            };
            match g.core_mut().import_remote(bytes) {
                Err(e) => {
                    if armed {
                        g.net.remote_since = None;
                    }
                    Err(e.to_string())
                }
                Ok(changed) => {
                    if changed {
                        if pending {
                            // The initial sync just landed — every op
                            // from now on is a genuine remote edit.
                            g.net.join_sync_pending = false;
                        }
                        // Engine push + client nudge + missing-blob
                        // queue — still under the dispatcher lock
                        // (never awaits, never locks a session mutex).
                        g.remote_imported();
                    } else if armed {
                        // Nothing merged — nothing to diff; don't
                        // leave a stale "before" for the next burst.
                        g.net.remote_since = None;
                    }
                    Ok(changed)
                }
            }
        })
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
/// same check `import_audio` runs) or a SoundFont preset table before
/// renaming into place; anything else dies in the temp file.
pub(crate) struct MediaStore {
    media_rx: watch::Receiver<Option<PathBuf>>,
    tmp_seq: AtomicU64,
}

impl MediaStore {
    /// The live media dir — moves with save_project/open_project/join.
    /// Read off the dispatcher's `media_tx` broadcast (a leaf watch
    /// channel): a blob task must never wait on the dispatcher lock.
    /// `None` until the dispatcher has published one.
    fn media_dir(&self) -> Option<PathBuf> {
        self.media_rx.borrow().clone()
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
        // A blob is audio or a SoundFont (`Instrument::SoundFont`).
        if let Err(audio) = rdaw_core::media::probe(tmp) {
            rdaw_core::soundfont::read_presets(tmp).map_err(|_| audio)?;
        }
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

/// First gap between a `fetch_missing` run's retry rounds — doubles
/// each round, capped at [`FETCH_RETRY_GAP_MAX`].
const FETCH_RETRY_GAP: Duration = Duration::from_millis(250);
/// The longest pause between retry rounds.
const FETCH_RETRY_GAP_MAX: Duration = Duration::from_secs(5);
/// How long one run keeps asking for a still-missing blob. The doc ops
/// naming a blob reach a joiner long before any connected peer can
/// serve it: on the star the host must pull it off the importing peer
/// first, and a big take on a home uplink takes minutes. ~10 minutes
/// keeps a healthy relay winning without looping forever — afterwards
/// the next remote import's rescan requeues it anyway.
const FETCH_RETRY_BUDGET: Duration = Duration::from_secs(10 * 60);

/// Pulls each missing blob through [`SyncSession::fetch_blob`]; every
/// landed blob recompiles the project into the engine and nudges ws
/// clients — the same side effects the import that queued it had.
/// Spawned, never under the dispatcher lock (fetch_blob awaits).
///
/// A hash is retried with exponential backoff (250 ms doubling to a
/// 5 s cap) until it lands, [`FETCH_RETRY_BUDGET`] runs out, the
/// session ends or is replaced, or the dispatcher dies — the run holds
/// only a [`Weak`] session, so it never keeps a dead one alive. A hash
/// that landed meanwhile answers `Ok` on the next try and drops out.
/// Each hash warns once (its first failure), not per round. On exit
/// the run frees its [`Net::blob_inflight`] marks, so a later
/// `kick_blob_fetch` can requeue whatever is still missing.
pub(crate) async fn fetch_missing(
    session: Weak<SyncSession>,
    this: Weak<Mutex<Dispatcher>>,
    hashes: Vec<[u8; 32]>,
) {
    let mut pending = hashes.clone();
    let mut warned = HashSet::new();
    let deadline = tokio::time::Instant::now() + FETCH_RETRY_BUDGET;
    let mut gap = FETCH_RETRY_GAP;
    'run: while !pending.is_empty() && tokio::time::Instant::now() < deadline {
        let (Some(live), Some(d)) = (session.upgrade(), this.upgrade()) else {
            break;
        };
        {
            // The dispatcher still owns THIS session? A leave or a
            // replacement session ends the run — never fetch on a
            // session nobody drives anymore. Brief lock, released
            // before any fetch/sleep await.
            let g = d.lock().await;
            let _h = d_hold(&d, "fetch_round");
            let current = g.net.session().is_some_and(|s| Arc::ptr_eq(&s, &live));
            drop(g);
            if !current {
                break;
            }
        }
        let mut still = Vec::new();
        for hash in pending.drain(..) {
            match live.fetch_blob(hash).await {
                Ok(()) => {
                    let Some(d) = this.upgrade() else {
                        break 'run;
                    };
                    let mut g = d.lock().await;
                    let _h = d_hold(&d, "blob_landed");
                    g.remote_blob_landed();
                }
                Err(e) => {
                    // Untrusted peer failure — logged once per hash
                    // per run, retried next round, never fatal.
                    if warned.insert(hash) {
                        eprintln!(
                            "warning: cannot fetch synced blob {}: {} — {}",
                            hex(&hash),
                            e.code,
                            e.message
                        );
                    }
                    still.push(hash);
                }
            }
        }
        pending = still;
        if pending.is_empty() {
            break;
        }
        // Drop the strong ref across the sleep: a session that ends
        // mid-gap stays dead — the next round's upgrade fails.
        drop(live);
        drop(d);
        tokio::time::sleep(gap).await;
        gap = (gap * 2).min(FETCH_RETRY_GAP_MAX);
    }
    // Free every mark this run owned — landed or not — so the next
    // kick_blob_fetch can requeue what is still missing.
    if let Some(d) = this.upgrade() {
        let mut g = d.lock().await;
        let _h = d_hold(&d, "fetch_done");
        for h in &hashes {
            g.net.blob_inflight.remove(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::OriginKind;

    /// A synced SoundFont blob lands; a blob that is neither audio nor a
    /// SoundFont does not.
    #[test]
    fn media_store_accepts_soundfonts_and_rejects_junk() {
        let dir = tempfile::tempdir().unwrap();
        let (_tx, media_rx) = watch::channel(Some(dir.path().to_path_buf()));
        let store = MediaStore {
            media_rx,
            tmp_seq: AtomicU64::new(0),
        };
        let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/gm/Jnsgm2.sf2");
        let tmp = store.temp_path(&[1; 32]);
        std::fs::copy(font, &tmp).unwrap();
        store
            .accept(&[1; 32], &tmp)
            .expect("a SoundFont is accepted");
        assert!(store.has(&[1; 32]));
        let tmp = store.temp_path(&[2; 32]);
        std::fs::write(&tmp, b"not audio, not a font").unwrap();
        assert!(store.accept(&[2; 32], &tmp).is_err());
        assert!(!store.has(&[2; 32]));
    }

    /// C-344 review: a fetch run whose session ends mid-retry stops
    /// promptly — the Weak never keeps the dead session alive — and
    /// frees its `blob_inflight` marks so a later kick requeues what
    /// is still missing.
    #[tokio::test(flavor = "multi_thread")]
    async fn fetch_missing_stops_when_the_session_ends() {
        let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
        d.set_net_local_only(true);
        let d = Arc::new(Mutex::new(d));
        d.lock().await.attach_net(&d);

        // A live hosting session on this dispatcher's doc, plus the
        // in-flight mark `kick_blob_fetch` leaves for every hash it
        // hands out. The hash never lands — the run must still die
        // with the session.
        let hash = [0xabu8; 32];
        let (this, weak) = {
            let mut g = d.lock().await;
            g.net.ensure_host().await.expect("bind local host");
            let doc: Arc<dyn SyncDoc> = g.net.doc_adapter().expect("doc adapter");
            {
                // The Arc dies inside this scope, so `net.session`
                // is the only strong ref left — the run's Weak is
                // all that remains.
                let session = Arc::new(g.net.host_ref().unwrap().enable_sync(doc));
                g.net.set_session(session.clone());
                g.net.blob_inflight.insert(hash);
                (g.net.this_weak().unwrap(), Arc::downgrade(&session))
            }
        };

        let run = tokio::spawn(fetch_missing(weak, this, vec![hash]));
        // Let the first failed round land (no blob store → instant
        // `no_store`), then end the session: the next round's
        // upgrade/identity check must end the run.
        tokio::time::sleep(Duration::from_millis(100)).await;
        d.lock().await.net.end_sessions();
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("fetch run kept looping on a dead session")
            .unwrap();
        assert!(
            d.lock().await.net.blob_inflight.is_empty(),
            "the run's in-flight marks were freed"
        );
    }
}
