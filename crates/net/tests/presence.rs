//! C-280: ephemeral presence over `rdaw/sync/1` — `Frame::Presence`
//! carries each peer's live view/selection/play state, host-stamped and
//! relayed through the star; `Frame::PeerGone` clears it when the peer
//! leaves. Everything is `local_only`: no traffic leaves the machine.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rdaw_core::Core;
use rdaw_net::{
    DocFuture, Frame, Host, HostOptions, Presence, SyncDoc, SyncSession, Ticket,
    MAX_PRESENCE_BYTES, MAX_PRESENCE_SELECTION,
};

const TIMEOUT: Duration = Duration::from_secs(40);
const DEADLINE: Duration = Duration::from_secs(15);

/// The test-side `SyncDoc` impl — same shape as the sync tests'.
struct CoreDoc(Mutex<Core>);

impl SyncDoc for CoreDoc {
    fn version(&self) -> DocFuture<'_, Vec<u8>> {
        Box::pin(async move { self.0.lock().unwrap().version() })
    }

    fn export_updates<'a>(&'a self, since: &'a [u8]) -> DocFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .export_updates(since)
                .map_err(|e| e.to_string())
        })
    }

    fn import_remote<'a>(&'a self, bytes: &'a [u8]) -> DocFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .import_remote(bytes)
                .map_err(|e| e.to_string())
        })
    }
}

fn local() -> HostOptions {
    HostOptions { local_only: true }
}

fn sync_doc(core: Core) -> Arc<dyn SyncDoc> {
    Arc::new(CoreDoc(Mutex::new(core)))
}

/// One peer: its own bound endpoint, its sync session.
struct Peer {
    host: Host,
    session: Arc<SyncSession>,
}

/// Binds an endpoint for `core` and joins `ticket` as a syncing peer.
async fn join(ticket: &Ticket, core: Core) -> Peer {
    let host = Host::bind(local()).await.unwrap();
    let session = Arc::new(
        SyncSession::connect(&host, ticket, sync_doc(core))
            .await
            .expect("join by ticket"),
    );
    Peer { host, session }
}

/// The host peer: project `core`, sync enabled, invite created.
async fn host_with(core: Core, project: &str) -> (Peer, Ticket) {
    let host = Host::bind(local()).await.unwrap();
    let session = Arc::new(host.enable_sync(sync_doc(core)));
    let ticket = host.create_invite(project);
    (Peer { host, session }, ticket)
}

/// Polls `f` until true or the deadline passes.
async fn until(what: &str, deadline: Duration, f: impl Fn() -> bool) {
    let end = Instant::now() + deadline;
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn presence(selection: &[&str]) -> Presence {
    Presence {
        view: "steps".to_string(),
        target: None,
        selection: selection.iter().map(|s| s.to_string()).collect(),
        playing: false,
        agent_busy: false,
    }
}

/// Writes one `Frame` on an authenticated `PeerConn` — the raw half of
/// the wire, for frames `set_local_presence` would never build.
async fn send(conn: &mut rdaw_net::PeerConn, frame: &Frame) {
    conn.send_frame(&postcard::to_allocvec(frame).unwrap())
        .await
        .unwrap();
}

/// Host + A + B: A's `set_local_presence` reaches B's `presence()` map
/// (relayed by the host) keyed by A's real endpoint id, and the host
/// sees it too.
#[tokio::test]
async fn presence_relays_from_a_to_b_through_host() {
    tokio::time::timeout(TIMEOUT, async {
        let (h, ticket) = host_with(Core::new(), "proj-pres").await;
        let a = join(&ticket, Core::new_empty()).await;
        let b = join(&ticket, Core::new_empty()).await;
        let a_id = a.host.endpoint_id();

        a.session.set_local_presence(presence(&["t1"]));

        until("B sees A's selection", DEADLINE, || {
            b.session
                .presence()
                .get(&a_id)
                .is_some_and(|p| p.selection == ["t1"] && p.view == "steps")
        })
        .await;
        until("host sees A's selection", DEADLINE, || {
            h.session
                .presence()
                .get(&a_id)
                .is_some_and(|p| p.selection == ["t1"])
        })
        .await;

        // An update replaces it — latest wins.
        a.session.set_local_presence(presence(&["t1", "t2"]));
        until("B sees A's update", DEADLINE, || {
            b.session
                .presence()
                .get(&a_id)
                .is_some_and(|p| p.selection == ["t1", "t2"])
        })
        .await;
    })
    .await
    .expect("test timed out");
}

/// A peer whose `Frame::Presence` claims somebody else's `from` is
/// stamped with the link's authenticated id before the relay — B's map
/// is keyed by the real sender, never the claim.
#[tokio::test]
async fn presence_from_is_stamped_by_host() {
    tokio::time::timeout(TIMEOUT, async {
        let (_h, ticket) = host_with(Core::new(), "proj-stamp").await;
        let b = join(&ticket, Core::new_empty()).await;

        // A's raw link: a real authenticated connection that is NOT a
        // sync session, so the test can send any `from` it likes.
        let a_host = Host::bind(local()).await.unwrap();
        let a_id = a_host.endpoint_id();
        let mut conn = a_host.connect(&ticket).await.expect("A connects");
        // A claims to be B.
        let claimed = *b.host.endpoint_id().as_bytes();
        send(
            &mut conn,
            &Frame::Presence {
                from: claimed,
                bytes: presence(&["claimed-by-b"]).encode(),
            },
        )
        .await;

        let b_id = b.host.endpoint_id();
        until("B sees A's real id, not the claim", DEADLINE, || {
            let map = b.session.presence();
            map.get(&a_id)
                .is_some_and(|p| p.selection == ["claimed-by-b"])
                && !map.contains_key(&b_id)
        })
        .await;
    })
    .await
    .expect("test timed out");
}

/// Oversized, non-JSON and over-cap presence payloads are dropped and
/// counted — never a panic, never a disconnect; the link still syncs
/// ops afterwards.
#[tokio::test]
async fn oversized_or_garbage_presence_is_dropped() {
    tokio::time::timeout(TIMEOUT, async {
        let (h, ticket) = host_with(Core::new(), "proj-garbage").await;

        let raw_host = Host::bind(local()).await.unwrap();
        let mut conn = raw_host.connect(&ticket).await.expect("raw peer");

        // 1) Bigger than MAX_PRESENCE_BYTES.
        send(
            &mut conn,
            &Frame::Presence {
                from: [1; 32],
                bytes: vec![0u8; MAX_PRESENCE_BYTES + 1],
            },
        )
        .await;
        // 2) Not JSON at all.
        send(
            &mut conn,
            &Frame::Presence {
                from: [1; 32],
                bytes: b"not json".to_vec(),
            },
        )
        .await;
        // 3) Valid JSON but an over-cap selection.
        send(
            &mut conn,
            &Frame::Presence {
                from: [1; 32],
                bytes: Presence {
                    view: "steps".to_string(),
                    target: None,
                    selection: (0..=MAX_PRESENCE_SELECTION)
                        .map(|i| format!("e{i}"))
                        .collect(),
                    playing: false,
                    agent_busy: false,
                }
                .encode(),
            },
        )
        .await;

        until("three bad presences counted", DEADLINE, || {
            h.session.stats().dropped_frames >= 3
        })
        .await;
        assert!(
            h.session.presence().is_empty(),
            "garbage presence must not land in the map"
        );

        // The link survived: a valid presence on the same connection lands.
        send(
            &mut conn,
            &Frame::Presence {
                from: [1; 32],
                bytes: presence(&["good"]).encode(),
            },
        )
        .await;
        let raw_id = raw_host.endpoint_id();
        until("valid presence after garbage lands", DEADLINE, || {
            h.session
                .presence()
                .get(&raw_id)
                .is_some_and(|p| p.selection == ["good"])
        })
        .await;

        // And ops still sync on the same link.
        let mut donor = Core::new();
        donor
            .dispatch(
                rdaw_core::Command::AddTrack {
                    kind: "instrument".to_string(),
                    instrument_preset: None,
                    name: Some("after-garbage".to_string()),
                    index: None,
                },
                rdaw_core::Origin::User("presence-test".to_string()),
            )
            .unwrap();
        send(
            &mut conn,
            &Frame::Updates {
                bytes: donor.export_updates(&[]).unwrap(),
            },
        )
        .await;
        until("update merged after garbage", DEADLINE, || {
            h.session.stats().imported_updates >= 1
        })
        .await;
    })
    .await
    .expect("test timed out");
}

/// When a peer's link dies its presence entry is dropped on the host —
/// and on every other peer (the host's `PeerGone` fan-out, which the
/// star topology needs: peers cannot see each other's links).
#[tokio::test]
async fn presence_cleared_when_peer_leaves() {
    tokio::time::timeout(TIMEOUT, async {
        let (h, ticket) = host_with(Core::new(), "proj-gone").await;
        let a = join(&ticket, Core::new_empty()).await;
        let b = join(&ticket, Core::new_empty()).await;
        let a_id = a.host.endpoint_id();

        a.session.set_local_presence(presence(&["t1"]));
        until("host + B see A", DEADLINE, || {
            h.session.presence().contains_key(&a_id) && b.session.presence().contains_key(&a_id)
        })
        .await;

        // A leaves: its session drops, its link closes.
        drop(a.session);

        until("host forgets A", DEADLINE, || {
            !h.session.presence().contains_key(&a_id)
        })
        .await;
        until("B forgets A too", DEADLINE, || {
            !b.session.presence().contains_key(&a_id)
        })
        .await;
    })
    .await
    .expect("test timed out");
}
