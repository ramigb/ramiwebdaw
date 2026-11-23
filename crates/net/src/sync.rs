//! Loro op sync on the authenticated `rdaw/sync/1` session stream.
//!
//! After the invite hello both ends send [`Frame::Version`] (their doc
//! version vector). A peer that sees a version it is ahead of answers with
//! [`Frame::Updates`] — exactly the ops that version is missing. From then
//! on local commits are pushed by [`SyncSession::notify_local_change`] and
//! a fast tick re-checks every peer so no change is missed. Ops imported
//! from one peer are re-exported to the others, which is how an edit
//! travels through the host in a star topology.
//!
//! Everything after the hello is untrusted peer input: undecodable or
//! out-of-place frames and `Updates` blobs that fail `import_remote` are
//! counted in [`SyncStats::dropped_frames`] — the link stays up, nothing
//! panics. Only doc bytes (version vectors and update blobs) ever cross
//! the session stream; audio blobs move on separate bi streams by BLAKE3
//! hash (see `crate::blob`), so no paths, settings, or keys.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointId};
use tokio::sync::{mpsc, watch};

use crate::blob::{self, BlobConfig};
use crate::endpoint::{
    decode_frame, encode, lock, read_frame, write_frame, Frame, HostState, CLOSE_PROTOCOL,
};
use crate::{connect, BlobStore, Host, NetError, PeerConn, Presence, Ticket};
use crate::{MAX_PRESENCE_BYTES, MAX_PRESENCE_SELECTION};

/// Outbound queue depth per peer. A full queue drops the *send* but never
/// the ops: `PeerState::synced_vv` stays stale and the next pass retries.
const OUTBOUND_CAP: usize = 64;
/// How often the session re-checks every peer against the live version.
/// Kept well under the 500 ms "peer sees the edit" target.
const TICK: Duration = Duration::from_millis(30);

/// The boxed future behind [`SyncDoc`]'s object-safe async surface.
///
/// Session tasks `.await` every doc access — the headless adapter
/// resolves each call by taking the shared dispatcher lock itself.
/// Waiting there MUST stay async: a session task that parks a thread
/// on the dispatcher (the old `block_in_place` + `blocking_lock`)
/// convoys the lock's wait queue with migrated workers — under a
/// resync storm a queued `lock().await` holder's wake can starve past
/// any bound and the whole node looks deadlocked.
pub type DocFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The project-document half of a [`SyncSession`].
///
/// All bytes are opaque to the session — Loro version vectors and update
/// blobs — so sync never sees project contents. `rdaw_core::Core` maps
/// onto this 1:1 (`version` / `export_updates` / `import_remote`); the
/// headless host will implement it the same way. Both inputs are
/// untrusted peer data: implementations must return `Err` on garbage and
/// must never panic.
pub trait SyncDoc: Send + Sync {
    /// The doc's version vector: "what this doc already knows".
    fn version(&self) -> DocFuture<'_, Vec<u8>>;
    /// The ops `since` does not cover, as an update blob a peer's
    /// `import_remote` can merge. `since` is a peer's [`SyncDoc::version`]
    /// bytes; an empty slice exports the whole history. `Err` when `since`
    /// is not a decodable version vector.
    fn export_updates<'a>(&'a self, since: &'a [u8]) -> DocFuture<'a, Result<Vec<u8>, String>>;
    /// `export_updates` for several peers at once. Adapters that gate
    /// every call on a shared lock (the headless dispatcher) take it
    /// once for the whole batch — one acquisition per sync pass instead
    /// of one per peer, so a resync storm cannot pile up the wait queue.
    /// The result vector must stay index-aligned with `sinces`; the
    /// default simply loops.
    fn export_updates_many<'a>(
        &'a self,
        sinces: &'a [Vec<u8>],
    ) -> DocFuture<'a, Vec<Result<Vec<u8>, String>>> {
        Box::pin(async move {
            let mut out = Vec::with_capacity(sinces.len());
            for s in sinces {
                out.push(self.export_updates(s).await);
            }
            out
        })
    }
    /// Merges a peer's update blob. `Ok(true)` when the doc gained new
    /// ops; `Err` when the blob is rejected — nothing is applied.
    fn import_remote<'a>(&'a self, bytes: &'a [u8]) -> DocFuture<'a, Result<bool, String>>;
}

/// A snapshot of [`SyncSession::stats`] counters, for tests and
/// diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncStats {
    /// Session frames dropped: undecodable, out-of-place handshake frames,
    /// an `Updates` blob `import_remote` rejected, or an announced version
    /// `export_updates` could not decode. Dropped input never kills the
    /// link and never reaches the doc.
    pub dropped_frames: u64,
    /// `Updates` blobs `import_remote` accepted.
    pub imported_updates: u64,
    /// `Updates` blobs queued for peers.
    pub sent_updates: u64,
    /// `fetch_blob` attempts that failed — missing, oversized, corrupt,
    /// or rejected as non-audio. A failure never kills the link.
    pub dropped_blobs: u64,
    /// `fetch_blob` calls that landed a verified blob in the store.
    pub fetched_blobs: u64,
}

#[derive(Default)]
struct Counters {
    dropped: AtomicU64,
    imported: AtomicU64,
    sent: AtomicU64,
    dropped_blobs: AtomicU64,
    fetched_blobs: AtomicU64,
}

/// One live sync link: an outbound queue the writer task drains, plus the
/// bookkeeping that decides what the peer still needs.
struct PeerState {
    tx: mpsc::Sender<Vec<u8>>,
    /// Lower bound of the peer's knowledge: its last announced version
    /// vector, or our doc version when we last queued it a delta. It is
    /// only ever advanced to versions the peer provably has, so exports
    /// may repeat ops but never skip them.
    since: Vec<u8>,
    /// Our doc version when this peer was last made current. Lagging
    /// `!= doc.version()` means the next sync pass owes it a delta.
    synced_vv: Vec<u8>,
    /// Held so teardown can close the link.
    conn: Connection,
    /// Keeps an ephemeral dialing endpoint alive on peer-initiated links;
    /// host-owned links leave this `None`.
    _endpoint: Option<Endpoint>,
}

/// One presence map entry: the presence plus the link it arrived on, so
/// teardown drops exactly the entries that died with a link (on the host
/// `link` is the peer itself; on a peer every entry's `link` is the
/// host's — one dead link drops them all).
struct PresenceEntry {
    link: EndpointId,
    presence: Presence,
}

/// Shared session state the per-link reader/writer tasks hold.
pub(crate) struct Inner {
    doc: Arc<dyn SyncDoc>,
    peers: Mutex<HashMap<EndpointId, PeerState>>,
    counters: Counters,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// The content-addressed audio store + size cap, once
    /// [`SyncSession::enable_blobs`] ran; `None` = this node neither
    /// serves nor fetches blobs.
    blobs: Mutex<Option<BlobConfig>>,
    /// This node's own endpoint id — the `from` it claims on the
    /// `Presence` frames it sends. Only the host's claim matters (peers
    /// accept the host's `from` as-is); a peer's claim is overwritten by
    /// the host's stamp anyway.
    self_id: Option<EndpointId>,
    /// The presence this node broadcasts — resent on every newly
    /// attached link so late joiners see it.
    local_presence: Mutex<Option<Presence>>,
    /// Latest presence per peer id (`from`, host-stamped where it
    /// matters). Entries die with the link that carried them.
    presence: Mutex<HashMap<EndpointId, PresenceEntry>>,
    /// Fires once per peers/presence change — link attach/detach and
    /// every accepted `Presence`/`PeerGone` — for the host's
    /// `peers_changed` push and `follow_peer` mirroring.
    presence_watch: watch::Sender<()>,
}

/// Lock order — one rule keeps this deadlock-free: every mutex below is
/// a LEAF. A guard may cover reads/writes/`try_send`/`conn.close`, but
/// NEVER a `self.doc` call and NEVER an `.await`. `self.doc` calls are
/// themselves leaves on the other side (the headless adapter takes the
/// dispatcher lock inside its own async body) — and the call sites keep
/// every session-mutex guard dropped before the `.await` anyway.
impl Inner {
    fn peers_lock(&self) -> MutexGuard<'_, HashMap<EndpointId, PeerState>> {
        self.peers.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn blobs_lock(&self) -> MutexGuard<'_, Option<BlobConfig>> {
        self.blobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn local_presence_lock(&self) -> MutexGuard<'_, Option<Presence>> {
        self.local_presence
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn presence_lock(&self) -> MutexGuard<'_, HashMap<EndpointId, PresenceEntry>> {
        self.presence.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One tick on the watch channel — watchers re-read `presence()` /
    /// `peers()` for the new state (multiple changes may collapse).
    fn notify_peers_changed(&self) {
        let _ = self.presence_watch.send(());
    }

    /// This node's presence as a wire frame, `from` claimed as its own
    /// endpoint id (zeroed when unknown — the host stamps it anyway).
    fn presence_frame(&self, presence: &Presence) -> Vec<u8> {
        encode(&Frame::Presence {
            from: self.self_id.map(|id| *id.as_bytes()).unwrap_or([0; 32]),
            bytes: presence.encode(),
        })
    }

    /// Queues for every lagging peer the ops its `since` is missing.
    ///
    /// Self-healing: a failed `try_send` or an `Err` export leaves
    /// `synced_vv` stale so the next pass retries. Never awaits and never
    /// holds the doc lock across one — the lock is only taken around
    /// `version`/`export_updates_many` calls, and all exports ride one
    /// acquisition so a resync storm costs two dispatcher lockings per
    /// pass, not one per peer. Waits on the doc adapter only through
    /// `.await` — never a parked thread (see [`SyncDoc`]).
    async fn sync_pass(&self) {
        let current = self.doc.version().await;
        let targets: Vec<(EndpointId, Vec<u8>)> = self
            .peers_lock()
            .iter()
            .filter(|(_, p)| p.synced_vv != current)
            .map(|(id, p)| (*id, p.since.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }
        let sinces: Vec<Vec<u8>> = targets.iter().map(|(_, s)| s.clone()).collect();
        // Commits landing between the `version` read and this batch only
        // widen the exported deltas; marking `since`/`synced_vv` with the
        // older `current` stays conservative — the next pass re-reads.
        let exports = self.doc.export_updates_many(&sinces).await;
        for ((id, _since), updates) in targets.into_iter().zip(exports) {
            let mut peers = self.peers_lock();
            let Some(p) = peers.get_mut(&id) else {
                continue;
            };
            match updates {
                // The peer's announced version was garbage — count it like
                // a dropped frame; the link stays up and the tick retries.
                Err(e) => {
                    log::warn!("rdaw-net: cannot export updates for peer {id}: {e}");
                    self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                }
                Ok(bytes) if bytes.is_empty() => {
                    p.synced_vv = current.clone();
                }
                Ok(bytes) => {
                    if p.tx.try_send(encode(&Frame::Updates { bytes })).is_ok() {
                        // The queued delta covers `since`..`current`, so once
                        // the peer merges it it provably knows `current`.
                        p.since = current.clone();
                        p.synced_vv = current.clone();
                        self.counters.sent.fetch_add(1, Ordering::Relaxed);
                    }
                    // A full queue leaves `synced_vv` stale — the next pass
                    // re-exports and retries, so no delta is lost.
                }
            }
        }
    }

    /// Wires an authenticated session stream into the session: registers
    /// the peer, sends the initial `Version`, and spawns the writer and
    /// reader tasks that own the two stream halves.
    ///
    /// `host_state` (host side only) is the invite registry, kept in step
    /// so `Host::peers`/`revoke_invites` still see this link.
    pub(crate) async fn attach(
        self: &Arc<Self>,
        peer: EndpointId,
        conn: Connection,
        send: SendStream,
        mut recv: RecvStream,
        endpoint_keepalive: Option<Endpoint>,
        host_state: Option<Arc<Mutex<HostState>>>,
    ) {
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(OUTBOUND_CAP);
        // First frame after the hello: what we know. The peer answers with
        // the ops we are missing, and its own `Version` does the same for us.
        let _ = tx.try_send(encode(&Frame::Version {
            vv: self.doc.version().await,
        }));
        // Late joiners see the latest presence right away — it queues
        // after `Version` on the same ordered channel.
        if let Some(local) = self.local_presence_lock().clone() {
            let _ = tx.try_send(self.presence_frame(&local));
        }

        self.peers_lock().insert(
            peer,
            PeerState {
                tx,
                since: Vec::new(),
                synced_vv: Vec::new(),
                conn: conn.clone(),
                _endpoint: endpoint_keepalive,
            },
        );
        self.notify_peers_changed();

        let writer = {
            let inner = self.clone();
            let conn = conn.clone();
            let host_state = host_state.clone();
            tokio::spawn(async move {
                let mut send = send;
                while let Some(bytes) = rx.recv().await {
                    if write_frame(&mut send, &bytes).await.is_err() {
                        break;
                    }
                }
                inner.detach(&peer, host_state.as_ref(), &conn);
            })
        };

        let reader = {
            let inner = self.clone();
            let conn = conn.clone();
            // A host-managed link means this node relays presence through
            // the star (stamping `from`); a dialed link means this node
            // is a peer and accepts the host's `from` as-is.
            let relay = host_state.is_some();
            tokio::spawn(async move {
                loop {
                    let Ok(bytes) = read_frame(&mut recv).await else {
                        break;
                    };
                    if !inner.handle_frame(&peer, &conn, relay, &bytes).await {
                        break;
                    }
                }
                inner.detach(&peer, host_state.as_ref(), &conn);
            })
        };

        let mut tasks = vec![writer, reader];
        // Blob serving: this peer may open extra bi streams on the
        // authenticated connection to pull blobs by hash. Spawning here
        // — after the hello — is what keeps unauthenticated peers away
        // from the store.
        if let Some(cfg) = self.blobs_lock().clone() {
            tasks.push(blob::spawn_acceptor(&conn, cfg.store));
        }

        self.tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(tasks);
    }

    /// One inbound session frame. `false` means the link must close.
    /// Untrusted throughout: garbage is counted and ignored or, for
    /// protocol violations, closes the connection — it never panics.
    /// `relay` marks a host-managed link (this node stamps and relays
    /// presence); a `false` link is this node's line to the host.
    async fn handle_frame(
        &self,
        peer: &EndpointId,
        conn: &Connection,
        relay: bool,
        bytes: &[u8],
    ) -> bool {
        let frame = match decode_frame::<Frame>(bytes) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("rdaw-net: peer {peer} sent an undecodable frame: {e}");
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"bad frame");
                return false;
            }
        };
        match frame {
            Frame::Version { vv } => {
                // The peer's own account of what it knows — export exactly
                // the ops it is missing.
                if let Some(p) = self.peers_lock().get_mut(peer) {
                    p.since = vv;
                }
                self.sync_pass().await;
                true
            }
            Frame::Updates { bytes } => {
                let result = self.doc.import_remote(&bytes).await;
                match result {
                    Err(e) => {
                        log::warn!("rdaw-net: peer {peer} sent updates that failed to merge: {e}");
                        self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(changed) => {
                        self.counters.imported.fetch_add(1, Ordering::Relaxed);
                        if changed {
                            // Relay: the doc moved, so every other peer is
                            // owed a delta (star topology: B's edit reaches
                            // C through the host).
                            //
                            // `p.since` is deliberately NOT advanced to the
                            // post-import vv: the import runs through the
                            // dispatcher lock, and commits from other peers
                            // or local edits can interleave between the
                            // pre- and post-import version reads — claiming
                            // those ops for `peer` would lose them forever
                            // (it would never be sent the gap). A stale
                            // `since` only costs a redundant — idempotent —
                            // echo of the peer's own ops.
                            self.sync_pass().await;
                        }
                    }
                }
                true
            }
            Frame::Presence { from, bytes } => self.handle_presence(peer, relay, &from, &bytes),
            Frame::PeerGone { peer: gone } => {
                if relay {
                    // A peer cannot tell the host who left — membership
                    // is the host's own knowledge. Counted, never fatal.
                    log::warn!("rdaw-net: peer {peer} sent an out-of-place PeerGone");
                    self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                } else {
                    match EndpointId::from_bytes(&gone) {
                        Ok(id) => {
                            self.presence_lock().remove(&id);
                            self.notify_peers_changed();
                        }
                        Err(_) => {
                            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                true
            }
            _ => {
                // A handshake frame mid-session: protocol violation.
                log::warn!("rdaw-net: peer {peer} sent an out-of-place handshake frame");
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"out-of-place frame");
                false
            }
        }
    }

    /// One `Frame::Presence`: validate the JSON payload, then store it —
    /// on a host link under the link's authenticated id (the claimed
    /// `from` is ignored), on the host-facing link under the claimed
    /// `from` (the host's relay/stamp is what the trust model accepts).
    /// The host then fans the corrected frame out to every other link —
    /// that is how a peer's view reaches the rest of the session through
    /// the star. Invalid payloads are counted and dropped; the link
    /// stays up (presence is lossy — the next update just retries).
    fn handle_presence(
        &self,
        link: &EndpointId,
        relay: bool,
        claimed: &[u8; 32],
        bytes: &[u8],
    ) -> bool {
        let presence = match Presence::parse(bytes) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("rdaw-net: peer {link} sent invalid presence: {e}");
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        };
        let from = if relay {
            *link
        } else {
            match EndpointId::from_bytes(claimed) {
                Ok(id) => id,
                Err(_) => {
                    log::warn!("rdaw-net: presence on the host link carried an invalid `from`");
                    self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
            }
        };
        self.presence_lock().insert(
            from,
            PresenceEntry {
                link: *link,
                presence,
            },
        );
        if relay {
            // Stamp + fan out: `from` is the authenticated sender, never
            // what it claimed; the sender's own link is skipped.
            let frame = encode(&Frame::Presence {
                from: *from.as_bytes(),
                bytes: bytes.to_vec(),
            });
            for (id, p) in self.peers_lock().iter() {
                if id != link {
                    let _ = p.tx.try_send(frame.clone());
                }
            }
        }
        self.notify_peers_changed();
        true
    }

    /// Removes a dead link from the session and (host side) the invite
    /// registry, and closes it. Idempotent — reader and writer both call
    /// it. The `stable_id` check guards a reconnect race: a peer's new
    /// link can register before its old link's tasks finish, and the old
    /// tasks' `detach` must not tear down the new `PeerState`.
    fn detach(
        &self,
        peer: &EndpointId,
        host_state: Option<&Arc<Mutex<HostState>>>,
        conn: &Connection,
    ) {
        {
            let mut peers = self.peers_lock();
            match peers.get(peer) {
                Some(p) if p.conn.stable_id() != conn.stable_id() => return,
                Some(_) => {
                    peers.remove(peer);
                }
                None => {}
            }
        }
        if let Some(st) = host_state {
            lock(st).peers.remove(peer);
        }
        conn.close(VarInt::from_u32(0), b"bye");
        // Everything this link announced dies with it — on a peer that
        // clears the whole map (every entry arrived over the host link).
        self.presence_lock().retain(|_, e| e.link != *peer);
        if host_state.is_some() {
            // The host arbitrates membership: tell the remaining links
            // this peer is gone so their presence maps drop it too.
            let frame = encode(&Frame::PeerGone {
                peer: *peer.as_bytes(),
            });
            for p in self.peers_lock().values() {
                let _ = p.tx.try_send(frame.clone());
            }
        }
        self.notify_peers_changed();
    }
}

/// A live op-sync session.
///
/// On a host: [`Host::enable_sync`]. On a peer: [`SyncSession::dial`] or
/// [`SyncSession::connect`] joins by ticket, [`SyncSession::over`] wraps an
/// existing [`PeerConn`]. After each local commit call
/// [`SyncSession::notify_local_change`] so peers get the new ops at once;
/// a 30 ms tick is the backstop. Drop the session to close its links and
/// stop the tick.
pub struct SyncSession {
    inner: Arc<Inner>,
}

impl SyncSession {
    /// Creates the session and its periodic resync task. Must run inside a
    /// tokio runtime. `self_id` is this node's endpoint id — the `from`
    /// claim on presence frames (`None` claims zeroed; the host stamps
    /// the real id on every peer link anyway).
    pub(crate) fn start(doc: Arc<dyn SyncDoc>, self_id: Option<EndpointId>) -> Self {
        let inner = Arc::new(Inner {
            doc,
            peers: Mutex::new(HashMap::new()),
            counters: Counters::default(),
            tasks: Mutex::new(Vec::new()),
            blobs: Mutex::new(None),
            self_id,
            local_presence: Mutex::new(None),
            presence: Mutex::new(HashMap::new()),
            presence_watch: watch::channel(()).0,
        });
        let tick = {
            let inner = inner.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(TICK);
                loop {
                    interval.tick().await;
                    inner.sync_pass().await;
                }
            })
        };
        inner
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(tick);
        Self { inner }
    }

    /// The shared state [`Host::enable_sync`] registers for new links.
    pub(crate) fn inner(&self) -> Arc<Inner> {
        self.inner.clone()
    }

    /// Joins a host by `ticket` on a fresh ephemeral endpoint and starts
    /// syncing `doc`. The endpoint lives as long as the session. Prefer
    /// [`SyncSession::connect`] when this node already runs a [`Host`].
    pub async fn dial(ticket: &Ticket, doc: Arc<dyn SyncDoc>) -> Result<Self, NetError> {
        Ok(Self::over(connect(ticket).await?, doc).await)
    }

    /// Joins a host by `ticket` through `host`'s own bound endpoint — the
    /// right choice on localhost and for a node that both hosts and joins.
    pub async fn connect(
        host: &Host,
        ticket: &Ticket,
        doc: Arc<dyn SyncDoc>,
    ) -> Result<Self, NetError> {
        Ok(Self::over_as(host.connect(ticket).await?, doc, host.endpoint_id()).await)
    }

    /// Starts syncing `doc` over an already-authenticated [`PeerConn`]
    /// (e.g. from the free [`connect`] or [`Host::connect`]). `async`
    /// because attach's first `Version` reads the doc.
    pub async fn over(conn: PeerConn, doc: Arc<dyn SyncDoc>) -> Self {
        Self::over_inner(conn, doc, None).await
    }

    /// [`SyncSession::over`] with an explicit local endpoint id — used by
    /// [`SyncSession::connect`], whose dial ran over `host`'s own endpoint
    /// (so the `from` claim on presence is `host`'s id, not a hidden one).
    pub(crate) async fn over_as(conn: PeerConn, doc: Arc<dyn SyncDoc>, id: EndpointId) -> Self {
        Self::over_inner(conn, doc, Some(id)).await
    }

    async fn over_inner(conn: PeerConn, doc: Arc<dyn SyncDoc>, id: Option<EndpointId>) -> Self {
        let (c, send, recv, endpoint) = conn.into_parts();
        let self_id = id.or_else(|| endpoint.as_ref().map(Endpoint::id));
        let session = Self::start(doc, self_id);
        session
            .inner
            .attach(c.remote_id(), c, send, recv, endpoint, None)
            .await;
        session
    }

    /// Pushes the local doc's newest ops to every peer. The doc owner calls
    /// this after each local commit; the periodic tick is the backstop.
    /// Async: the doc adapter itself takes the caller's lock internally —
    /// awaiting here keeps every waiter a schedulable task, never a parked
    /// thread.
    pub async fn notify_local_change(&self) {
        self.inner.sync_pass().await;
    }

    /// Session counters: dropped frames plus imported/sent update blobs
    /// and blob-fetch outcomes.
    pub fn stats(&self) -> SyncStats {
        SyncStats {
            dropped_frames: self.inner.counters.dropped.load(Ordering::Relaxed),
            imported_updates: self.inner.counters.imported.load(Ordering::Relaxed),
            sent_updates: self.inner.counters.sent.load(Ordering::Relaxed),
            dropped_blobs: self.inner.counters.dropped_blobs.load(Ordering::Relaxed),
            fetched_blobs: self.inner.counters.fetched_blobs.load(Ordering::Relaxed),
        }
    }

    /// Enables blob sync: peers that are (or become) connected may pull
    /// audio blobs from `store` by BLAKE3 hash, and [`SyncSession::fetch_blob`]
    /// starts working. `max_blob_bytes` caps the declared size a peer may
    /// offer — [`crate::MAX_BLOB_BYTES`] (2 GiB) in production; tests set
    /// it small to exercise the cap without gigabytes. Call once; calling
    /// again replaces the store but leaves the old acceptor tasks running
    /// alongside (same store semantics, harmless but wasteful).
    pub fn enable_blobs(&self, store: Arc<dyn BlobStore>, max_blob_bytes: u64) {
        let cfg = BlobConfig {
            store,
            max_blob_bytes,
        };
        *self.inner.blobs_lock() = Some(cfg.clone());
        // Links that attached before this call still need their acceptor.
        let conns: Vec<Connection> = self
            .inner
            .peers_lock()
            .values()
            .map(|p| p.conn.clone())
            .collect();
        let mut tasks = self.inner.tasks.lock().unwrap_or_else(|e| e.into_inner());
        for conn in conns {
            tasks.push(blob::spawn_acceptor(&conn, cfg.store.clone()));
        }
    }

    /// Fetches the audio blob with BLAKE3 `hash` from a connected peer:
    /// asks each linked peer in turn until one serves it. The bytes
    /// arrive hash-verified, capped at the `enable_blobs` limit, and are
    /// moved into the store by [`BlobStore::accept`] only when they probe
    /// as audio — a failure (codes `blob_missing`, `blob_too_large`,
    /// `blob_corrupt`, `blob_not_audio`) deletes the temp file, bumps
    /// `stats().dropped_blobs`, and leaves the link usable. `Ok` with no
    /// transfer when the store already has `hash`.
    ///
    /// `hash` is the 32 raw bytes — the value `project.audio[id].hash`
    /// holds as 64-char lowercase hex (`blake3::Hash::from_hex` decodes
    /// it). Do not call this while holding the doc's lock.
    pub async fn fetch_blob(&self, hash: [u8; 32]) -> Result<(), NetError> {
        let hex = || blake3::Hash::from_bytes(hash).to_hex().to_string();
        let cfg = self.inner.blobs_lock().clone().ok_or_else(|| {
            NetError::new(
                "no_store",
                "blob sync is not enabled on this session — call enable_blobs \
                 with the project's blob store first",
            )
        })?;
        if cfg.store.has(&hash) {
            return Ok(());
        }
        let conns: Vec<Connection> = self
            .inner
            .peers_lock()
            .values()
            .map(|p| p.conn.clone())
            .collect();
        if conns.is_empty() {
            return Err(NetError::new(
                "no_peers",
                format!(
                    "no peer is connected, so blob {} cannot be fetched — join a host \
                     that has the file (connect by ticket), then retry",
                    hex()
                ),
            ));
        }
        let mut last_err: Option<NetError> = None;
        for conn in conns {
            match blob::fetch_from(&conn, &cfg, hash).await {
                Ok(()) => {
                    self.inner
                        .counters
                        .fetched_blobs
                        .fetch_add(1, Ordering::Relaxed);
                    return Ok(());
                }
                Err(e) => {
                    self.inner
                        .counters
                        .dropped_blobs
                        .fetch_add(1, Ordering::Relaxed);
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            NetError::new(
                "blob_missing",
                format!(
                    "no connected peer has blob {} — ask a peer to re-import the file",
                    hex()
                ),
            )
        }))
    }

    /// Node ids with a live sync link.
    pub fn peers(&self) -> Vec<EndpointId> {
        self.inner.peers_lock().keys().copied().collect()
    }

    /// Sets this node's presence — the ephemeral `{view, target,
    /// selection, playing, agent_busy, name}` every peer sees through
    /// [`SyncSession::presence`]. No-ops when the value is unchanged;
    /// otherwise a `Frame::Presence` queues on every link. The latest is
    /// also re-sent to each link as it attaches, so late joiners see it.
    /// The name is sanitized like the parse side's; a selection over
    /// [`MAX_PRESENCE_SELECTION`] is truncated, then shrunk further if
    /// the payload still exceeds [`MAX_PRESENCE_BYTES`] — an oversized
    /// presence is never sent.
    ///
    /// A full outbound queue drops the send — presence is lossy, the
    /// next update just retries.
    pub fn set_local_presence(&self, mut presence: Presence) {
        Presence::sanitize_name(&mut presence.name);
        Presence::sanitize_doc_peer(&mut presence.doc_peer);
        presence.selection.truncate(MAX_PRESENCE_SELECTION);
        // The wire cap is on BYTES and selection ids are unbounded —
        // drop ids off the tail until the payload fits (with a ≤32-char
        // name and no selection a presence always does).
        while !presence.selection.is_empty() && presence.encode().len() > MAX_PRESENCE_BYTES {
            presence.selection.pop();
        }
        {
            let mut local = self.inner.local_presence_lock();
            if local.as_ref() == Some(&presence) {
                return;
            }
            *local = Some(presence.clone());
        }
        let frame = self.inner.presence_frame(&presence);
        for p in self.inner.peers_lock().values() {
            let _ = p.tx.try_send(frame.clone());
        }
    }

    /// The latest presence each peer sent, keyed by endpoint id —
    /// host-stamped where it matters, so the keys are always the real
    /// (authenticated) senders, never what a peer claimed. A peer's
    /// entry dies when its link closes (or when the host reports it
    /// gone). This node's own presence is not in the map — the caller
    /// already knows it.
    pub fn presence(&self) -> HashMap<EndpointId, Presence> {
        self.inner
            .presence_lock()
            .iter()
            .map(|(id, e)| (*id, e.presence.clone()))
            .collect()
    }

    /// A receiver that ticks once whenever the peers/presence picture
    /// changes — a `Presence` accepted, a `PeerGone`, a link attach or
    /// detach. Several changes may collapse into one tick: re-read
    /// [`SyncSession::presence`]/[`SyncSession::peers`] for current
    /// state (that is the point — the channel is a nudge, not a log).
    pub fn presence_changes(&self) -> watch::Receiver<()> {
        self.inner.presence_watch.subscribe()
    }
}

impl Drop for SyncSession {
    fn drop(&mut self) {
        for h in self
            .inner
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            h.abort();
        }
        for (_, p) in self.inner.peers_lock().drain() {
            p.conn.close(VarInt::from_u32(0), b"bye");
        }
    }
}
