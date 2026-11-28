//! `set_mcp_server`'s streamable-HTTP MCP server (docs §10), over real
//! loopback sockets:
//!
//! - off by default: `get_mcp_server` reports nulls and a bare
//!   dispatcher answers `set_mcp_server` `unavailable`, never a panic;
//! - the bearer token gates every request: missing or wrong → 401, a
//!   foreign `Origin` → 403;
//! - `tools/list` serves exactly `ui/src/gen/tools.json`'s names and
//!   `tools/call get_context` returns the project;
//! - `set_mcp_server {enabled:false}` closes the listener.
//!
//! HTTP is hand-rolled on `TcpStream` (`Connection: close`, read to
//! EOF) — no client dependency; every wait has a timeout so a hang
//! fails instead of blocking.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout, Instant};

const TIMEOUT: Duration = Duration::from_secs(15);

/// A dispatcher wrapped like the transports hold it — `attach_net`
/// installs the MCP backend + runtime exactly as `--mcp-stdio`/`--ws`
/// do at startup.
async fn shared_dispatcher() -> Arc<Mutex<Dispatcher>> {
    let shared = Arc::new(Mutex::new(Dispatcher::new(
        Core::new(),
        None,
        OriginKind::Agent,
    )));
    shared.lock().await.attach_net(&shared);
    shared
}

/// `set_mcp_server {enabled:true, port:0}` → `(url, token)`.
async fn enable(d: &Arc<Mutex<Dispatcher>>) -> (String, String) {
    let ok = d
        .lock()
        .await
        .call("set_mcp_server", json!({"enabled": true, "port": 0}))
        .expect("set_mcp_server enable");
    let url = ok.value["url"].as_str().expect("url").to_owned();
    let token = ok.value["token"].as_str().expect("token").to_owned();
    (url, token)
}

/// `http://127.0.0.1:<port>/mcp` → the port.
fn url_port(url: &str) -> u16 {
    url.strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/mcp"))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("unexpected mcp url {url}"))
}

/// Headers every MCP POST needs (the service 406s without both
/// accepts, 415s without JSON content-type) plus the bearer token
/// when the caller has one.
fn mcp_headers(token: Option<&str>) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("Accept", "application/json, text/event-stream".to_owned()),
        ("Content-Type", "application/json".to_owned()),
    ];
    if let Some(token) = token {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    headers
}

fn initialize_body() -> Vec<u8> {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "mcp_http_test", "version": "0"},
        },
    })
    .to_string()
    .into_bytes()
}

fn rpc_body(id: u64, method: &str, params: Value) -> Vec<u8> {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        .to_string()
        .into_bytes()
}

struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

/// POST `body` to `127.0.0.1:port/path` and read the reply to EOF
/// (`Connection: close`). Body decoding handles both content-length
/// and chunked — hyper picks per response.
async fn http_post(port: u16, path: &str, headers: &[(&str, String)], body: &[u8]) -> HttpResponse {
    timeout(TIMEOUT, async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("connect to the MCP server");
        let mut request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(name);
            request.push_str(": ");
            request.push_str(value);
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut raw = Vec::new();
        // macOS resets the socket when the server rejects (401) before reading the body,
        // after the response is already received; keep what arrived.
        if let Err(e) = stream.read_to_end(&mut raw).await {
            assert!(
                e.kind() == std::io::ErrorKind::ConnectionReset && !raw.is_empty(),
                "read response: {e:?}"
            );
        }
        parse_response(&raw)
    })
    .await
    .expect("http request timed out")
}

fn parse_response(raw: &[u8]) -> HttpResponse {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("response has a header/body split");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("status line parses");
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let body = &raw[split + 4..];
    let chunked = headers
        .iter()
        .any(|(n, v)| n == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        dechunk(body)
    } else if let Some((_, len)) = headers.iter().find(|(n, _)| n == "content-length") {
        let len: usize = len.parse().expect("content-length parses");
        body[..len.min(body.len())].to_vec()
    } else {
        body.to_vec()
    };
    HttpResponse { status, body }
}

/// HTTP chunked transfer decoding for the responses hyper frames
/// that way.
fn dechunk(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let crlf = raw
            .windows(2)
            .position(|w| w == b"\r\n")
            .expect("chunk size line");
        let size_str = std::str::from_utf8(&raw[..crlf]).expect("chunk size utf8");
        let size = usize::from_str_radix(size_str.split(';').next().unwrap_or_default().trim(), 16)
            .expect("chunk size hex");
        raw = &raw[crlf + 2..];
        if size == 0 {
            return out;
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

/// The generated tool surface — the same `tools.json` `tools/list`
/// must mirror.
fn tools_json_names() -> BTreeSet<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/gen/tools.json");
    let json: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("tools.json exists — run scripts/gen-schema.sh"),
    )
    .expect("tools.json is valid JSON");
    json["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name").to_owned())
        .collect()
}

#[tokio::test]
async fn mcp_http_is_off_by_default() {
    // A bare dispatcher — no transport ever attached a handle — still
    // answers both tools cleanly.
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let ok = d.call("get_mcp_server", json!({})).expect("get_mcp_server");
    assert_eq!(
        ok.value,
        json!({"enabled": false, "url": null, "token": null})
    );
    // Enabling needs a host dispatch handle; without one the answer is
    // a fixable error, not a panic or a half-bound listener.
    let err = d
        .call("set_mcp_server", json!({"enabled": true, "port": 0}))
        .expect_err("set_mcp_server without a backend fails");
    assert_eq!(err.code, "unavailable");
    // Disabling while off is a quiet no-op.
    let ok = d
        .call("set_mcp_server", json!({"enabled": false}))
        .expect("set_mcp_server disable");
    assert_eq!(ok.value["enabled"], json!(false));
}

#[tokio::test]
async fn mcp_http_requires_bearer_token() {
    let d = shared_dispatcher().await;
    let (url, token) = enable(&d).await;
    let port = url_port(&url);
    let init = initialize_body();

    // No token → 401 with the Settings hint.
    let res = http_post(port, "/mcp", &mcp_headers(None), &init).await;
    assert_eq!(res.status, 401);
    let body: Value = serde_json::from_slice(&res.body).expect("401 body is json");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("bearer"),
        "401 body names the fix: {body}"
    );

    // A wrong token is the same 401 (constant-time compare — no
    // oracle).
    let wrong = "0".repeat(64);
    let res = http_post(port, "/mcp", &mcp_headers(Some(&wrong)), &init).await;
    assert_eq!(res.status, 401);

    // A foreign Origin is 403 even with the right token — the
    // DNS-rebinding guard runs before auth.
    let mut headers = mcp_headers(Some(&token));
    headers.push(("Origin", "http://evil.example".to_owned()));
    let res = http_post(port, "/mcp", &headers, &init).await;
    assert_eq!(res.status, 403);

    // Sanity: the minted token opens the door.
    let res = http_post(port, "/mcp", &mcp_headers(Some(&token)), &init).await;
    assert_eq!(res.status, 200, "initialize with the real token");
}

#[tokio::test]
async fn mcp_http_tools_list_matches_tools_json() {
    let d = shared_dispatcher().await;
    let (url, token) = enable(&d).await;
    let port = url_port(&url);
    let headers = mcp_headers(Some(&token));

    // Enabling again is idempotent: same url, same token — the token
    // does not rotate under a running server.
    let (url2, token2) = enable(&d).await;
    assert_eq!(
        (url.as_str(), token.as_str()),
        (url2.as_str(), token2.as_str())
    );

    let res = http_post(port, "/mcp", &headers, &initialize_body()).await;
    assert_eq!(res.status, 200, "initialize");
    let init: Value = serde_json::from_slice(&res.body).expect("initialize json");
    assert!(
        init["result"]["protocolVersion"].is_string(),
        "initialize result: {init}"
    );

    let res = http_post(
        port,
        "/mcp",
        &headers,
        &rpc_body(2, "tools/list", json!({})),
    )
    .await;
    assert_eq!(res.status, 200, "tools/list");
    let listed: Value = serde_json::from_slice(&res.body).expect("tools/list json");
    let served: BTreeSet<String> = listed["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name").to_owned())
        .collect();
    assert_eq!(served, tools_json_names(), "served tools == tools.json");

    // tools/call get_context → the project snapshot, not an isError.
    let res = http_post(
        port,
        "/mcp",
        &headers,
        &rpc_body(
            3,
            "tools/call",
            json!({"name": "get_context", "arguments": {}}),
        ),
    )
    .await;
    assert_eq!(res.status, 200, "tools/call get_context");
    let call: Value = serde_json::from_slice(&res.body).expect("tools/call json");
    assert_ne!(call["result"]["isError"], json!(true), "{call}");
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let ctx: Value = serde_json::from_str(text).expect("get_context returns json");
    assert!(ctx["project"].is_object(), "get_context project: {ctx}");
}

#[tokio::test]
async fn mcp_http_disable_closes_port() {
    let d = shared_dispatcher().await;
    let (url, _token) = enable(&d).await;
    let port = url_port(&url);
    TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .expect("the listener accepts before disable");

    let ok = d
        .lock()
        .await
        .call("set_mcp_server", json!({"enabled": false}))
        .expect("set_mcp_server disable");
    assert_eq!(
        ok.value,
        json!({"enabled": false, "url": null, "token": null})
    );

    // Dropping the server cancels and aborts the accept task — the
    // listener closes on the next runtime tick, so poll for it.
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .is_ok()
    {
        assert!(
            Instant::now() < deadline,
            "port {port} still accepts after set_mcp_server {{enabled:false}}"
        );
        sleep(Duration::from_millis(25)).await;
    }

    // And get_mcp_server reports it gone.
    let ok = d
        .lock()
        .await
        .call("get_mcp_server", json!({}))
        .expect("get_mcp_server");
    assert_eq!(
        ok.value,
        json!({"enabled": false, "url": null, "token": null})
    );
}

/// The agent panel runs Claude Code / Codex inside its own agent
/// `begin_tx` (ui/src/agent/cli.ts): the CLI's MCP edits must be accepted
/// inside it (same origin) and undo as ONE step with the tx.
#[tokio::test]
async fn mcp_edits_join_the_panels_agent_tx_as_one_undo_step() {
    let shared = Arc::new(Mutex::new(Dispatcher::new(
        Core::new(),
        None,
        OriginKind::User,
    )));
    shared.lock().await.attach_net(&shared);
    let (url, token) = enable(&shared).await;
    let port = url_port(&url);
    let headers = mcp_headers(Some(&token));
    let project = |d: &mut Dispatcher| {
        d.call_tagged("query", "get_context", json!({}))
            .expect("get_context")
            .value["project"]
            .clone()
    };
    let before = project(&mut *shared.lock().await);

    shared
        .lock()
        .await
        .call_tagged_as(
            "cmd",
            "begin_tx",
            json!({"label": "Claude Code: slower"}),
            Some(OriginKind::Agent),
        )
        .expect("panel opens the agent tx");
    assert_eq!(
        http_post(port, "/mcp", &headers, &initialize_body())
            .await
            .status,
        200
    );
    for (id, name, args) in [
        (2, "set_tempo", json!({"bpm": 85})),
        (3, "rename_project", json!({"name": "From the CLI"})),
    ] {
        let res = http_post(
            port,
            "/mcp",
            &headers,
            &rpc_body(id, "tools/call", json!({"name": name, "arguments": args})),
        )
        .await;
        let call: Value = serde_json::from_slice(&res.body).expect("tools/call json");
        assert_ne!(
            call["result"]["isError"],
            json!(true),
            "{name} refused inside the tx: {call}"
        );
    }
    let mut d = shared.lock().await;
    d.call_tagged_as("cmd", "end_tx", json!({}), Some(OriginKind::Agent))
        .expect("end_tx");
    assert_ne!(project(&mut d), before, "the MCP edits landed");
    d.call_tagged("cmd", "undo", json!({})).expect("undo");
    assert_eq!(
        project(&mut d),
        before,
        "one undo reverts the whole CLI reply"
    );
}
