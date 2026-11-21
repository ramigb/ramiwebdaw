//! ONNX Runtime smoke test on the real CLAP audio model. Skipped (with a
//! printed warning) when the model files or the ORT shared library are
//! missing.

#[test]
fn clap_audio_session_loads() {
    if !rdaw_ml::runtime_available() {
        eprintln!(
            "warning: skipping clap_audio_session_loads: ONNX Runtime not found, run scripts/fetch-models.sh"
        );
        return;
    }
    let path = rdaw_ml::models_dir().join("clap/onnx/audio_model_quantized.onnx");
    if !path.is_file() {
        eprintln!(
            "warning: {} missing — run scripts/fetch-models.sh; skipping clap_audio_session_loads",
            path.display()
        );
        return;
    }
    match rdaw_ml::session(&path) {
        Ok(session) => assert!(!session.inputs().is_empty(), "session has no inputs"),
        // No ONNX Runtime dylib on this machine: environment issue, not a code bug.
        Err(e) if e.to_string().contains("no ONNX Runtime library found") => {
            eprintln!("warning: {e}; skipping clap_audio_session_loads");
        }
        Err(e) => panic!("{e}"),
    }
}
