//! C-278 M15-5: multiplayer through the headless tool surface —
//! `create_invite` → ticket, `join`, `leave`, `list_peers`,
//! `revoke_invites`; 3 headless dispatchers join by ticket, edit
//! concurrently and converge, missing audio arrives by BLAKE3 hash,
//! a revoked ticket is rejected (docs/milestones.md M15).
//!
//! Every peer is a `Dispatcher` behind the shared `Arc<Mutex<…>>` on
//! this test's multi_thread runtime — the same shape ws/mcp serve.
//! `local_only` binds 127.0.0.1; nothing leaves the machine.

// Multiplayer needs rdaw-net — the whole test is empty without the
// `net` feature (the WSL msvc type check's --no-default-features build).
#![cfg(feature = "net")]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::Mutex;

/// Per-phase budget — deadline polls, never fixed sleeps.
const DEADLINE: Duration = Duration::from_secs(40);

type Shared = Arc<Mutex<Dispatcher>>;

/// A multiplayer peer: document-only dispatcher behind the shared
/// lock, net attached and bound local-only. `OriginKind::Agent` so
/// history origins show `agent:<peer>` — the assertion the milestone
/// wants.
async fn mkpeer() -> Shared {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.set_net_local_only(true);
    let d = Arc::new(Mutex::new(d));
    d.lock().await.attach_net(&d);
    d
}

/// One tool call (`cmd` or `query` — `call` resolves by name).
///
/// The dispatcher lock is held across `g.call` — including a join's
/// `block_on` handshake (bounded by net's connect+hello timeouts) — so
/// a wedged holder would hang the test's own deadline forever. The
/// 30 s bound turns that into a panic naming the call AND the lock
/// holder (`d_holder_snapshot`), so a regression fails fast with a
/// diagnostic instead of hanging to the 120 s external timeout.
async fn call(d: &Shared, name: &str, args: Value) -> Result<Value, (String, String)> {
    let mut g = tokio::time::timeout(Duration::from_secs(30), d.lock())
        .await
        .unwrap_or_else(|_| {
            let probe = if d.try_lock().is_ok() {
                "FREE (queue starved)"
            } else {
                "locked"
            };
            panic!(
                "dispatcher lock not released within 30s (call {name}) — holder: {} — lock now: {}",
                rdaw_headless::d_holder_snapshot(d),
                probe
            )
        });
    g.call(name, args)
        .map(|ok| ok.value)
        .map_err(|e| (e.code, e.message))
}

/// The materialized project JSON — what must converge identical on
/// every peer.
async fn project_json(d: &Shared) -> Value {
    call(d, "get_context", json!({"full": true}))
        .await
        .expect("get_context")["project"]
        .clone()
}

/// Poll until every peer's `project` JSON is identical, or fail.
async fn wait_converged(peers: &[&Shared], deadline: Instant) {
    loop {
        let mut projects = Vec::with_capacity(peers.len());
        for p in peers {
            projects.push(project_json(p).await);
        }
        if projects.len() > 1 && projects.windows(2).all(|w| w[0] == w[1]) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "peers did not converge in {DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Poll `pred` until it holds, or fail at `deadline`. The peer is
/// cloned in — the spawned future must be `'static`.
async fn wait_until<F, Fut>(d: &Shared, deadline: Instant, what: &str, mut pred: F)
where
    F: FnMut(Shared) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    loop {
        if pred(d.clone()).await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what} did not happen in {DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// ~n deterministic-but-varied edits: tempo moves, track adds,
/// renames of this peer's own new tracks.
async fn edits(d: &Shared, seed: u64, n: u64) {
    let mut own_tracks: Vec<String> = Vec::new();
    for i in 0..n {
        match (seed * 7 + i) % 3 {
            0 => {
                let bpm = 60.0 + ((seed * 13 + i * 11) % 200) as f64;
                call(d, "set_tempo", json!({"bpm": bpm}))
                    .await
                    .expect("set_tempo");
            }
            1 => {
                let v = call(d, "add_track", json!({"kind": "instrument"}))
                    .await
                    .expect("add_track");
                own_tracks.push(v["track_id"].as_str().unwrap().to_owned());
            }
            _ => {
                let Some(track) = own_tracks.last() else {
                    continue;
                };
                call(
                    d,
                    "rename_track",
                    json!({"track": track, "name": format!("peer{seed}-take{i}")}),
                )
                .await
                .expect("rename_track");
            }
        }
    }
}

/// A tiny PCM WAV a media probe accepts: 22050 Hz mono 16-bit,
/// ~50 ms of a rough ramp — hand-rolled, no deps.
fn tiny_wav(path: &Path) {
    let rate = 22_050u32;
    let n = 1_100u32;
    let mut data = Vec::with_capacity(44 + n as usize * 2);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(36 + n * 2).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes()); // PCM
    data.extend_from_slice(&1u16.to_le_bytes()); // mono
    data.extend_from_slice(&rate.to_le_bytes());
    data.extend_from_slice(&(rate * 2).to_le_bytes());
    data.extend_from_slice(&2u16.to_le_bytes());
    data.extend_from_slice(&16u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let s = (((i * 7) % 2000) as i32 - 1000) * 10;
        data.extend_from_slice(&(s as i16).to_le_bytes());
    }
    std::fs::write(path, &data).expect("write wav");
}

/// M15-5: A hosts, B and C join by ticket, all three edit
/// concurrently, and the full project JSON converges identical —
/// B's edit shows `agent:<peer>` in A's history.
#[tokio::test(flavor = "multi_thread")]
async fn three_headless_peers_join_and_converge() {
    let a = mkpeer().await;
    let b = mkpeer().await;
    let c = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .expect("ticket string")
        .to_owned();
    assert!(ticket.starts_with("rdaw1"), "ticket text starts rdaw1");

    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");
    call(&c, "join", json!({"ticket": ticket}))
        .await
        .expect("C joins");

    // Sessions attach off-lock; list_peers eventually reports them.
    let deadline = Instant::now() + DEADLINE;
    wait_until(&a, deadline, "A sees two peers", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["hosting"] == json!(true)
            && v["peers"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["connected"] == json!(true))
                .count()
                >= 2
    })
    .await;
    let b_list = call(&b, "list_peers", json!({}))
        .await
        .expect("B list_peers");
    assert_eq!(b_list["joined"], json!(true));
    assert_eq!(b_list["hosting"], json!(false));

    // Initial sync filled B/C's docs; then ~10 concurrent edits each.
    wait_converged(&[&a, &b, &c], deadline).await;
    let b_peer = b.lock().await.core_peer_id();
    tokio::join!(edits(&a, 1, 10), edits(&b, 2, 10), edits(&c, 3, 10));
    wait_converged(&[&a, &b, &c], Instant::now() + DEADLINE).await;

    // B's commits reached A's history with B's `agent:<peer>` origin.
    let want_origin = format!("agent:{b_peer}");
    wait_until(&a, Instant::now() + DEADLINE, "B's origin on A", |d| {
        let want = want_origin.clone();
        async move {
            let v = call(&d, "list_history", json!({"limit": 200}))
                .await
                .expect("list_history");
            v["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["peer"].as_u64() == Some(b_peer) && e["origin"] == json!(want))
        }
    })
    .await;
}

/// M15-5: A imports a wav + audio clip, B joins, and the content-
/// addressed blob lands in B's media dir — hash-verified and
/// decodable.
#[tokio::test(flavor = "multi_thread")]
async fn missing_audio_reaches_joined_peer() {
    let a = mkpeer().await;
    let b = mkpeer().await;

    let dir = TempDir::new().unwrap();
    let wav = dir.path().join("tick.wav");
    tiny_wav(&wav);
    let audio_id = call(&a, "import_audio", json!({"path": wav}))
        .await
        .expect("import_audio")["audio_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let track = call(&a, "add_track", json!({"kind": "audio"}))
        .await
        .expect("add_track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &a,
        "add_audio_clip",
        json!({"track": track, "audio": audio_id, "start": 0}),
    )
    .await
    .expect("add_audio_clip");

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");

    // The synced project carries the audio entry; its hash names the blob.
    let deadline = Instant::now() + DEADLINE;
    let id = audio_id.clone();
    wait_until(&b, deadline, "B sees the audio entry", |d| {
        let id = id.clone();
        async move {
            let p = project_json(&d).await;
            p["audio"][id.as_str()]["hash"].as_str().is_some()
        }
    })
    .await;
    let hash = project_json(&b).await["audio"][audio_id.as_str()]["hash"]
        .as_str()
        .expect("audio entry has a hash")
        .to_owned();
    assert_eq!(hash.len(), 64, "audio hash is 64-char hex");

    // The blob itself arrives by fetch_blob into B's media dir.
    let blob_path = b.lock().await.media_dir().join(&hash);
    wait_until(&b, deadline, "blob lands on B", |_| {
        let p = blob_path.clone();
        async move { p.is_file() }
    })
    .await;

    let bytes = std::fs::read(&blob_path).expect("read landed blob");
    assert_eq!(
        blake3::hash(&bytes).to_hex().as_str(),
        hash,
        "landed blob verifies against the project's hash"
    );
    // "at least decodes": the same file the engine would load.
    let buf = rdaw_engine::decode_mono(&blob_path, 48_000).expect("blob decodes");
    assert!(!buf.is_empty(), "decoded buffer is non-empty");
    assert!(
        buf.iter().any(|s| s.abs() > 1e-4),
        "decoded buffer is non-silent"
    );
}

/// C-344 M15: the importer is a NON-host peer — A hosts, B and C
/// join; B imports a wav + adds an audio clip. The content-addressed
/// blob reaches C through the host (C's only link in the star), and
/// the relay itself ends up with a copy — hash-verified, decodable
/// and non-silent on both.
#[tokio::test(flavor = "multi_thread")]
async fn blob_imported_by_joiner_reaches_other_joiner() {
    let a = mkpeer().await;
    let b = mkpeer().await;
    let c = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");
    call(&c, "join", json!({"ticket": ticket}))
        .await
        .expect("C joins");

    // Sessions attach off-lock; wait until the star is up and the
    // (empty) initial projects agree before B edits.
    let deadline = Instant::now() + DEADLINE;
    wait_until(&a, deadline, "A sees two peers", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["connected"] == json!(true))
            .count()
            >= 2
    })
    .await;
    wait_converged(&[&a, &b, &c], deadline).await;

    // B — a joiner, not the host — imports the wav and clips it.
    let dir = TempDir::new().unwrap();
    let wav = dir.path().join("joiner-tick.wav");
    tiny_wav(&wav);
    let audio_id = call(&b, "import_audio", json!({"path": wav}))
        .await
        .expect("B import_audio")["audio_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let track = call(&b, "add_track", json!({"kind": "audio"}))
        .await
        .expect("B add_track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &b,
        "add_audio_clip",
        json!({"track": track, "audio": audio_id, "start": 0}),
    )
    .await
    .expect("B add_audio_clip");

    // C's synced project carries the audio entry; its hash names the blob.
    let id = audio_id.clone();
    wait_until(&c, deadline, "C sees the audio entry", |d| {
        let id = id.clone();
        async move {
            let p = project_json(&d).await;
            p["audio"][id.as_str()]["hash"].as_str().is_some()
        }
    })
    .await;
    let hash = project_json(&c).await["audio"][audio_id.as_str()]["hash"]
        .as_str()
        .expect("audio entry has a hash")
        .to_owned();
    assert_eq!(hash.len(), 64, "audio hash is 64-char hex");

    // The blob itself lands in C's media dir — fetched from host A,
    // the only peer C is connected to in the star.
    let blob_path = c.lock().await.media_dir().join(&hash);
    wait_until(&c, deadline, "blob lands on C", |_| {
        let p = blob_path.clone();
        async move { p.is_file() }
    })
    .await;
    let bytes = std::fs::read(&blob_path).expect("read landed blob");
    assert_eq!(
        blake3::hash(&bytes).to_hex().as_str(),
        hash,
        "landed blob verifies against the project's hash"
    );
    // "at least decodes": the same file the engine would load.
    let buf = rdaw_engine::decode_mono(&blob_path, 48_000).expect("blob decodes");
    assert!(!buf.is_empty(), "decoded buffer is non-empty");
    assert!(
        buf.iter().any(|s| s.abs() > 1e-4),
        "decoded buffer is non-silent"
    );

    // The relay ends up with it too — A pulled it off B before it
    // could serve C.
    let a_blob = a.lock().await.media_dir().join(&hash);
    wait_until(&a, deadline, "blob lands on the relay A", |_| {
        let p = a_blob.clone();
        async move { p.is_file() }
    })
    .await;
    assert_eq!(
        blake3::hash(&std::fs::read(&a_blob).expect("read relay blob"))
            .to_hex()
            .as_str(),
        hash,
        "the relay's copy verifies against the project's hash"
    );
}

/// M15-5: after `revoke_invites`, a join with the stale ticket fails
/// `invite_revoked` and tells the caller to ask for a fresh invite.
#[tokio::test(flavor = "multi_thread")]
async fn revoked_ticket_rejected_by_join() {
    let a = mkpeer().await;
    let b = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&a, "revoke_invites", json!({}))
        .await
        .expect("revoke_invites");

    let (code, message) = call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect_err("stale ticket is rejected");
    assert_eq!(code, "invite_revoked");
    assert!(
        message.contains("invite"),
        "error says to ask the host for a new invite: {message}"
    );
}

/// M15 presence: A selects a track → B's `list_peers` carries it under
/// A's `presence`. B's own selection reaches C the same way — relayed
/// by the host, since peers link only the host (the star): on C it is
/// a `connected:false` entry with `presence` set.
#[tokio::test(flavor = "multi_thread")]
async fn peer_b_sees_peer_a_selection() {
    let a = mkpeer().await;
    let b = mkpeer().await;
    let c = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");
    call(&c, "join", json!({"ticket": ticket}))
        .await
        .expect("C joins");

    let deadline = Instant::now() + DEADLINE;
    wait_until(&a, deadline, "A sees two peers", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["connected"] == json!(true))
            .count()
            >= 2
    })
    .await;

    // A selects its new track — the presence frame lands on B.
    let track = call(&a, "add_track", json!({"kind": "instrument"}))
        .await
        .expect("add_track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&a, "select", json!({"entities": [track]}))
        .await
        .expect("A selects");

    let want = track.clone();
    wait_until(&b, deadline, "B sees A's selection", |d| {
        let want = want.clone();
        async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            v["peers"].as_array().unwrap().iter().any(|p| {
                p["connected"] == json!(true) && p["presence"]["selection"] == json!([want])
            })
        }
    })
    .await;

    // B selects its own track → the host relays it to C, where B has
    // no direct link: a `connected:false` entry with `presence` set.
    let track_b = call(&b, "add_track", json!({"kind": "instrument"}))
        .await
        .expect("add_track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "select", json!({"entities": [track_b]}))
        .await
        .expect("B selects");

    let want = track_b.clone();
    wait_until(&c, deadline, "C sees B's selection via the relay", |d| {
        let want = want.clone();
        async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            v["peers"].as_array().unwrap().iter().any(|p| {
                p["connected"] == json!(false) && p["presence"]["selection"] == json!([want])
            })
        }
    })
    .await;
}

/// C-341: A `set_display_name`s, B joins, and B's `list_peers` shows
/// the name on A's row — renaming A republishes and B's row updates.
#[tokio::test(flavor = "multi_thread")]
async fn list_peers_shows_display_names() {
    let a = mkpeer().await;
    let b = mkpeer().await;

    // Works before any session: the reply echoes it, and the tool
    // list reports it on `list_peers` → `display_name`.
    let r = call(&a, "set_display_name", json!({"name": "Sam"}))
        .await
        .expect("set_display_name");
    assert_eq!(r["display_name"], json!("Sam"));
    let v = call(&a, "list_peers", json!({})).await.expect("list_peers");
    assert_eq!(v["display_name"], json!("Sam"), "{v:?}");

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");

    let deadline = Instant::now() + DEADLINE;
    // A's name rides its presence: B sees it on A's peer row (and in
    // the row's presence payload); B has no name itself.
    wait_until(&b, deadline, "B sees A's name", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == json!("Sam") && p["presence"]["name"] == json!("Sam"))
    })
    .await;
    let v = call(&b, "list_peers", json!({})).await.expect("list_peers");
    assert_eq!(v["display_name"], json!(null), "{v:?}");

    // Renaming A republishes presence right away — B's row updates
    // with no further action on B.
    call(&a, "set_display_name", json!({"name": "Samantha"}))
        .await
        .expect("rename");
    wait_until(&b, deadline, "B sees A's new name", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == json!("Samantha"))
    })
    .await;
}

/// M15 follow: B `follow_peer`s A (the host id `join` returned); A's
/// `show` then lands on B as its own view — through the same `show`
/// path, never selection/transport. `follow_peer null` stops it.
#[tokio::test(flavor = "multi_thread")]
async fn follow_peer_mirrors_view() {
    let a = mkpeer().await;
    let b = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    let host_id = call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins")["peer"]
        .as_str()
        .unwrap()
        .to_owned();

    let deadline = Instant::now() + DEADLINE;
    wait_until(&b, deadline, "B sees the host link", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["connected"] == json!(true))
    })
    .await;

    let r = call(&b, "follow_peer", json!({"peer": host_id}))
        .await
        .expect("follow_peer");
    assert_eq!(r["following"], json!(host_id));

    call(&a, "show", json!({"view": "steps"}))
        .await
        .expect("A shows steps");
    wait_until(&b, deadline, "B mirrors A's view", |d| async move {
        call(&d, "get_context", json!({}))
            .await
            .expect("get_context")["view"]["view"]
            == json!("steps")
    })
    .await;
    assert_eq!(
        call(&b, "list_peers", json!({})).await.expect("list_peers")["following"],
        json!(host_id)
    );

    // Unfollow: A's next view change still reaches B's presence map —
    // but never touches B's own view again.
    let r = call(&b, "follow_peer", json!({"peer": null}))
        .await
        .expect("unfollow");
    assert_eq!(r["following"], json!(null));
    call(&a, "show", json!({"view": "mixer"}))
        .await
        .expect("A shows mixer");
    wait_until(
        &b,
        deadline,
        "A's mixer presence still lands",
        |d| async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            v["peers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["presence"]["view"] == json!("mixer"))
        },
    )
    .await;
    assert_eq!(
        call(&b, "get_context", json!({}))
            .await
            .expect("get_context")["view"]["view"],
        json!("steps"),
        "unfollowed: B keeps its own view"
    );
}

/// M15 follow errors: off a session `follow_peer` is `not_in_session`;
/// in one, an unknown peer id is `invalid_args` listing the connected
/// peer ids from `list_peers`.
#[tokio::test(flavor = "multi_thread")]
async fn follow_peer_unknown_lists_connected_peers() {
    // No session at all — says to create_invite or join first.
    let solo = mkpeer().await;
    let (code, message) = call(&solo, "follow_peer", json!({"peer": "x"}))
        .await
        .expect_err("follow_peer off a session fails");
    assert_eq!(code, "not_in_session");
    assert!(
        message.contains("create_invite") && message.contains("join"),
        "error names the way in: {message}"
    );

    let a = mkpeer().await;
    let b = mkpeer().await;
    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    let host_id = call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins")["peer"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_until(
        &b,
        Instant::now() + DEADLINE,
        "B sees the host link",
        |d| async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            v["peers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["connected"] == json!(true))
        },
    )
    .await;

    let (code, message) = call(&b, "follow_peer", json!({"peer": "bogus"}))
        .await
        .expect_err("unknown peer fails");
    assert_eq!(code, "invalid_args");
    assert!(
        message.contains(&host_id),
        "error lists the connected peer ids: {message}"
    );
}

/// C-342: B's synced edits land in A's `list_peers` → `recent_edits` —
/// attributed to B's node id + doc peer, flagged `agent` (mkpeer
/// dispatches as an agent), naming the entity ids — seq grows per
/// burst, A's own edits are never listed, the ring stays ≤ 32. The
/// join's initial sync (the host's whole history) never lands in the
/// joiner's ring: B's `recent_edits` is empty once the sync has
/// landed, and A's first post-join edit is its only row.
#[tokio::test(flavor = "multi_thread")]
async fn list_peers_reports_recent_edits() {
    let a = mkpeer().await;
    let b = mkpeer().await;

    let ticket = call(&a, "create_invite", json!({}))
        .await
        .expect("create_invite")["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    // A's project already has this track when B joins — it arrives in
    // the initial sync, which must not flash as a "recent edit".
    let existing = call(&a, "add_track", json!({"kind": "instrument"}))
        .await
        .expect("A's pre-join track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(&b, "join", json!({"ticket": ticket}))
        .await
        .expect("B joins");

    let deadline = Instant::now() + DEADLINE;
    wait_until(&a, deadline, "A sees B connected", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["connected"] == json!(true))
    })
    .await;

    // The initial sync has landed on B — A's pre-join track is in the
    // materialized project — yet recent_edits stayed empty: the
    // host's whole history is not a "recent edit".
    let want = existing.clone();
    wait_until(&b, deadline, "B has A's pre-join track", |d| {
        let t = want.clone();
        async move {
            call(&d, "get_context", json!({"full": true}))
                .await
                .expect("get_context")
                .to_string()
                .contains(&t)
        }
    })
    .await;
    let v = call(&b, "list_peers", json!({})).await.expect("list_peers");
    assert_eq!(
        v["recent_edits"],
        json!([]),
        "the join's initial sync never lands in recent_edits"
    );

    // A's next edit lands as exactly one row — attributed to A's node
    // through the doc_peer join key (decimal string).
    call(
        &a,
        "set_track_volume",
        json!({"track": existing, "volume_db": -3}),
    )
    .await
    .expect("A's post-join edit");
    let want = existing.clone();
    wait_until(&b, deadline, "B's recent_edits is exactly A's edit", |d| {
        let t = want.clone();
        async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            let rows = v["recent_edits"].as_array().unwrap();
            rows.len() == 1
                && rows[0]["agent"] == json!(true)
                && rows[0]["entities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| x.as_str() == Some(t.as_str()))
        }
    })
    .await;
    let v = call(&b, "list_peers", json!({})).await.expect("list_peers");
    let a_row = v["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["connected"] == json!(true))
        .expect("A's peer row on B");
    let a_doc_peer = a_row["doc_peer"].as_str().expect("A's doc_peer string");
    let edit = &v["recent_edits"][0];
    assert_eq!(edit["doc_peer"], json!(a_doc_peer));
    assert_eq!(edit["peer"], a_row["peer"]);

    // B edits: a track, a pattern + notes, a volume tweak — mkpeer's
    // OriginKind::Agent makes these `agent:` commits.
    let track = call(&b, "add_track", json!({"kind": "instrument"}))
        .await
        .expect("add_track")["track_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pat = call(&b, "create_pattern", json!({"track": track}))
        .await
        .expect("create_pattern");
    let pattern = pat["pattern_id"].as_str().unwrap().to_owned();
    let note = call(
        &b,
        "add_notes",
        json!({"pattern": pattern, "notes": [{"key": 36, "start": 0, "len": 240}]}),
    )
    .await
    .expect("add_notes")["note_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &b,
        "set_track_volume",
        json!({"track": track, "volume_db": -6}),
    )
    .await
    .expect("set_track_volume");

    // The edits may land in several bursts (each import window is one
    // ring entry) — union the entities across B's agent rows.
    let (want_track, want_pattern, want_note) = (track.clone(), pattern.clone(), note.clone());
    wait_until(&a, deadline, "recent_edits names B's entities", |d| {
        let (t, p, n) = (want_track.clone(), want_pattern.clone(), want_note.clone());
        async move {
            let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
            let Some(rows) = v["recent_edits"].as_array() else {
                return false;
            };
            let b_rows = rows
                .iter()
                .filter(|e| e["agent"] == json!(true))
                .collect::<Vec<_>>();
            !b_rows.is_empty()
                && [t.as_str(), p.as_str(), n.as_str()].iter().all(|id| {
                    b_rows.iter().any(|e| {
                        e["entities"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|x| x.as_str() == Some(id))
                    })
                })
        }
    })
    .await;

    let v = call(&a, "list_peers", json!({})).await.expect("list_peers");
    let edits = v["recent_edits"].as_array().unwrap();
    assert!(edits.len() <= 32, "the ring is bounded: {}", edits.len());
    let seqs: Vec<u64> = edits
        .iter()
        .map(|e| e["seq"].as_u64().expect("seq is u64"))
        .collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "seq is monotonic, oldest first: {seqs:?}"
    );
    // B's peer row carries its doc peer; the matching edit row
    // resolves the node id through it.
    let b_row = v["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["connected"] == json!(true))
        .expect("B's peer row");
    let b_doc_peer = b_row["doc_peer"]
        .as_str()
        .expect("B's row carries doc_peer as a decimal string");
    let b_node = b_row["peer"].as_str().unwrap().to_owned();
    // B's doc also carries its `user:` "New project" init commit — pick
    // the agent row the edits landed in.
    let b_edit = edits
        .iter()
        .find(|e| e["doc_peer"].as_str() == Some(b_doc_peer) && e["agent"] == json!(true))
        .expect("an agent edit row for B's doc peer");
    assert_eq!(b_edit["peer"], json!(b_node));

    // A's own edits are never listed — every row stays B's.
    call(&a, "add_track", json!({"kind": "instrument"}))
        .await
        .expect("A's own track");
    let v = call(&a, "list_peers", json!({})).await.expect("list_peers");
    let edits = v["recent_edits"].as_array().unwrap();
    assert!(
        edits
            .iter()
            .all(|e| e["doc_peer"].as_str() == Some(b_doc_peer)),
        "own edits are never listed: {edits:?}"
    );

    // seq grows: another B edit lands a new row past the last seq.
    let last_seq = seqs.last().copied().unwrap_or(0);
    call(
        &b,
        "set_track_volume",
        json!({"track": track, "volume_db": -12}),
    )
    .await
    .expect("second volume tweak");
    wait_until(&a, deadline, "a new recent_edits row", |d| async move {
        let v = call(&d, "list_peers", json!({})).await.expect("list_peers");
        v["recent_edits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["seq"].as_u64().unwrap() > last_seq)
    })
    .await;
}
