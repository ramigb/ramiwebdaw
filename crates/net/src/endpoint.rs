//! The iroh endpoint, invite handshake, and peer registry.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use iroh::endpoint::{presets, Connection, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{NetError, Ticket, ALPN};

/// Largest frame we will read from a peer: 4-byte LE length + payload.
const MAX_FRAME_LEN: u64 = 64 * 1024 * 1024; // 64 MiB
/// How long a fresh connection gets to present its invite hello — a live
/// host answers in milliseconds; 30 s leaves generous headroom for a
/// loaded runtime while still failing a dead or mismatched one.
const HELLO_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounds the QUIC connect itself — `ep.connect` has no application
/// timeout, so without this a stalled network black-holes the join
/// call (and the dispatcher lock around it) forever.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// QUIC application close code used when the host revokes invites.
const CLOSE_INVITE_REVOKED: u32 = 0x1;
/// QUIC application close code for protocol violations (bad frames).
pub(crate) const CLOSE_PROTOCOL: u32 = 0x2;

/// Every frame on a `rdaw/sync/1` stream: postcard-encoded inside a
/// u32-LE length prefix (max 64 MiB). `Hello`/`Accepted`/`Rejected` are the
/// first-frame invite handshake; after `Accepted` the hello stream carries
/// `Version`/`Updates` — Loro op sync. `Rejected` carries a
/// [`NetError`]-style code/message so the peer knows how to fix the call.
///
/// `BlobWant`/`BlobMissing`/`BlobHeader` are the blob-fetch protocol and
/// never travel on the session stream: a fetch opens a NEW bi stream on
/// the authenticated connection and sends `BlobWant`; the reply is
/// `BlobMissing` or `BlobHeader` followed by `size` raw, unframed bytes.
/// (Variants are appended — postcard encodes the variant index, so
/// reordering would break the wire format.)
#[derive(Debug, Serialize, Deserialize)]
pub enum Frame {
    /// Proves the peer holds a live invite for `project_id`.
    Hello {
        /// Shared invite secret from the ticket.
        secret: [u8; 32],
        /// Project this invite admits the peer to.
        project_id: String,
    },
    /// Host accepted the hello; this stream is the session channel.
    Accepted,
    /// Host refused the hello.
    Rejected {
        /// Stable machine-readable code, e.g. `"invite_revoked"`.
        code: String,
        /// Human/LLM-readable explanation + how to fix it.
        message: String,
    },
    /// Announces the sender's document version vector (opaque bytes from
    /// `SyncDoc::version`) — the peer answers with the ops it is missing.
    Version { vv: Vec<u8> },
    /// Document ops (a `SyncDoc::export_updates` blob) covering the
    /// receiver's last-announced version.
    Updates { bytes: Vec<u8> },
    /// Ask the peer for the audio blob with this BLAKE3 hash — the only
    /// frame on a dedicated bi stream opened on the authenticated
    /// connection. The wire carries hashes, never paths or file names.
    BlobWant {
        /// The blob's BLAKE3 content hash (64-hex in project docs).
        hash: [u8; 32],
    },
    /// `BlobWant` answer: this peer does not have the blob.
    BlobMissing,
    /// `BlobWant` answer: the blob follows — `size` raw bytes stream on
    /// this same stream right after this frame (unframed, in chunks; not
    /// length-prefixed and not counted against the 64 MiB frame cap).
    BlobHeader {
        /// Declared byte length of the blob body that follows.
        size: u64,
    },
    /// Ephemeral presence: the sender's live view/selection/play state
    /// and display name — a JSON [`crate::Presence`] in `bytes` (≤
    /// [`crate::MAX_PRESENCE_BYTES`]), never stored in the document.
    /// `from` is the sender's endpoint id: the host ignores the claim and
    /// stamps the link's authenticated id before relaying to every other
    /// link; a peer accepts `from` as-is only from its host link.
    Presence {
        /// Endpoint id the presence belongs to (host-stamped on relay).
        from: [u8; 32],
        /// JSON-serialized [`crate::Presence`] — validated on receipt.
        bytes: Vec<u8>,
    },
    /// Host → every other link: `peer` left the session, so its presence
    /// entry dies. Peers link only the host (star topology) and cannot
    /// observe each other's link state — the host arbitrates membership.
    /// A `PeerGone` arriving on a host-side link is a protocol error
    /// (peers do not arbitrate membership): counted and ignored.
    PeerGone {
        /// The endpoint id whose link closed.
        peer: [u8; 32],
    },
}

/// Options for [`Host::bind`].
#[derive(Debug, Clone, Default)]
pub struct HostOptions {
    /// Bind only 127.0.0.1 with no relays and no address lookup — for tests
    /// and offline use. Outside peers cannot reach a local-only host.
    pub local_only: bool,
}

/// A hosted sync endpoint: accepts peers on ALPN `rdaw/sync/1` that present
/// a live invite secret.
///
/// Runs a background accept loop; drop the `Host` to shut it down.
pub struct Host {
    endpoint: Endpoint,
    state: Arc<Mutex<HostState>>,
    accept_task: tokio::task::JoinHandle<()>,
}

pub(crate) struct HostState {
    /// Current invite secret. `revoke_invites` rotates it.
    secret: [u8; 32],
    /// Every project_id ever named in a live invite; cleared on revoke.
    projects: HashSet<String>,
    /// Authenticated connections, by peer node id.
    pub(crate) peers: HashMap<EndpointId, Connection>,
    /// The op-sync session authenticated links are handed to, once
    /// [`Host::enable_sync`] ran; `None` keeps the drop-on-garbage loop.
    pub(crate) session: Option<Arc<crate::sync::Inner>>,
}

/// One authenticated peer of a [`Host`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    /// The peer's iroh node id (its public key).
    pub node_id: EndpointId,
}

/// An authenticated connection to a host. The hello stream doubles as the
/// session channel: later milestones send Loro ops over [`PeerConn::send_frame`]
/// / [`PeerConn::recv_frame`].
pub struct PeerConn {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    peer: PeerInfo,
    /// Keeps the ephemeral endpoint alive when the free [`connect`] created
    /// one; `None` when the caller's own [`Host`] was used.
    _endpoint: Option<Endpoint>,
}

impl std::fmt::Debug for PeerConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerConn")
            .field("peer", &self.peer)
            .finish()
    }
}

pub(crate) fn lock(state: &Mutex<HostState>) -> MutexGuard<'_, HostState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn random_secret() -> Result<[u8; 32], NetError> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret)
        .map_err(|e| NetError::new("rng", format!("cannot generate an invite secret: {e}")))?;
    Ok(secret)
}

/// Constant-time secret comparison — invite secrets are credentials.
fn secret_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn encode(msg: &impl Serialize) -> Vec<u8> {
    postcard::to_allocvec(msg).expect("frame serialization cannot fail")
}

pub(crate) fn decode_frame<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, NetError> {
    postcard::from_bytes(bytes)
        .map_err(|e| NetError::new("protocol", format!("peer sent an undecodable frame: {e}")))
}

/// Writes one length-prefixed frame. `bytes` must be ≤ 64 MiB.
pub(crate) async fn write_frame(send: &mut SendStream, bytes: &[u8]) -> Result<(), NetError> {
    let len = u32::try_from(bytes.len())
        .map_err(|_| NetError::new("invalid_args", "frame payload exceeds u32::MAX".to_string()))?;
    send.write_all(&len.to_le_bytes())
        .await
        .map_err(|e| NetError::new("io", format!("cannot write frame: {e}")))?;
    send.write_all(bytes)
        .await
        .map_err(|e| NetError::new("io", format!("cannot write frame: {e}")))
}

/// Reads one length-prefixed frame. Oversized or truncated frames are errors —
/// the caller drops the connection.
pub(crate) async fn read_frame(recv: &mut RecvStream) -> Result<Vec<u8>, NetError> {
    let mut len_bytes = [0u8; 4];
    recv.read_exact(&mut len_bytes)
        .await
        .map_err(|e| NetError::new("io", format!("cannot read frame length: {e}")))?;
    let len = u32::from_le_bytes(len_bytes) as u64;
    if len > MAX_FRAME_LEN {
        return Err(NetError::new(
            "protocol",
            format!("peer sent a {len}-byte frame; max is {MAX_FRAME_LEN} — dropping"),
        ));
    }
    let mut buf = vec![0u8; len as usize];
    recv.read_exact(&mut buf)
        .await
        .map_err(|e| NetError::new("io", format!("cannot read frame body: {e}")))?;
    Ok(buf)
}

fn new_endpoint_builder(local_only: bool) -> Result<iroh::endpoint::Builder, NetError> {
    if local_only {
        Ok(Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .map_err(|e| NetError::new("bind", format!("cannot bind 127.0.0.1:0: {e}")))?)
    } else {
        Ok(Endpoint::builder(presets::N0))
    }
}

impl Host {
    /// Binds an iroh endpoint that accepts ALPN `rdaw/sync/1` connections.
    /// `opts.local_only` disables relays and address lookup and binds only
    /// 127.0.0.1 — use it in tests.
    ///
    /// Must be called inside a tokio runtime (it spawns the accept loop).
    pub async fn bind(opts: HostOptions) -> Result<Host, NetError> {
        let secret = random_secret()?;
        let endpoint = new_endpoint_builder(opts.local_only)?
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| NetError::new("bind", format!("cannot bind iroh endpoint: {e}")))?;

        let state = Arc::new(Mutex::new(HostState {
            secret,
            projects: HashSet::new(),
            peers: HashMap::new(),
            session: None,
        }));

        let accept_task = {
            let endpoint = endpoint.clone();
            let state = state.clone();
            tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    // A bad QUIC Initial or failed handshake (e.g. wrong ALPN)
                    // is routine noise — ignore it and keep accepting.
                    let Ok(accepting) = incoming.accept() else {
                        continue;
                    };
                    let state = state.clone();
                    tokio::spawn(async move {
                        if let Ok(conn) = accepting.await {
                            handle_conn(state, conn).await;
                        }
                    });
                }
            })
        };

        Ok(Host {
            endpoint,
            state,
            accept_task,
        })
    }

    /// This host's node id (its public key).
    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    /// This host's current dialable address — embedded in tickets.
    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Creates a join ticket for `project_id` embedding the current invite
    /// secret. Render with `ticket.to_string()`; the peer joins by passing
    /// the text to `Ticket::parse` + [`connect`].
    pub fn create_invite(&self, project_id: impl Into<String>) -> Ticket {
        let project_id = project_id.into();
        let mut st = lock(&self.state);
        st.projects.insert(project_id.clone());
        Ticket {
            node: self.endpoint.addr(),
            project_id,
            secret: st.secret,
        }
    }

    /// Rotates the invite secret and closes every connection that
    /// authenticated with the old one. All outstanding tickets die; call
    /// [`Host::create_invite`] again to admit new peers.
    /// `Err` (RNG failure) leaves everything untouched: retry the call.
    pub fn revoke_invites(&self) -> Result<(), NetError> {
        let new = random_secret()?;
        let mut st = lock(&self.state);
        st.secret = new;
        st.projects.clear();
        for (_, conn) in st.peers.drain() {
            conn.close(VarInt::from_u32(CLOSE_INVITE_REVOKED), b"invite revoked");
        }
        Ok(())
    }

    /// The currently authenticated peers.
    pub fn peers(&self) -> Vec<PeerInfo> {
        lock(&self.state)
            .peers
            .keys()
            .map(|&node_id| PeerInfo { node_id })
            .collect()
    }

    /// Dials `ticket` through this host's own endpoint — the right choice on
    /// localhost and when this node both hosts and joins.
    pub async fn connect(&self, ticket: &Ticket) -> Result<PeerConn, NetError> {
        connect_via(self.endpoint.clone(), false, ticket).await
    }

    /// Starts Loro op sync on this host: every peer that joins from now on
    /// gets a `Version`/`Updates` session on its hello stream, and imported
    /// ops are relayed to the other peers (a peer's edit reaches the rest
    /// through this host in a star topology). Returns the
    /// [`SyncSession`](crate::SyncSession) handle — the caller drives
    /// `notify_local_change` after local commits and reads `stats`.
    ///
    /// Call before peers join: connections already authenticated keep the
    /// untrusted drop-on-garbage loop, not a sync session.
    pub fn enable_sync(&self, doc: Arc<dyn crate::SyncDoc>) -> crate::SyncSession {
        let session = crate::SyncSession::start(doc, Some(self.endpoint.id()));
        lock(&self.state).session = Some(session.inner());
        session
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.accept_task.abort();
        for (_, conn) in lock(&self.state).peers.drain() {
            conn.close(VarInt::from_u32(0), b"host closed");
        }
    }
}

/// Dials `ticket` from a fresh ephemeral endpoint and performs the invite
/// handshake. Prefer [`Host::connect`] when the node already has one.
///
/// Tickets that carry only loopback addresses are dialed with relays and
/// address lookup off — no traffic leaves the machine.
///
/// `Err.code == "invite_revoked"` means the ticket's secret is dead — ask the
/// host for a new invite.
pub async fn connect(ticket: &Ticket) -> Result<PeerConn, NetError> {
    let local_only = ticket.node.relay_urls().next().is_none()
        && ticket.node.ip_addrs().all(|a| a.ip().is_loopback());
    let endpoint = new_endpoint_builder(local_only)?
        .bind()
        .await
        .map_err(|e| NetError::new("bind", format!("cannot bind iroh endpoint: {e}")))?;
    connect_via(endpoint, true, ticket).await
}

async fn connect_via(
    endpoint: Endpoint,
    owns_endpoint: bool,
    ticket: &Ticket,
) -> Result<PeerConn, NetError> {
    let conn = tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(ticket.node.clone(), ALPN))
        .await
        .map_err(|_| {
            NetError::new(
                "timeout",
                format!(
                    "no handshake from host {} in {}s — check the ticket text is \
                 complete and the host is online",
                    ticket.node.id.fmt_short(),
                    CONNECT_TIMEOUT.as_secs()
                ),
            )
        })?
        .map_err(|e| {
            NetError::new(
                "connect",
                format!(
                    "cannot reach host {}: {e} — check the ticket text is complete \
                 and the host is online",
                    ticket.node.id.fmt_short()
                ),
            )
        })?;

    let peer = PeerInfo {
        node_id: conn.remote_id(),
    };

    let result = handshake_as_client(&conn, ticket).await;
    match result {
        Ok((send, recv)) => Ok(PeerConn {
            conn,
            send,
            recv,
            peer,
            _endpoint: owns_endpoint.then_some(endpoint),
        }),
        Err(e) => {
            conn.close(VarInt::from_u32(0), b"bye");
            Err(e)
        }
    }
}

async fn handshake_as_client(
    conn: &Connection,
    ticket: &Ticket,
) -> Result<(SendStream, RecvStream), NetError> {
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| NetError::new("io", format!("host closed the connection: {e}")))?;

    let hello = encode(&Frame::Hello {
        secret: ticket.secret,
        project_id: ticket.project_id.clone(),
    });
    write_frame(&mut send, &hello).await?;

    let reply = tokio::time::timeout(HELLO_TIMEOUT, read_frame(&mut recv))
        .await
        .map_err(|_| {
            NetError::new(
                "timeout",
                format!(
                    "host did not answer the invite hello in {}s — is it \
                     running the same version?",
                    HELLO_TIMEOUT.as_secs()
                ),
            )
        })??;

    match decode_frame::<Frame>(&reply)? {
        Frame::Accepted => Ok((send, recv)),
        Frame::Rejected { code, message } => Err(NetError::new(code, message)),
        _ => Err(NetError::new(
            "protocol",
            "host answered the invite hello with an out-of-place frame — is it \
             running the same version?",
        )),
    }
}

/// Server side of one connection: hello handshake, then a session read loop.
/// Peer input is untrusted — every failure path just drops the connection.
async fn handle_conn(state: Arc<Mutex<HostState>>, conn: Connection) {
    let (send, mut recv) =
        match tokio::time::timeout(HELLO_TIMEOUT, handshake_as_host(&state, &conn)).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(_)) => {
                // The reject frame is already on the wire — give it a moment to
                // reach the peer before the connection goes away.
                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"rejected");
                return;
            }
            Err(_) => {
                conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"bad hello");
                return;
            }
        };

    let node_id = conn.remote_id();
    let session = {
        let mut st = lock(&state);
        st.peers.insert(node_id, conn.clone());
        st.session.clone()
    };

    match session {
        // Sync enabled: the session owns the stream — reader/writer tasks,
        // doc lock discipline, relay fan-out, teardown bookkeeping.
        Some(inner) => {
            inner
                .attach(node_id, conn, send, recv, None, Some(state))
                .await
        }
        None => {
            // `send` is held for the session's lifetime: dropping it would
            // FIN the stream and look like a hangup to the peer.
            let _send = send;
            // Session loop: frames after the hello are sync traffic, ignored
            // here. Undecodable or oversized frames drop the connection.
            while let Ok(bytes) = read_frame(&mut recv).await {
                if decode_frame::<Frame>(&bytes).is_err() {
                    conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"bad frame");
                    break;
                }
            }
            lock(&state).peers.remove(&node_id);
        }
    }
}

/// Reads the peer's hello and verifies it against the live invite state.
/// Replies `Accepted` or `Rejected` on the same stream.
async fn handshake_as_host(
    state: &Arc<Mutex<HostState>>,
    conn: &Connection,
) -> Result<(SendStream, RecvStream), NetError> {
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|e| NetError::new("io", format!("peer closed before hello: {e}")))?;

    let bytes = read_frame(&mut recv).await?;
    let Frame::Hello { secret, project_id } = decode_frame::<Frame>(&bytes)? else {
        return Err(NetError::new("protocol", "first frame was not a hello"));
    };

    let check = {
        let st = lock(state);
        if !secret_eq(&secret, &st.secret) {
            Err(NetError::new(
                "invite_revoked",
                "invite secret rejected — it is stale or wrong; ask the host \
                 for a fresh invite ticket",
            ))
        } else if st.projects.is_empty() {
            // Only reachable if the secret rotation's RNG failed at revoke.
            Err(NetError::new(
                "no_invites",
                "host has no live invite — call create_invite first",
            ))
        } else if !st.projects.contains(&project_id) {
            let known: Vec<&str> = st.projects.iter().map(String::as_str).collect();
            Err(NetError::new(
                "wrong_project",
                format!(
                    "invite is for project \"{project_id}\" but the host's live \
                     invites are for {known:?} — ask the host for a fresh invite"
                ),
            ))
        } else {
            Ok(())
        }
    };

    match check {
        Ok(()) => {
            write_frame(&mut send, &encode(&Frame::Accepted)).await?;
            Ok((send, recv))
        }
        Err(e) => {
            let reply = encode(&Frame::Rejected {
                code: e.code.clone(),
                message: e.message.clone(),
            });
            let _ = write_frame(&mut send, &reply).await;
            let _ = send.finish();
            Err(e)
        }
    }
}

impl PeerConn {
    /// The host this connection is authenticated to.
    pub fn peer(&self) -> &PeerInfo {
        &self.peer
    }

    /// Writes one length-prefixed frame (payload ≤ 64 MiB).
    pub async fn send_frame(&mut self, bytes: &[u8]) -> Result<(), NetError> {
        write_frame(&mut self.send, bytes).await
    }

    /// Reads the next frame. An `Err` means the session is over.
    pub async fn recv_frame(&mut self) -> Result<Vec<u8>, NetError> {
        read_frame(&mut self.recv).await
    }

    /// Resolves when the connection ends (e.g. the host revoked invites).
    pub async fn closed(&self) -> iroh::endpoint::ConnectionError {
        self.conn.closed().await
    }

    /// Closes the connection politely.
    pub fn close(&self) {
        self.conn.close(VarInt::from_u32(0), b"bye");
    }

    /// Hands the connection's halves to a [`crate::SyncSession`]: connection,
    /// send stream, receive stream, and the keep-alive endpoint an ephemeral
    /// dial created (always `None` for [`Host::connect`]).
    pub(crate) fn into_parts(self) -> (Connection, SendStream, RecvStream, Option<Endpoint>) {
        (self.conn, self.send, self.recv, self._endpoint)
    }
}
