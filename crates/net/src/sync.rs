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
//! panics. Only doc bytes (version vectors and update blobs) ever cross;
//! no paths, settings, or keys.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointId};
use tokio::sync::mpsc;

use crate::endpoint::{
    decode_frame, encode, lock, read_frame, write_frame, Frame, HostState, CLOSE_PROTOCOL,
};
use crate::{connect, Host, NetError, PeerConn, Ticket};

/// Outbound queue depth per peer. A full queue drops the *send* but never
/// the ops: `PeerState::synced_vv` stays stale and the next pass retries.
const OUTBOUND_CAP: usize = 64;
/// How often the session re-checks every peer against the live version.
/// Kept well under the 500 ms "peer sees the edit" target.
const TICK: Duration = Duration::from_millis(30);

/// The project-document half of a [`SyncSession`].
///
/// All bytes are opaque to the session — Loro version vectors and update
/// blobs — so sync never sees project contents. `rdaw_core::Core` maps
/// onto this 1:1 (`version` / `export_updates` / `import_remote`); the
/// headless host will implement it the same way. Both inputs are
/// untrusted peer data: implementations must return `Err` on garbage and
/// must never panic.
pub trait SyncDoc: Send {
    /// The doc's version vector: "what this doc already knows".
    fn version(&self) -> Vec<u8>;
    /// The ops `since` does not cover, as an update blob a peer's
    /// `import_remote` can merge. `since` is a peer's [`SyncDoc::version`]
    /// bytes; an empty slice exports the whole history. `Err` when `since`
    /// is not a decodable version vector.
    fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, String>;
    /// Merges a peer's update blob. `Ok(true)` when the doc gained new
    /// ops; `Err` when the blob is rejected — nothing is applied.
    fn import_remote(&mut self, bytes: &[u8]) -> Result<bool, String>;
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
}

#[derive(Default)]
struct Counters {
    dropped: AtomicU64,
    imported: AtomicU64,
    sent: AtomicU64,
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

/// Shared session state the per-link reader/writer tasks hold.
pub(crate) struct Inner {
    doc: Arc<Mutex<dyn SyncDoc>>,
    peers: Mutex<HashMap<EndpointId, PeerState>>,
    counters: Counters,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn doc_lock<'a>(doc: &'a Mutex<dyn SyncDoc>) -> MutexGuard<'a, dyn SyncDoc + 'static> {
    doc.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    fn peers_lock(&self) -> MutexGuard<'_, HashMap<EndpointId, PeerState>> {
        self.peers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues for every lagging peer the ops its `since` is missing.
    ///
    /// Self-healing: a failed `try_send` or an `Err` export leaves
    /// `synced_vv` stale so the next pass retries. Never awaits and never
    /// holds the doc lock across one — the lock is only taken around
    /// `version`/`export_updates` calls.
    fn sync_pass(&self) {
        let current = doc_lock(&self.doc).version();
        let targets: Vec<(EndpointId, Vec<u8>)> = self
            .peers_lock()
            .iter()
            .filter(|(_, p)| p.synced_vv != current)
            .map(|(id, p)| (*id, p.since.clone()))
            .collect();
        for (id, since) in targets {
            let updates = doc_lock(&self.doc).export_updates(&since);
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
    pub(crate) fn attach(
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
            vv: doc_lock(&self.doc).version(),
        }));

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
            tokio::spawn(async move {
                loop {
                    let Ok(bytes) = read_frame(&mut recv).await else {
                        break;
                    };
                    if !inner.handle_frame(&peer, &conn, &bytes) {
                        break;
                    }
                }
                inner.detach(&peer, host_state.as_ref(), &conn);
            })
        };

        self.tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend([writer, reader]);
    }

    /// One inbound session frame. `false` means the link must close.
    /// Untrusted throughout: garbage is counted and ignored or, for
    /// protocol violations, closes the connection — it never panics.
    fn handle_frame(&self, peer: &EndpointId, conn: &Connection, bytes: &[u8]) -> bool {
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
                self.sync_pass();
                true
            }
            Frame::Updates { bytes } => {
                let old_vv = doc_lock(&self.doc).version();
                // Bound to `let` so the doc guard drops at `;` — a match
                // scrutinee temporary would hold it for the whole match and
                // `version()`/`sync_pass()` inside would re-lock it.
                let result = doc_lock(&self.doc).import_remote(&bytes);
                match result {
                    Err(e) => {
                        log::warn!("rdaw-net: peer {peer} sent updates that failed to merge: {e}");
                        self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(changed) => {
                        self.counters.imported.fetch_add(1, Ordering::Relaxed);
                        if changed {
                            let new_vv = doc_lock(&self.doc).version();
                            // The sender knows what it sent. If we believed
                            // it current at `old_vv`, it is now current at
                            // `new_vv` — this suppresses the echo back of
                            // its own ops. Otherwise leave `since` stale:
                            // a behind peer needs the full delta anyway.
                            if let Some(p) = self.peers_lock().get_mut(peer) {
                                if p.since == old_vv {
                                    p.since = new_vv.clone();
                                    p.synced_vv = new_vv;
                                }
                            }
                            // Relay: the doc moved, so every other peer is
                            // owed a delta (star topology: B's edit reaches
                            // C through the host).
                            self.sync_pass();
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

    /// Removes a dead link from the session and (host side) the invite
    /// registry, and closes it. Idempotent — reader and writer both call it.
    fn detach(
        &self,
        peer: &EndpointId,
        host_state: Option<&Arc<Mutex<HostState>>>,
        conn: &Connection,
    ) {
        self.peers_lock().remove(peer);
        if let Some(st) = host_state {
            lock(st).peers.remove(peer);
        }
        conn.close(VarInt::from_u32(0), b"bye");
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
    /// tokio runtime.
    pub(crate) fn start(doc: Arc<Mutex<dyn SyncDoc>>) -> Self {
        let inner = Arc::new(Inner {
            doc,
            peers: Mutex::new(HashMap::new()),
            counters: Counters::default(),
            tasks: Mutex::new(Vec::new()),
        });
        let tick = {
            let inner = inner.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(TICK);
                loop {
                    interval.tick().await;
                    inner.sync_pass();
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
    pub async fn dial(ticket: &Ticket, doc: Arc<Mutex<dyn SyncDoc>>) -> Result<Self, NetError> {
        Ok(Self::over(connect(ticket).await?, doc))
    }

    /// Joins a host by `ticket` through `host`'s own bound endpoint — the
    /// right choice on localhost and for a node that both hosts and joins.
    pub async fn connect(
        host: &Host,
        ticket: &Ticket,
        doc: Arc<Mutex<dyn SyncDoc>>,
    ) -> Result<Self, NetError> {
        Ok(Self::over(host.connect(ticket).await?, doc))
    }

    /// Starts syncing `doc` over an already-authenticated [`PeerConn`]
    /// (e.g. from the free [`connect`] or [`Host::connect`]).
    pub fn over(conn: PeerConn, doc: Arc<Mutex<dyn SyncDoc>>) -> Self {
        let session = Self::start(doc);
        let (c, send, recv, endpoint) = conn.into_parts();
        session
            .inner
            .attach(c.remote_id(), c, send, recv, endpoint, None);
        session
    }

    /// Pushes the local doc's newest ops to every peer. The doc owner calls
    /// this after each local commit; the periodic tick is the backstop.
    /// Do not call it while holding the doc's lock — the session takes the
    /// lock itself and `Mutex` is not reentrant.
    pub fn notify_local_change(&self) {
        self.inner.sync_pass();
    }

    /// Session counters: dropped frames plus imported/sent update blobs.
    pub fn stats(&self) -> SyncStats {
        SyncStats {
            dropped_frames: self.inner.counters.dropped.load(Ordering::Relaxed),
            imported_updates: self.inner.counters.imported.load(Ordering::Relaxed),
            sent_updates: self.inner.counters.sent.load(Ordering::Relaxed),
        }
    }

    /// Node ids with a live sync link.
    pub fn peers(&self) -> Vec<EndpointId> {
        self.inner.peers_lock().keys().copied().collect()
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
