//! M8-1 tests (C-164): the Slicer instrument — `set_instrument` preset
//! `"slicer"` with an imported `audio` arg, `set_slice_markers`
//! validation + one-step undo, materialize repair of untrusted remote
//! ops, and save/open round-trips. No engine sound yet — model only.

use loro::{LoroList, LoroMap, LoroMovableList};
use rdaw_core::{
    AutoSliceMethod, Command, Core, CoreError, Instrument, Origin, Pad, PadMode, ProjectDoc, Query,
    SamplerMode, TrackKind, SLICER_EDGE_MS, SLICER_ROOT_DEFAULT,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-slicer-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

/// A 48kHz stereo i16 WAV at `dir/<name>.wav` — `frames`/48000 seconds.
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

fn import_audio(core: &mut Core, dir: &Path, name: &str, frames: u32) -> String {
    let src = write_wav(dir, name, frames);
    cmd(
        core,
        Command::ImportAudio {
            path: src.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn add_track(core: &mut Core) -> String {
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

fn set_slicer(core: &mut Core, track: &str, audio: &str) {
    cmd(
        core,
        Command::SetInstrument {
            track: track.to_string(),
            preset: "slicer".to_string(),
            audio: Some(audio.to_string()),
        },
    )
    .unwrap();
}

/// `(audio, markers_sec, root_key)` of the track's slicer instrument.
fn slicer(core: &Core, track_id: &str) -> (String, Vec<f64>, u8) {
    let p = core.project();
    let t = p
        .tracks
        .iter()
        .find(|t| t.id == track_id)
        .expect("track exists");
    let TrackKind::Instrument { instrument } = &t.kind else {
        panic!("expected an instrument track, got {:?}", t.kind)
    };
    let Instrument::Slicer {
        audio,
        markers_sec,
        root_key,
        ..
    } = instrument
    else {
        panic!("expected a slicer, got {instrument:?}")
    };
    (audio.clone(), markers_sec.clone(), *root_key)
}

fn set_markers(core: &mut Core, track: &str, markers: &[f64]) -> Result<Value, CoreError> {
    cmd(
        core,
        Command::SetSliceMarkers {
            track: track.to_string(),
            markers_sec: markers.to_vec(),
        },
    )
}

#[test]
fn set_instrument_slicer_needs_valid_audio() {
    let dir = temp_dir("slicer-audio");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "break", 96_000);
    let tid = add_track(&mut core);

    // Missing `audio` → error that names the arg and lists valid ids.
    let e = cmd_err(
        &mut core,
        Command::SetInstrument {
            track: tid.clone(),
            preset: "slicer".to_string(),
            audio: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("\"audio\""), "{}", e.message);
    assert!(
        e.message.contains(&audio_id),
        "the error must list the valid audio id: {}",
        e.message
    );

    // Unknown `audio` → same fix path.
    let e = cmd_err(
        &mut core,
        Command::SetInstrument {
            track: tid.clone(),
            preset: "slicer".to_string(),
            audio: Some("nope".to_string()),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&audio_id), "{}", e.message);

    // `audio` on a non-slicer preset → error saying to omit it.
    let e = cmd_err(
        &mut core,
        Command::SetInstrument {
            track: tid.clone(),
            preset: "808".to_string(),
            audio: Some(audio_id.clone()),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("omit"), "{}", e.message);

    // Valid call → one slice (whole file) at root 36.
    let v = cmd(
        &mut core,
        Command::SetInstrument {
            track: tid.clone(),
            preset: "slicer".to_string(),
            audio: Some(audio_id.clone()),
        },
    )
    .unwrap();
    assert_eq!(v["instrument"]["type"], json!("slicer"));
    assert_eq!(v["instrument"]["audio"], json!(audio_id));
    assert_eq!(v["instrument"]["markers_sec"], json!([0.0]));
    assert_eq!(v["instrument"]["root_key"], json!(SLICER_ROOT_DEFAULT));

    let (audio, markers, root) = slicer(&core, &tid);
    assert_eq!(audio, audio_id);
    assert_eq!(markers, vec![0.0]);
    assert_eq!(root, 36);

    // get_track and get_context expose it too.
    let g = core.query(Query::GetTrack { track: tid.clone() }).unwrap();
    assert_eq!(
        g["track"]["kind"]["instrument"]["type"],
        json!("slicer"),
        "get_track must show the slicer: {g:?}"
    );
    let ctx = core.query(Query::GetContext { full: Some(true) }).unwrap();
    let shown = ctx["project"]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(tid))
        .unwrap();
    assert_eq!(
        shown["kind"]["instrument"]["type"],
        json!("slicer"),
        "get_context must show the slicer: {shown:?}"
    );

    // list_instruments_and_presets lists it as its own kind.
    let lp = core.query(Query::ListInstrumentsAndPresets {}).unwrap();
    let slicer_kind = lp["instruments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == json!("slicer"))
        .expect("a slicer kind");
    assert!(
        slicer_kind["presets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == json!("slicer")),
        "the slicer kind must list the slicer preset: {slicer_kind:?}"
    );

    // add_track cannot take the preset — it has no audio arg.
    let e = cmd_err(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("slicer".to_string()),
            name: None,
            index: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("set_instrument"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn set_slice_markers_roundtrip_and_one_undo_step() {
    let dir = temp_dir("slicer-roundtrip");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "amen", 96_000); // 2.0 s
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    let undo_before = core.undo_count();
    let v = set_markers(&mut core, &tid, &[0.0, 0.5, 1.25]).unwrap();
    assert_eq!(v["track_id"], json!(tid));
    assert_eq!(v["slices"], json!(3));
    assert_eq!(v["markers_sec"], json!([0.0, 0.5, 1.25]));
    let (_, markers, _) = slicer(&core, &tid);
    assert_eq!(markers, vec![0.0, 0.5, 1.25]);
    assert_eq!(core.undo_count(), undo_before + 1, "one undo step");

    // The same list is a no-op.
    let before = core.undo_count();
    let r = core
        .dispatch(
            Command::SetSliceMarkers {
                track: tid.clone(),
                markers_sec: vec![0.0, 0.5, 1.25],
            },
            origin(),
        )
        .unwrap();
    assert!(!r.changed, "identical markers are a no-op");
    assert_eq!(core.undo_count(), before, "no undo step on a no-op");

    // One undo restores [0.0].
    cmd(&mut core, Command::Undo {}).unwrap();
    let (_, markers, _) = slicer(&core, &tid);
    assert_eq!(markers, vec![0.0], "one undo restores the old markers");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn set_slice_markers_rejects_unsorted_out_of_range_and_too_many() {
    let dir = temp_dir("slicer-bad");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000); // 2.0 s
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    // Unsorted and duplicated lists error with the fix, never re-sort.
    for bad in [vec![0.5, 0.2], vec![0.5, 0.5], vec![1.0, 0.4, 0.4]] {
        let e = set_markers(&mut core, &tid, &bad).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains("sort ascending") && e.message.contains("duplicates"),
            "the error must say to sort and dedupe: {}",
            e.message
        );
    }

    // Negative, NaN-free but past the duration, and exactly at it.
    for bad in [vec![-0.1, 0.5], vec![0.0, 2.0], vec![0.0, 9.9]] {
        let e = set_markers(&mut core, &tid, &bad).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains("duration"),
            "the error must name the audio duration: {}",
            e.message
        );
    }

    // Empty → at least one slice is required.
    let e = set_markers(&mut core, &tid, &[]).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("at least one"), "{}", e.message);

    // 93 markers on root 36 → max is 92 (36 + 92 = 128 > 127).
    let many: Vec<f64> = (0..93).map(|i| i as f64 * 0.02).collect();
    let e = set_markers(&mut core, &tid, &many).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("92"),
        "the error names the max: {}",
        e.message
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn set_slice_markers_on_kit_track_errors() {
    let mut core = Core::new(); // ships a "Drums" kit track
    let p = core.project();
    let kit = p
        .tracks
        .iter()
        .find(|t| {
            matches!(
                &t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Sampler { .. },
                }
            )
        })
        .expect("the default project ships a kit track")
        .id
        .clone();

    let e = set_markers(&mut core, &kit, &[0.0, 0.5]).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("kit sampler"),
        "the error names the actual instrument: {}",
        e.message
    );
    assert!(
        e.message.contains("set_instrument") && e.message.contains("slicer"),
        "the error says to set_instrument slicer first: {}",
        e.message
    );
}

/// Writes a slicer instrument onto a pushed track map — the shape a
/// hostile/buggy remote peer could produce.
fn put_slicer(tracks: &LoroMovableList, id: &str, audio: &str, markers: &[f64], root_key: i64) {
    let tm = tracks.push_container(LoroMap::new()).unwrap();
    tm.insert("id", id).unwrap();
    tm.insert("name", "S").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "slicer").unwrap();
    im.insert("audio", audio).unwrap();
    let ml = im.insert_container("markers_sec", LoroList::new()).unwrap();
    for m in markers {
        ml.push(*m).unwrap();
    }
    im.insert("root_key", root_key).unwrap();
    im.insert_container("params", LoroMap::new()).unwrap();
}

#[test]
fn materialize_sanitizes_bad_remote_markers() {
    let doc = ProjectDoc::new();
    let raw = doc.raw_doc();
    let root = raw.get_map("project");
    // A 1-second file.
    let audio = root.ensure_mergeable_map("audio").unwrap();
    let am = audio.insert_container("a1", LoroMap::new()).unwrap();
    am.insert("id", "a1").unwrap();
    am.insert("hash", "b".repeat(64)).unwrap();
    am.insert("name", "loop.wav").unwrap();
    am.insert("sample_rate", 48_000_i64).unwrap();
    am.insert("channels", 2_i64).unwrap();
    am.insert("frames", 48_000_i64).unwrap();

    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    // t1: negative, unsorted, duplicate, past-the-end and NaN markers.
    put_slicer(
        &tracks,
        "t1",
        "a1",
        &[0.8, -0.5, 0.2, 0.2, 2.5, f64::NAN],
        36,
    );
    // t2: root 120 caps the list at 8 slices (120 + i <= 127).
    let ten: Vec<f64> = (0..10).map(|i| i as f64 * 0.05).collect();
    put_slicer(&tracks, "t2", "a1", &ten, 120);
    // t3: a dangling audio id keeps the instrument with a warning.
    put_slicer(&tracks, "t3", "ghost", &[0.0], 36);
    raw.commit();

    let m = doc.materialize();
    assert_eq!(m.project.tracks.len(), 3, "no track is dropped");

    let TrackKind::Instrument {
        instrument:
            Instrument::Slicer {
                audio,
                markers_sec,
                root_key,
                ..
            },
    } = &m.project.tracks[0].kind
    else {
        panic!("t1 must stay a slicer: {:?}", m.project.tracks[0].kind)
    };
    assert_eq!(audio, "a1");
    assert_eq!(
        markers_sec,
        &vec![0.2, 0.8],
        "negative, NaN, past-end and duplicates are dropped, the rest sorts"
    );
    assert_eq!(*root_key, 36);

    let TrackKind::Instrument {
        instrument: Instrument::Slicer {
            markers_sec: m2, ..
        },
    } = &m.project.tracks[1].kind
    else {
        panic!("t2 must stay a slicer")
    };
    assert_eq!(m2.len(), 8, "root 120 caps at 8 slices: {m2:?}");

    let TrackKind::Instrument {
        instrument: Instrument::Slicer { audio: a3, .. },
    } = &m.project.tracks[2].kind
    else {
        panic!("t3 must stay a slicer")
    };
    assert_eq!(a3, "ghost", "a dangling audio id is kept, not dropped");

    for needle in [
        "finite",
        "not in project.audio",
        "cap",
        "not strictly increasing",
    ] {
        assert!(
            m.warnings.iter().any(|w| w.contains(needle)),
            "a warning must mention {needle}: {:?}",
            m.warnings
        );
    }
}

/// A 48kHz mono i16 WAV of exponentially decaying noise bursts —
/// `hits` as `(start_sec, peak amplitude)` — over a −70 dBFS floor,
/// so `auto_slice` `"transients"` has real transients to find. Same
/// constructions as the analysis truth tests (golden-ratio weyl
/// floor, `add_burst` clicks).
fn write_hits_wav(dir: &Path, name: &str, hits: &[(f64, f64)], secs: f64) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let frames = (secs * 48_000.0) as usize;
    let mut pcm: Vec<f64> = (0..frames)
        .map(|i| {
            let h = (i as u32).wrapping_mul(2_654_435_761);
            f64::from(3.16e-4 * ((h >> 8) as f32 / 8_388_608.0 - 1.0))
        })
        .collect();
    for (k, &(start, amp)) in hits.iter().enumerate() {
        let t0 = (start * 48_000.0) as usize;
        // 5 ms burst, 1.5 ms decay constant — a percussive click.
        for i in 0..(0.005 * 48_000.0) as usize {
            let h = (i as u32).wrapping_mul(747_796_405).wrapping_add(k as u32);
            let n = f64::from((h >> 8) as f32 / 8_388_608.0 - 1.0);
            if let Some(s) = pcm.get_mut(t0 + i) {
                *s += amp * n * (-(i as f64) / 72.0).exp();
            }
        }
    }
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for s in pcm {
        w.write_sample((s.clamp(-1.0, 1.0) * f64::from(i16::MAX)) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

fn auto_slice(
    core: &mut Core,
    track: &str,
    method: AutoSliceMethod,
    sensitivity: Option<f64>,
    count: Option<u32>,
) -> Result<Value, CoreError> {
    cmd(
        core,
        Command::AutoSlice {
            track: track.to_string(),
            method,
            sensitivity,
            count,
        },
    )
}

#[test]
fn auto_slice_transients_within_5ms() {
    let dir = temp_dir("autoslice-transients");
    let mut core = Core::new();
    // Seven hits, varied amplitudes, off the grid, none at 0.
    let hits = [
        (0.183, 0.8),
        (0.437, 0.45),
        (0.782, 0.65),
        (1.121, 0.35),
        (1.467, 0.75),
        (1.834, 0.5),
        (2.195, 0.6),
    ];
    let src = write_hits_wav(&dir, "break", &hits, 2.6);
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
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    let v = auto_slice(&mut core, &tid, AutoSliceMethod::Transients, None, None).unwrap();
    assert_eq!(v["method"], json!("transients"));
    assert_eq!(v["truncated"], json!(false));
    let markers: Vec<f64> = v["markers_sec"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_f64().unwrap())
        .collect();
    assert_eq!(
        markers.len(),
        hits.len(),
        "one marker per hit, no extras: {markers:?}"
    );
    for &(t, _) in &hits {
        let err = markers
            .iter()
            .map(|&m| (m - t).abs())
            .fold(f64::MAX, f64::min);
        assert!(
            err <= 0.005,
            "no marker within 5 ms of hit {t}: {markers:?}"
        );
    }
    for &m in &markers {
        let err = hits
            .iter()
            .map(|&(t, _)| (m - t).abs())
            .fold(f64::MAX, f64::min);
        assert!(err <= 0.005, "marker {m} is > 5 ms off a hit: {markers:?}");
    }
    let (_, doc_markers, _) = slicer(&core, &tid);
    assert_eq!(doc_markers, markers, "the doc holds the reply's markers");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_slice_grid_evenly_spaced() {
    let dir = temp_dir("autoslice-grid");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000); // 2.0 s
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    let v = auto_slice(&mut core, &tid, AutoSliceMethod::Grid, None, Some(8)).unwrap();
    assert_eq!(v["method"], json!("grid"));
    assert!(
        v.get("truncated").is_none(),
        "grid has no truncated field: {v}"
    );
    assert_eq!(v["slices"], json!(8));
    let markers: Vec<f64> = v["markers_sec"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_f64().unwrap())
        .collect();
    assert_eq!(markers.len(), 8);
    let dur = 96_000f64 / 48_000.0;
    let step = dur / 8.0;
    for (i, &m) in markers.iter().enumerate() {
        assert!(
            (m - i as f64 * step).abs() <= 1e-6,
            "marker {i} = {m}, expected {}",
            i as f64 * step
        );
    }
    for w in markers.windows(2) {
        assert!(
            (w[1] - w[0] - step).abs() <= 1e-6,
            "spacing {} ≠ {step}",
            w[1] - w[0]
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_slice_is_one_undo_step() {
    let dir = temp_dir("autoslice-undo");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000); // 2.0 s
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);
    set_markers(&mut core, &tid, &[0.0, 0.25]).unwrap();

    let undo_before = core.undo_count();
    auto_slice(&mut core, &tid, AutoSliceMethod::Grid, None, Some(4)).unwrap();
    assert_eq!(
        core.undo_count(),
        undo_before + 1,
        "auto_slice is one undo step"
    );
    let (_, markers, _) = slicer(&core, &tid);
    assert_eq!(markers.len(), 4);

    cmd(&mut core, Command::Undo {}).unwrap();
    let (_, markers, _) = slicer(&core, &tid);
    assert_eq!(
        markers,
        vec![0.0, 0.25],
        "one undo restores the previous markers exactly"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_slice_errors_are_fixable() {
    let dir = temp_dir("autoslice-errors");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000);
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    // A kit track → the same error set_slice_markers gives: it names
    // the actual instrument and lists the slicer track ids.
    let kit = core
        .project()
        .tracks
        .iter()
        .find(|t| {
            matches!(
                &t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Sampler { .. },
                }
            )
        })
        .expect("the default project ships a kit track")
        .id
        .clone();
    let e = auto_slice(&mut core, &kit, AutoSliceMethod::Transients, None, None).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("kit sampler") && e.message.contains(&tid),
        "the error names the instrument and lists the slicer track: {}",
        e.message
    );

    // Grid without count → names the arg and its range.
    let e = auto_slice(&mut core, &tid, AutoSliceMethod::Grid, None, None).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("\"count\""), "{}", e.message);
    assert!(
        e.message.contains("92"),
        "the error names the max: {}",
        e.message
    );

    // Count over the cap → names the max.
    let e = auto_slice(&mut core, &tid, AutoSliceMethod::Grid, None, Some(93)).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("92"), "{}", e.message);

    // Sensitivity on grid → says which arg to drop.
    let e = auto_slice(&mut core, &tid, AutoSliceMethod::Grid, Some(0.8), Some(8)).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("sensitivity") && e.message.contains("drop"),
        "{}",
        e.message
    );

    // Count on transients → says which arg to drop.
    let e = auto_slice(&mut core, &tid, AutoSliceMethod::Transients, None, Some(8)).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("count") && e.message.contains("drop"),
        "{}",
        e.message
    );

    // Sensitivity out of range → names the range.
    let e = auto_slice(
        &mut core,
        &tid,
        AutoSliceMethod::Transients,
        Some(1.5),
        None,
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("between 0 and 1"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slicer_survives_save_open() {
    let dir = temp_dir("slicer-save");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "break", 96_000);
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);
    set_markers(&mut core, &tid, &[0.0, 0.75, 1.5]).unwrap();

    let path = dir.join("song").to_string_lossy().into_owned();
    cmd(
        &mut core,
        Command::SaveProject {
            path: Some(path.clone()),
        },
    )
    .unwrap();

    let mut loaded = Core::new_empty();
    cmd(&mut loaded, Command::OpenProject { path }).unwrap();
    let (audio, markers, root) = slicer(&loaded, &tid);
    assert_eq!(audio, audio_id);
    assert_eq!(markers, vec![0.0, 0.75, 1.5]);
    assert_eq!(root, 36);
    let _ = std::fs::remove_dir_all(&dir);
}

fn slicer_to_kit(core: &mut Core, track: &str) -> Result<Value, CoreError> {
    cmd(
        core,
        Command::SlicerToKit {
            track: track.to_string(),
        },
    )
}

/// The track's kit pads — panics unless its instrument is a kit.
fn kit_pads(core: &Core, track_id: &str) -> Vec<Pad> {
    let p = core.project();
    let t = p
        .tracks
        .iter()
        .find(|t| t.id == track_id)
        .expect("track exists");
    let TrackKind::Instrument { instrument } = &t.kind else {
        panic!("expected an instrument track, got {:?}", t.kind)
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("expected a kit sampler, got {instrument:?}")
    };
    pads.clone()
}

#[test]
fn slicer_to_kit_one_pad_per_slice() {
    let dir = temp_dir("slicer2kit-pads");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "amen", 96_000); // 2.0 s
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);
    let markers = [0.0, 0.2, 0.5, 1.25];
    set_markers(&mut core, &tid, &markers).unwrap();

    let v = slicer_to_kit(&mut core, &tid).unwrap();
    assert_eq!(v["track_id"], json!(tid));
    let reply_pads = v["pads"].as_array().expect("pads list");
    assert_eq!(reply_pads.len(), markers.len());
    for (i, p) in reply_pads.iter().enumerate() {
        assert_eq!(p["key"], json!(36 + i as u64), "slice {i} on root + i");
        assert!(!p["id"].as_str().unwrap().is_empty());
    }
    // The reply's instrument is the materialized kit.
    assert_eq!(v["instrument"]["type"], json!("sampler"));
    assert_eq!(v["instrument"]["mode"]["type"], json!("kit"));

    let dur = 96_000f64 / 48_000.0;
    let pads = kit_pads(&core, &tid);
    assert_eq!(pads.len(), markers.len(), "one pad per slice");
    let mut ids = std::collections::HashSet::new();
    for (i, pad) in pads.iter().enumerate() {
        assert_eq!(pad.key, 36 + i as u8);
        assert_eq!(pad.sample, audio_id, "pad {i} plays the slicer's audio");
        assert!(
            (pad.start - markers[i] / dur).abs() < 1e-12,
            "pad {i} start {} = marker {}/{}",
            pad.start,
            markers[i],
            dur
        );
        let want_end = markers.get(i + 1).map_or(1.0, |&n| n / dur);
        assert!(
            (pad.end - want_end).abs() < 1e-12,
            "pad {i} end {}, expected {want_end}",
            pad.end
        );
        assert_eq!(pad.mode, PadMode::OneShot);
        assert_eq!(pad.gain_db, 0.0);
        assert_eq!(pad.pan, 0.0);
        assert_eq!(pad.pitch, 0.0);
        assert_eq!(pad.choke, 0);
        assert_eq!(pad.decay_ms, 0.0);
        assert_eq!(pad.sustain, 1.0);
        assert_eq!(
            pad.attack_ms, SLICER_EDGE_MS,
            "pad {i} keeps the slicer's edge fade"
        );
        assert_eq!(pad.release_ms, SLICER_EDGE_MS);
        assert_eq!(pad.id, reply_pads[i]["id"].as_str().unwrap());
        assert!(ids.insert(pad.id.clone()), "pad ids are unique");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slicer_to_kit_is_one_undo_step() {
    let dir = temp_dir("slicer2kit-undo");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000);
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);
    set_markers(&mut core, &tid, &[0.0, 0.25, 0.75]).unwrap();

    let undo_before = core.undo_count();
    slicer_to_kit(&mut core, &tid).unwrap();
    assert_eq!(core.undo_count(), undo_before + 1, "one undo step");
    assert_eq!(kit_pads(&core, &tid).len(), 3);

    cmd(&mut core, Command::Undo {}).unwrap();
    let (audio, markers, root) = slicer(&core, &tid);
    assert_eq!(audio, audio_id);
    assert_eq!(
        markers,
        vec![0.0, 0.25, 0.75],
        "one undo restores the slicer exactly"
    );
    assert_eq!(root, 36);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slicer_to_kit_rejects_non_slicer() {
    let dir = temp_dir("slicer2kit-err");
    let mut core = Core::new();
    let audio_id = import_audio(&mut core, &dir, "loop", 96_000);
    let tid = add_track(&mut core);
    set_slicer(&mut core, &tid, &audio_id);

    // A kit track → the same error set_slice_markers gives: it names
    // the actual instrument and lists the slicer track ids.
    let kit = core
        .project()
        .tracks
        .iter()
        .find(|t| {
            matches!(
                &t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Sampler { .. },
                }
            )
        })
        .expect("the default project ships a kit track")
        .id
        .clone();
    let e = slicer_to_kit(&mut core, &kit).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("kit sampler") && e.message.contains(&tid),
        "the error names the instrument and lists the slicer track: {}",
        e.message
    );

    // An unknown track → the unknown-track error listing valid ids.
    let e = cmd_err(
        &mut core,
        Command::SlicerToKit {
            track: "nope".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&tid), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}
