//! RamiWebDAW headless runner: same core + engine + analysis + ml, driven
//! over a websocket, MCP stdio, or as a P2P peer.
//!
//! Stub crate — real implementation lands in later milestone cards.

pub mod schema;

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
