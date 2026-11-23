//! `render_and_analyze` — the dispatcher intercepts the query before
//! core (which has no engine), renders the project offline through the
//! real `Engine` and hands the mono mixdown to core's
//! `analyze_features`. A one-bar kit pattern with kicks on beats
//! 1–4 is the ground truth.

use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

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
