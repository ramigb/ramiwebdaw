//! RamiWebDAW headless runner: same core + engine + analysis + ml, driven
//! over a websocket, MCP stdio, or as a P2P peer.
//!
//! - [`schema`] generates `ui/src/gen/` (`--dump-schema`).
//! - [`dispatch`] is the shared tool surface both transports serve.
//! - [`ws`] is `--ws`, the UI/Playwright transport.
//! - [`mcp`] is `--mcp-stdio`, the agent transport.
//! - `mcp_http` is `set_mcp_server`'s streamable-HTTP MCP server on
//!   127.0.0.1 — off by default, bearer-token guarded, serving the same
//!   tools through a host-supplied dispatch handle.
//! - `ml` is host-side model download + background indexing
//!   (`download_model`/`ml_status`) — feature `ml` (default-on); a
//!   `ml_stub` fallback answers those tools with `engine_required` in
//!   `--no-default-features` builds.
//! - `net` is host-side multiplayer (P2P sync behind `create_invite`/
//!   `join`/`leave`/`list_peers`) — feature `net` (default-on); a
//!   `net_stub` fallback answers those tools with `net_unavailable` in
//!   `--no-default-features` builds.
//! - [`settings`] is app-level settings persistence
//!   (`<app data>/ramiwebdaw/settings.json`): devices, engine
//!   rate/buffer, latency offset and library folders survive a restart.
//! - [`host`] is the desktop-app startup path src-tauri uses:
//!   [`host::start_host`] builds the shared dispatcher in `--ws`
//!   order (settings before audio, `attach_net` under the lock) and
//!   [`host::forward_changes`] turns `change_events` ticks into a
//!   plain callback, so the app needs no tokio dependency.

use std::ffi::OsString;
use std::path::PathBuf;

use rdaw_core::Core;

pub mod audio;
pub mod cli_agent;
pub mod dispatch;
pub mod hear;
pub mod host;
pub mod match_synth;
pub mod mcp;
pub(crate) mod mcp_http;
#[cfg(feature = "ml")]
pub(crate) mod ml;
#[cfg(feature = "net")]
pub(crate) mod net;
// Without `ml`, rdaw-ml (and its ring/ureq/ort C builds) is not a
// dependency; the stub keeps `crate::ml`'s functions so dispatch needs
// no cfg at the call sites.
#[cfg(not(feature = "ml"))]
#[path = "ml_stub.rs"]
pub(crate) mod ml;
// Without `net`, rdaw-net (and its iroh → ring build) is not a
// dependency; the stub keeps `crate::net`'s surface so dispatch needs
// no cfg at the call sites — the five multiplayer tools answer
// `net_unavailable`.
#[cfg(not(feature = "net"))]
#[path = "net_stub.rs"]
pub(crate) mod net;
pub mod pandora_lib;
pub mod plugins;
pub mod schema;
pub mod settings;
#[cfg(feature = "vst3")]
pub mod vst3;
pub mod ws;

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-headless"
}

/// Who currently holds this dispatcher's lock — a tag like
/// `call:join` or `netdoc::import` plus how long. Integration-test
/// diagnostics (the `call` helper's lock bound panics with it); not a
/// tool surface.
#[cfg(feature = "net")]
#[doc(hidden)]
pub fn d_holder_snapshot(d: &tokio::sync::Mutex<dispatch::Dispatcher>) -> String {
    net::d_holder_snapshot(d)
}

/// No-net twin of `d_holder_snapshot`.
#[cfg(not(feature = "net"))]
#[doc(hidden)]
pub fn d_holder_snapshot(_d: &tokio::sync::Mutex<dispatch::Dispatcher>) -> String {
    "no-net".into()
}

/// Directory the taste profiles live in: `$RDAW_TASTE_DIR` if set and
/// non-empty, else `<app data>/ramiwebdaw/taste` — the same app-data
/// root rdaw-ml uses for models and indexes
/// (`%APPDATA%\ramiwebdaw\taste` on Windows,
/// `$XDG_DATA_HOME/ramiwebdaw/taste`, defaulting `XDG_DATA_HOME` to
/// `$HOME/.local/share`, elsewhere).
pub fn taste_dir() -> PathBuf {
    taste_dir_from(std::env::var_os("RDAW_TASTE_DIR"))
}

/// The pure logic behind [`taste_dir`], env injected so tests never
/// touch the process environment (they run in parallel).
fn taste_dir_from(env: Option<OsString>) -> PathBuf {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    app_data_root().join("taste")
}

/// App-data root shared with rdaw-ml's models/index dirs — duplicated
/// here (rather than calling `rdaw_ml`) so [`taste_dir`] compiles
/// without the `ml` feature, where rdaw-ml is not a dependency.
#[cfg(windows)]
pub(crate) fn app_data_root() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()));
    base.join("ramiwebdaw")
}

/// See [`app_data_root`].
#[cfg(not(windows))]
pub(crate) fn app_data_root() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local")
                .join("share")
        });
    base.join("ramiwebdaw")
}

/// Points `core`'s taste memory at [`taste_dir`] — the startup call
/// every host (`--ws`, `--mcp-stdio`, the Tauri app) makes. A bad
/// app-data dir is a one-line warning, never fatal: the core keeps its
/// in-memory store.
pub fn open_taste_dir(core: &mut Core) {
    if let Err(e) = core.set_taste_dir(taste_dir()) {
        eprintln!("warning: cannot open the taste dir: {}", e.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_stub_works() {
        assert_eq!(crate_name(), "rdaw-headless");
    }

    /// C-268: `RDAW_TASTE_DIR` wins when non-empty; unset or empty falls
    /// back to `<app data>/ramiwebdaw/taste`. Env is injected — the
    /// process environment is never touched (tests run in parallel).
    #[test]
    fn taste_dir_honors_env() {
        let explicit = PathBuf::from("/some/where/taste-x");
        assert_eq!(taste_dir_from(Some(OsString::from(&explicit))), explicit);
        for env in [None, Some(OsString::new())] {
            let dir = taste_dir_from(env);
            assert_eq!(
                dir.file_name().and_then(|n| n.to_str()),
                Some("taste"),
                "{dir:?}"
            );
            assert_eq!(
                dir.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str()),
                Some("ramiwebdaw"),
                "{dir:?}"
            );
        }
    }
}
