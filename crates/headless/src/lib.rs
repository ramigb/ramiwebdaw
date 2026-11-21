//! RamiWebDAW headless runner: same core + engine + analysis + ml, driven
//! over a websocket, MCP stdio, or as a P2P peer.
//!
//! - [`schema`] generates `ui/src/gen/` (`--dump-schema`).
//! - [`dispatch`] is the shared tool surface both transports serve.
//! - [`ws`] is `--ws`, the UI/Playwright transport.
//! - [`mcp`] is `--mcp-stdio`, the agent transport.
//! - `ml` is host-side model download + background indexing
//!   (`download_model`/`ml_status`) — feature `ml` (default-on); a
//!   `ml_stub` fallback answers those tools with `engine_required` in
//!   `--no-default-features` builds.

pub mod audio;
pub mod dispatch;
pub mod mcp;
#[cfg(feature = "ml")]
pub(crate) mod ml;
// Without `ml`, rdaw-ml (and its ring/ureq/ort C builds) is not a
// dependency; the stub keeps `crate::ml`'s functions so dispatch needs
// no cfg at the call sites.
#[cfg(not(feature = "ml"))]
#[path = "ml_stub.rs"]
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
