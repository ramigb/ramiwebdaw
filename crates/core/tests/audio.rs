//! `import_audio`, audio tracks, and the content-addressed media dir.
//! WAVs are generated with hound into a per-test temp dir; the project
//! is never given the source dir again so context/snapshot leak checks
//! can grep for its string.

use rdaw_core::model::latest_audio;
use rdaw_core::{
    AudioFile, Clip, Command, Core, CoreError, Origin, Project, ProjectDoc, Query, Track, TrackKind,
};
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
fn import_audio_rejects_non_audio_with_fix_it() {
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
    assert_eq!(e.code, "unsupported_audio");
    assert!(e.message.contains("WAV"), "{}", e.message);
    assert!(e.message.contains("MP3"), "{}", e.message);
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
fn import_order_increases_per_import() {
    let dir = temp_dir("order");
    // Distinct lengths → distinct bytes → three real entries (no dedup).
    let one = write_wav(&dir, "first", 100);
    let two = write_wav(&dir, "second", 200);
    let three = write_wav(&dir, "third", 300);

    let mut core = Core::new();
    let id1 = import_wav(&mut core, &one);
    let id2 = import_wav(&mut core, &two);
    let id3 = import_wav(&mut core, &three);

    let project = core.project();
    assert_eq!(project.audio[&id1].order, 1);
    assert_eq!(project.audio[&id2].order, 2);
    assert_eq!(project.audio[&id3].order, 3);
    // "Latest imported audio" is the highest order — never key order.
    assert_eq!(latest_audio(&project).unwrap().id, id3);

    // Order, not the map's key order, decides "latest": the last key
    // "zzz" loses to a higher order, and an order tie breaks on the
    // highest id.
    let mut p = Project::default();
    for (id, order) in [("zzz", 1u64), ("aaa", 2), ("mmm", 2)] {
        p.audio.insert(
            id.to_string(),
            AudioFile {
                id: id.to_string(),
                hash: "e".repeat(64),
                name: format!("{id}.wav"),
                sample_rate: 48_000,
                channels: 2,
                frames: 1,
                derived_from: None,
                order,
            },
        );
    }
    assert_eq!(latest_audio(&p).unwrap().id, "mmm");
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
            audio: None,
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
            mute: None,
            solo: None,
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
    for k in [
        "id",
        "name",
        "sample_rate",
        "channels",
        "frames",
        "seconds",
        "order",
    ] {
        assert!(a.get(k).is_some(), "context audio has {k}: {a}");
    }
    assert_eq!(a["name"], json!("vox.wav"));
    assert_eq!(a["seconds"], json!(2.0)); // 96000 frames / 48000 Hz
    assert_eq!(a["order"], json!(1), "the first import is order 1");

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

/// An otherwise-valid `audio` map entry for the order tests.
fn raw_audio_entry(audio: &loro::LoroMap, key: &str) -> loro::LoroMap {
    let m = audio.insert_container(key, loro::LoroMap::new()).unwrap();
    m.insert("id", key).unwrap();
    m.insert("hash", "e".repeat(64)).unwrap();
    m.insert("name", "x.wav").unwrap();
    m.insert("sample_rate", 48_000_i64).unwrap();
    m.insert("channels", 2_i64).unwrap();
    m.insert("frames", 10_i64).unwrap();
    m
}

#[test]
fn import_order_garbage_from_peer_reads_zero() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let audio = root.ensure_mergeable_map("audio").unwrap();
    // A string order, a negative, a non-integer and an absurd value
    // past 2^53 all materialize as 0 = unknown — no panic, no drop.
    raw_audio_entry(&audio, "a_str")
        .insert("order", "soon")
        .unwrap();
    raw_audio_entry(&audio, "a_neg")
        .insert("order", -7_i64)
        .unwrap();
    raw_audio_entry(&audio, "a_frac")
        .insert("order", 1.5_f64)
        .unwrap();
    raw_audio_entry(&audio, "a_huge")
        .insert("order", 1_i64 << 60)
        .unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.audio.len(), 4, "{:?}", m.project.audio);
    for key in ["a_str", "a_neg", "a_frac", "a_huge"] {
        assert_eq!(m.project.audio[key].order, 0, "{key}");
    }
    assert_eq!(
        m.warnings.iter().filter(|w| w.contains("order")).count(),
        4,
        "{:?}",
        m.warnings
    );
}

#[test]
fn old_project_without_order_loads() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let audio = root.ensure_mergeable_map("audio").unwrap();
    let a = raw_audio_entry(&audio, "a1");
    a.insert("name", "loop.wav").unwrap();
    a.insert("frames", 96_000_i64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    let f = &m.project.audio["a1"];
    assert_eq!(f.order, 0, "a pre-order entry reads as unknown");
    assert_eq!(f.name, "loop.wav");
    assert_eq!(f.frames, 96_000);
    // No order warning: a missing field is a normal older project.
    assert!(
        m.warnings.iter().all(|w| !w.contains("order")),
        "{:?}",
        m.warnings
    );
}

// ---------- add_audio_clip + clip gestures on audio clips ----------

/// A project at 120 BPM, where one beat is 0.5 s and one bar 3840
/// ticks (the project's default tempo is 90 BPM).
fn core_at_120() -> Core {
    let mut core = Core::new();
    cmd(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    core
}

fn add_audio_track(core: &mut Core) -> String {
    cmd(
        core,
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
        .to_string()
}

fn import_wav(core: &mut Core, path: &Path) -> String {
    cmd(
        core,
        Command::ImportAudio {
            path: path.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn add_audio_clip(core: &mut Core, track: &str, audio: &str, start: u64) -> String {
    cmd(
        core,
        Command::AddAudioClip {
            track: track.to_string(),
            audio: audio.to_string(),
            start,
            len: None,
        },
    )
    .unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// `(start, len, active take's src_offset_sec)` of an audio clip.
fn audio_clip(core: &Core, track_id: &str, clip_id: &str) -> (u64, u64, f64) {
    let t = track(core, track_id);
    let c = t
        .clips
        .iter()
        .find(|c| match c {
            Clip::AudioClip { id, .. } => id == clip_id,
            _ => false,
        })
        .unwrap_or_else(|| panic!("audio clip {clip_id} on {track_id}"));
    let Clip::AudioClip {
        takes,
        active,
        start,
        len,
        ..
    } = c
    else {
        panic!("audio clip {clip_id} on {track_id}")
    };
    (*start, *len, takes[*active].src_offset_sec)
}

#[test]
fn add_audio_clip_defaults_to_file_length_and_one_take() {
    let dir = temp_dir("aclen");
    // 2 s at 48 kHz; at 120 BPM that is one bar = 3840 ticks.
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);

    let clip_id = add_audio_clip(&mut core, &track_id, &audio, 0);

    let t = track(&core, &track_id);
    assert_eq!(t.clips.len(), 1);
    let Clip::AudioClip {
        id,
        takes,
        active,
        start,
        len,
        gain_db,
        fade_in,
        fade_out,
        fade_curve,
        muted,
    } = &t.clips[0]
    else {
        panic!("expected an audio clip, got {:?}", t.clips[0])
    };
    assert_eq!(id, &clip_id);
    assert_eq!(*len, 3840, "2 s at 120 BPM = 1 bar");
    assert_eq!(*start, 0);
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].audio, audio);
    assert_eq!(takes[0].src_offset_sec, 0.0);
    assert_eq!(*active, 0);
    assert_eq!(*gain_db, 0.0);
    assert_eq!(*fade_in, 0);
    assert_eq!(*fade_out, 0);
    assert_eq!(fade_curve, "linear");
    assert!(!muted);

    // An explicit len wins over the file-length default; 0 is rejected.
    let other = cmd(
        &mut core,
        Command::AddAudioClip {
            track: track_id.clone(),
            audio: audio.clone(),
            start: 3840,
            len: Some(240),
        },
    )
    .unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(audio_clip(&core, &track_id, &other).1, 240);
    let e = cmd_err(
        &mut core,
        Command::AddAudioClip {
            track: track_id.clone(),
            audio,
            start: 0,
            len: Some(0),
        },
    );
    assert_eq!(e.code, "invalid_args");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_audio_clip_errors_list_valid_ids_and_guidance() {
    let mut core = Core::new();
    let inst = cmd(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Instrument track, and no audio tracks exist yet → say how to add one.
    let e = cmd_err(
        &mut core,
        Command::AddAudioClip {
            track: inst.clone(),
            audio: "a".to_string(),
            start: 0,
            len: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("add_track") && e.message.contains("audio"),
        "guidance to create an audio track: {}",
        e.message
    );

    // With an audio track around, the instrument-track error lists it.
    let at = add_audio_track(&mut core);
    let e = cmd_err(
        &mut core,
        Command::AddAudioClip {
            track: inst,
            audio: "a".to_string(),
            start: 0,
            len: None,
        },
    );
    assert!(
        e.message.contains(&at),
        "lists audio track ids: {}",
        e.message
    );

    // No imported audio → say to call import_audio.
    let e = cmd_err(
        &mut core,
        Command::AddAudioClip {
            track: at.clone(),
            audio: "ghost".to_string(),
            start: 0,
            len: None,
        },
    );
    assert!(e.message.contains("import_audio"), "{}", e.message);

    // With a file imported, an unknown id lists the valid audio ids.
    let dir = temp_dir("acerr");
    let src = write_wav(&dir, "kick", 48_000);
    let audio = import_wav(&mut core, &src);
    let e = cmd_err(
        &mut core,
        Command::AddAudioClip {
            track: at.clone(),
            audio: "ghost".to_string(),
            start: 0,
            len: None,
        },
    );
    assert!(e.message.contains(&audio), "lists audio ids: {}", e.message);

    // add_pattern_clip on an audio track points at add_audio_clip.
    let e = cmd_err(
        &mut core,
        Command::AddPatternClip {
            track: at,
            slot: None,
            pattern: None,
            start: 0,
            len: None,
        },
    );
    assert!(e.message.contains("add_audio_clip"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn split_audio_clip_advances_take_offsets() {
    let dir = temp_dir("acsplit");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    let clip = add_audio_clip(&mut core, &track_id, &audio, 0);

    // One beat = 960 ticks = 0.5 s at 120 BPM.
    let v = cmd(&mut core, Command::SplitClip { clip, at: 960 }).unwrap();
    let tail = v["clip_ids"][1].as_str().unwrap().to_string();

    let t = track(&core, &track_id);
    assert_eq!(t.clips.len(), 2);
    let head = v["clip_ids"][0].as_str().unwrap();
    let (h_start, h_len, h_off) = audio_clip(&core, &track_id, head);
    assert_eq!((h_start, h_len), (0, 960));
    assert_eq!(h_off, 0.0);
    let (t_start, t_len, t_off) = audio_clip(&core, &track_id, &tail);
    assert_eq!((t_start, t_len), (960, 3840 - 960));
    assert!(
        (t_off - 0.5).abs() < 1e-9,
        "the tail's take advanced one beat = 0.5 s, got {t_off}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trim_audio_clip_left_edge_advances_take_offsets() {
    let dir = temp_dir("actrim");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    let clip = add_audio_clip(&mut core, &track_id, &audio, 0);

    // Trim the left edge rightward one beat: the kept audio holds its
    // absolute position, so the take's source offset moves +0.5 s.
    cmd(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: Some(960),
            len: None,
        },
    )
    .unwrap();
    let (start, len, off) = audio_clip(&core, &track_id, &clip);
    assert_eq!((start, len), (960, 2880));
    assert!((off - 0.5).abs() < 1e-9, "offset advanced 0.5 s, got {off}");

    // A right-edge trim (len only) does not touch the source offset.
    cmd(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: None,
            len: Some(480),
        },
    )
    .unwrap();
    let (start, len, off) = audio_clip(&core, &track_id, &clip);
    assert_eq!((start, len), (960, 480));
    assert!((off - 0.5).abs() < 1e-9);

    // Extending the left edge back shifts the offset toward the file
    // start and clamps at 0 — nothing exists before it.
    cmd(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: Some(0),
            len: None,
        },
    )
    .unwrap();
    let (start, len, off) = audio_clip(&core, &track_id, &clip);
    assert_eq!((start, len), (0, 1440));
    assert_eq!(off, 0.0, "offset clamps at the file start, got {off}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_clip_move_duplicate_delete_and_mute() {
    let dir = temp_dir("acgest");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    let clip = add_audio_clip(&mut core, &track_id, &audio, 0);

    // move_clips shifts the timeline start like any clip.
    cmd(
        &mut core,
        Command::MoveClips {
            clips: vec![clip.clone()],
            delta: 3840,
            track: None,
        },
    )
    .unwrap();
    assert_eq!(audio_clip(&core, &track_id, &clip).0, 3840);

    // set_clip_muted toggles the same `muted` field as pattern clips.
    cmd(
        &mut core,
        Command::SetClipMuted {
            clips: vec![clip.clone()],
            muted: true,
        },
    )
    .unwrap();
    let t = track(&core, &track_id);
    let Clip::AudioClip { muted, .. } = &t.clips[0] else {
        panic!("audio clip")
    };
    assert!(muted);
    cmd(
        &mut core,
        Command::SetClipMuted {
            clips: vec![clip.clone()],
            muted: false,
        },
    )
    .unwrap();

    // duplicate_clips copies takes and placement under a fresh id.
    let v = cmd(
        &mut core,
        Command::DuplicateClips {
            clips: vec![clip.clone()],
            delta: None,
            track: None,
        },
    )
    .unwrap();
    let dup = v["clip_ids"][0].as_str().unwrap().to_string();
    assert_ne!(dup, clip);
    let t = track(&core, &track_id);
    assert_eq!(t.clips.len(), 2);
    let (d_start, d_len, d_off) = audio_clip(&core, &track_id, &dup);
    assert_eq!((d_start, d_len, d_off), (3840 + 3840, 3840, 0.0));
    let Clip::AudioClip { takes, .. } = &t.clips[1] else {
        panic!("audio clip")
    };
    assert_eq!(takes[0].audio, audio);

    // An audio clip moves to another audio track, never to an
    // instrument track (the error lists the audio tracks).
    let other = add_audio_track(&mut core);
    let inst = cmd(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let e = cmd_err(
        &mut core,
        Command::MoveClips {
            clips: vec![dup.clone()],
            delta: 0,
            track: Some(inst),
        },
    )
    .to_string();
    assert!(e.contains(&other) && e.contains("audio tracks"), "{e}");
    cmd(
        &mut core,
        Command::MoveClips {
            clips: vec![dup.clone()],
            delta: -3840,
            track: Some(other.clone()),
        },
    )
    .unwrap();
    assert_eq!(audio_clip(&core, &other, &dup), (3840, 3840, 0.0));
    assert_eq!(track(&core, &track_id).clips.len(), 1);

    // delete_clips removes audio clips like pattern clips.
    cmd(
        &mut core,
        Command::DeleteClips {
            clips: vec![clip, dup],
        },
    )
    .unwrap();
    assert!(track(&core, &track_id).clips.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn make_slot_unique_on_audio_clip_is_a_clear_error() {
    let dir = temp_dir("acuniq");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    let clip = add_audio_clip(&mut core, &track_id, &audio, 0);

    let e = cmd_err(&mut core, Command::MakeSlotUnique { clip });
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("audio clips are not linked"),
        "{}",
        e.message
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undo_add_audio_clip_removes_it() {
    let dir = temp_dir("acundo");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    add_audio_clip(&mut core, &track_id, &audio, 0);
    assert_eq!(track(&core, &track_id).clips.len(), 1);

    cmd(&mut core, Command::Undo {}).unwrap();
    assert!(track(&core, &track_id).clips.is_empty());

    cmd(&mut core, Command::Redo {}).unwrap();
    assert_eq!(track(&core, &track_id).clips.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_clips_appear_in_get_context() {
    let dir = temp_dir("acctx");
    let src = write_wav(&dir, "loop", 96_000);
    let mut core = core_at_120();
    let audio = import_wav(&mut core, &src);
    let track_id = add_audio_track(&mut core);
    let clip = add_audio_clip(&mut core, &track_id, &audio, 3840);

    let ctx = get_context(&core);
    let clips = ctx["project"]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(track_id))
        .unwrap()["clips"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(clips.len(), 1);
    let c = &clips[0];
    assert_eq!(c["id"], json!(clip));
    assert_eq!(c["type"], json!("audio_clip"));
    assert_eq!(c["start"], json!(3840));
    assert_eq!(c["len"], json!(3840));
    assert_eq!(c["muted"], json!(false));
    assert_eq!(c["audio"], json!(audio), "active take's audio id");
    assert_eq!(c["src_offset_sec"], json!(0.0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A valid `audio` map entry + audio track in a raw doc for the
/// materialize garbage test.
fn raw_audio_track(doc: &ProjectDoc) -> (loro::LoroList,) {
    let root = doc.raw_doc().get_map("project");
    let audio = root.ensure_mergeable_map("audio").unwrap();
    let a = audio.insert_container("a1", loro::LoroMap::new()).unwrap();
    a.insert("id", "a1").unwrap();
    a.insert(
        "hash",
        "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
    )
    .unwrap();
    a.insert("name", "loop.wav").unwrap();
    a.insert("sample_rate", 48_000_i64).unwrap();
    a.insert("channels", 2_i64).unwrap();
    a.insert("frames", 96_000_i64).unwrap();
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, loro::LoroMap::new()).unwrap();
    tm.insert("id", "ta").unwrap();
    tm.insert("name", "A").unwrap();
    tm.insert("kind", "audio").unwrap();
    (tm.insert_container("clips", loro::LoroList::new()).unwrap(),)
}

/// Push an `audio_clip` map onto `clips` with take ids `take_ids`;
/// returns the clip map and its takes list for extra fields.
fn raw_audio_clip(
    clips: &loro::LoroList,
    id: &str,
    len: i64,
    take_ids: &[&str],
) -> (loro::LoroMap, Vec<loro::LoroMap>) {
    let cm = clips.push_container(loro::LoroMap::new()).unwrap();
    cm.insert("type", "audio_clip").unwrap();
    cm.insert("id", id).unwrap();
    cm.insert("start", 0_i64).unwrap();
    cm.insert("len", len).unwrap();
    let takes = cm.insert_container("takes", loro::LoroList::new()).unwrap();
    let take_maps: Vec<loro::LoroMap> = take_ids
        .iter()
        .map(|tid| {
            let t = takes.push_container(loro::LoroMap::new()).unwrap();
            t.insert("audio", *tid).unwrap();
            t
        })
        .collect();
    (cm, take_maps)
}

#[test]
fn materialize_drops_garbage_audio_clips() {
    let doc = ProjectDoc::new();
    let (clips,) = raw_audio_track(&doc);

    // No takes list at all.
    let c = clips.push_container(loro::LoroMap::new()).unwrap();
    c.insert("type", "audio_clip").unwrap();
    c.insert("id", "c-no-takes").unwrap();
    c.insert("start", 0_i64).unwrap();
    c.insert("len", 3840_i64).unwrap();
    // Empty takes list.
    let c = clips.push_container(loro::LoroMap::new()).unwrap();
    c.insert("type", "audio_clip").unwrap();
    c.insert("id", "c-empty-takes").unwrap();
    c.insert("start", 0_i64).unwrap();
    c.insert("len", 3840_i64).unwrap();
    c.insert_container("takes", loro::LoroList::new()).unwrap();
    // The only take points at an audio id that is not in project.audio.
    raw_audio_clip(&clips, "c-ghost", 3840, &["ghost"]);
    // len 0.
    raw_audio_clip(&clips, "c-zerolen", 0, &["a1"]);
    // A pattern clip on an audio track.
    let c = clips.push_container(loro::LoroMap::new()).unwrap();
    c.insert("type", "pattern_clip").unwrap();
    c.insert("id", "c-wrongkind").unwrap();
    c.insert("slot", "s1").unwrap();
    c.insert("start", 0_i64).unwrap();
    c.insert("len", 3840_i64).unwrap();

    // Mixed takes: the dangling one drops, the good one keeps the clip.
    raw_audio_clip(&clips, "c-mixed", 3840, &["ghost", "a1"]);
    // Everything clampable: active out of range, negative and NaN
    // src_offset_sec, out-of-range gain_db, negative fades.
    let (c, take_maps) = raw_audio_clip(&clips, "c-clamps", 3840, &["a1"]);
    c.insert("active", 7_i64).unwrap();
    c.insert("gain_db", -70.0_f64).unwrap();
    c.insert("fade_in", -10_i64).unwrap();
    c.insert("fade_out", -10_i64).unwrap();
    take_maps[0].insert("src_offset_sec", -1.5_f64).unwrap();
    // A NaN src_offset and NaN gain in another clip.
    let (c, take_maps) = raw_audio_clip(&clips, "c-nan", 3840, &["a1"]);
    c.insert("gain_db", f64::NAN).unwrap();
    take_maps[0].insert("src_offset_sec", f64::NAN).unwrap();

    // An audio clip on an instrument track → the whole clip drops.
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let im = tracks.insert_container(1, loro::LoroMap::new()).unwrap();
    im.insert("id", "ti").unwrap();
    im.insert("name", "I").unwrap();
    im.insert("kind", "instrument").unwrap();
    let inst = im
        .insert_container("instrument", loro::LoroMap::new())
        .unwrap();
    inst.insert("type", "sampler").unwrap();
    let mode = inst.insert_container("mode", loro::LoroMap::new()).unwrap();
    mode.insert("type", "kit").unwrap();
    mode.insert_container("pads", loro::LoroList::new())
        .unwrap();
    let iclips = im.insert_container("clips", loro::LoroList::new()).unwrap();
    raw_audio_clip(&iclips, "c-on-inst", 3840, &["a1"]);
    doc.raw_doc().commit();

    let m = doc.materialize();
    let audio_track = &m.project.tracks[0];
    let ids: Vec<&str> = audio_track
        .clips
        .iter()
        .map(|c| match c {
            Clip::AudioClip { id, .. } => id.as_str(),
            Clip::PatternClip { id, .. } => id.as_str(),
        })
        .collect();
    assert_eq!(
        ids,
        vec!["c-mixed", "c-clamps", "c-nan"],
        "only usable audio clips survive: {ids:?}"
    );
    // c-mixed kept only the take pointing at a real audio id.
    let Clip::AudioClip { takes, .. } = &audio_track.clips[0] else {
        panic!("audio clip")
    };
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].audio, "a1");
    // c-clamps: every hostile field repaired.
    let Clip::AudioClip {
        takes,
        active,
        gain_db,
        fade_in,
        fade_out,
        ..
    } = &audio_track.clips[1]
    else {
        panic!("audio clip")
    };
    assert_eq!(*active, 0, "active 7 with 1 take clamps to 0");
    assert_eq!(takes[0].src_offset_sec, 0.0, "negative offset clamps to 0");
    assert_eq!(*gain_db, -60.0, "gain below the -60 dB floor clamps to it");
    assert_eq!(*fade_in, 0);
    assert_eq!(*fade_out, 0);
    // c-nan: NaN src_offset_sec and gain_db clamp to 0.
    let Clip::AudioClip { takes, gain_db, .. } = &audio_track.clips[2] else {
        panic!("audio clip")
    };
    assert_eq!(takes[0].src_offset_sec, 0.0, "NaN offset clamps to 0");
    assert_eq!(*gain_db, 0.0, "NaN gain clamps to 0");
    // The instrument track kept no clips.
    assert!(
        m.project.tracks[1].clips.is_empty(),
        "audio clip on instrument track dropped"
    );
    assert!(!m.warnings.is_empty(), "warnings: {:?}", m.warnings);
}

// ---------- recording: arm/monitor, transport, land_recording ----------

/// Like `write_wav` but mixes a seed into the samples so two same-length
/// takes hash differently (the take stack needs distinct audio ids).
fn write_wav_seeded(dir: &Path, name: &str, frames: u32, seed: i16) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        let s = ((i as i16).wrapping_mul(97) % 1000).wrapping_add(seed);
        w.write_sample(s).unwrap();
        w.write_sample(-s).unwrap();
    }
    w.finalize().unwrap();
    path
}

fn add_instrument_track(core: &mut Core) -> String {
    cmd(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The (takes, active) of the track's only audio clip.
fn only_clip_takes(core: &Core, track_id: &str) -> (Vec<rdaw_core::Take>, usize) {
    let t = track(core, track_id);
    assert_eq!(t.clips.len(), 1, "expected exactly one clip");
    let Clip::AudioClip { takes, active, .. } = &t.clips[0] else {
        panic!("audio clip")
    };
    (takes.clone(), *active)
}

#[test]
fn set_track_arm_and_monitor_audio_tracks_only() {
    let mut core = Core::new();
    let kit = add_instrument_track(&mut core);
    let audio = add_audio_track(&mut core);

    let r = core
        .dispatch(
            Command::SetTrackArm {
                track: audio.clone(),
                arm: true,
            },
            origin(),
        )
        .unwrap();
    assert!(r.changed);
    assert_eq!(r.value["arm"], json!(true));
    assert_eq!(
        track(&core, &audio).kind,
        TrackKind::Audio {
            arm: true,
            monitor: false
        }
    );

    let r = core
        .dispatch(
            Command::SetTrackMonitor {
                track: audio.clone(),
                monitor: true,
            },
            origin(),
        )
        .unwrap();
    assert!(r.changed);
    assert_eq!(
        track(&core, &audio).kind,
        TrackKind::Audio {
            arm: true,
            monitor: true
        }
    );

    // Same value is a no-op (changed:false, no undo step).
    let r = core
        .dispatch(
            Command::SetTrackArm {
                track: audio.clone(),
                arm: true,
            },
            origin(),
        )
        .unwrap();
    assert!(!r.changed);

    // An instrument track errors and names the audio track ids.
    for c in [
        Command::SetTrackArm {
            track: kit.clone(),
            arm: true,
        },
        Command::SetTrackMonitor {
            track: kit.clone(),
            monitor: true,
        },
    ] {
        let name = c.name().to_string();
        let e = core.dispatch(c, origin()).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{name}");
        assert!(e.message.contains("instrument track"), "{name}: {e}");
        assert!(e.message.contains(&audio), "{name}: {e}");
    }
    // An unknown id lists every track.
    let e = cmd_err(
        &mut core,
        Command::SetTrackArm {
            track: "nope".to_string(),
            arm: true,
        },
    );
    assert!(e.message.contains(&audio), "{e}");
    assert!(e.message.contains(&kit), "{e}");

    // Undoable like other track settings.
    core.dispatch(Command::Undo {}, origin()).unwrap();
    core.dispatch(Command::Undo {}, origin()).unwrap();
    assert_eq!(
        track(&core, &audio).kind,
        TrackKind::Audio {
            arm: false,
            monitor: false
        }
    );
}

#[test]
fn start_stop_recording_is_transport_state_only() {
    let mut core = Core::new();
    let audio = add_audio_track(&mut core);

    // Nothing armed: the error says to arm and lists the audio tracks.
    let e = cmd_err(&mut core, Command::StartRecording {});
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("set_track_arm"), "{e}");
    assert!(e.message.contains(&audio), "{e}");

    cmd(
        &mut core,
        Command::SetTrackArm {
            track: audio.clone(),
            arm: true,
        },
    )
    .unwrap();
    cmd(&mut core, Command::SetPlayhead { ticks: 480 }).unwrap();
    let undo_before = core.undo_count();

    let v = cmd(&mut core, Command::StartRecording {}).unwrap();
    assert_eq!(v["start_tick"], json!(480));
    assert_eq!(v["tracks"], json!([audio.clone()]));
    assert_eq!(v["playing"], json!(true));

    let t = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["recording"]["start_tick"], json!(480));
    assert_eq!(t["recording"]["tracks"], json!([audio.clone()]));
    assert_eq!(t["playing"], json!(true));

    // A second start errors until the take is stopped.
    let e = cmd_err(&mut core, Command::StartRecording {});
    assert!(e.message.contains("already recording"), "{e}");

    let v = cmd(&mut core, Command::StopRecording {}).unwrap();
    assert_eq!(v["start_tick"], json!(480));
    assert_eq!(v["tracks"], json!([audio.clone()]));

    let t = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["recording"], serde_json::Value::Null);
    // Playback state is a separate transport call — recording stop
    // leaves it running.
    assert_eq!(t["playing"], json!(true));

    let e = cmd_err(&mut core, Command::StopRecording {});
    assert!(e.message.contains("not recording"), "{e}");

    // Transport commands never record an undo step.
    assert_eq!(core.undo_count(), undo_before);
}

#[test]
fn land_recording_stacks_takes_and_undoes_one_step() {
    let dir = temp_dir("land-stack");
    // 48000 frames @ 48 kHz = 1 s = 1920 ticks at 120 BPM.
    let w1 = write_wav_seeded(&dir, "take1", 48_000, 11);
    let w2 = write_wav_seeded(&dir, "take2", 48_000, 77);

    let mut core = core_at_120();
    let tr = add_audio_track(&mut core);
    let undo_before = core.undo_count();

    let r1 = core.land_recording(&tr, 0, &w1, &origin()).unwrap();
    let clip = r1.value["clip"].as_str().unwrap().to_string();
    let audio1 = r1.value["audio"].as_str().unwrap().to_string();
    assert_eq!(r1.value["take"], json!(0));
    assert_eq!(audio_clip(&core, &tr, &clip), (0, 1920, 0.0));
    // One land = ONE undo step (audio entry + clip land together).
    assert_eq!(core.undo_count(), undo_before + 1);

    let r2 = core.land_recording(&tr, 0, &w2, &origin()).unwrap();
    assert_eq!(core.undo_count(), undo_before + 2);
    assert_eq!(r2.value["clip"].as_str().unwrap(), clip);
    assert_eq!(r2.value["take"], json!(1));
    let audio2 = r2.value["audio"].as_str().unwrap().to_string();
    assert_ne!(audio1, audio2, "distinct bytes → distinct audio ids");

    // One clip with two takes; the new take is active.
    let (takes, active) = only_clip_takes(&core, &tr);
    assert_eq!(takes.len(), 2);
    assert_eq!(active, 1);
    assert_eq!(takes[0].audio, audio1);
    assert_eq!(takes[1].audio, audio2);
    assert_eq!(takes[1].src_offset_sec, 0.0);

    // set_active_take flips which take sounds; same value no-ops.
    let r = core
        .dispatch(
            Command::SetActiveTake {
                clip: clip.clone(),
                take: 0,
            },
            origin(),
        )
        .unwrap();
    assert!(r.changed);
    assert_eq!(only_clip_takes(&core, &tr).1, 0);
    let r = core
        .dispatch(
            Command::SetActiveTake {
                clip: clip.clone(),
                take: 0,
            },
            origin(),
        )
        .unwrap();
    assert!(!r.changed);
    let e = cmd_err(
        &mut core,
        Command::SetActiveTake {
            clip: clip.clone(),
            take: 2,
        },
    );
    assert!(e.message.contains("0 to 1"), "{e}");
    assert!(e.message.contains("2 takes"), "{e}");

    // Undo the take flip first — the land's undo is next.
    core.dispatch(Command::Undo {}, origin()).unwrap();
    let (_, active) = only_clip_takes(&core, &tr);
    assert_eq!(active, 1, "undo of set_active_take(0) restores take 1");
    core.dispatch(Command::Undo {}, origin()).unwrap();
    // The land undid: only the second take (and its audio entry)
    // is gone — the first take and clip remain.
    let (takes, active) = only_clip_takes(&core, &tr);
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].audio, audio1);
    assert_eq!(active, 0);
    assert_eq!(core.project().audio.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn land_recording_new_clip_offsets_and_source_untouched() {
    let dir = temp_dir("land-new");
    let w1 = write_wav_seeded(&dir, "vox", 48_000, 3); // 1 s
    let w2 = write_wav_seeded(&dir, "vox2", 96_000, 42); // 2 s
    let before = std::fs::read(&w1).unwrap();

    let mut core = core_at_120();
    let kit = add_instrument_track(&mut core);
    let tr = add_audio_track(&mut core);

    // Landing on an instrument track errors naming the audio tracks.
    let e = core.land_recording(&kit, 0, &w1, &origin()).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&tr), "{e}");

    // Empty range → a new clip at start_tick, take 0.
    let r = core.land_recording(&tr, 3840, &w1, &origin()).unwrap();
    let clip = r.value["clip"].as_str().unwrap().to_string();
    assert_eq!(r.value["take"], json!(0));
    assert_eq!(audio_clip(&core, &tr, &clip), (3840, 1920, 0.0));
    // The source file is never modified — non-destructive.
    assert_eq!(std::fs::read(&w1).unwrap(), before);
    // The blob landed under its hash in the media dir.
    let a = &core.project().audio[r.value["audio"].as_str().unwrap()];
    assert_eq!(a.name, "vox.wav");
    assert_eq!(a.frames, 48_000);

    // A recording that starts before the clip and runs past its end
    // overlaps → stacks a take whose src_offset keeps file 0 at the
    // recording's start (960 ticks = 0.5 s at 120 BPM), and the clip
    // extends to the recording's end.
    let r = core.land_recording(&tr, 2880, &w2, &origin()).unwrap();
    assert_eq!(r.value["clip"].as_str().unwrap(), clip);
    assert_eq!(r.value["take"], json!(1));
    let (start, len, off) = audio_clip(&core, &tr, &clip);
    assert_eq!(start, 3840);
    assert_eq!(len, 6720 - 3840, "clip extends to the recording's end");
    assert_eq!(off, 0.5);

    // An adjacent range does not overlap — a second clip is created.
    let r = core.land_recording(&tr, 6720, &w1, &origin()).unwrap();
    assert_ne!(r.value["clip"].as_str().unwrap(), clip);
    assert_eq!(track(&core, &tr).clips.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn land_recording_mid_clip_punch_in_makes_a_new_aligned_clip() {
    let dir = temp_dir("land-punch");
    // 120 BPM: 1 bar = 2 s. An 8 s WAV spans exactly 4 bars
    // [3840, 19200); a 1 s WAV spans 1920 ticks.
    let w_clip = write_wav_seeded(&dir, "bed", 384_000, 5);
    let w_take = write_wav_seeded(&dir, "punch", 48_000, 9);

    let mut core = core_at_120();
    let tr = add_audio_track(&mut core);
    let r = core.land_recording(&tr, 3840, &w_clip, &origin()).unwrap();
    let clip = r.value["clip"].as_str().unwrap().to_string();
    assert_eq!(audio_clip(&core, &tr, &clip), (3840, 4 * 3840, 0.0));

    // A recording starting mid-clip never stacks (its take could not
    // stay aligned): it lands as a new clip at its own start.
    let r = core
        .land_recording(&tr, 3 * 3840, &w_take, &origin())
        .unwrap();
    let new_clip = r.value["clip"].as_str().unwrap().to_string();
    assert_ne!(new_clip, clip);
    assert_eq!(r.value["take"], json!(0));
    assert_eq!(audio_clip(&core, &tr, &new_clip), (3 * 3840, 1920, 0.0));

    // The original clip is untouched: still one take.
    let t = track(&core, &tr);
    assert_eq!(t.clips.len(), 2);
    let old = t
        .clips
        .iter()
        .find(|c| matches!(c, Clip::AudioClip { id, .. } if *id == clip))
        .unwrap();
    let Clip::AudioClip { takes, active, .. } = old else {
        panic!("audio clip")
    };
    assert_eq!(takes.len(), 1);
    assert_eq!(*active, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

/// C-295: with no real audio output attached (`audible` unset), `play`
/// still plays but answers `audible:false` plus a `hint` pointing at
/// `render_and_analyze` — the same for `get_transport`. Once the host
/// injects a real output (`set_audible(true)`), both report
/// `audible:true` with no hint.
#[test]
fn play_reports_not_audible_without_output() {
    let mut core = Core::new();

    let v = cmd(&mut core, Command::Play {}).unwrap();
    assert_eq!(v["playing"], json!(true), "{v}");
    assert_eq!(v["audible"], json!(false), "{v}");
    assert!(
        v["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("render_and_analyze"),
        "{v}"
    );
    let t = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["playing"], json!(true), "{t}");
    assert_eq!(t["audible"], json!(false), "{t}");
    assert!(
        t["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("render_and_analyze"),
        "{t}"
    );

    // Host injected a real output: audible:true, no hint anywhere.
    core.set_audible(true);
    let v = cmd(&mut core, Command::Play {}).unwrap();
    assert_eq!(v["playing"], json!(true), "{v}");
    assert_eq!(v["audible"], json!(true), "{v}");
    assert_eq!(v["hint"], Value::Null, "{v}");
    let t = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["audible"], json!(true), "{t}");
    assert_eq!(t["hint"], Value::Null, "{t}");
}

#[test]
fn replace_audio_updates_entry_keeps_clips_and_undoes() {
    let dir = temp_dir("replace_audio");
    let v1 = write_wav(&dir, "stem_v1", 96_000);
    let v2 = write_wav(&dir, "stem_v2", 48_000);
    let mut core = core_at_120();

    let audio_id = import_wav(&mut core, &v1);
    let track_id = add_audio_track(&mut core);
    let clip_id = add_audio_clip(&mut core, &track_id, &audio_id, 3840);
    let origin = || Origin::User("tester".to_string());

    let before = core.project().audio.get(&audio_id).unwrap().clone();
    assert_eq!(before.name, "stem_v1.wav");
    assert_eq!(before.frames, 96_000);

    // Replace with v2: keeps id, order, clip id and position; updates hash, name, frames.
    let res = core
        .dispatch(
            Command::ReplaceAudio {
                audio: audio_id.clone(),
                path: v2.to_string_lossy().into_owned(),
            },
            origin(),
        )
        .expect("replace_audio");
    assert!(res.changed);
    assert_eq!(res.value["audio_id"], json!(audio_id));
    assert_eq!(res.value["frames"], json!(48_000));

    let after = core.project().audio.get(&audio_id).unwrap().clone();
    assert_eq!(after.id, before.id);
    assert_eq!(after.order, before.order);
    assert_ne!(after.hash, before.hash);
    assert_eq!(after.name, "stem_v2.wav");
    assert_eq!(after.frames, 48_000);
    assert_eq!(
        audio_clip(&core, &track_id, &clip_id),
        (3840, 3840, 0.0),
        "clip keeps its id, start and length"
    );

    // Replacing with the exact same bytes is a no-op (changed: false, no undo step).
    let noop = core
        .dispatch(
            Command::ReplaceAudio {
                audio: audio_id.clone(),
                path: v2.to_string_lossy().into_owned(),
            },
            origin(),
        )
        .expect("replace_audio same bytes");
    assert!(!noop.changed);

    // Bytes matching ANOTHER imported audio entry still replace this entry (no dedup).
    let other_id = import_wav(&mut core, &v1);
    assert_ne!(other_id, audio_id);
    let reuse = core
        .dispatch(
            Command::ReplaceAudio {
                audio: audio_id.clone(),
                path: v1.to_string_lossy().into_owned(),
            },
            origin(),
        )
        .expect("replace_audio with bytes matching another entry");
    assert!(reuse.changed);
    assert_eq!(
        core.project().audio.get(&audio_id).unwrap().hash,
        before.hash
    );

    // Undo restores v2, then another undo removes other_id, then undo restores v1.
    cmd(&mut core, Command::Undo {}).unwrap();
    assert_eq!(
        core.project().audio.get(&audio_id).unwrap().hash,
        after.hash
    );
    cmd(&mut core, Command::Undo {}).unwrap(); // undo import other_id
    cmd(&mut core, Command::Undo {}).unwrap(); // undo first replace_audio
    let restored = core.project().audio.get(&audio_id).unwrap().clone();
    assert_eq!(restored.hash, before.hash);
    assert_eq!(restored.name, before.name);
    assert_eq!(restored.frames, before.frames);

    // Unknown audio id lists valid ids with names.
    let e = cmd_err(
        &mut core,
        Command::ReplaceAudio {
            audio: "ghost".to_string(),
            path: v2.to_string_lossy().into_owned(),
        },
    );
    assert!(e.message.contains(&audio_id), "{}", e.message);
    assert!(e.message.contains("stem_v1.wav"), "{}", e.message);

    // Non-existent path errors clearly.
    let e = cmd_err(
        &mut core,
        Command::ReplaceAudio {
            audio: audio_id.clone(),
            path: dir.join("missing.wav").to_string_lossy().into_owned(),
        },
    );
    assert!(e.message.contains("not an existing file"), "{}", e.message);

    let _ = std::fs::remove_dir_all(&dir);
}
