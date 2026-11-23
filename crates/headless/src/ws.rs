//! `--ws`: JSON-over-WebSocket access to the shared [`Core`](rdaw_core::Core),
//! the transport the UI uses in dev and the Playwright stories run against.
//!
//! Protocol — one JSON object per text frame:
//!
//! ```text
//! client → {"id":<n>,"cmd":"set_tempo","args":{"bpm":120}}
//!        | {"id":<n>,"query":"get_context","args":{}}
//!        | any request may add "origin":"user"|"agent" — the per-call
//!          commit-origin override the in-UI agent uses; absent = the
//!          transport default (`user`), anything else = `bad_request`
//! server → {"id":<n>,"ok":true,"value":<json>,"changed":<bool>}
//!        | {"id":<n>,"ok":false,"error":{"code":"…","message":"…"}}
//! push   → {"event":"project_changed"}   (to every client after a
//!          dispatch that returned changed:true, the sender included)
//! ```
//!
//! Malformed frames get an error reply (`id:null` when unreadable) and never
//! close the connection or stop the server. Commands dispatch with
//! `Origin::User(<peer>)` unless the frame overrides it.

use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::{self, Sender};
use tokio::sync::Mutex;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::dispatch::{Dispatcher, OriginKind};

/// The push event every client receives after a `changed:true` dispatch.
const CHANGED_EVENT: &str = r#"{"event":"project_changed"}"#;
/// The push event every client receives after a peers/presence change —
/// the session's watch fires it on join/leave and on every remote
/// presence update; clients re-query `list_peers`.
const PEERS_EVENT: &str = r#"{"event":"peers_changed"}"#;

/// Binds `addr` (`"host:port"`; port `0` picks a free one), prints exactly
/// one `listening ws://<actual addr>` line to stdout, then serves
/// connections forever.
pub async fn serve(dispatcher: Arc<Mutex<Dispatcher>>, addr: &str) -> std::io::Result<()> {
    // The net half gets its back-reference and the broadcasts live on
    // the dispatcher — remote sync imports fire `project_changed`
    // through one just like a changed dispatch does, and the presence
    // watch fires `peers_changed` through the other.
    let (events, peer_events) = {
        let mut d = dispatcher.lock().await;
        d.attach_net(&dispatcher);
        (d.change_events(), d.peer_events())
    };
    let listener = TcpListener::bind(addr).await?;
    let actual = listener.local_addr()?;
    println!("listening ws://{actual}");
    std::io::stdout().flush()?;

    loop {
        let (stream, peer) = listener.accept().await?;
        tokio::spawn(handle(
            stream,
            peer,
            Arc::clone(&dispatcher),
            events.clone(),
            events.subscribe(),
            peer_events.subscribe(),
        ));
    }
}

/// One connection: reply to request frames, forward `project_changed`
/// and `peers_changed` pushes, never take down the server on a bad frame.
async fn handle(
    stream: TcpStream,
    peer: SocketAddr,
    dispatcher: Arc<Mutex<Dispatcher>>,
    events: Sender<()>,
    mut rx: broadcast::Receiver<()>,
    mut peer_rx: broadcast::Receiver<()>,
) {
    let ws = match accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("ws: handshake with {peer} failed: {e}");
            return;
        }
    };
    let (mut sink, mut source) = ws.split();
    loop {
        enum Next {
            Msg(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
            Event(&'static str),
        }
        let next = tokio::select! {
            m = source.next() => Next::Msg(m),
            r = rx.recv() => match r {
                Ok(()) => Next::Event(CHANGED_EVENT),
                // A slow client may miss a nudge; the next re-query still
                // sees full state, so this is only worth a stderr note.
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    eprintln!("ws: {peer} lagged {n} change events");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            r = peer_rx.recv() => match r {
                Ok(()) => Next::Event(PEERS_EVENT),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    eprintln!("ws: {peer} lagged {n} peer events");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        };
        match next {
            Next::Event(event) => {
                if sink.send(Message::text(event)).await.is_err() {
                    break;
                }
            }
            Next::Msg(None) => break,
            Next::Msg(Some(Err(e))) => {
                eprintln!("ws: read error from {peer}: {e}");
                break;
            }
            Next::Msg(Some(Ok(msg))) => match msg {
                Message::Text(text) => {
                    let (reply, changed) = dispatch_frame(&dispatcher, &text).await;
                    if sink.send(Message::text(reply.to_string())).await.is_err() {
                        break;
                    }
                    if changed {
                        // Notify every connected client, this one included.
                        let _ = events.send(());
                    }
                }
                Message::Ping(p) => {
                    if sink.send(Message::Pong(p)).await.is_err() {
                        break;
                    }
                }
                // Pongs carry no request; Close ends the connection.
                Message::Pong(_) => {}
                Message::Close(_) => break,
                _ => {
                    let reply = err_reply(
                        Value::Null,
                        "bad_frame",
                        "expected a text frame containing one JSON request object",
                    );
                    if sink.send(Message::text(reply.to_string())).await.is_err() {
                        break;
                    }
                }
            },
        }
    }
}

/// One text frame → (reply JSON, `changed`). Always answers; never panics —
/// clients are untrusted.
async fn dispatch_frame(dispatcher: &Arc<Mutex<Dispatcher>>, text: &str) -> (Value, bool) {
    let request: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            return (
                err_reply(
                    Value::Null,
                    "bad_json",
                    &format!("frame is not a JSON request object: {e}"),
                ),
                false,
            );
        }
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(obj) = request.as_object() else {
        return (
            err_reply(
                id,
                "bad_request",
                "request must be a JSON object like {\"id\":1,\"cmd\":\"set_tempo\",\"args\":{\"bpm\":120}}",
            ),
            false,
        );
    };
    let (tag, name) = match (obj.get("cmd"), obj.get("query")) {
        (Some(Value::String(n)), None) => ("cmd", n.clone()),
        (None, Some(Value::String(n))) => ("query", n.clone()),
        (None, None) => {
            return (
                err_reply(
                    id,
                    "bad_request",
                    "request needs a \"cmd\" or \"query\" name: e.g. {\"id\":1,\"cmd\":\"undo\",\"args\":{}}",
                ),
                false,
            );
        }
        _ => {
            return (
                err_reply(
                    id,
                    "bad_request",
                    "request must contain exactly one of \"cmd\" or \"query\", as a string",
                ),
                false,
            );
        }
    };
    let origin = match obj.get("origin") {
        None => None,
        Some(Value::String(s)) if s == "user" => Some(OriginKind::User),
        Some(Value::String(s)) if s == "agent" => Some(OriginKind::Agent),
        Some(_) => {
            return (
                err_reply(
                    id,
                    "bad_request",
                    "\"origin\" must be \"user\" or \"agent\" (or omitted — the transport default applies)",
                ),
                false,
            );
        }
    };
    let args = obj.get("args").cloned().unwrap_or_else(|| json!({}));
    match dispatcher
        .lock()
        .await
        .call_tagged_as(tag, &name, args, origin)
    {
        Ok(ok) => {
            let changed = ok.changed;
            (
                json!({"id": id, "ok": true, "value": ok.value, "changed": changed}),
                changed,
            )
        }
        Err(e) => (err_reply(id, &e.code, &e.message), false),
    }
}

fn err_reply(id: Value, code: &str, message: &str) -> Value {
    json!({"id": id, "ok": false, "error": {"code": code, "message": message}})
}
