//! C-275: Loro op sync over `rdaw/sync/1`. Three in-process peers — each a
//! real `rdaw_core::Core` behind `SyncDoc` plus a real rdaw-net endpoint —
//! join by ticket on localhost and converge. Everything is `local_only`:
//! no traffic leaves the machine.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::endpoint::{RecvStream, SendStream};
use rdaw_core::{Command, Core, Origin};
use rdaw_net::{DocFuture, Frame, Host, HostOptions, SyncDoc, SyncSession, Ticket, ALPN};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(40);
/// Fixed test seed, printed so a rare failure reproduces exactly.
const SEED: u64 = 0xC275_5EED;
/// ~30 random commands per peer, per the card.
const EDITS_PER_PEER: usize = 30;
/// GM keys of the starter kit's 8 step-sequencer rows.
const PAD_KEYS: [u64; 8] = [36, 38, 39, 42, 46, 37, 45, 70];

/// The test-side `SyncDoc` impl: a real `Core`, the same wiring headless
/// will use — rdaw-net itself stays independent of rdaw-core.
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

type SharedDoc = Arc<CoreDoc>;

fn shared(core: Core) -> (SharedDoc, Arc<dyn SyncDoc>) {
    let doc = Arc::new(CoreDoc(Mutex::new(core)));
    let sync_doc: Arc<dyn SyncDoc> = doc.clone();
    (doc, sync_doc)
}

fn local() -> HostOptions {
    HostOptions { local_only: true }
}

fn user() -> Origin {
    Origin::User("sync-test".to_string())
}

/// Polls `f` until true or the deadline passes — convergence is async, so
/// tests never sleep a fixed time hoping the ops landed.
async fn until(what: &str, deadline: Duration, f: impl Fn() -> bool) {
    let end = Instant::now() + deadline;
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn project_json(doc: &SharedDoc) -> Value {
    let guard = doc.0.lock().unwrap();
    serde_json::to_value(guard.project()).unwrap()
}

/// One peer: its own bound endpoint, its doc, its sync session.
struct Peer {
    host: Host,
    doc: SharedDoc,
    session: Arc<SyncSession>,
}

/// Binds an endpoint for `core` and joins `ticket` as a syncing peer.
async fn join(ticket: &Ticket, core: Core) -> Peer {
    let host = Host::bind(local()).await.unwrap();
    let (doc, sync_doc) = shared(core);
    let session = Arc::new(
        SyncSession::connect(&host, ticket, sync_doc)
            .await
            .expect("join by ticket"),
    );
    Peer { host, doc, session }
}

/// The host peer: project `core`, sync enabled, invite created.
async fn host_with(core: Core, project: &str) -> (Peer, Ticket) {
    let host = Host::bind(local()).await.unwrap();
    let (doc, sync_doc) = shared(core);
    let session = Arc::new(host.enable_sync(sync_doc));
    let ticket = host.create_invite(project);
    (Peer { host, doc, session }, ticket)
}

/// Tiny deterministic RNG (xorshift64*) — a test-local seed beats a `rand`
/// dev-dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
}

/// A random valid command against the doc's current state: add/rename a
/// track, set the tempo, or toggle a step on a pattern that exists.
fn random_cmd(rng: &mut Rng, doc: &SharedDoc) -> Command {
    let (tracks, patterns) = {
        let project = doc.0.lock().unwrap().project();
        (
            project
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<String>>(),
            project.patterns.keys().cloned().collect::<Vec<String>>(),
        )
    };
    match rng.below(4) {
        0 => Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: Some(format!("track-{:x}", rng.next())),
            index: None,
        },
        1 if !tracks.is_empty() => Command::RenameTrack {
            track: rng.pick(&tracks).clone(),
            name: format!("renamed-{:x}", rng.next()),
        },
        2 if !patterns.is_empty() => Command::ToggleStep {
            pattern: rng.pick(&patterns).clone(),
            key: *rng.pick(&PAD_KEYS),
            step: rng.below(16),
            vel: None,
            detune: None,
        },
        _ => Command::SetTempo {
            bpm: 40.0 + rng.below(261) as f64,
        },
    }
}

/// Runs `n` seeded random edits on `doc`, notifying the session after each.
async fn random_edits(doc: SharedDoc, session: Arc<SyncSession>, salt: u64, n: usize) {
    let mut rng = Rng((SEED ^ salt) | 1);
    for _ in 0..n {
        let cmd = random_cmd(&mut rng, &doc);
        doc.0
            .lock()
            .unwrap()
            .dispatch(cmd, user())
            .expect("dispatch");
        session.notify_local_change().await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn three_peers_random_concurrent_edits_converge() {
    eprintln!("rng seed: {SEED:#x}");
    tokio::time::timeout(TIMEOUT, async {
        // Host A holds the real project; B and C join empty and receive
        // the full history over the session.
        let (a, ticket) = host_with(Core::new(), "proj-sync").await;
        let b = join(&ticket, Core::new_empty()).await;
        let c = join(&ticket, Core::new_empty()).await;

        until("initial sync", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
                && project_json(&a.doc) == project_json(&c.doc)
        })
        .await;

        // ~30 seeded random commands per peer, all three editing at once.
        let mut tasks = Vec::new();
        for (doc, session, salt) in [
            (a.doc.clone(), a.session.clone(), 0xAAAA),
            (b.doc.clone(), b.session.clone(), 0xBBBB),
            (c.doc.clone(), c.session.clone(), 0xCCCC),
        ] {
            tasks.push(tokio::spawn(random_edits(
                doc,
                session,
                salt,
                EDITS_PER_PEER,
            )));
        }
        for t in tasks {
            t.await.unwrap();
        }

        // B's and C's edits reach each other relayed through host A.
        let converged = || {
            project_json(&a.doc) == project_json(&b.doc)
                && project_json(&b.doc) == project_json(&c.doc)
        };
        until("convergence", Duration::from_secs(20), converged).await;
        // Settle: a straggler frame would only push identical state.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(converged(), "peers diverged after settling");
    })
    .await
    .expect("test timed out");
}

/// Writes one length-prefixed `Frame` — the raw peer's half of the wire.
async fn write_frame(send: &mut SendStream, frame: &Frame) {
    let bytes = postcard::to_allocvec(frame).unwrap();
    send.write_all(&(bytes.len() as u32).to_le_bytes())
        .await
        .unwrap();
    send.write_all(&bytes).await.unwrap();
}

/// Reads one length-prefixed frame back.
async fn read_frame(recv: &mut RecvStream) -> Vec<u8> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await.unwrap();
    let mut buf = vec![0u8; u32::from_le_bytes(len) as usize];
    recv.read_exact(&mut buf).await.unwrap();
    buf
}

#[tokio::test]
async fn malformed_updates_are_dropped_without_crash() {
    tokio::time::timeout(TIMEOUT, async {
        let (a, ticket) = host_with(Core::new(), "proj-bad").await;

        // A raw endpoint that completes the invite hello by hand, then
        // sends whatever bytes it likes on the session stream.
        let raw = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let conn = raw.connect(a.host.addr(), ALPN).await.unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_frame(
            &mut send,
            &Frame::Hello {
                secret: ticket.secret,
                project_id: ticket.project_id.clone(),
            },
        )
        .await;
        let reply = read_frame(&mut recv).await;
        assert!(
            matches!(postcard::from_bytes::<Frame>(&reply), Ok(Frame::Accepted)),
            "raw peer was not accepted"
        );

        // 1) A garbage Updates payload — counted, ignored, link stays up.
        write_frame(
            &mut send,
            &Frame::Updates {
                bytes: vec![0xde, 0xad, 0xbe, 0xef],
            },
        )
        .await;

        // 2) A truncated real update — also rejected, nothing applied.
        let mut donor = Core::new();
        donor
            .dispatch(
                Command::AddTrack {
                    kind: "instrument".to_string(),
                    instrument_preset: None,
                    name: Some("donor".to_string()),
                    index: None,
                },
                user(),
            )
            .unwrap();
        let blob = donor.export_updates(&[]).unwrap();
        write_frame(
            &mut send,
            &Frame::Updates {
                bytes: blob[..blob.len() / 2].to_vec(),
            },
        )
        .await;

        until("dropped frames counted", Duration::from_secs(10), || {
            a.session.stats().dropped_frames >= 2
        })
        .await;

        // 3) A valid update over the SAME connection still merges — proof
        // the link survived the garbage.
        let mut donor2 = Core::new();
        donor2
            .dispatch(
                Command::AddTrack {
                    kind: "instrument".to_string(),
                    instrument_preset: None,
                    name: Some("FromRawPeer".to_string()),
                    index: None,
                },
                user(),
            )
            .unwrap();
        write_frame(
            &mut send,
            &Frame::Updates {
                bytes: donor2.export_updates(&[]).unwrap(),
            },
        )
        .await;
        until("valid update merged", Duration::from_secs(10), || {
            a.doc
                .0
                .lock()
                .unwrap()
                .project()
                .tracks
                .iter()
                .any(|t| t.name == "FromRawPeer")
        })
        .await;

        // 4) A real peer joins and edits afterwards — the host's session is
        // still healthy end to end, and relays the donor ops onward.
        let b = join(&ticket, Core::new_empty()).await;
        until("late peer caught up", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
        })
        .await;
        b.doc
            .0
            .lock()
            .unwrap()
            .dispatch(Command::SetTempo { bpm: 123.0 }, user())
            .unwrap();
        b.session.notify_local_change().await;
        until("post-garbage edit syncs", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
                && a.doc.0.lock().unwrap().project().tempo_bpm == 123.0
        })
        .await;
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn late_joiner_gets_full_history() {
    tokio::time::timeout(TIMEOUT, async {
        let (a, ticket) = host_with(Core::new(), "proj-late").await;
        let b = join(&ticket, Core::new_empty()).await;

        // A and B edit concurrently before C exists.
        let mut tasks = Vec::new();
        for (doc, session, salt) in [
            (a.doc.clone(), a.session.clone(), 0xD1A1),
            (b.doc.clone(), b.session.clone(), 0xD2B2),
        ] {
            tasks.push(tokio::spawn(random_edits(doc, session, salt, 10)));
        }
        for t in tasks {
            t.await.unwrap();
        }
        until("A/B converge", Duration::from_secs(15), || {
            project_json(&a.doc) == project_json(&b.doc)
        })
        .await;

        // C joins an empty doc into the running session.
        let c = join(&ticket, Core::new_empty()).await;
        until("late joiner converged", Duration::from_secs(20), || {
            project_json(&a.doc) == project_json(&c.doc)
        })
        .await;
    })
    .await
    .expect("test timed out");
}
