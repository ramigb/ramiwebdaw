//! The desktop-app host path (src-tauri): builds the shared dispatcher
//! exactly like `rdaw-headless --ws` startup — saved settings applied
//! before audio attaches, multiplayer and the MCP backend wired to the
//! shared handle — plus the `project_changed` forwarder the app spawns
//! so remote/MCP edits reach the UI. Keeping it here means the
//! uncompiled-on-WSL crate stays thin and every step is testable.

use std::path::PathBuf;
use std::sync::Arc;

use rdaw_core::Core;
use tokio::sync::{broadcast, Mutex};

use crate::dispatch::{Dispatcher, OriginKind};

/// The shared dispatcher handle every async transport holds — what
/// [`Dispatcher::attach_net`] back-references and the ws/mcp/tauri
/// transports lock per call.
pub type SharedDispatcher = Arc<Mutex<Dispatcher>>;

/// Build the app host in `--ws` order: fresh [`Core`], the taste dir
/// opened, a [`Dispatcher`] with `OriginKind::User`, the settings dir
/// pointed at `settings_dir` and loaded BEFORE
/// [`crate::audio::start_audio`] so saved device/rate picks steer the
/// first opens, then the shared handle wrapped and `attach_net`
/// called under the lock. `attach_net` needs a tokio runtime in
/// context, hence async. Production passes
/// [`crate::settings::settings_dir`].
pub async fn start_host(settings_dir: PathBuf) -> SharedDispatcher {
    let mut core = Core::new();
    crate::open_taste_dir(&mut core);
    start_host_on(core, settings_dir).await
}

/// [`start_host`] over an injected core — tests point the taste dir at
/// a tempdir ([`Core::set_taste_dir`]) so nothing touches real
/// app-data dirs.
pub async fn start_host_on(core: Core, settings_dir: PathBuf) -> SharedDispatcher {
    let mut d = Dispatcher::new(core, None, OriginKind::User);
    d.set_settings_dir(settings_dir);
    d.load_settings();
    crate::audio::start_audio(&mut d);
    let shared: SharedDispatcher = Arc::new(Mutex::new(d));
    shared.lock().await.attach_net(&shared);
    shared
}

/// Forward every `project_changed` nudge on `rx` to `on_change`: a
/// delivered event and a `Lagged` (the receiver fell behind — state
/// still moved, and the next re-query sees all of it) each fire once;
/// `Closed` ends the loop. Exists so src-tauri needs no tokio
/// dependency: `.setup` spawns it with an `emit` closure.
pub async fn forward_changes(mut rx: broadcast::Receiver<()>, on_change: impl Fn()) {
    loop {
        match rx.recv().await {
            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => on_change(),
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}
