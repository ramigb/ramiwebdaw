//! RamiWebDAW headless runner: same core + engine + analysis + ml, driven
//! over a websocket, MCP stdio, or as a P2P peer.
//!
//! - [`schema`] generates `ui/src/gen/` (`--dump-schema`).
//! - [`dispatch`] is the shared tool surface both transports serve.
//! - [`ws`] is `--ws`, the UI/Playwright transport.
//! - [`mcp`] is `--mcp-stdio`, the agent transport.
//! - `ml` is host-side model download + background indexing
//!   (`download_model`/`ml_status`).

pub mod audio;
pub mod dispatch;
pub mod mcp;
pub(crate) mod ml;
pub mod schema;
pub mod ws;

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-headless"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_stub_works() {
        assert_eq!(crate_name(), "rdaw-headless");
    }
}
