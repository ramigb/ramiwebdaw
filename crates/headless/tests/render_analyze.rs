//! `render_and_analyze` — the dispatcher intercepts the query before
//! core (which has no engine), renders the project offline through the
//! real `Engine` and hands the mono mixdown to core's
//! `analyze_features`. A one-bar kit pattern with kicks on beats
//! 1–4 is the ground truth.

use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};
use std::path::Path;

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, Origin::User("test-user".to_string()))
        .expect("command")
        .value
}

fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

/// One instrument track, one two-bar clip: kicks (key 36) on steps
/// 1/5/9/13 — every beat of each bar at the default 90 BPM (2 bars =
/// 5.33 s, long enough for `bpm`'s ~4 s minimum).
fn beat_dispatcher() -> Dispatcher {
    let mut core = Core::new_empty();
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern,
            notes: vec![note(36, 0), note(36, 960), note(36, 1920), note(36, 2880)],
        },
    );
    dispatch(
        &mut core,
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(7680),
        },
    );
    Dispatcher::new(core, None, OriginKind::Agent)
}

fn analyze(d: &mut Dispatcher, args: Value) -> Value {
    d.call("render_and_analyze", args).expect("query").value
}

/// The newest `list_history` entry id — the moment just after the
/// last commit.
fn newest_moment_id(d: &mut Dispatcher) -> String {
    d.call("list_history", json!({}))
        .expect("list_history")
        .value["entries"][0]["id"]
        .as_str()
        .expect("id")
        .to_string()
}

/// A four-on-the-floor kick clip (same notes as `beat_dispatcher`)
/// on `track` — for adding a sounding track to a branch.
fn add_kick_clip(d: &mut Dispatcher, track: &str) {
    let r = d
        .call("create_pattern", json!({"track": track}))
        .expect("create_pattern")
        .value;
    let pattern = r["pattern_id"].as_str().unwrap().to_string();
    let slot = r["slot_id"].as_str().unwrap().to_string();
    let notes: Vec<Value> = [0u64, 960, 1920, 2880]
        .iter()
        .map(|&s| json!({"key": 36, "start": s, "len": 240}))
        .collect();
    d.call("add_notes", json!({"pattern": pattern, "notes": notes}))
        .expect("add_notes");
    d.call(
        "add_pattern_clip",
        json!({"track": track, "slot": slot, "start": 0, "len": 7680}),
    )
    .expect("add_pattern_clip");
}

/// A minimal mono i16 PCM WAV: 44-byte RIFF header + samples (hound
/// is not a dev-dependency).
fn write_wav16(path: &Path, sample_rate: u32, samples: &[i16]) {
    let data_len = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&sample_rate.to_le_bytes());
    b.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

#[test]
fn render_and_analyze_hears_the_beat() {
    let mut d = beat_dispatcher();
    let v = analyze(
        &mut d,
        json!({"features": ["onsets", "peak_db", "duration", "bpm"]}),
    );

    assert!(v["peak_db"].is_number(), "kick render has a level: {v}");
    assert_eq!(v["range"], json!({"start": 0, "end": 7680}));
    // 90 BPM → a kick every 960 ticks = every 0.6667 s, 8 beats.
    let expected: Vec<f64> = (0..8).map(|b| b as f64 * 2.0 / 3.0).collect();
    let onsets = v["onsets"].as_array().expect("onsets");
    for &t in &expected {
        assert!(
            onsets
                .iter()
                .any(|o| (o.as_f64().unwrap() - t).abs() <= 0.005),
            "no onset within 5 ms of {t} in {onsets:?}"
        );
    }
    let bpm = v["bpm"].as_f64().expect("bpm");
    assert!(
        (bpm - 90.0).abs() < 3.0 || (bpm - 180.0).abs() < 3.0,
        "bpm {bpm} should track the 90 BPM grid (double-time 180 also reads)"
    );
}

#[test]
fn render_and_analyze_track_filter_mutes_the_rest() {
    let mut d = beat_dispatcher();
    let drums = d.project_for_engine().tracks[0].id.clone();
    let other = d
        .call("add_track", json!({"kind": "audio"}))
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Only the audio track plays → silence → peak_db null.
    let v = analyze(
        &mut d,
        json!({"tracks": [other.clone()], "features": ["peak_db"]}),
    );
    assert!(v["peak_db"].is_null(), "audio-only render is silent: {v}");
    assert_eq!(v["tracks"], json!([other]));

    // Only the drums track → the kick is still heard.
    let v = analyze(
        &mut d,
        json!({"tracks": [drums], "features": ["peak_db", "onsets"]}),
    );
    assert!(v["peak_db"].is_number(), "drums-only render: {v}");

    // An unknown id errors and lists the valid ones.
    let e = d
        .call(
            "render_and_analyze",
            json!({"tracks": ["nope"], "features": ["peak_db"]}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("Drums"), "{}", e.message);

    // An empty list is an error, not a silent mix.
    let e = d
        .call("render_and_analyze", json!({"tracks": []}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
}

#[test]
fn render_and_analyze_leaves_doc_and_history_untouched() {
    let mut d = beat_dispatcher();
    let ctx_before = d.call("get_context", json!({"full": true})).unwrap().value;
    let hist_before = d.call("list_history", json!({})).unwrap().value;

    analyze(&mut d, json!({}));

    let ctx_after = d.call("get_context", json!({"full": true})).unwrap().value;
    let hist_after = d.call("list_history", json!({})).unwrap().value;
    assert_eq!(ctx_before, ctx_after, "the query must not touch state");
    assert_eq!(hist_before, hist_after, "no history entry added");
}

#[test]
fn render_and_analyze_range_selects_the_span() {
    let mut d = beat_dispatcher();
    // The second half of the bar: kicks at ticks 1920 and 2880 only —
    // onset times are relative to the rendered span's start.
    let v = analyze(
        &mut d,
        json!({"range": {"start": 1920, "end": 3840}, "features": ["onsets", "duration"]}),
    );
    assert_eq!(v["range"], json!({"start": 1920, "end": 3840}));
    let dur = v["duration"].as_f64().unwrap();
    assert!((dur - 4.0 / 3.0).abs() < 0.001, "span duration {dur}");
    let onsets = v["onsets"].as_array().expect("onsets");
    for &t in &[0.0, 2.0 / 3.0] {
        assert!(
            onsets
                .iter()
                .any(|o| (o.as_f64().unwrap() - t).abs() <= 0.005),
            "no onset within 5 ms of {t} in {onsets:?}"
        );
    }
    // A backwards range errors and names tick units.
    let e = d
        .call(
            "render_and_analyze",
            json!({"range": {"start": 3840, "end": 1920}}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("3840"), "{}", e.message);
}

#[test]
fn render_and_analyze_empty_project_says_add_clips() {
    let mut d = Dispatcher::new(Core::new_empty(), None, OriginKind::Agent);
    let e = d.call("render_and_analyze", json!({})).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("add_pattern_clip") || e.message.contains("clips"),
        "{}",
        e.message
    );
}

/// `per_track: true` renders every track in the render set alone and
/// ranks the results loudest-first — "which track is loud?" in one
/// call. Two instrument tracks play the same kick pattern, one mixed
/// 12 dB down via `set_track_volume`.
#[test]
fn render_and_analyze_per_track_ranks_tracks() {
    let mut d = beat_dispatcher();
    let loud_id = d.project_for_engine().tracks[0].id.clone();
    let loud_name = d.project_for_engine().tracks[0].name.clone();

    let quiet_id = d
        .call("add_track", json!({"kind": "instrument"}))
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let quiet_name = d
        .project_for_engine()
        .tracks
        .iter()
        .find(|t| t.id == quiet_id)
        .expect("quiet track")
        .name
        .clone();
    let r = d
        .call("create_pattern", json!({"track": quiet_id}))
        .expect("create_pattern")
        .value;
    let pattern = r["pattern_id"].as_str().unwrap().to_string();
    let slot = r["slot_id"].as_str().unwrap().to_string();
    let notes: Vec<Value> = [0u64, 960, 1920, 2880]
        .iter()
        .map(|&s| json!({"key": 36, "start": s, "len": 240}))
        .collect();
    d.call("add_notes", json!({"pattern": pattern, "notes": notes}))
        .expect("add_notes");
    d.call(
        "add_pattern_clip",
        json!({"track": quiet_id, "slot": slot, "start": 0, "len": 7680}),
    )
    .expect("add_pattern_clip");
    d.call(
        "set_track_volume",
        json!({"track": quiet_id, "volume_db": -12}),
    )
    .expect("set_track_volume");

    let v = analyze(&mut d, json!({"per_track": true}));
    let pt = v["per_track"].as_array().expect("per_track array");
    assert_eq!(pt.len(), 2, "one entry per track: {pt:?}");
    assert_eq!(pt[0]["track"], json!(loud_id));
    assert_eq!(pt[0]["name"], json!(loud_name));
    assert_eq!(pt[1]["track"], json!(quiet_id));
    assert_eq!(pt[1]["name"], json!(quiet_name));
    let loud_lufs = pt[0]["lufs"].as_f64().expect("loud lufs");
    let quiet_lufs = pt[1]["lufs"].as_f64().expect("quiet lufs");
    assert!(loud_lufs > quiet_lufs, "sorted by lufs desc: {pt:?}");
    assert!(
        loud_lufs - quiet_lufs > 5.0,
        "12 dB down should read clearly quieter: {loud_lufs} vs {quiet_lufs}"
    );
    for e in pt {
        assert!(e["peak_db"].is_number(), "numeric peak_db: {e}");
    }
    // The mix-level keys are still there, unchanged.
    assert!(v["peak_db"].is_number(), "{v}");
    assert!(v["lufs"].is_number(), "{v}");
    assert_eq!(v["range"], json!({"start": 0, "end": 7680}));
    assert_eq!(v["tracks"], json!([loud_id, quiet_id]));
    assert_eq!(v["sample_rate"], json!(48_000));
}

/// `per_track` omitted or false: no `per_track` key in the reply at
/// all — the shape stays byte-identical to before the flag existed.
#[test]
fn render_and_analyze_without_per_track_has_no_per_track_key() {
    let mut d = beat_dispatcher();
    let v = analyze(&mut d, json!({}));
    assert!(v.get("per_track").is_none(), "{v}");
    let v = analyze(&mut d, json!({"per_track": false}));
    assert!(v.get("per_track").is_none(), "{v}");
}

/// `moment` renders the project as it was at that history entry —
/// exactly what previewing it renders — while the live doc, the
/// preview flag, the transport, the branch and the undo stack never
/// move.
#[test]
fn render_moment_matches_preview_and_leaves_doc_alone() {
    let mut d = beat_dispatcher();
    let features = json!(["peak_db", "onsets", "bpm"]);
    // The moment right after the clip landed, then an edit the live
    // project moved on from: 90 → 150 BPM renders differently.
    let a = newest_moment_id(&mut d);
    d.call("set_tempo", json!({"bpm": 150.0}))
        .expect("set_tempo");
    let v_live = analyze(&mut d, json!({"features": features}));

    let ctx_before = d.call("get_context", json!({})).unwrap().value;
    let hist_before = d.call("list_history", json!({})).unwrap().value;
    let transport_before = d.call("get_transport", json!({})).unwrap().value;
    let undo_before = d.call("undo_history", json!({})).unwrap().value;

    // The moment render is the 90 BPM beat the live project left
    // behind…
    let v_moment = analyze(&mut d, json!({"features": features, "moment": a}));
    assert_ne!(v_moment, v_live, "sanity: the moment render differs");
    let bpm = v_moment["bpm"].as_f64().expect("bpm");
    assert!(
        (bpm - 90.0).abs() < 3.0 || (bpm - 180.0).abs() < 3.0,
        "the moment renders the 90 BPM grid: {v_moment}"
    );

    // … identical to what previewing that moment renders, and both
    // leave `previewing` alone (the preview below is set and cleared
    // by the TEST, not the query).
    d.call("preview_moment", json!({"moment": a}))
        .expect("preview_moment");
    let v_preview = analyze(&mut d, json!({"features": features}));
    assert_eq!(v_moment, v_preview);
    d.call("preview_moment", json!({"moment": Value::Null}))
        .expect("exit preview");

    let v_live_after = analyze(&mut d, json!({"features": features}));
    assert_eq!(v_live, v_live_after, "the live render never moved");
    let ctx_after = d.call("get_context", json!({})).unwrap().value;
    assert_eq!(ctx_before["previewing"], Value::Null, "no preview leaked");
    assert_eq!(ctx_after["previewing"], Value::Null, "{ctx_after}");
    assert_eq!(ctx_before, ctx_after, "context untouched by the query");
    assert_eq!(
        d.call("list_history", json!({})).unwrap().value,
        hist_before,
        "no history entry added"
    );
    assert_eq!(
        d.call("get_transport", json!({})).unwrap().value,
        transport_before,
        "playhead/playing untouched"
    );
    assert_eq!(
        d.call("undo_history", json!({})).unwrap().value,
        undo_before,
        "undo stack untouched"
    );
}

/// `branch` renders that branch's project without switching to it —
/// the same answer `switch_branch` + a plain call gives, with the
/// live branch staying put.
#[test]
fn render_branch_matches_switched_branch() {
    let mut d = beat_dispatcher();
    let features = json!(["peak_db", "onsets", "bpm"]);
    let main = d.call("get_context", json!({})).unwrap().value["branch"]["id"]
        .as_str()
        .expect("branch id")
        .to_string();
    d.call("create_branch", json!({"name": "alt"}))
        .expect("create_branch");
    d.call("switch_branch", json!({"branch": "alt"}))
        .expect("switch_branch");
    d.call("set_tempo", json!({"bpm": 150.0}))
        .expect("set_tempo");
    // The reference: the same call made while the branch is live.
    let v_on_branch = analyze(&mut d, json!({"features": features}));
    d.call("switch_branch", json!({"branch": "main"}))
        .expect("switch back");

    let v_branch = analyze(&mut d, json!({"features": features, "branch": "alt"}));
    assert_eq!(
        v_branch, v_on_branch,
        "branch render == render taken while switched to it"
    );
    let v_main = analyze(&mut d, json!({"features": features}));
    assert_ne!(v_branch, v_main, "sanity: the branches differ");
    let ctx = d.call("get_context", json!({})).unwrap().value;
    assert_eq!(
        ctx["branch"]["id"],
        json!(main),
        "the live branch never moved"
    );
    assert_eq!(ctx["previewing"], Value::Null);
}

/// The audio trap: an audio file imported on a branch exists in the
/// media dir but NOT in the live doc — resolving the blob by the
/// branch project's own hash still renders it.
#[test]
fn render_branch_hears_audio_only_on_that_branch() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = dir.path().join("tone.wav");
    write_wav16(&wav, 48_000, &vec![16_384i16; 48_000]); // constant 0.5, 1 s

    let mut d = beat_dispatcher();
    d.call("create_branch", json!({"name": "alt"}))
        .expect("create_branch");
    d.call("switch_branch", json!({"branch": "alt"}))
        .expect("switch_branch");
    let audio_id = d
        .call("import_audio", json!({"path": wav.to_string_lossy()}))
        .expect("import_audio")
        .value["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let audio_track = d
        .call("add_track", json!({"kind": "audio"}))
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    d.call(
        "add_audio_clip",
        json!({"track": audio_track, "audio": audio_id, "start": 0}),
    )
    .expect("add_audio_clip");
    d.call("switch_branch", json!({"branch": "main"}))
        .expect("switch back");

    // Live, the audio track does not exist — the `tracks` arg
    // validates against the live project and errors.
    let e = d
        .call(
            "render_and_analyze",
            json!({"tracks": [audio_track.clone()]}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&audio_track), "{}", e.message);

    // On the branch the same track plays the tone — the audio id is
    // unknown to the live doc, so this render only works when the
    // blob resolves by the branch project's own hash.
    let v = analyze(
        &mut d,
        json!({
            "branch": "alt",
            "tracks": [audio_track],
            "features": ["peak_db", "lufs"],
        }),
    );
    assert!(
        v["peak_db"].as_f64().is_some_and(|p| p > -10.0),
        "the 0.5 tone on the branch reads ≈ −6 dBFS: {v}"
    );
}

/// `moment` and `branch` together is an `invalid_args` that tells
/// the caller to drop one.
#[test]
fn render_moment_and_branch_together_errors() {
    let mut d = beat_dispatcher();
    let a = newest_moment_id(&mut d);
    d.call("create_branch", json!({"name": "alt"}))
        .expect("create_branch");
    let e = d
        .call("render_and_analyze", json!({"moment": a, "branch": "alt"}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("drop one"), "{}", e.message);
}

/// An unknown `branch` errors through `resolve_branch`'s existing
/// message, which lists every valid `id ("name")` pair.
#[test]
fn render_unknown_branch_lists_valid() {
    let mut d = beat_dispatcher();
    d.call("create_branch", json!({"name": "alt"}))
        .expect("create_branch");
    let e = d
        .call("render_and_analyze", json!({"branch": "nope"}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("alt"), "{}", e.message);
    assert!(e.message.contains("main"), "{}", e.message);
    // An unknown `moment` goes through `resolve_moment`'s error —
    // it names list_history and the newest valid ids.
    let e = d
        .call("render_and_analyze", json!({"moment": "999@999"}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("list_history"), "{}", e.message);
}

/// `per_track` under `branch` renders and ranks THAT branch's
/// tracks and names — the live project's names do not leak in.
#[test]
fn per_track_follows_branch() {
    let mut d = beat_dispatcher();
    let drums = d.project_for_engine().tracks[0].id.clone();
    d.call("create_branch", json!({"name": "alt"}))
        .expect("create_branch");
    d.call("switch_branch", json!({"branch": "alt"}))
        .expect("switch_branch");
    // On the branch: rename the drum track and add a second, quieter
    // one — the live project knows neither.
    d.call(
        "rename_track",
        json!({"track": drums, "name": "BranchDrums"}),
    )
    .expect("rename_track");
    let quiet_id = d
        .call("add_track", json!({"kind": "instrument"}))
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    add_kick_clip(&mut d, &quiet_id);
    d.call(
        "set_track_volume",
        json!({"track": quiet_id, "volume_db": -12}),
    )
    .expect("set_track_volume");
    d.call("switch_branch", json!({"branch": "main"}))
        .expect("switch back");

    let v = analyze(&mut d, json!({"branch": "alt", "per_track": true}));
    let pt = v["per_track"].as_array().expect("per_track array");
    assert_eq!(pt.len(), 2, "the branch's two tracks rank: {pt:?}");
    assert_eq!(pt[0]["track"], json!(drums));
    assert_eq!(pt[0]["name"], json!("BranchDrums"), "the branch's name");
    assert_eq!(pt[1]["track"], json!(quiet_id));
    assert!(
        pt[0]["lufs"].as_f64().unwrap() > pt[1]["lufs"].as_f64().unwrap(),
        "ranked loudest first: {pt:?}"
    );

    // The live project still sees its single, unrenamed track.
    let v_live = analyze(&mut d, json!({"per_track": true}));
    let pt_live = v_live["per_track"].as_array().expect("per_track array");
    assert_eq!(pt_live.len(), 1, "{pt_live:?}");
    assert_ne!(pt_live[0]["name"], json!("BranchDrums"));
}

/// Adds a one-bar-pattern kit track playing kicks at `starts` over
/// two bars; returns its track id.
fn add_kick_track(core: &mut Core, starts: &[u64]) -> String {
    let track = dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(
        core,
        Command::AddNotes {
            pattern,
            notes: starts.iter().map(|&s| note(36, s)).collect(),
        },
    );
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(7680),
        },
    );
    track
}

#[test]
fn render_and_analyze_compare_to_scores_a_recreation() {
    let beats = [0, 960, 1920, 2880];
    let mut core = Core::new_empty();
    let new = add_kick_track(&mut core, &beats);
    let same = add_kick_track(&mut core, &beats);
    let late = add_kick_track(&mut core, &[480, 1440, 2400, 3360]);
    let mut d = Dispatcher::new(core, None, OriginKind::Agent);

    // Same hits: everything matches, same loudness.
    let v = analyze(&mut d, json!({ "tracks": [new], "compare_to": same }));
    let c = &v["compare"];
    let hits = &c["hits"];
    assert!(
        (6..=10).contains(&hits["reference"].as_u64().unwrap()),
        "{c}"
    );
    assert_eq!(hits["matched"], hits["reference"], "{c}");
    assert!(hits["mean_offset_ms"].as_f64().unwrap().abs() < 5.0, "{c}");
    assert!(c["lufs"]["diff"].as_f64().unwrap().abs() < 0.5, "{c}");
    assert!(c["summary"].as_str().unwrap().starts_with("matched"), "{c}");

    // 8th-note kicks (333 ms apart) stay separate hits, not one smear.
    let eighths: Vec<u64> = (0..8).map(|i| i * 480).collect();
    let mut core8 = Core::new_empty();
    let e1 = add_kick_track(&mut core8, &eighths);
    let e2 = add_kick_track(&mut core8, &eighths);
    let mut d8 = Dispatcher::new(core8, None, OriginKind::Agent);
    let v = analyze(&mut d8, json!({ "tracks": [e1], "compare_to": e2 }));
    let hits = &v["compare"]["hits"];
    assert!(hits["reference"].as_u64().unwrap() >= 14, "{hits}");
    assert!(hits["reference"].as_u64().unwrap() <= 18, "{hits}");
    assert_eq!(hits["matched"], hits["reference"], "{hits}");

    // Hits an 8th off (333 ms at 90 BPM): none match, all listed.
    let v = analyze(&mut d, json!({ "tracks": [new], "compare_to": late }));
    let hits = &v["compare"]["hits"];
    assert_eq!(hits["matched"], json!(0), "{hits}");
    assert!(!hits["missed_sec"].as_array().unwrap().is_empty(), "{hits}");

    // Default mix leaves the reference out: `new` + `same` play, no
    // hit lands on `late`'s offbeats (a leak would match all of them).
    let v = analyze(&mut d, json!({ "compare_to": late }));
    assert_eq!(v["compare"]["hits"]["matched"], json!(0), "{v}");

    // The reference can't be in `tracks`; an unknown id lists tracks.
    let e = d
        .call(
            "render_and_analyze",
            json!({ "tracks": [same], "compare_to": same }),
        )
        .unwrap_err();
    assert!(e.message.contains("drop it from tracks"), "{}", e.message);
    let e = d
        .call("render_and_analyze", json!({ "compare_to": "nope" }))
        .unwrap_err();
    assert!(e.message.contains("Existing tracks"), "{}", e.message);
}
