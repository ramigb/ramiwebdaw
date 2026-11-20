//! Tauri host for the Rust core: the UI talks to the shared
//! [`Dispatcher`] through two IPC commands, `dispatch` and `query`.
//!
//! Wire contract (mirrors `rdaw-headless`'s websocket transport):
//!
//! ```text
//! dispatch {"cmd":"set_tempo","args":{"bpm":120},"origin"?: "user"|"agent"}
//!   → {"ok":true,"value":…,"changed":true|false}
//!   | {"ok":false,"error":{"code":"…","message":"…"}}
//! query {"query":"get_context","args":{}}
//!   → {"ok":true,"value":…}
//!   | {"ok":false,"error":{"code":"…","message":"…"}}
//! ```
//!
//! `"origin"` is the optional per-call commit-origin override the in-UI
//! agent uses (`"user"` or `"agent"`; absent = the transport default
//! `user`, anything else = `bad_request`).
//!
//! After a dispatch with `changed:true` the app emits `"project_changed"`.
//! Requests are untrusted: malformed shapes get an `ok:false` reply that
//! shows the correct shape, and core errors are never returned as `Err`.

use std::sync::Mutex;

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};

struct AppState {
    dispatcher: Mutex<Dispatcher>,
}

#[tauri::command]
fn dispatch(state: State<'_, AppState>, app: AppHandle, request: Value) -> Value {
    let (name, args) = match extract(&request, "cmd") {
        Ok(ok) => ok,
        Err(reply) => return reply,
    };
    let origin = match parse_origin(&request) {
        Ok(origin) => origin,
        Err(reply) => return reply,
    };
    let reply = {
        let mut dispatcher = lock(&state);
        match dispatcher.call_tagged_as("cmd", name, args, origin) {
            Ok(ok) => json!({"ok": true, "value": ok.value, "changed": ok.changed}),
            Err(e) => return err(&e.code, e.message),
        }
    };
    if reply["changed"].as_bool() == Some(true) {
        let _ = app.emit("project_changed", ());
    }
    reply
}

#[tauri::command]
fn query(state: State<'_, AppState>, request: Value) -> Value {
    let (name, args) = match extract(&request, "query") {
        Ok(ok) => ok,
        Err(reply) => return reply,
    };
    if let Err(reply) = parse_origin(&request) {
        return reply;
    }
    let mut dispatcher = lock(&state);
    match dispatcher.call_tagged("query", name, args) {
        Ok(ok) => json!({"ok": true, "value": ok.value}),
        Err(e) => err(&e.code, e.message),
    }
}

/// Pulls the optional `"origin":"user"|"agent"` override out of a
/// request — the per-call commit origin the in-UI agent sends (see
/// `rdaw-headless`'s websocket transport, same wire shape). Any other
/// value gets a `bad_request` reply naming the two valid ones; absent
/// means the transport default (`user`).
fn parse_origin(request: &Value) -> Result<Option<OriginKind>, Value> {
    match request.get("origin") {
        None => Ok(None),
        Some(Value::String(s)) if s == "user" => Ok(Some(OriginKind::User)),
        Some(Value::String(s)) if s == "agent" => Ok(Some(OriginKind::Agent)),
        Some(_) => Err(err(
            "bad_request",
            "\"origin\" must be \"user\" or \"agent\" (or omitted — the transport default applies)"
                .to_string(),
        )),
    }
}

/// Pulls `("<tag>": name, "args": args)` out of a request, or returns the
/// `ok:false` reply describing the expected shape.
fn extract<'a>(request: &'a Value, tag: &str) -> Result<(&'a str, Value), Value> {
    let hint = format!("{{\"{tag}\":\"undo\",\"args\":{{}}}}");
    let Some(obj) = request.as_object() else {
        return Err(err(
            "bad_request",
            format!("request must be a JSON object like {hint}"),
        ));
    };
    match obj.get(tag) {
        Some(Value::String(name)) => {
            let args = obj.get("args").cloned().unwrap_or_else(|| json!({}));
            Ok((name.as_str(), args))
        }
        Some(_) => Err(err(
            "bad_request",
            format!("\"{tag}\" must be a string tool name, e.g. {hint}"),
        )),
        None => Err(err(
            "bad_request",
            format!("request needs a \"{tag}\" name: e.g. {hint}"),
        )),
    }
}

fn err(code: &str, message: String) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message}})
}

/// Poisoned mutexes still yield the dispatcher: a panicking IPC call must
/// not wedge the whole UI.
fn lock<'a>(state: &'a State<'_, AppState>) -> std::sync::MutexGuard<'a, Dispatcher> {
    state
        .dispatcher
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Same live engine as the headless servers: `audio-out` is enabled
    // for this crate, so `start_audio` opens the default device and
    // falls back to the silent output when none can be opened.
    let mut dispatcher = Dispatcher::new(Core::new(), None, OriginKind::User);
    rdaw_headless::audio::start_audio(&mut dispatcher);
    let state = AppState {
        dispatcher: Mutex::new(dispatcher),
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![dispatch, query])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
