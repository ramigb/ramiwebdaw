//! `set_mcp_server`'s server half (docs/architecture.md §10): the shared
//! tool surface as an MCP streamable-HTTP service on `http://127.0.0.1:
//! <port>/mcp` — off by default, guarded by a bearer token.
//!
//! Stack: a std `TcpListener` bound to loopback (bind is sync — the
//! dispatcher lock is held by a sync caller), a hyper HTTP/1.1
//! connection per accept, and rmcp's [`StreamableHttpService`] for the
//! MCP protocol. Before rmcp sees a request a small guard runs:
//!
//! - path must be `/mcp` (404 anything else),
//! - `Host` must name `127.0.0.1` or `localhost` (403 — DNS-rebinding
//!   guard, same check the `Origin` header gets when present),
//! - `Authorization: Bearer <token>` must match the token minted at
//!   `start` — compared in constant time, so a wrong guess answers
//!   401 with a hint pointing at Settings.
//!
//! Tool calls reach the project through the host-supplied
//! [`McpBackend`] closure — never a dispatcher type — so a host that
//! holds its dispatcher differently plugs in without this module
//! changing (every built-in host shares `Arc<tokio::Mutex<Dispatcher>>`
//! through `attach_net`).
//!
//! Stateless by config: `legacy_session_mode` off + `json_response`
//! on — every POST is self-contained (the bearer token authenticates
//! each one anyway) and answers `application/json`, which is what an
//! agent wants from a localhost sidecar. rmcp's own loopback
//! host/origin validation still runs inside the service.

use std::convert::Infallible;
use std::fmt::Write as _;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use bytes::Bytes;
use http::header::{self, HeaderValue};
use http::{Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rdaw_core::CoreError;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

use crate::dispatch::ToolDef;
use crate::mcp::{McpBackend, RdawMcp};

/// The path the MCP endpoint answers — the advertised url's tail.
const MCP_PATH: &str = "/mcp";

/// The 401 body — names the fix the Settings page offers, per the
/// tool-error rule (an agent must be able to fix the call).
const BEARER_HINT: &str = "missing or wrong bearer token — copy it from Settings → MCP server";

/// What a request looks like after the guard: the rmcp service's
/// reply type (`BoxBody` because SSE replies and JSON replies share
/// one body type).
type BoxResponse = Response<BoxBody<Bytes, Infallible>>;

/// The rmcp service type this server runs — `RdawMcp` over no session
/// manager (stateless mode).
type McpService = StreamableHttpService<RdawMcp, NeverSessionManager>;

/// The running server [`Dispatcher`](crate::dispatch::Dispatcher)
/// holds while `set_mcp_server` is on: the bound url + bearer token
/// `get_mcp_server` reports, plus the shutdown handles. Host state
/// only — never in the document, never synced, never exported.
pub(crate) struct McpHttp {
    url: String,
    token: String,
    cancel: CancellationToken,
    accept: JoinHandle<()>,
}

impl McpHttp {
    /// `{"enabled":true,"url","token"}` — the shape `set_mcp_server`
    /// and `get_mcp_server` report.
    pub(crate) fn info(&self) -> Value {
        json!({
            "enabled": true,
            "url": self.url,
            "token": self.token,
        })
    }
}

impl Drop for McpHttp {
    /// `set_mcp_server {enabled:false}` (or the dispatcher dying)
    /// drops this: cancel exits the accept loop — the listener drops,
    /// the port closes — and every live connection graceful-shuts
    /// (an in-flight request still gets its reply). `abort` is the
    /// backstop should a task wedge.
    fn drop(&mut self) {
        self.cancel.cancel();
        self.accept.abort();
    }
}

/// Start the server on 127.0.0.1:`port` (`0` = ephemeral; a busy
/// nonzero port falls back to ephemeral) serving `tools` through
/// `backend`, spawning onto `rt` (the runtime the host attached — the
/// dispatch under the lock may not itself be on a runtime).
///
/// Everything the HTTP request path needs is built up-front (token,
/// service factory) so a failure leaves nothing half-bound.
pub(crate) fn start(
    backend: McpBackend,
    rt: &tokio::runtime::Handle,
    tools: &[ToolDef],
    port: u16,
) -> Result<McpHttp, CoreError> {
    // Bind first, synchronously — a std listener converts to tokio
    // inside the spawned task (from_std needs the runtime's reactor,
    // which this caller may not be running on).
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = std::net::TcpListener::bind(addr)
        .or_else(|_| std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))))
        .map_err(|e| {
            mcp_err(format!(
                "cannot bind the MCP HTTP server on 127.0.0.1:{port}: {e}"
            ))
        })?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| mcp_err(format!("cannot read the MCP server's bound address: {e}")))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| mcp_err(format!("cannot prepare the MCP server's listener: {e}")))?;

    // A fresh 32-byte token per enable — hex so it pastes into a
    // client config; never logged, never in the doc.
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)
        .map_err(|e| mcp_err(format!("cannot mint the MCP bearer token: {e}")))?;
    let mut token = String::with_capacity(64);
    for b in raw {
        let _ = write!(token, "{b:02x}");
    }
    let token: Arc<str> = Arc::from(token);

    let cancel = CancellationToken::new();
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_cancellation_token(cancel.child_token())
        .with_allowed_origins([
            "http://127.0.0.1:*",
            "https://127.0.0.1:*",
            "http://localhost:*",
            "https://localhost:*",
        ]);
    let tools = tools.to_vec();
    let service = StreamableHttpService::new(
        move || Ok::<_, io::Error>(RdawMcp::new(backend.clone(), &tools)),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    let accept = {
        let cancel = cancel.clone();
        let token = token.clone();
        let task = async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                eprintln!("mcp-http: cannot register the listener with the tokio reactor");
                return;
            };
            loop {
                let (stream, _peer) = tokio::select! {
                    _ = cancel.cancelled() => break,
                    accepted = listener.accept() => match accepted {
                        Ok(ok) => ok,
                        Err(e) => {
                            eprintln!("mcp-http: accept failed: {e}");
                            continue;
                        }
                    },
                };
                tokio::spawn(serve_conn(
                    stream,
                    service.clone(),
                    token.clone(),
                    cancel.clone(),
                ));
            }
        };
        // `Handle::spawn` panics when the attached runtime is already
        // gone — a host error surfaces as `unavailable`, not a panic.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.spawn(task))).map_err(|_| {
            mcp_err("the attached tokio runtime is gone — re-attach a live handle".into())
        })?
    };

    Ok(McpHttp {
        url: format!("http://127.0.0.1:{bound_port}{MCP_PATH}"),
        token: token.to_string(),
        cancel,
        accept,
    })
}

fn mcp_err(message: String) -> CoreError {
    CoreError::new("mcp_server_unavailable", message)
}

/// One HTTP/1.1 connection: hyper serves it through the guard until
/// the peer hangs up or the server cancels (then `graceful_shutdown`
/// lets an in-flight request finish before the socket closes).
async fn serve_conn(
    stream: tokio::net::TcpStream,
    service: McpService,
    token: Arc<str>,
    cancel: CancellationToken,
) {
    let svc = service_fn(move |req| {
        let mut service = service.clone();
        let token = token.clone();
        async move { Ok::<_, Infallible>(guard(&mut service, &token, req).await) }
    });
    let conn = http1::Builder::new().serve_connection(TokioIo::new(stream), svc);
    tokio::pin!(conn);
    tokio::select! {
        res = &mut conn => {
            if let Err(e) = res {
                eprintln!("mcp-http: connection error: {e}");
            }
        }
        _ = cancel.cancelled() => {
            conn.as_mut().graceful_shutdown();
            let _ = conn.await;
        }
    }
}

/// The guard every request passes before rmcp: `/mcp` path, loopback
/// `Host`/`Origin` (DNS-rebinding guards), then the bearer token.
/// Everything failing a check is answered here — untrusted input
/// never reaches MCP.
async fn guard(service: &mut McpService, token: &str, req: Request<Incoming>) -> BoxResponse {
    if req.uri().path() != MCP_PATH {
        return json_reply(
            StatusCode::NOT_FOUND,
            json!({"error": "not found — the MCP endpoint is /mcp"}),
        );
    }
    if let Err(msg) = check_host(&req).and_then(|()| check_origin(&req)) {
        return forbidden(msg);
    }
    if !bearer_ok(&req, token) {
        let mut res = json_reply(StatusCode::UNAUTHORIZED, json!({"error": BEARER_HINT}));
        res.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return res;
    }
    service
        .call(req)
        .await
        .expect("the rmcp service is infallible")
}

/// `Host` must be `127.0.0.1` or `localhost` (any port) — a foreign
/// name is a DNS-rebinding smell, answered 403 like a bad `Origin`.
/// A missing host fails closed (HTTP/1.1 requires it anyway).
fn check_host(req: &Request<Incoming>) -> Result<(), &'static str> {
    let Some(host) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return Err("missing or unreadable Host header — only 127.0.0.1/localhost are served");
    };
    if authority_is_loopback(host) {
        return Ok(());
    }
    Err("Host is not 127.0.0.1 or localhost — this MCP server only serves loopback clients")
}

/// A present `Origin` must be `http(s)://127.0.0.1|localhost[:port]`
/// — the same DNS-rebinding guard browsers rely on. Absent is fine
/// (agents and curl send none).
fn check_origin(req: &Request<Incoming>) -> Result<(), &'static str> {
    let Some(origin) = req.headers().get(header::ORIGIN) else {
        return Ok(());
    };
    let Ok(origin) = origin.to_str() else {
        return Err("unreadable Origin header");
    };
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .map(|rest| rest.split('/').next().unwrap_or_default())
        .unwrap_or_default();
    if authority_is_loopback(authority) {
        return Ok(());
    }
    Err("Origin is not http(s)://127.0.0.1 or localhost — this MCP server only serves loopback clients")
}

/// `Authorization: Bearer <token>`, compared in constant time — a
/// wrong or missing token is indistinguishable to a timing probe.
fn bearer_ok(req: &Request<Incoming>, token: &str) -> bool {
    req.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|presented| presented.as_bytes().ct_eq(token.as_bytes()).into())
}

/// The host part of a `host[:port]` authority is 127.0.0.1 or
/// localhost (case-insensitive). No userinfo, no IPv6 literals —
/// the listener only ever binds 127.0.0.1.
fn authority_is_loopback(authority: &str) -> bool {
    if authority.is_empty() || authority.contains('@') || authority.contains('[') {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host,
        _ => authority,
    };
    host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost")
}

fn forbidden(message: &str) -> BoxResponse {
    json_reply(StatusCode::FORBIDDEN, json!({"error": message}))
}

fn json_reply(status: StatusCode, body: Value) -> BoxResponse {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body.to_string())).boxed())
        .expect("a fixed status and a JSON body always build a response")
}
