//! RamiWebDAW audio engine: DSP, instruments, effects, mixer, transport,
//! scheduler, recorder, offline render.
//!
//! Stub crate — real implementation lands in later milestone cards.

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-engine"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_stub_works() {
        assert_eq!(crate_name(), "rdaw-engine");
    }
}
