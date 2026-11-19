//! RamiWebDAW analysis: peaks, rms, lufs, silences, onsets, pitch, key, bpm,
//! spectrum, spectrogram PNG.
//!
//! Stub crate — real implementation lands in later milestone cards.

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-analysis"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_stub_works() {
        assert_eq!(crate_name(), "rdaw-analysis");
    }
}
