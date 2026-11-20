//! `import_audio`, audio tracks, and the content-addressed media dir.
//! WAVs are generated with hound into a per-test temp dir; the project
//! is never given the source dir again so context/snapshot leak checks
//! can grep for its string.

use rdaw_core::{Command, Core, CoreError, Origin, ProjectDoc, Query, Track, TrackKind};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-audio-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

/// A 100-frame, 48kHz stereo i16 WAV at `dir/<name>.wav`.
fn write_wav(dir: &Path, name: &str, frames: u32) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        let s = (i as i16).wrapping_mul(97) % 1000;
        w.write_sample(s).unwrap();
        w.write_sample(-s).unwrap();
    }
    w.finalize().unwrap();
    path
}

fn cmd(core: &mut Core, c: Command) -> Result<Value, CoreError> {
    core.dispatch(c, origin()).map(|r| r.value)
}

fn cmd_err(core: &mut Core, c: Command) -> CoreError {
    core.dispatch(c, origin()).unwrap_err()
}

fn get_context(core: &Core) -> Value {
    core.query(Query::GetContext { full: Some(true) }).unwrap()
}

fn track(core: &Core, track_id: &str) -> Track {
    core.project()
        .tracks
        .into_iter()
        .find(|t| t.id == track_id)
        .unwrap()
}

#[test]
fn import_audio_copies_hash_named_blob_and_leaves_source_untouched() {
    let dir = temp_dir("copy");
    let src = write_wav(&dir, "break", 100);
    let before = std::fs::read(&src).unwrap();

    let mut core = Core::new();
    let v = cmd(
        &mut core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let audio_id = v["audio_id"].as_str().unwrap().to_string();

    // The blob is named exactly by the lowercase BLAKE3 hex of the bytes.
    let expected = blake3::hash(&before).to_hex().to_string();
    let blob = core.audio_path(&audio_id).expect("blob exists");
    assert_eq!(blob.file_name().unwrap().to_str().unwrap(), expected);
    assert_eq!(blob.extension(), None);
    assert_eq!(std::fs::read(&blob).unwrap(), before);
    // The source is byte-identical — import never modifies it.
    assert_eq!(std::fs::read(&src).unwrap(), before);

    // Metadata is in the materialized project.
    let a = &core.project().audio[&audio_id];
    assert_eq!(a.hash, expected);
    assert_eq!(a.name, "break.wav");
    assert_eq!(a.sample_rate, 48_000);
    assert_eq!(a.channels, 2);
    assert_eq!(a.frames, 100);
    assert_eq!(a.derived_from, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_audio_dedups_by_hash() {
    let dir = temp_dir("dedup");
    let src = write_wav(&dir, "one", 100);
    let copy = dir.join("two.wav");
    std::fs::copy(&src, &copy).unwrap();

    let mut core = Core::new();
    let a = cmd(
        &mut core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    // A different path with identical bytes returns the same audio id
    // and adds no second entry.
    let b = cmd(
        &mut core,
        Command::ImportAudio {
            path: copy.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(a, b);
    assert_eq!(core.project().audio.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_audio_rejects_non_wav_with_fix_it() {
    let dir = temp_dir("notwav");
    let mp3 = dir.join("song.mp3");
    let mut f = std::fs::File::create(&mp3).unwrap();
    f.write_all(b"ID3\x04\x00not really an mp3 but enough")
        .unwrap();
    drop(f);

    let mut core = Core::new();
    let e = cmd_err(
        &mut core,
        Command::ImportAudio {
            path: mp3.to_string_lossy().into_owned(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message
            .contains("only .wav for now; MP3 support is coming"),
        "{}",
        e.message
    );
    assert!(core.project().audio.is_empty());

    // And a missing file tells the caller what a valid call needs.
    let e = cmd_err(
        &mut core,
        Command::ImportAudio {
            path: dir.join("nope.wav").to_string_lossy().into_owned(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("Example:"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_audio_is_undoable_blob_stays() {
    let dir = temp_dir("undo");
    let src = write_wav(&dir, "snap", 100);

    let mut core = Core::new();
    let v = cmd(
        &mut core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let audio_id = v["audio_id"].as_str().unwrap().to_string();
    let blob = core.audio_path(&audio_id).unwrap();

    core.dispatch(Command::Undo {}, origin()).unwrap();
    assert!(core.project().audio.is_empty(), "doc entry undone");
    // The copied blob is content-addressed and stays on disk.
    assert!(blob.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_track_kind_audio() {
    let mut core = Core::new();
    let v = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .unwrap();
    let track_id = v["track_id"].as_str().unwrap().to_string();

    let t = track(&core, &track_id);
    assert_eq!(t.name, "Audio");
    assert_eq!(
        t.kind,
        TrackKind::Audio {
            arm: false,
            monitor: false
        }
    );

    // instrument_preset is rejected on audio tracks.
    let e = cmd_err(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("audio"), "{}", e.message);
}

#[test]
fn instrument_commands_on_audio_track_list_instrument_tracks() {
    let mut core = Core::new();
    let kit_id = cmd(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: Some("Drums".to_string()),
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let audio_id = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    for c in [
        Command::SetInstrument {
            track: audio_id.clone(),
            preset: "808".to_string(),
        },
        Command::SetInstrumentParam {
            track: audio_id.clone(),
            param: "decay".to_string(),
            value: json!(0.5),
        },
        Command::AddPad {
            track: audio_id.clone(),
            key: 60,
            sample: "kit:808/kick".to_string(),
            gain_db: None,
            pan: None,
            pitch: None,
            start: None,
            end: None,
            attack_ms: None,
            decay_ms: None,
            sustain: None,
            release_ms: None,
            choke: None,
            mode: None,
        },
        Command::CreatePattern {
            track: audio_id.clone(),
            name: None,
            length_ticks: None,
        },
    ] {
        let e = cmd_err(&mut core, c);
        assert_eq!(e.code, "invalid_args", "{}", e.message);
        assert!(e.message.contains("audio"), "{}", e.message);
        assert!(
            e.message.contains(&kit_id),
            "lists instrument track ids: {}",
            e.message
        );
    }
}

#[test]
fn audio_survives_save_and_open_under_project_audio_dir() {
    let dir = temp_dir("saveopen");
    let src_dir = dir.join("srcs");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = write_wav(&src_dir, "take1", 100);
    let proj_dir = dir.join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();

    let mut core = Core::new();
    let audio_id = cmd(
        &mut core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();

    cmd(
        &mut core,
        Command::SaveProject {
            path: Some(proj_dir.to_string_lossy().into_owned()),
        },
    )
    .unwrap();
    let hash = core.project().audio[&audio_id].hash.clone();
    // The blob was copied next to project.loro under audio/<hash>.
    assert!(proj_dir.join("audio").join(&hash).is_file());

    // Reopen: audio_path resolves inside <dir>/audio even though the
    // original media dir was elsewhere.
    let mut core2 = Core::new_empty();
    cmd(
        &mut core2,
        Command::OpenProject {
            path: proj_dir.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let p = core2.audio_path(&audio_id).expect("blob resolves");
    assert_eq!(p, proj_dir.join("audio").join(&hash));
    assert_eq!(core2.project().audio[&audio_id].name, "take1.wav");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn source_paths_never_leak_into_context_or_snapshot() {
    let dir = temp_dir("leak");
    let src_dir = dir.join("sEcReTs");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = write_wav(&src_dir, "vox", 96_000);
    let src_dir_str = src_dir.to_string_lossy().into_owned();

    let mut core = Core::new();
    cmd(
        &mut core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap();

    // Context: metadata only — id, name, rates, seconds.
    let ctx = get_context(&core);
    let ctx_str = serde_json::to_string(&ctx).unwrap();
    assert!(!ctx_str.contains(&src_dir_str), "{ctx_str}");
    let audio = ctx["project"]["audio"].as_object().unwrap();
    let a = audio.values().next().unwrap();
    for k in ["id", "name", "sample_rate", "channels", "frames", "seconds"] {
        assert!(a.get(k).is_some(), "context audio has {k}: {a}");
    }
    assert_eq!(a["name"], json!("vox.wav"));
    assert_eq!(a["seconds"], json!(2.0)); // 96000 frames / 48000 Hz

    // Exported doc bytes: no source dir either.
    let bytes = core.export_updates(&[]).unwrap();
    let s = String::from_utf8_lossy(&bytes);
    assert!(!s.contains(&src_dir_str), "snapshot leaked source dir");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn materialize_drops_garbage_audio_entries() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let audio = root.ensure_mergeable_map("audio").unwrap();

    // Path-traversal hash: must be dropped, never become a file name.
    let bad = audio.insert_container("a1", loro::LoroMap::new()).unwrap();
    bad.insert("id", "a1").unwrap();
    bad.insert("hash", "../../x").unwrap();
    bad.insert("name", "evil").unwrap();
    bad.insert("sample_rate", 48_000_i64).unwrap();
    bad.insert("channels", 2_i64).unwrap();
    bad.insert("frames", 10_i64).unwrap();

    // Uppercase hex is also invalid (blob names are lowercase).
    let bad2 = audio.insert_container("a2", loro::LoroMap::new()).unwrap();
    bad2.insert("id", "a2").unwrap();
    bad2.insert(
        "hash",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    )
    .unwrap();
    bad2.insert("name", "up").unwrap();
    bad2.insert("sample_rate", 48_000_i64).unwrap();
    bad2.insert("channels", 2_i64).unwrap();
    bad2.insert("frames", 10_i64).unwrap();

    // Zero sample rate → dropped.
    let bad3 = audio.insert_container("a3", loro::LoroMap::new()).unwrap();
    bad3.insert("id", "a3").unwrap();
    bad3.insert(
        "hash",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .unwrap();
    bad3.insert("name", "zeros").unwrap();
    bad3.insert("sample_rate", 0_i64).unwrap();
    bad3.insert("channels", 2_i64).unwrap();
    bad3.insert("frames", 10_i64).unwrap();

    // Zero channels → dropped.
    let bad4 = audio.insert_container("a4", loro::LoroMap::new()).unwrap();
    bad4.insert("id", "a4").unwrap();
    bad4.insert(
        "hash",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    )
    .unwrap();
    bad4.insert("name", "zeros").unwrap();
    bad4.insert("sample_rate", 48_000_i64).unwrap();
    bad4.insert("channels", 0_i64).unwrap();
    bad4.insert("frames", 10_i64).unwrap();

    // A good entry with a hostile name: kept, name stripped to basename.
    let good = audio.insert_container("a5", loro::LoroMap::new()).unwrap();
    good.insert("id", "a5").unwrap();
    good.insert(
        "hash",
        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    )
    .unwrap();
    good.insert("name", "../../etc/passwd").unwrap();
    good.insert("sample_rate", 48_000_i64).unwrap();
    good.insert("channels", 2_i64).unwrap();
    good.insert("frames", 10_i64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.audio.len(), 1, "{:?}", m.project.audio);
    let a = m.project.audio.values().next().unwrap();
    assert_eq!(a.id, "a5");
    assert_eq!(a.name, "passwd", "name stripped to basename");
}
