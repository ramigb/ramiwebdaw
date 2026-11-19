//! RamiWebDAW core: Loro document schema, typed project model,
//! Command/Query dispatch, undo, branches, history.
//!
//! Stub crate — real implementation lands in later milestone cards.

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-core"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_stub_works() {
        assert_eq!(crate_name(), "rdaw-core");
    }
}
