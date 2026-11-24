// ---------------------------------------------------------------------------
// Windows check notes (src-tauri does not build under WSL — verify on Windows):
//  1. `cargo tauri dev`, open the agent panel (Ctrl+K), pick Anthropic,
//     paste a Claude key, "Save key" → "Key saved". The credential appears
//     in Credential Manager → Windows Credentials as service "RamiWebDAW",
//     user "anthropic". Reload the app → still "Key saved"; "Clear"
//     removes it → "No key saved".
//  2. Send the boom-bap prompt → a beat appears live. The provider request
//     goes through tauri-plugin-http's fetch (scope in
//     capabilities/default.json); a scope/CORS error means the panel did
//     not pick up the plugin fetch (see AgentPanel.tsx `buildModel`).
//  3. Unknown provider ids must be refused with the valid list; no key
//     material may appear in any error or log.
//  4. Settings survive a restart: set a display name, an audio config and
//     a library folder → quit → relaunch → Settings shows all three
//     (settings.json under %APPDATA%\ramiwebdaw).
//  5. Invite a friend: create_invite → ticket; a friend joins → both
//     sides see each other in the peer list and each other's edits land
//     live (the shared-handle `attach_net` from `host::start_host` wires
//     it — `net_unattached` means the host path was bypassed).
//  6. MCP switch on + an agent edit shows up live: Settings → MCP server
//     on → url + token print; point an MCP client at it → its edits
//     refresh the UI without a click (change_events → "project_changed").
//  7. close the app while a model downloads: it closes within seconds,
//     no crash.
// ---------------------------------------------------------------------------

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
//! `"project_changed"` fires two ways: directly after a `changed:true`
//! dispatch/query, and through `host::forward_changes` for every edit
//! that lands off the IPC path — remote sync imports and MCP clients
//! (`set_mcp_server`'s HTTP server and any future transport that sends
//! on `change_events`). Requests are untrusted: malformed shapes get an
//! `ok:false` reply that shows the correct shape, and core errors are
//! never returned as `Err` — the reply is always `Ok`, so the JS side
//! never sees a rejected promise for a domain error.

use std::sync::Arc;

use rdaw_headless::dispatch::OriginKind;
use rdaw_headless::host::{self, SharedDispatcher};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};

struct AppState {
    dispatcher: SharedDispatcher,
}

#[tauri::command]
async fn dispatch(state: State<'_, AppState>, app: AppHandle, request: Value) -> Result<Value, ()> {
    let (name, args) = match extract(&request, "cmd") {
        Ok(ok) => ok,
        Err(reply) => return Ok(reply),
    };
    let origin = match parse_origin(&request) {
        Ok(origin) => origin,
        Err(reply) => return Ok(reply),
    };
    let reply = {
        // The async lock is held across the whole `call`, exactly like
        // ws.rs: dispatches serialize on the shared dispatcher.
        let mut dispatcher = state.dispatcher.lock().await;
        match dispatcher.call_tagged_as("cmd", name, args, origin) {
            Ok(ok) => json!({"ok": true, "value": ok.value, "changed": ok.changed}),
            Err(e) => return Ok(err(&e.code, e.message)),
        }
    };
    if reply["changed"].as_bool() == Some(true) {
        let _ = app.emit("project_changed", ());
    }
    Ok(reply)
}

#[tauri::command]
async fn query(state: State<'_, AppState>, app: AppHandle, request: Value) -> Result<Value, ()> {
    let (name, args) = match extract(&request, "query") {
        Ok(ok) => ok,
        Err(reply) => return Ok(reply),
    };
    if let Err(reply) = parse_origin(&request) {
        return Ok(reply);
    }
    let (reply, changed) = {
        let mut dispatcher = state.dispatcher.lock().await;
        match dispatcher.call_tagged("query", name, args) {
            Ok(ok) => (json!({"ok": true, "value": ok.value}), ok.changed),
            Err(e) => return Ok(err(&e.code, e.message)),
        }
    };
    // A query can land a finished background job (job_status).
    if changed {
        let _ = app.emit("project_changed", ());
    }
    Ok(reply)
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

// ---------------------------------------------------------------------------
// Provider API keys (ui/src/keys.ts `TauriKeyStore`): the OS keychain via
// `keyring`, service "RamiWebDAW", user = provider id. Only providers that
// need a key (ui/src/agent/realProviders.ts `needsKey`) are accepted; any
// other id is refused with the valid list. Keys are capped at 4096 chars,
// never logged, and never appear in error strings.

const KEYCHAIN_SERVICE: &str = "RamiWebDAW";
const KEY_PROVIDERS: [&str; 3] = ["anthropic", "openai", "google"];
const MAX_KEY_CHARS: usize = 4096;

fn key_entry(provider: &str) -> Result<keyring::Entry, String> {
    if !KEY_PROVIDERS.contains(&provider) {
        return Err(format!(
            "Unknown provider \"{provider}\". Valid providers: {}.",
            KEY_PROVIDERS.join(", ")
        ));
    }
    keyring::Entry::new(KEYCHAIN_SERVICE, provider)
        .map_err(|e| format!("keychain unavailable for provider \"{provider}\": {e}"))
}

/// Returns the saved API key for `provider`, or null when none is saved.
/// `provider` must be one of: anthropic, openai, google.
#[tauri::command]
fn get_api_key(provider: String) -> Result<Option<String>, String> {
    match key_entry(&provider)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!(
            "keychain read failed for provider \"{provider}\": {e}"
        )),
    }
}

/// Saves `key` as the API key for `provider` (non-empty, ≤ 4096 chars).
/// `provider` must be one of: anthropic, openai, google.
#[tauri::command]
fn set_api_key(provider: String, key: String) -> Result<(), String> {
    let entry = key_entry(&provider)?;
    if key.is_empty() {
        return Err("\"key\" must be a non-empty API key string.".to_string());
    }
    if key.chars().count() > MAX_KEY_CHARS {
        return Err(format!(
            "\"key\" exceeds the {MAX_KEY_CHARS}-character limit."
        ));
    }
    entry
        .set_password(&key)
        .map_err(|e| format!("keychain write failed for provider \"{provider}\": {e}"))
}

/// Removes the saved API key for `provider`; succeeds when none is saved.
#[tauri::command]
fn delete_api_key(provider: String) -> Result<(), String> {
    match key_entry(&provider)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!(
            "keychain delete failed for provider \"{provider}\": {e}"
        )),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The same live engine as the headless servers: `audio-out` is
    // enabled for this crate, so `start_host` opens the default device
    // and falls back to the silent output when none can be opened.
    // `start_host` runs the `--ws` startup order — saved settings load
    // BEFORE `start_audio`, `attach_net` wires multiplayer + the MCP
    // backend to the shared handle — and must run inside tauri's
    // (multi-thread) async runtime so `attach_net` and the net paths'
    // `block_in_place` see the runtime the dispatch commands later run
    // on.
    let (dispatcher, changes) = tauri::async_runtime::block_on(async {
        let dispatcher = host::start_host(rdaw_headless::settings::settings_dir()).await;
        let changes = dispatcher.lock().await.change_events().subscribe();
        (dispatcher, changes)
    });
    // A second handle for the quit hook: `dispatcher` moves into
    // managed state, and `RunEvent::Exit` still needs to reach it.
    let exit_dispatcher = Arc::clone(&dispatcher);
    tauri::Builder::default()
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState { dispatcher })
        .invoke_handler(tauri::generate_handler![
            dispatch,
            query,
            get_api_key,
            set_api_key,
            delete_api_key
        ])
        .setup(|app| {
            // Remote sync imports and MCP-client edits send on
            // `change_events`; forward each tick (and a lagged receive —
            // state still moved) as the "project_changed" the UI listens
            // for. `forward_changes` exists so this crate needs no tokio
            // dependency.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(host::forward_changes(changes, move || {
                let _ = handle.emit("project_changed", ());
            }));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                shutdown_on_exit(&exit_dispatcher);
            }
        });
}

/// App quit: run [`rdaw_headless::dispatch::Dispatcher::shutdown`] —
/// the same teardown `Drop` runs — but bound the wait so a dispatcher
/// busy on a dispatch in flight can never hang the quit. The
/// lock+shutdown run on the async runtime; this thread gives the
/// result channel `QUIT_SHUTDOWN_TIMEOUT` and then exits anyway
/// (`ml::shutdown` is itself bounded, and a worker that ignores
/// cancel is left to the exiting process). The bound is enforced with
/// a std channel rather than `tokio::time` — this crate has no direct
/// tokio dependency.
fn shutdown_on_exit(dispatcher: &SharedDispatcher) {
    /// Hard bound on the whole lock+shutdown wait at quit.
    const QUIT_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    let dispatcher = Arc::clone(dispatcher);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    tauri::async_runtime::spawn(async move {
        dispatcher.lock().await.shutdown();
        let _ = done_tx.send(());
    });
    if done_rx.recv_timeout(QUIT_SHUTDOWN_TIMEOUT).is_err() {
        eprintln!(
            "ramiwebdaw: dispatcher still busy {QUIT_SHUTDOWN_TIMEOUT:?} after quit — exiting without finishing ML shutdown"
        );
    }
}
