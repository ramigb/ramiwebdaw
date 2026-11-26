//! C-348: the app host path (`rdaw_headless::host`, what src-tauri
//! runs): saved settings load before audio attaches, `set_mcp_server`
//! and `create_invite` work off the shared handle, an MCP-client edit
//! fires `change_events` (what the app turns into `project_changed`),
//! and `forward_changes` survives a lagged receiver.
//!
//! Dirs are injected (`start_host_on` + `Core::set_taste_dir`) — real
//! app-data dirs are never touched.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rdaw_core::{Core, CoreError};
use rdaw_headless::host::{forward_changes, shutdown_bounded, start_host_on, SharedDispatcher};
use rdaw_headless::settings;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::time::timeout;

const TIMEOUT: Duration = Duration::from_secs(15);

/// A host over injected dirs: settings live in `settings`, the taste
/// store in `taste` — nothing lands in real app-data.
async fn host(settings: &TempDir, taste: &TempDir) -> SharedDispatcher {
    let mut core = Core::new();
    core.set_taste_dir(taste.path().join("taste")).unwrap();
    start_host_on(core, settings.path().to_path_buf()).await
}

/// One tool call under the shared lock — `call` resolves cmd vs query
/// by name, like the transports' dispatch paths.
async fn call(d: &SharedDispatcher, name: &str, args: Value) -> Result<Value, CoreError> {
    d.lock().await.call(name, args).map(|ok| ok.value)
}

/// A `settings.json` written before `start_host` is applied through
/// the core's own setters BEFORE `start_audio` — the same order
/// `main.rs --ws` documents, so the engine comes up at the saved rate.
#[tokio::test(flavor = "multi_thread")]
async fn host_loads_saved_settings_before_audio() {
    let dir = TempDir::new().unwrap();
    let taste = TempDir::new().unwrap();
    let folder_dir = TempDir::new().unwrap();
    let folder = folder_dir
        .path()
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    std::fs::write(
        settings::file_path(dir.path()),
        json!({
            "display_name": "Sam",
            "sample_rate": 44100,
            "buffer_size": 512,
            "library_folders": [folder],
        })
        .to_string(),
    )
    .unwrap();

    let d = host(&dir, &taste).await;
    let peers = call(&d, "list_peers", json!({})).await.expect("list_peers");
    assert_eq!(peers["display_name"], json!("Sam"), "{peers:?}");
    let folders = call(&d, "list_library_folders", json!({}))
        .await
        .expect("list_library_folders");
    assert!(
        folders["folders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str() == Some(folder.as_str())),
        "{folders:?}"
    );
    let devices = call(&d, "list_audio_devices", json!({}))
        .await
        .expect("list_audio_devices");
    assert_eq!(devices["sample_rate"], json!(44100), "{devices:?}");
    assert_eq!(devices["buffer_size"], json!(512), "{devices:?}");
    // The settings were applied BEFORE the engine attached — the live
    // engine channel is at the saved rate, not the 48 kHz default a
    // post-audio load would have left behind.
    assert_eq!(d.lock().await.engine_sample_rate(), 44_100);
}

/// `start_host` attached the MCP backend (`attach_net` under the
/// lock): `set_mcp_server {enabled:true}` answers a bound url instead
/// of the `unavailable` a bare `Dispatcher::new` gives.
#[tokio::test(flavor = "multi_thread")]
async fn host_mcp_switch_works() {
    let dir = TempDir::new().unwrap();
    let taste = TempDir::new().unwrap();
    let d = host(&dir, &taste).await;
    let ok = call(&d, "set_mcp_server", json!({"enabled": true, "port": 0}))
        .await
        .expect("set_mcp_server enable");
    let url = ok["url"].as_str().expect("url");
    assert!(
        url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"),
        "{url}"
    );
    assert_eq!(ok["token"].as_str().unwrap().len(), 64, "bearer token");
}

/// `start_host` attached the shared handle: `create_invite` binds the
/// endpoint instead of answering `net_unattached` like a bare
/// `Dispatcher::new` does.
#[cfg(feature = "net")]
#[tokio::test(flavor = "multi_thread")]
async fn host_create_invite_is_attached() {
    let dir = TempDir::new().unwrap();
    let taste = TempDir::new().unwrap();
    let d = host(&dir, &taste).await;
    d.lock().await.set_net_local_only(true);
    let ok = call(&d, "create_invite", json!({}))
        .await
        .expect("create_invite");
    let ticket = ok["ticket"].as_str().expect("ticket string");
    assert!(ticket.starts_with("rdaw1"), "ticket text starts rdaw1");
}

/// An edit that arrives through the MCP HTTP server fires
/// `change_events` — the nudge src-tauri forwards as `project_changed`
/// (previously the backend dropped `changed`, so MCP edits never
/// reached the app or ws clients).
#[tokio::test(flavor = "multi_thread")]
async fn mcp_edit_broadcasts_change() {
    let dir = TempDir::new().unwrap();
    let taste = TempDir::new().unwrap();
    let d = host(&dir, &taste).await;
    let mut rx = d.lock().await.change_events().subscribe();

    let ok = call(&d, "set_mcp_server", json!({"enabled": true, "port": 0}))
        .await
        .expect("set_mcp_server enable");
    let url = ok["url"].as_str().unwrap();
    let token = ok["token"].as_str().unwrap().to_owned();
    let port: u16 = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/mcp"))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("unexpected mcp url {url}"));

    // MCP handshake, then an edit through the wire a real client uses.
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "host_test", "version": "0"},
        },
    })
    .to_string();
    let (status, _body) = mcp_post(port, &token, init.as_bytes()).await;
    assert_eq!(status, 200, "initialize");
    let edit = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "set_tempo", "arguments": {"bpm": 133}},
    })
    .to_string();
    let (status, _body) = mcp_post(port, &token, edit.as_bytes()).await;
    assert_eq!(status, 200, "tools/call set_tempo");

    // The edit fired the broadcast the app forwards as project_changed.
    timeout(TIMEOUT, rx.recv())
        .await
        .expect("change_events fired for the MCP edit")
        .expect("channel open");

    // And it actually landed on the project.
    let ctx = call(&d, "get_context", json!({}))
        .await
        .expect("get_context");
    assert_eq!(ctx["project"]["tempo_bpm"], json!(133.0), "{ctx:?}");
}

/// C-348: `shutdown_bounded` is the app-quit teardown the WSL build
/// can't reach through src-tauri — verify it here. A free lock runs
/// `Dispatcher::shutdown` and reports `true`; a held lock makes the
/// wait give up at the bound and return `false` — a busy dispatcher
/// must never hang the quit.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_bounded_runs_and_bounds() {
    let dir = TempDir::new().unwrap();
    let taste = TempDir::new().unwrap();
    let d = host(&dir, &taste).await;

    // Free lock: shutdown runs and reports done inside the bound.
    let t0 = Instant::now();
    assert!(shutdown_bounded(&d, Duration::from_secs(5)));
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "shutdown on a free dispatcher took {:?}",
        t0.elapsed()
    );

    // Held lock (a dispatch in flight): give up at the bound.
    let _guard = d.lock().await;
    let bound = Duration::from_millis(300);
    let t0 = Instant::now();
    assert!(
        !shutdown_bounded(&d, bound),
        "a busy dispatcher must not report a completed shutdown"
    );
    let elapsed = t0.elapsed();
    assert!(
        elapsed < bound + Duration::from_secs(5),
        "the bounded wait took {elapsed:?}"
    );
}

/// One POST to the MCP endpoint, read to EOF (`Connection: close`) —
/// returns (status, raw body); a hang fails on the timeout instead of
/// blocking. Mirrors tests/mcp_http.rs's minimal client.
async fn mcp_post(port: u16, token: &str, body: &[u8]) -> (u16, Vec<u8>) {
    timeout(TIMEOUT, async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("connect to the MCP server");
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             Accept: application/json, text/event-stream\r\n\
             Content-Type: application/json\r\n\
             Authorization: Bearer {token}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read response");
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("response has a header/body split");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .expect("status line parses");
        (status, raw[split + 4..].to_vec())
    })
    .await
    .expect("mcp request timed out")
}

/// A lagged receiver still fires `on_change` once (state moved — the
/// next re-query sees all of it), the loop keeps going, and `Closed`
/// ends it: src-tauri emits `project_changed` through this exact path.
#[tokio::test(flavor = "multi_thread")]
async fn forward_changes_survives_lag() {
    // Capacity 1 with two sends: the first is evicted → Lagged(1),
    // then the retained message → Ok. Both must call on_change.
    let (tx, rx) = broadcast::channel::<()>(1);
    let _ = tx.send(());
    let _ = tx.send(());
    drop(tx);

    let hits = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&hits);
    timeout(
        TIMEOUT,
        forward_changes(rx, move || {
            n.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .await
    .expect("forward_changes returns when the sender closes");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "Lagged and the retained event each fired on_change once"
    );

    // No lag: every delivered event fires exactly once, then Closed.
    let (tx, rx) = broadcast::channel::<()>(4);
    for _ in 0..3 {
        let _ = tx.send(());
    }
    drop(tx);
    let n = Arc::clone(&hits);
    timeout(
        TIMEOUT,
        forward_changes(rx, move || {
            n.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .await
    .expect("forward_changes returns on Closed");
    assert_eq!(hits.load(Ordering::SeqCst), 5);
}

/// Windows gives the main thread a 1 MB stack, and src-tauri runs
/// `start_host` there through `block_on` (Linux's 8 MB hid this). The
/// whole startup must fit 640 KB in a debug build, leaving headroom
/// for tauri and cpal. It needed ~1 MB once the renderer moved an
/// inline 30 KB `Engine` by value through the output-open path.
#[test]
fn host_startup_fits_a_small_main_stack() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = rt.handle().clone();
    let joined = std::thread::Builder::new()
        .stack_size(640 * 1024)
        .spawn(move || {
            let dir = TempDir::new().unwrap();
            let taste = TempDir::new().unwrap();
            handle.block_on(async {
                let d = host(&dir, &taste).await;
                assert!(shutdown_bounded(&d, TIMEOUT));
            });
        })
        .unwrap()
        .join();
    assert!(joined.is_ok(), "host startup overflowed a 640 KB stack");
}
