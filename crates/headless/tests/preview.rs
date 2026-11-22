//! C-62: `preview_sample` and `audition_note` end to end — dispatcher
//! → control ring → engine preview voice (docs/milestones.md M2:
//! browser preview, PC keyboard as piano).

use std::fs;
use std::path::PathBuf;

use rdaw_core::Core;
use rdaw_engine::channel;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::json;
use tempfile::TempDir;

const SR: u32 = 48_000;

fn kit_wav(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../assets/kit/{name}.wav"))
}

fn add_track(d: &mut Dispatcher) -> String {
    d.call("add_track", json!({"kind": "instrument"}))
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// `preview_sample {path}` on a `.wav` inside a library folder: the
/// dispatcher decodes it on the control thread and the preview voice
/// renders it on the next block — on a stopped engine.
#[test]
fn preview_folder_wav_renders() {
    let dir = TempDir::new().unwrap();
    let wav = dir.path().join("my_snare.wav");
    fs::copy(kit_wav("snare"), &wav).unwrap();

    let (handle, mut renderer) = channel(SR);
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.attach_engine(handle, SR);
    d.call("add_library_folder", json!({"path": dir.path()}))
        .unwrap();

    // A stopped engine drains to silence first.
    let mut buf = vec![0.0f32; 8192];
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().all(|s| *s == 0.0),
        "stopped engine is silent before the preview"
    );

    let ok = d
        .call("preview_sample", json!({"path": wav.to_string_lossy()}))
        .unwrap();
    assert_eq!(ok.value["previewing"], json!("my_snare"));
    assert!(!ok.changed);
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "previewing a library .wav produced audio"
    );
}

/// `audition_note` on a stopped engine: key 36 resolves to the starter
/// kit's kick pad and sounds through the preview voice.
#[test]
fn audition_note_plays_pad_for_key() {
    let (handle, mut renderer) = channel(SR);
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.attach_engine(handle, SR);
    let track = add_track(&mut d);

    let mut buf = vec![0.0f32; 8192];
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().all(|s| *s == 0.0),
        "stopped engine is silent before the audition"
    );

    let ok = d
        .call("audition_note", json!({"track": track, "key": 36}))
        .unwrap();
    assert_eq!(ok.value["auditioning"], json!(36));
    assert!(!ok.changed);
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "auditioning a key produced audio"
    );
}

/// C-100: `audition_note` on a Basic Synth track — the note is
/// rendered through the track's instrument on the control thread and
/// sounds through the preview voice on a stopped engine.
#[test]
fn audition_synth_track_plays() {
    let (handle, mut renderer) = channel(SR);
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.attach_engine(handle, SR);
    let track = d
        .call(
            "add_track",
            json!({"kind": "instrument", "instrument_preset": "synth_basic"}),
        )
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut buf = vec![0.0f32; 8192];
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().all(|s| *s == 0.0),
        "stopped engine is silent before the audition"
    );

    let ok = d
        .call("audition_note", json!({"track": track, "key": 60}))
        .unwrap();
    assert_eq!(ok.value["auditioning"], json!(60));
    assert!(!ok.changed);
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "auditioning a synth key produced audio"
    );
}

/// C-100: `audition_note` on a Melodic Sampler track — its sample
/// pitched to the key sounds through the preview voice.
#[test]
fn audition_melodic_track_plays() {
    let (handle, mut renderer) = channel(SR);
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.attach_engine(handle, SR);
    let track = d
        .call(
            "add_track",
            json!({"kind": "instrument", "instrument_preset": "sampler_melodic"}),
        )
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut buf = vec![0.0f32; 8192];
    let ok = d
        .call("audition_note", json!({"track": track, "key": 60}))
        .unwrap();
    assert_eq!(ok.value["auditioning"], json!(60));
    assert!(!ok.changed);
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "auditioning a melodic-sampler key produced audio"
    );
}

/// A preview keeps sounding over a rolling transport: the kit sample
/// lands in the same blocks the playhead advances through.
#[test]
fn preview_mixes_over_playing_transport() {
    let (handle, mut renderer) = channel(SR);
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.attach_engine(handle, SR);
    add_track(&mut d);
    d.call("play", json!({})).unwrap();

    let mut buf = vec![0.0f32; 8192];
    d.call("preview_sample", json!({"sample": "kit:clap"}))
        .unwrap();
    renderer.render(&mut buf, 2);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "the preview rendered while playing"
    );
    let t = d.call("get_transport", json!({})).unwrap();
    assert_eq!(t.value["playing"], json!(true));
}

/// Without an attached engine both commands still validate and return
/// OK — there is just nothing to play through.
#[test]
fn preview_commands_validate_without_an_engine() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let ok = d
        .call("preview_sample", json!({"sample": "kit:rim"}))
        .unwrap();
    assert_eq!(ok.value["previewing"], json!("rim"));
    assert!(!ok.changed);

    let track = add_track(&mut d);
    let ok = d
        .call("audition_note", json!({"track": track, "key": 38}))
        .unwrap();
    assert_eq!(ok.value["auditioning"], json!(38));
    assert!(!ok.changed);
}
