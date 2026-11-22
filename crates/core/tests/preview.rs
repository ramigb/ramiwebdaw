//! C-62: `preview_sample` / `audition_note` validation — the
//! library-folder sandbox (a preview never reads an arbitrary path),
//! the kit-ref and key→pad resolution, and the LLM-facing error
//! contract (docs/milestones.md M2: browser preview, PC keyboard as
//! piano).

use std::fs;

use rdaw_core::{
    AuditionTarget, Command, Core, CoreError, DispatchOk, Instrument, Origin, PreviewSource,
    ProjectDoc, SamplerMode,
};
use tempfile::TempDir;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn preview_sample(
    core: &mut Core,
    sample: Option<&str>,
    path: Option<&str>,
    gain_db: Option<f64>,
) -> Result<DispatchOk, CoreError> {
    core.dispatch(
        Command::PreviewSample {
            sample: sample.map(str::to_string),
            path: path.map(str::to_string),
            gain_db,
        },
        user(),
    )
}

fn audition(
    core: &mut Core,
    track: &str,
    key: u8,
    velocity: Option<f64>,
) -> Result<DispatchOk, CoreError> {
    core.dispatch(
        Command::AuditionNote {
            track: track.to_string(),
            key,
            velocity,
        },
        user(),
    )
}

fn add_track(core: &mut Core) -> String {
    add_track_preset(core, "starter_kit")
}

fn add_track_preset(core: &mut Core, preset: &str) -> String {
    let ok = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some(preset.to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    ok.value["track_id"].as_str().expect("track_id").to_string()
}

fn add_audio_track(core: &mut Core) -> String {
    let ok = core
        .dispatch(
            Command::AddTrack {
                kind: "audio".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    ok.value["track_id"].as_str().expect("track_id").to_string()
}

fn add_folder(core: &mut Core, dir: &TempDir) -> String {
    core.dispatch(
        Command::AddLibraryFolder {
            path: dir.path().to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("add_library_folder");
    let canon = fs::canonicalize(dir.path()).unwrap();
    canon.to_string_lossy().into_owned()
}

#[test]
fn preview_needs_exactly_one_target() {
    let mut core = Core::new_empty();
    let e = preview_sample(&mut core, None, None, None).unwrap_err();
    assert!(e.message.contains("sample"), "{}", e.message);
    assert!(e.message.contains("path"), "{}", e.message);

    let e = preview_sample(&mut core, Some("kit:snare"), Some("/tmp/x.wav"), None).unwrap_err();
    assert!(e.message.contains("exactly one"), "{}", e.message);
}

#[test]
fn preview_kit_sample_ok_and_lists_valid_refs() {
    let mut core = Core::new_empty();
    let ok = preview_sample(&mut core, Some("kit:snare"), None, None).unwrap();
    assert_eq!(ok.value["previewing"], "snare");
    assert!(!ok.changed);

    // The host resolution helper returns the kit source.
    assert_eq!(
        core.preview_source(Some("kit:snare"), None).unwrap(),
        PreviewSource::Kit("snare".to_string())
    );

    // Unknown refs list every valid "kit:<name>".
    let e = preview_sample(&mut core, Some("kit:triangle"), None, None).unwrap_err();
    for name in [
        "kit:kick",
        "kit:kick_808",
        "kit:snare",
        "kit:clap",
        "kit:rim",
        "kit:hat_closed",
        "kit:hat_open",
        "kit:shaker",
        "kit:tom",
        "kit:perc_1",
        "kit:perc_2",
        "kit:crash",
    ] {
        assert!(e.message.contains(name), "{} missing {name}", e.message);
    }

    // gain_db shares the pad range −60–12.
    let e = preview_sample(&mut core, Some("kit:snare"), None, Some(40.0)).unwrap_err();
    assert!(e.message.contains("gain_db"), "{}", e.message);
}

#[test]
fn preview_path_outside_library_errors() {
    let mut core = Core::new_empty();
    let lib = TempDir::new().unwrap();
    let canon = add_folder(&mut core, &lib);
    let outside = TempDir::new().unwrap();
    let wav = outside.path().join("sneaky.wav");
    fs::write(&wav, b"x").unwrap();

    // A real file that exists but is not under a library folder: the
    // error says so and lists the folders — never reads it.
    let e = preview_sample(&mut core, None, Some(&wav.to_string_lossy()), None).unwrap_err();
    assert!(
        e.message.contains("not under a library folder"),
        "{}",
        e.message
    );
    assert!(e.message.contains(&canon), "{}", e.message);

    // A missing path errors the same way (lists folders).
    let e = preview_sample(&mut core, None, Some("/definitely/missing.wav"), None).unwrap_err();
    assert!(e.message.contains(&canon), "{}", e.message);

    // No library folders at all: the error says how to add one.
    let mut bare = Core::new_empty();
    let e = preview_sample(&mut bare, None, Some(&wav.to_string_lossy()), None).unwrap_err();
    assert!(e.message.contains("add_library_folder"), "{}", e.message);
}

#[test]
fn preview_folder_wav_ok_and_non_wav_errors() {
    let mut core = Core::new_empty();
    let lib = TempDir::new().unwrap();
    let canon = add_folder(&mut core, &lib);
    let wav = lib.path().join("deep_kick.wav");
    fs::create_dir(lib.path().join("sub")).unwrap();
    fs::write(lib.path().join("sub").join("deep_kick.wav"), b"x").unwrap();
    fs::write(&wav, b"x").unwrap();
    fs::write(lib.path().join("loop.flac"), b"x").unwrap();
    fs::write(lib.path().join("notes.txt"), b"x").unwrap();

    // A .wav under the folder previews; the stem is reported.
    let ok = preview_sample(&mut core, None, Some(&wav.to_string_lossy()), None).unwrap();
    assert_eq!(ok.value["previewing"], "deep_kick");
    // …and resolves to the canonical path for the host.
    let source = core
        .preview_source(None, Some(&wav.to_string_lossy()))
        .unwrap();
    let PreviewSource::Wav(p) = source else {
        panic!("expected Wav source, got {source:?}");
    };
    assert!(p.starts_with(&canon));

    // Nested files under the folder work too.
    let nested = lib.path().join("sub").join("deep_kick.wav");
    preview_sample(&mut core, None, Some(&nested.to_string_lossy()), None).unwrap();

    // Non-wav extensions error with the M7-decoder message.
    for f in ["loop.flac", "notes.txt"] {
        let p = lib.path().join(f);
        let e = preview_sample(&mut core, None, Some(&p.to_string_lossy()), None).unwrap_err();
        assert!(
            e.message
                .contains("preview supports .wav until the M7 decoder"),
            "{f}: {}",
            e.message
        );
    }

    // The library directory itself is not a file.
    let e = preview_sample(&mut core, None, Some(&canon), None).unwrap_err();
    assert!(e.message.contains("not a file"), "{}", e.message);
}

#[test]
fn audition_unknown_key_lists_keys() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    // The starter kit has keys 35,36,37,38,39,42,45,46,49,60,61,70 —
    // 100 is unmapped: the error lists the kit's keys.
    let e = audition(&mut core, &track, 100, None).unwrap_err();
    assert!(e.message.contains("no pad"), "{}", e.message);
    for k in ["35", "36", "38", "42", "46", "49", "70"] {
        assert!(e.message.contains(k), "{} missing {k}", e.message);
    }
    // A mapped key resolves to its pad for the host.
    let pad = core.audition_pad(&track, 36).unwrap();
    assert_eq!(pad.sample, "kit:kick");
    let pad = core.audition_pad(&track, 46).unwrap();
    assert_eq!(pad.sample, "kit:hat_open");
}

#[test]
fn audition_unknown_track_lists_tracks() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let e = audition(&mut core, "bogus-track", 36, None).unwrap_err();
    assert!(e.message.contains(&track), "{}", e.message);
}

#[test]
fn audition_key_and_velocity_ranges() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let e = audition(&mut core, &track, 200, None).unwrap_err();
    assert!(e.message.contains("0–127"), "{}", e.message);
    let e = audition(&mut core, &track, 36, Some(2.0)).unwrap_err();
    assert!(e.message.contains("velocity"), "{}", e.message);
    let e = audition(&mut core, &track, 36, Some(f64::NAN)).unwrap_err();
    assert!(e.message.contains("velocity"), "{}", e.message);

    // In-range calls return {"auditioning":key} and change nothing.
    let ok = audition(&mut core, &track, 36, Some(0.5)).unwrap();
    assert_eq!(ok.value["auditioning"], 36);
    assert!(!ok.changed);
}

#[test]
fn preview_and_audition_write_nothing() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let before = core.export_updates(&[]).unwrap();

    preview_sample(&mut core, Some("kit:rim"), None, None).unwrap();
    audition(&mut core, &track, 38, None).unwrap();

    // The doc is byte-identical and nothing landed on the undo stack.
    assert_eq!(core.export_updates(&[]).unwrap(), before);
    let v = core.dispatch(Command::Undo {}, user()).unwrap().value;
    assert_eq!(v["undone"], true, "only add_track is on the stack");
}

/// C-100: `audition_note` works on every instrument track — kit,
/// synth, 808, melodic sampler — not just kits. The resolved target
/// is a pad for a kit, the cloned instrument otherwise.
#[test]
fn audition_any_instrument_track() {
    let mut core = Core::new_empty();
    let kit = add_track(&mut core);
    let synth = add_track_preset(&mut core, "synth_basic");
    let bass = add_track_preset(&mut core, "808");
    let melodic = add_track_preset(&mut core, "sampler_melodic");
    let audio = add_audio_track(&mut core);

    // Every instrument track auditions.
    for track in [&synth, &bass, &melodic] {
        let ok = audition(&mut core, track, 60, None).unwrap();
        assert_eq!(ok.value["auditioning"], 60);
        assert!(!ok.changed);
    }

    // The kit still resolves to its pad; the others to their
    // instrument for the host to render.
    match core.audition_target(&kit, 36).unwrap() {
        AuditionTarget::Pad(pad) => assert_eq!(pad.sample, "kit:kick"),
        other => panic!("kit must resolve a pad, got {other:?}"),
    }
    match core.audition_target(&synth, 60).unwrap() {
        AuditionTarget::Instrument(Instrument::Synth { .. }) => {}
        other => panic!("synth must resolve its instrument, got {other:?}"),
    }
    match core.audition_target(&bass, 60).unwrap() {
        AuditionTarget::Instrument(Instrument::Synth { .. }) => {}
        other => panic!("808 is a synth patch, got {other:?}"),
    }
    match core.audition_target(&melodic, 60).unwrap() {
        AuditionTarget::Instrument(Instrument::Sampler {
            mode: SamplerMode::Melodic { .. },
        }) => {}
        other => panic!("melodic must resolve its instrument, got {other:?}"),
    }

    // An audio track is not auditionable: the error lists the
    // instrument track ids.
    let e = audition(&mut core, &audio, 60, None).unwrap_err();
    assert!(e.message.contains("instrument"), "{}", e.message);
    for id in [&kit, &synth, &melodic] {
        assert!(e.message.contains(id), "{} missing {id}", e.message);
    }

    // An unknown id lists the instrument tracks too.
    let e = audition(&mut core, "bogus-track", 60, None).unwrap_err();
    for id in [&kit, &synth, &melodic] {
        assert!(e.message.contains(id), "{} missing {id}", e.message);
    }
}

/// C-100: a melodic sampler whose `sample` can't play today (only a
/// remote/crafted doc can hold one — every command writes a valid
/// `"kit:<name>"`) errors telling the caller to pick a sample with
/// `set_instrument_param`.
#[test]
fn audition_melodic_without_sample_explains() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, loro::LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "Sampler").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm
        .insert_container("instrument", loro::LoroMap::new())
        .unwrap();
    im.insert("type", "sampler").unwrap();
    let mode = im.insert_container("mode", loro::LoroMap::new()).unwrap();
    mode.insert("type", "melodic").unwrap();
    // An audio-id-shaped ref no command can write — it resolves to
    // nothing playback can sound today.
    mode.insert("sample", "a1b2c3").unwrap();
    mode.insert("root", 60_i64).unwrap();
    doc.raw_doc().commit();
    let bytes = doc
        .raw_doc()
        .export(loro::ExportMode::all_updates())
        .unwrap();
    let mut core = Core::new_empty();
    core.import_remote(&bytes).unwrap();

    let e = audition(&mut core, "t1", 60, None).unwrap_err();
    assert!(e.message.contains("set_instrument_param"), "{}", e.message);
    assert!(e.message.contains("\"sample\""), "{}", e.message);
    assert!(e.message.contains("kit:"), "{}", e.message);

    // Picking a sample is the fix the message prescribes.
    core.dispatch(
        Command::SetInstrumentParam {
            track: "t1".to_string(),
            param: "sample".to_string(),
            value: serde_json::json!("kit:snare"),
        },
        user(),
    )
    .unwrap();
    let ok = audition(&mut core, "t1", 60, None).unwrap();
    assert_eq!(ok.value["auditioning"], 60);
}
