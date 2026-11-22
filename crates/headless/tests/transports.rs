//! End-to-end tests against the real `rdaw-headless` binary (spawned via
//! `CARGO_BIN_EXE_rdaw-headless`) over its two transports:
//!
//! - `--mcp-stdio`: raw newline-delimited JSON-RPC — `tools/list` must equal
//!   `ui/src/gen/tools.json`, and `set_tempo` must show up in `get_context`
//!   (docs/milestones.md M0: "MCP stdio smoke test").
//! - `--ws`: request/reply plus the `project_changed` push to every client.
//! - `--project <dir>`: opens `project.loro` or targets it on first save.
//!
//! Every wait is wrapped in a timeout so a hang fails instead of blocking.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

const TIMEOUT: Duration = Duration::from_secs(30);

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rdaw-headless"));
    // The spawned server's startup opens the app-data taste dir —
    // point it at a fresh tempdir so tests never write into the real
    // user taste dir. `keep` leaves it in /tmp like media scratch.
    let taste = TempDir::new().expect("taste tempdir").keep();
    cmd.env("RDAW_TASTE_DIR", taste);
    cmd
}

fn tools_json_len() -> usize {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/gen/tools.json");
    let json: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("tools.json exists — run scripts/gen-schema.sh"),
    )
    .expect("tools.json is valid JSON");
    json["tools"].as_array().expect("tools array").len()
}

/// Kills the spawned binary on drop, including on panic — no orphans.
struct ChildGuard(Child);

impl ChildGuard {
    fn spawn(cmd: &mut Command) -> Self {
        let child = cmd.kill_on_drop(true).spawn().expect("spawn rdaw-headless");
        Self(child)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.start_kill();
    }
}

// ---------------------------------------------------------------------
// MCP stdio
// ---------------------------------------------------------------------

/// A raw JSON-RPC peer on the child's stdin/stdout.
struct Mcp {
    stdin: ChildStdin,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

impl Mcp {
    /// Spawn `--mcp-stdio` (optionally with `--project`), run the
    /// `initialize` handshake + `notifications/initialized`, and return the
    /// child guard + ready client.
    async fn connect(project_dir: Option<&Path>) -> (ChildGuard, Mcp) {
        let mut cmd = bin();
        cmd.arg("--mcp-stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(dir) = project_dir {
            cmd.arg("--project").arg(dir);
        }
        let mut guard = ChildGuard::spawn(&mut cmd);
        let stdin = guard.0.stdin.take().expect("stdin piped");
        let lines = BufReader::new(guard.0.stdout.take().expect("stdout piped")).lines();
        let mut mcp = Mcp {
            stdin,
            lines,
            next_id: 0,
        };

        let init = mcp
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "smoke-test", "version": "0.0.0"},
                }),
            )
            .await;
        assert_eq!(
            init["result"]["serverInfo"]["name"],
            json!("rdaw"),
            "server introduces itself as rdaw: {init}"
        );
        mcp.send(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        }))
        .await;
        (guard, mcp)
    }

    async fn send(&mut self, msg: Value) {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .expect("write to child stdin");
        self.stdin.flush().await.expect("flush child stdin");
    }

    /// Send a request, read the next stdout line, return the full
    /// JSON-RPC response object (asserting it answers our id).
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let line = timeout(TIMEOUT, self.lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("'{method}' response timed out"))
            .expect("reading child stdout")
            .unwrap_or_else(|| panic!("server closed stdout during '{method}'"));
        let msg: Value =
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("response is JSON: {e}: {line}"));
        assert_eq!(
            msg["id"],
            json!(id),
            "response id must match the request: {msg}"
        );
        msg
    }

    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
            .await
    }
}

/// The `content[0].text` of a `tools/call` result, parsed as JSON.
fn call_text_json(result: &Value) -> Value {
    let text = result["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("tool result has text content: {result}"));
    serde_json::from_str(text).unwrap_or_else(|e| panic!("tool text is JSON: {e}: {text}"))
}

fn is_tool_error(result: &Value) -> bool {
    result["result"]["isError"].as_bool().unwrap_or(false)
}

/// M0: "MCP stdio smoke test: list tools, `set_tempo`, then `get_context`
/// reflects it."
#[tokio::test]
async fn mcp_stdio_smoke() {
    timeout(TIMEOUT * 3, async {
        let (_guard, mut mcp) = Mcp::connect(None).await;

        // tools/list = every tools.json entry.
        let list = mcp.request("tools/list", json!({})).await;
        let tools = list["result"]["tools"]
            .as_array()
            .expect("tools/list returns a tools array");
        assert_eq!(
            tools.len(),
            tools_json_len(),
            "tools/list must expose exactly the tools.json surface"
        );
        for name in ["set_tempo", "get_context"] {
            assert!(
                tools.iter().any(|t| t["name"] == json!(name)),
                "tools/list contains {name}"
            );
        }

        // tools/call set_tempo {bpm:120}.
        let set = mcp.call("set_tempo", json!({"bpm": 120})).await;
        assert!(!is_tool_error(&set), "set_tempo ok: {set}");
        let value = call_text_json(&set);
        assert_eq!(value["tempo_bpm"].as_f64(), Some(120.0), "{value}");

        // tools/call get_context reflects it.
        let ctx = mcp.call("get_context", json!({})).await;
        assert!(!is_tool_error(&ctx), "get_context ok: {ctx}");
        let value = call_text_json(&ctx);
        assert_eq!(
            value["project"]["tempo_bpm"].as_f64(),
            Some(120.0),
            "get_context reflects the set tempo: {value}"
        );

        // Out of range → isError result naming the valid range.
        let bad = mcp.call("set_tempo", json!({"bpm": 999})).await;
        assert!(
            is_tool_error(&bad),
            "bpm=999 is a tool error, not a protocol error: {bad}"
        );
        assert!(
            bad["result"]["error"].is_null(),
            "CoreError is not a JSON-RPC error: {bad}"
        );
        let text = bad["result"]["content"][0]["text"]
            .as_str()
            .expect("error result has text");
        assert!(
            text.contains("40") && text.contains("300"),
            "error names the valid range: {text}"
        );
    })
    .await
    .expect("mcp_stdio_smoke timed out");
}

/// `--project <dir>`: an empty dir means "new project that saves here" —
/// nothing is created until `save_project`; a second run opens it.
#[tokio::test]
async fn project_flag_opens_or_targets_dir() {
    timeout(TIMEOUT * 4, async {
        let dir = TempDir::new().expect("temp dir");
        let project_file = dir.path().join("project.loro");

        {
            let (_guard, mut mcp) = Mcp::connect(Some(dir.path())).await;
            assert!(
                !project_file.exists(),
                "--project must not create project.loro before save"
            );
            let set = mcp.call("set_tempo", json!({"bpm": 150})).await;
            assert!(!is_tool_error(&set), "set_tempo ok: {set}");

            // save_project {} (no path) writes into the --project dir.
            let save = mcp.call("save_project", json!({})).await;
            assert!(!is_tool_error(&save), "save_project ok: {save}");
            assert!(
                project_file.exists(),
                "save_project wrote {}",
                project_file.display()
            );
        } // first server exits with the guard

        {
            let (_guard, mut mcp) = Mcp::connect(Some(dir.path())).await;
            let ctx = mcp.call("get_context", json!({})).await;
            let value = call_text_json(&ctx);
            assert_eq!(
                value["project"]["tempo_bpm"].as_f64(),
                Some(150.0),
                "second run opened the saved project: {value}"
            );
            assert_eq!(
                value["project_path"].as_str(),
                Some(dir.path().to_string_lossy().as_ref()),
                "project_path points at --project dir: {value}"
            );
        }
    })
    .await
    .expect("project_flag_opens_or_targets_dir timed out");
}

// ---------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn ws_send(ws: &mut Ws, msg: Value) {
    ws.send(Message::text(msg.to_string()))
        .await
        .expect("ws send");
}

/// The next text frame, parsed (skips pings).
async fn ws_next(ws: &mut Ws) -> Value {
    loop {
        let msg = timeout(TIMEOUT, ws.next())
            .await
            .expect("ws read timed out")
            .expect("ws stream open")
            .expect("ws frame ok");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("server frame is JSON: {e}: {text}"));
        }
    }
}

/// Read until the reply carrying `id` (skipping `project_changed` pushes).
async fn ws_reply(ws: &mut Ws, id: u64) -> Value {
    loop {
        let msg = ws_next(ws).await;
        if msg["id"] == json!(id) {
            return msg;
        }
        assert_eq!(
            msg["event"],
            json!("project_changed"),
            "unexpected frame while waiting for id {id}: {msg}"
        );
    }
}

#[tokio::test]
async fn ws_round_trip() {
    timeout(TIMEOUT * 3, async {
        let mut cmd = bin();
        cmd.args(["--ws", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut guard = ChildGuard::spawn(&mut cmd);
        let mut lines = BufReader::new(guard.0.stdout.take().expect("stdout piped")).lines();
        let line = timeout(TIMEOUT, lines.next_line())
            .await
            .expect("listening line timed out")
            .expect("stdout readable")
            .expect("server prints a listening line");
        let addr = line
            .strip_prefix("listening ws://")
            .unwrap_or_else(|| panic!("expected 'listening ws://<addr>', got: {line}"));
        let url = format!("ws://{addr}");

        let (mut a, _) = connect_async(url.as_str())
            .await
            .expect("client A connects");
        let (mut b, _) = connect_async(url.as_str())
            .await
            .expect("client B connects");

        // Setup: set tempo 100 first so the later undo restores 100 (the
        // default project tempo is 90 — a same-value set is a no-op and
        // pushes no event).
        ws_send(
            &mut a,
            json!({"id": 0, "cmd": "set_tempo", "args": {"bpm": 100}}),
        )
        .await;
        let r = ws_reply(&mut a, 0).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        let ev = timeout(TIMEOUT, ws_next(&mut b))
            .await
            .expect("B gets the setup event");
        assert_eq!(ev, json!({"event": "project_changed"}));

        // A: set_tempo 120 → ok + changed.
        ws_send(
            &mut a,
            json!({"id": 1, "cmd": "set_tempo", "args": {"bpm": 120}}),
        )
        .await;
        let r = ws_reply(&mut a, 1).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        assert_eq!(r["changed"], json!(true), "{r}");
        assert_eq!(r["value"]["tempo_bpm"].as_f64(), Some(120.0), "{r}");

        // B receives the push event.
        let ev = timeout(TIMEOUT, ws_next(&mut b))
            .await
            .expect("B gets the change event");
        assert_eq!(ev, json!({"event": "project_changed"}));

        // B: get_context shows 120.
        ws_send(&mut b, json!({"id": 2, "query": "get_context", "args": {}})).await;
        let r = ws_reply(&mut b, 2).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        assert_eq!(r["changed"], json!(false), "queries never change: {r}");
        assert_eq!(
            r["value"]["project"]["tempo_bpm"].as_f64(),
            Some(120.0),
            "{r}"
        );

        // A: undo → back to the previous tempo, 100.
        ws_send(&mut a, json!({"id": 3, "cmd": "undo", "args": {}})).await;
        let r = ws_reply(&mut a, 3).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        ws_send(&mut a, json!({"id": 4, "query": "get_context", "args": {}})).await;
        let r = ws_reply(&mut a, 4).await;
        assert_eq!(
            r["value"]["project"]["tempo_bpm"].as_f64(),
            Some(100.0),
            "undo restored the previous tempo: {r}"
        );
        // B saw that change too.
        let ev = timeout(TIMEOUT, ws_next(&mut b))
            .await
            .expect("B gets the undo event");
        assert_eq!(ev, json!({"event": "project_changed"}));

        // A garbage frame → error reply, connection still alive.
        a.send(Message::text("this is not json"))
            .await
            .expect("send garbage");
        let r = ws_next(&mut a).await;
        assert_eq!(r["id"], Value::Null, "{r}");
        assert_eq!(r["ok"], json!(false), "{r}");
        assert!(
            r["error"]["code"].as_str().is_some(),
            "error reply has a code: {r}"
        );
        ws_send(&mut a, json!({"id": 5, "query": "get_context", "args": {}})).await;
        let r = ws_reply(&mut a, 5).await;
        assert_eq!(
            r["ok"],
            json!(true),
            "connection still works after a bad frame: {r}"
        );
    })
    .await
    .expect("ws_round_trip timed out");
}

/// Spawns `--ws` on a free port and returns the child guard + one
/// connected client.
async fn ws_connect() -> (ChildGuard, Ws) {
    let mut cmd = bin();
    cmd.args(["--ws", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut guard = ChildGuard::spawn(&mut cmd);
    let mut lines = BufReader::new(guard.0.stdout.take().expect("stdout piped")).lines();
    let line = timeout(TIMEOUT, lines.next_line())
        .await
        .expect("listening line timed out")
        .expect("stdout readable")
        .expect("server prints a listening line");
    let addr = line
        .strip_prefix("listening ws://")
        .unwrap_or_else(|| panic!("expected 'listening ws://<addr>', got: {line}"));
    let url = format!("ws://{addr}");
    let (ws, _) = connect_async(url.as_str()).await.expect("client connects");
    (guard, ws)
}

/// M3-4: a request's optional top-level `"origin"` tags that call's
/// commits — `"agent"` produces `agent:<peer>` history entries, absent
/// keeps the transport default `user:<peer>`, and any other value is a
/// `bad_request` naming the two valid ones.
#[tokio::test]
async fn ws_origin_override_tags_commits() {
    timeout(TIMEOUT * 3, async {
        let (_guard, mut ws) = ws_connect().await;

        // "origin":"agent" → newest history entry is agent-authored.
        ws_send(
            &mut ws,
            json!({"id": 1, "cmd": "set_tempo", "args": {"bpm": 111}, "origin": "agent"}),
        )
        .await;
        let r = ws_reply(&mut ws, 1).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        // Drain the project_changed push.
        let ev = ws_next(&mut ws).await;
        assert_eq!(ev, json!({"event": "project_changed"}));

        ws_send(&mut ws, json!({"id": 2, "cmd": "list_history", "args": {}})).await;
        let r = ws_reply(&mut ws, 2).await;
        let origin = r["value"]["entries"][0]["origin"]
            .as_str()
            .unwrap_or_else(|| panic!("newest entry has an origin: {r}"));
        assert!(origin.starts_with("agent:"), "origin: {origin}");

        // No "origin" → the WS transport default is the user.
        ws_send(
            &mut ws,
            json!({"id": 3, "cmd": "set_tempo", "args": {"bpm": 122}}),
        )
        .await;
        let r = ws_reply(&mut ws, 3).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        let ev = ws_next(&mut ws).await;
        assert_eq!(ev, json!({"event": "project_changed"}));

        ws_send(&mut ws, json!({"id": 4, "cmd": "list_history", "args": {}})).await;
        let r = ws_reply(&mut ws, 4).await;
        let origin = r["value"]["entries"][0]["origin"]
            .as_str()
            .unwrap_or_else(|| panic!("newest entry has an origin: {r}"));
        assert!(origin.starts_with("user:"), "origin: {origin}");

        // "origin":"robot" → bad_request listing the two valid values.
        ws_send(
            &mut ws,
            json!({"id": 5, "cmd": "set_tempo", "args": {"bpm": 133}, "origin": "robot"}),
        )
        .await;
        let r = ws_reply(&mut ws, 5).await;
        assert_eq!(r["ok"], json!(false), "{r}");
        assert_eq!(r["error"]["code"], json!("bad_request"), "{r}");
        let msg = r["error"]["message"].as_str().expect("error message");
        assert!(
            msg.contains("\"user\"") && msg.contains("\"agent\""),
            "{msg}"
        );
        // The rejected frame wrote nothing.
        ws_send(
            &mut ws,
            json!({"id": 6, "query": "get_context", "args": {}}),
        )
        .await;
        let r = ws_reply(&mut ws, 6).await;
        assert_eq!(
            r["value"]["project"]["tempo_bpm"].as_f64(),
            Some(122.0),
            "{r}"
        );
    })
    .await
    .expect("ws_origin_override_tags_commits timed out");
}

/// M3 done-when, end to end over the wire the in-UI agent uses:
/// `begin_tx` + 5 tool calls + `end_tx` (all `"origin":"agent"`) = one
/// undo step restoring the pre-turn project.
#[tokio::test]
async fn ws_agent_turn_is_one_undo_step() {
    timeout(TIMEOUT * 3, async {
        let (_guard, mut ws) = ws_connect().await;

        // The default project's pattern id.
        ws_send(&mut ws, json!({"id": 0, "query": "get_context", "args": {}})).await;
        let r = ws_reply(&mut ws, 0).await;
        let pattern = r["value"]["project"]["patterns"]
            .as_object()
            .and_then(|p| p.keys().next().cloned())
            .expect("default project has a pattern");
        let notes_before = r["value"]["project"]["patterns"][&pattern]["notes"]
            .as_array()
            .expect("notes array")
            .len();

        // One agent turn: tx framing + 5 tool calls, all tagged agent.
        let mut id = 1_u64;
        ws_send(
            &mut ws,
            json!({"id": id, "cmd": "begin_tx", "args": {"label": "Agent: beat"}, "origin": "agent"}),
        )
        .await;
        assert_eq!(ws_reply(&mut ws, id).await["ok"], json!(true));
        for step in [0_u64, 1, 2, 3, 4] {
            id += 1;
            ws_send(
                &mut ws,
                json!({"id": id, "cmd": "toggle_step", "args": {"pattern": pattern, "key": 36, "step": step}, "origin": "agent"}),
            )
            .await;
            assert_eq!(ws_reply(&mut ws, id).await["ok"], json!(true));
            // Drain the project_changed push each changed:true sends.
            let ev = ws_next(&mut ws).await;
            assert_eq!(ev, json!({"event": "project_changed"}));
        }
        id += 1;
        ws_send(
            &mut ws,
            json!({"id": id, "cmd": "end_tx", "args": {}, "origin": "agent"}),
        )
        .await;
        assert_eq!(ws_reply(&mut ws, id).await["ok"], json!(true));

        // The turn wrote 5 agent-authored history entries.
        id += 1;
        ws_send(&mut ws, json!({"id": id, "cmd": "list_history", "args": {}})).await;
        let r = ws_reply(&mut ws, id).await;
        for e in r["value"]["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .take(5)
        {
            let origin = e["origin"].as_str().expect("origin");
            assert!(origin.starts_with("agent:"), "origin: {origin}");
        }

        // One undo reverts the whole turn.
        id += 1;
        ws_send(&mut ws, json!({"id": id, "cmd": "undo", "args": {}})).await;
        let r = ws_reply(&mut ws, id).await;
        assert_eq!(r["value"]["undone"], json!(true), "{r}");
        let ev = ws_next(&mut ws).await;
        assert_eq!(ev, json!({"event": "project_changed"}));

        id += 1;
        ws_send(&mut ws, json!({"id": id, "query": "get_context", "args": {}})).await;
        let r = ws_reply(&mut ws, id).await;
        assert_eq!(
            r["value"]["project"]["patterns"][&pattern]["notes"]
                .as_array()
                .expect("notes array")
                .len(),
            notes_before,
            "one undo restored the pre-turn project: {r}"
        );
        assert_eq!(r["value"]["can_undo"], json!(false), "{r}");
    })
    .await
    .expect("ws_agent_turn_is_one_undo_step timed out");
}

/// M1-6b: `--ws` runs a live engine (NullOutput, 48 kHz/256): `play`
/// really advances the playhead `get_transport` reports, and `stop`
/// freezes it.
#[tokio::test]
async fn ws_play_moves_playhead() {
    timeout(TIMEOUT * 3, async {
        let mut cmd = bin();
        cmd.args(["--ws", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut guard = ChildGuard::spawn(&mut cmd);
        let mut lines = BufReader::new(guard.0.stdout.take().expect("stdout piped")).lines();
        let line = timeout(TIMEOUT, lines.next_line())
            .await
            .expect("listening line timed out")
            .expect("stdout readable")
            .expect("server prints a listening line");
        let addr = line
            .strip_prefix("listening ws://")
            .unwrap_or_else(|| panic!("expected 'listening ws://<addr>', got: {line}"));
        let url = format!("ws://{addr}");
        let (mut ws, _) = connect_async(url.as_str()).await.expect("client connects");

        // play → the engine starts; NullOutput paces it by wall clock.
        ws_send(&mut ws, json!({"id": 1, "cmd": "play", "args": {}})).await;
        let r = ws_reply(&mut ws, 1).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        tokio::time::sleep(Duration::from_millis(300)).await;

        ws_send(
            &mut ws,
            json!({"id": 2, "query": "get_transport", "args": {}}),
        )
        .await;
        let r = ws_reply(&mut ws, 2).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        assert_eq!(r["value"]["playing"], json!(true), "{r}");
        assert!(
            r["value"]["playhead_ticks"].as_u64().unwrap() > 0,
            "playhead advances while playing: {r}"
        );

        // stop → playing:false; give the render thread a few blocks to
        // drain the stop control, then the playhead must not move.
        ws_send(&mut ws, json!({"id": 3, "cmd": "stop", "args": {}})).await;
        let r = ws_reply(&mut ws, 3).await;
        assert_eq!(r["ok"], json!(true), "{r}");
        tokio::time::sleep(Duration::from_millis(100)).await;

        ws_send(
            &mut ws,
            json!({"id": 4, "query": "get_transport", "args": {}}),
        )
        .await;
        let r = ws_reply(&mut ws, 4).await;
        assert_eq!(r["value"]["playing"], json!(false), "{r}");
        let p1 = r["value"]["playhead_ticks"].as_u64().unwrap();

        tokio::time::sleep(Duration::from_millis(200)).await;
        ws_send(
            &mut ws,
            json!({"id": 5, "query": "get_transport", "args": {}}),
        )
        .await;
        let r = ws_reply(&mut ws, 5).await;
        let p2 = r["value"]["playhead_ticks"].as_u64().unwrap();
        assert_eq!(p1, p2, "playhead frozen after stop: {p1} vs {p2}");
    })
    .await
    .expect("ws_play_moves_playhead timed out");
}
