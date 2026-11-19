//! RamiWebDAW networking: iroh endpoint, Loro doc sync, blob sync, invites,
//! presence.
//!
//! Stub crate — real implementation lands in later milestone cards.

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-net"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_stub_works() {
        assert_eq!(crate_name(), "rdaw-net");
    }
}
