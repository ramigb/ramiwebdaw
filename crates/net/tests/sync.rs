//! C-275: Loro op sync over `rdaw/sync/1`. Three in-process peers — each a
//! real `rdaw_core::Core` behind `SyncDoc` plus a real rdaw-net endpoint —
//! join by ticket on localhost and converge. Everything is `local_only`:
//! no traffic leaves the machine.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::endpoint::{RecvStream, SendStream};
use rdaw_core::{Clip, Command, Core, CoreError, NewNote, Origin};
use rdaw_net::{DocFuture, Frame, Host, HostOptions, SyncDoc, SyncSession, Ticket, ALPN};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(40);
/// Fixed test seed, printed so a rare failure reproduces exactly.
const SEED: u64 = 0xC275_5EED;
/// Base seed for the 10-seed structural-race sweep — each run adds its index.
const SEED_RACES: u64 = 0xC344_0000;
/// ~40 random commands per peer — enough draws that every structural
/// kind (remove/move track, add/remove notes) lands at least once.
const EDITS_PER_PEER: usize = 40;
/// Fewer edits for the 10-seed sweep so the whole file stays < 90 s.
const RACE_EDITS_PER_PEER: usize = 12;
/// The structural kinds C-344 added to the mix — each must land at
/// least once across a run for the run to have exercised it.
const NEW_KINDS: [&str; 4] = ["remove_track", "move_track", "add_notes", "remove_notes"];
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

/// A random valid command against the doc's current state: add/rename/
/// remove/move a track, create a pattern, add or remove notes, toggle a
/// step, or set the tempo. Ids are picked from THIS peer's materialized
/// project, so a command that races a peer's removal can only fail
/// "unknown <entity>" at dispatch — `random_edits` absorbs exactly
/// those and treats anything else as a bug.
///
/// `create_pattern` is in the mix so removals of pattern-owning tracks
/// leave fresh note targets behind — without it `add_notes`/
/// `remove_notes` could never succeed once the seeded pattern went.
fn random_cmd(rng: &mut Rng, doc: &SharedDoc) -> Command {
    struct Pat {
        id: String,
        length_ticks: u64,
        notes: Vec<String>,
    }
    let (tracks, patterns) = {
        let project = doc.0.lock().unwrap().project();
        (
            project
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<String>>(),
            project
                .patterns
                .values()
                .map(|p| Pat {
                    id: p.id.clone(),
                    length_ticks: p.length_ticks,
                    notes: p.notes.iter().map(|n| n.id.clone()).collect(),
                })
                .collect::<Vec<Pat>>(),
        )
    };
    let with_notes: Vec<&Pat> = patterns.iter().filter(|p| !p.notes.is_empty()).collect();
    match rng.below(13) {
        0 | 1 => Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: Some(format!("track-{:x}", rng.next())),
            index: None,
        },
        2 if !tracks.is_empty() => Command::RenameTrack {
            track: rng.pick(&tracks).clone(),
            name: format!("renamed-{:x}", rng.next()),
        },
        3 if !patterns.is_empty() => Command::ToggleStep {
            pattern: rng.pick(&patterns).id.clone(),
            key: *rng.pick(&PAD_KEYS),
            step: rng.below(16),
            vel: None,
            detune: None,
        },
        // Never the last track — keeps tracks around for the moves/
        // patterns the rest of the mix needs.
        4 if tracks.len() >= 2 => Command::RemoveTrack {
            track: rng.pick(&tracks).clone(),
        },
        // Always a different position of this peer's list: `to` can
        // never clamp onto `from`, so a non-raced dispatch always
        // lands (a remote move racing the pick can still no-op it).
        5 | 6 if tracks.len() >= 2 => {
            let len = tracks.len() as u64;
            let i = rng.below(len);
            Command::MoveTrack {
                track: tracks[i as usize].clone(),
                index: (i + 1 + rng.below(len - 1)) % len,
            }
        }
        7 | 8 if !patterns.is_empty() => {
            let pat = rng.pick(&patterns);
            Command::AddNotes {
                pattern: pat.id.clone(),
                notes: (0..=rng.below(3))
                    .map(|_| NewNote {
                        // key 0–127, start < length_ticks, len ≥ 1.
                        key: *rng.pick(&PAD_KEYS),
                        start: rng.below(pat.length_ticks),
                        len: 240,
                        vel: None,
                        detune: None,
                    })
                    .collect(),
            }
        }
        9 | 10 if !with_notes.is_empty() => {
            let pat = rng.pick(&with_notes);
            let mut note_ids = pat.notes.clone();
            let off = rng.below(note_ids.len() as u64) as usize;
            note_ids.rotate_left(off);
            note_ids.truncate(1 + rng.below(2) as usize);
            Command::RemoveNotes {
                pattern: pat.id.clone(),
                note_ids,
            }
        }
        11 if !tracks.is_empty() => Command::CreatePattern {
            track: rng.pick(&tracks).clone(),
            name: None,
            length_ticks: None,
        },
        _ => Command::SetTempo {
            bpm: 40.0 + rng.below(261) as f64,
        },
    }
}

/// Per-peer tally of a random-edits run: which command kinds actually
/// changed the doc, and how many dispatches raced a remote removal
/// (the only errors the run is allowed to absorb).
#[derive(Default)]
struct EditStats {
    landed: BTreeMap<&'static str, u64>,
    raced: u64,
}

impl EditStats {
    fn merge(&mut self, other: EditStats) {
        for (k, n) in other.landed {
            *self.landed.entry(k).or_insert(0) += n;
        }
        self.raced += other.raced;
    }
}

/// `true` when the dispatch failed because its target raced away — a
/// remote peer's removal merged between the pick and the commit, so
/// the id the command names no longer exists. Only `invalid_args`
/// "unknown <entity>" errors qualify; anything else is a real bug.
fn raced_removal(e: &CoreError) -> bool {
    e.code == "invalid_args" && e.message.starts_with("unknown ")
}

/// Runs `n` seeded random edits on `doc`, notifying the session after
/// each. Raced-removal errors are counted, every other error panics
/// naming the seed, the command kind and the message.
async fn random_edits(
    doc: SharedDoc,
    session: Arc<SyncSession>,
    seed: u64,
    salt: u64,
    n: usize,
) -> EditStats {
    let mut rng = Rng((seed ^ salt) | 1);
    let mut stats = EditStats::default();
    for _ in 0..n {
        let cmd = random_cmd(&mut rng, &doc);
        let kind = cmd.name();
        match doc.0.lock().unwrap().dispatch(cmd, user()) {
            Ok(ok) => {
                if ok.changed {
                    *stats.landed.entry(kind).or_insert(0) += 1;
                }
            }
            Err(e) if raced_removal(&e) => stats.raced += 1,
            Err(e) => panic!(
                "seed {seed:#x} salt {salt:#x}: {kind} failed: {} — {}",
                e.code, e.message
            ),
        }
        session.notify_local_change().await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stats
}

/// C-344's bar: each structural kind the mix added landed at least
/// once — a run that never dispatches one proves nothing about it.
fn assert_new_kinds(stats: &EditStats, what: &str) {
    eprintln!(
        "{what}: landed {:?}, raced-removal tolerated {}",
        stats.landed, stats.raced
    );
    for kind in NEW_KINDS {
        assert!(
            stats.landed.get(kind).copied().unwrap_or(0) >= 1,
            "{what}: {kind} never landed — landed: {:?}, raced: {}",
            stats.landed,
            stats.raced
        );
    }
}

/// get_context-level validity on converged peers: every slot points at
/// a live track and live patterns, every clip at a live slot or audio
/// id — and all peers report the SAME materialize warnings (a
/// convergent doc repairs the same way everywhere).
fn assert_valid_converged(docs: &[&SharedDoc], seed: u64) {
    let mut warnings: Option<Vec<String>> = None;
    for (i, doc) in docs.iter().enumerate() {
        let m = doc.0.lock().unwrap().doc().materialize();
        let p = &m.project;
        for s in p.slots.values() {
            assert!(
                p.tracks.iter().any(|t| t.id == s.track),
                "seed {seed:#x} peer {i}: slot {} → removed track {}",
                s.id,
                s.track
            );
            for v in &s.variants {
                assert!(
                    p.patterns.contains_key(v),
                    "seed {seed:#x} peer {i}: slot {} → missing pattern {v}",
                    s.id
                );
            }
        }
        for t in &p.tracks {
            for c in &t.clips {
                match c {
                    Clip::PatternClip { id, slot, .. } => assert!(
                        p.slots.contains_key(slot),
                        "seed {seed:#x} peer {i}: clip {id} → missing slot {slot}"
                    ),
                    Clip::AudioClip { id, takes, .. } => {
                        for take in takes {
                            assert!(
                                p.audio.contains_key(&take.audio),
                                "seed {seed:#x} peer {i}: clip {id} → missing audio {}",
                                take.audio
                            );
                        }
                    }
                }
            }
        }
        match &warnings {
            None => warnings = Some(m.warnings.clone()),
            Some(w) => assert_eq!(
                m.warnings, *w,
                "seed {seed:#x} peer {i}: materialize warnings differ across converged peers"
            ),
        }
    }
}

/// One seeded 3-peer structural-race run: host A holds the real
/// project, B and C join empty and receive the full history, then all
/// three fire `edits` random commands at once. The materialized
/// projects must converge identical AND schema-valid — failures panic
/// naming the seed. Returns the merged edit stats.
async fn structural_race(seed: u64, edits: usize) -> EditStats {
    let (a, ticket) = host_with(Core::new(), "proj-sync").await;
    let b = join(&ticket, Core::new_empty()).await;
    let c = join(&ticket, Core::new_empty()).await;

    until("initial sync", Duration::from_secs(15), || {
        project_json(&a.doc) == project_json(&b.doc) && project_json(&a.doc) == project_json(&c.doc)
    })
    .await;

    let mut tasks = Vec::new();
    for (doc, session, salt) in [
        (a.doc.clone(), a.session.clone(), 0xAAAA),
        (b.doc.clone(), b.session.clone(), 0xBBBB),
        (c.doc.clone(), c.session.clone(), 0xCCCC),
    ] {
        tasks.push(tokio::spawn(random_edits(doc, session, seed, salt, edits)));
    }
    let mut stats = EditStats::default();
    for t in tasks {
        stats.merge(t.await.unwrap());
    }

    // B's and C's edits reach each other relayed through host A.
    let converged = || {
        project_json(&a.doc) == project_json(&b.doc) && project_json(&b.doc) == project_json(&c.doc)
    };
    until("convergence", Duration::from_secs(20), converged).await;
    // Settle: a straggler frame would only push identical state.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        converged(),
        "peers diverged after settling (seed {seed:#x})"
    );
    assert_valid_converged(&[&a.doc, &b.doc, &c.doc], seed);
    stats
}

#[tokio::test]
async fn three_peers_random_concurrent_edits_converge() {
    eprintln!("rng seed: {SEED:#x}");
    tokio::time::timeout(TIMEOUT, async {
        // ~40 seeded random commands per peer, all three editing at once.
        let stats = structural_race(SEED, EDITS_PER_PEER).await;
        assert_new_kinds(&stats, &format!("seed {SEED:#x}"));
    })
    .await
    .expect("test timed out");
}

/// The same race under 10 more seeds — fewer edits each so the sweep
/// stays quick. Every run must converge valid; across the sweep each
/// structural kind must have landed at least once.
#[tokio::test]
async fn three_peers_structural_races_many_seeds() {
    tokio::time::timeout(Duration::from_secs(80), async {
        let mut stats = EditStats::default();
        for i in 0..10u64 {
            let seed = SEED_RACES + i;
            eprintln!("rng seed: {seed:#x}");
            stats.merge(structural_race(seed, RACE_EDITS_PER_PEER).await);
        }
        assert_new_kinds(&stats, "10-seed sweep");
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
            tasks.push(tokio::spawn(random_edits(doc, session, SEED, salt, 10)));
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
