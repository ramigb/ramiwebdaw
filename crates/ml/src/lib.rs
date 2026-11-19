//! RamiWebDAW local ML: ONNX runtime, model download/verify, CLAP, Demucs,
//! Basic Pitch, embedding index.
//!
//! Stub crate — real implementation lands in later milestone cards.

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-ml"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_stub_works() {
        assert_eq!(crate_name(), "rdaw-ml");
    }
}
