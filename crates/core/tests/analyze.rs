//! `analyze_audio` + the shared `analyze_features` — a hound-written
//! −20 dBFS 1 kHz sine with a silent gap is the ground truth the
//! feature JSON is checked against.

use rdaw_core::{
    analyze_features, AnalyzeOpts, Command, Core, CoreError, Origin, Query, SecRange,
    ANALYZE_FEATURES,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-analyze-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

fn cmd(core: &mut Core, c: Command) -> Value {
    core.dispatch(c, origin()).expect("command").value
}

/// A mono 48 kHz i16 WAV: `segments` of `(seconds, sine Hz or None for
/// silence)` at `amp` full-scale.
fn write_wav(dir: &Path, name: &str, segments: &[(f64, Option<f64>)], amp: f64) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    let mut t = 0f64;
    for &(secs, freq) in segments {
        for _ in 0..(secs * 48_000.0) as usize {
            let s = freq.map_or(0.0, |f| (2.0 * std::f64::consts::PI * f * t).sin() * amp);
            w.write_sample((s * f64::from(i16::MAX)) as i16).unwrap();
            t += 1.0 / 48_000.0;
        }
    }
    w.finalize().unwrap();
    path
}

fn import(core: &mut Core, path: &Path) -> String {
    cmd(
        core,
        Command::ImportAudio {
            path: path.to_string_lossy().into_owned(),
        },
    )["audio_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn analyze(core: &Core, source: &str, features: &[&str]) -> Result<Value, CoreError> {
    core.query(Query::AnalyzeAudio {
        source: source.to_string(),
        range: None,
        features: Some(features.iter().map(|s| s.to_string()).collect()),
        threshold_db: None,
        min_silence_ms: None,
        sensitivity: None,
    })
}

/// The fixture: 1 s of −20 dBFS 1 kHz sine, a 0.5 s silent gap, 1 s
/// more sine. `tag` must be unique per test — temp dirs are per-tag
/// and tests run in parallel.
fn core_with_tone(tag: &str) -> (Core, String) {
    let dir = temp_dir(tag);
    let src = write_wav(
        &dir,
        "tone",
        &[(1.0, Some(1000.0)), (0.5, None), (1.0, Some(1000.0))],
        0.1,
    );
    let mut core = Core::new();
    let audio = import(&mut core, &src);
    (core, audio)
}

#[test]
fn analyze_audio_file_reports_peak_silences_and_pitch() {
    let (core, audio) = core_with_tone("t1");
    let v = analyze(&core, &audio, &["peak_db", "silences", "pitch", "duration"]).unwrap();

    let peak = v["peak_db"].as_f64().expect("peak_db");
    assert!((peak - -20.0).abs() <= 0.1, "peak_db {peak} (full {v})");

    let sils = v["silences"].as_array().expect("silences");
    assert_eq!(sils.len(), 1, "one silent gap: {sils:?}");
    let (s0, s1) = (sils[0][0].as_f64().unwrap(), sils[0][1].as_f64().unwrap());
    assert!(
        (s0 - 1.0).abs() < 0.02 && (s1 - 1.5).abs() < 0.02,
        "gap ~[1.0,1.5]: [{s0},{s1}]"
    );

    let hz = v["pitch"]["hz"].as_f64().expect("pitch.hz");
    assert!((hz - 1000.0).abs() < 5.0, "pitch {hz} Hz (full {v})");
    assert!(v["pitch"]["note"].is_string());
    assert_eq!(v["duration"].as_f64().unwrap(), 2.5);
    assert_eq!(v["source"], json!(audio));
    assert_eq!(v["sample_rate"], json!(48_000));
}

#[test]
fn analyze_audio_omitted_features_runs_the_default_set() {
    let (core, audio) = core_with_tone("t2");
    let v = core
        .query(Query::AnalyzeAudio {
            source: audio,
            range: None,
            features: None,
            threshold_db: None,
            min_silence_ms: None,
            sensitivity: None,
        })
        .unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    for k in [
        "peak_db",
        "rms_db",
        "lufs",
        "duration",
        "source",
        "sample_rate",
    ] {
        assert!(keys.contains(&k), "missing {k} in {v}");
    }
    for k in ["silences", "onsets", "bpm", "bands", "pitch", "key"] {
        assert!(!keys.contains(&k), "unexpected {k} in default set: {v}");
    }
    // The tone is audible — the level features are real numbers.
    assert!(v["peak_db"].is_number());
    assert!(v["rms_db"].is_number());
    assert!(v["lufs"].is_number());
}

#[test]
fn unknown_feature_errors_listing_the_vocabulary() {
    let (core, audio) = core_with_tone("t3");
    let e = analyze(&core, &audio, &["peak_db", "bogus"]).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for f in ANALYZE_FEATURES {
        assert!(e.message.contains(f), "missing {f} in: {}", e.message);
    }
    assert!(e.message.contains("bogus"));
}

#[test]
fn unknown_source_errors_listing_audio_and_clip_ids() {
    let (mut core, audio) = core_with_tone("t4");
    let track = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let clip = cmd(
        &mut core,
        Command::AddAudioClip {
            track,
            audio: audio.clone(),
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();

    let e = analyze(&core, "nope", &["peak_db"]).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains(&audio),
        "audio id missing: {}",
        e.message
    );
    assert!(e.message.contains(&clip), "clip id missing: {}", e.message);

    // A pattern clip id is a real clip but not an audio source.
    let pattern_clip = match &core.project().tracks[0].clips[0] {
        rdaw_core::Clip::PatternClip { id, .. } => id.clone(),
        other => panic!("expected the default pattern clip, got {other:?}"),
    };
    let e = analyze(&core, &pattern_clip, &["peak_db"]).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("pattern clip"), "{}", e.message);
}

#[test]
fn clip_source_plays_the_active_take_region_with_gain() {
    let dir = temp_dir("clip");
    // 1 s of 1 kHz then 1 s of 500 Hz — the trim cuts the first half.
    let src = write_wav(&dir, "two", &[(1.0, Some(1000.0)), (1.0, Some(500.0))], 0.1);
    let mut core = Core::new();
    let audio = import(&mut core, &src);
    let track = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let clip = cmd(
        &mut core,
        Command::AddAudioClip {
            track,
            audio,
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    // At 90 BPM one second is 1440 ticks: start the clip at the
    // timeline end of its first half → src_offset_sec = 1.0.
    cmd(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: Some(1440),
            len: None,
        },
    );

    let v = analyze(&core, &clip, &["peak_db", "pitch", "duration"]).unwrap();
    let hz = v["pitch"]["hz"].as_f64().expect("pitch.hz");
    assert!(
        (hz - 500.0).abs() < 5.0,
        "clip plays the 500 Hz half, got {hz} ({v})"
    );
    let peak = v["peak_db"].as_f64().unwrap();
    assert!((peak - -20.0).abs() <= 0.2, "peak_db {peak} ({v})");
    assert_eq!(v["duration"].as_f64().unwrap(), 1.0);

    // Clip gain is part of what an agent hears.
    cmd(
        &mut core,
        Command::SetClipGain {
            clip: clip.clone(),
            gain_db: -6.0,
        },
    );
    let v = analyze(&core, &clip, &["peak_db"]).unwrap();
    let peak = v["peak_db"].as_f64().unwrap();
    assert!((peak - -26.0).abs() <= 0.2, "gained peak {peak} ({v})");
}

#[test]
fn range_slices_the_decoded_material() {
    let (core, audio) = core_with_tone("t5");
    let silent = core
        .query(Query::AnalyzeAudio {
            source: audio.clone(),
            range: Some(SecRange {
                start_sec: 1.0,
                end_sec: 1.5,
            }),
            features: Some(vec!["peak_db".to_string(), "duration".to_string()]),
            threshold_db: None,
            min_silence_ms: None,
            sensitivity: None,
        })
        .unwrap();
    assert!(silent["peak_db"].is_null(), "silent slice: {silent}");
    assert_eq!(silent["duration"].as_f64().unwrap(), 0.5);

    let loud = core
        .query(Query::AnalyzeAudio {
            source: audio.clone(),
            range: Some(SecRange {
                start_sec: 0.0,
                end_sec: 1.0,
            }),
            features: Some(vec!["peak_db".to_string()]),
            threshold_db: None,
            min_silence_ms: None,
            sensitivity: None,
        })
        .unwrap();
    let peak = loud["peak_db"].as_f64().unwrap();
    assert!((peak - -20.0).abs() <= 0.1, "peak_db {peak}");

    // A range starting past the material end names the duration.
    let e = core
        .query(Query::AnalyzeAudio {
            source: audio,
            range: Some(SecRange {
                start_sec: 3.0,
                end_sec: 3.5,
            }),
            features: None,
            threshold_db: None,
            min_silence_ms: None,
            sensitivity: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("2.5"), "{}", e.message);
}

#[test]
fn analyze_features_on_silence_returns_nulls_never_nan() {
    let silent = vec![0.0f32; 48_000];
    let v = analyze_features(
        &silent,
        48_000,
        &[
            "peak_db".to_string(),
            "rms_db".to_string(),
            "lufs".to_string(),
            "silences".to_string(),
            "onsets".to_string(),
            "bpm".to_string(),
            "bands".to_string(),
            "pitch".to_string(),
            "key".to_string(),
            "duration".to_string(),
        ],
        AnalyzeOpts::default(),
    )
    .unwrap();
    for k in ["peak_db", "rms_db", "lufs", "bpm", "pitch", "key"] {
        assert!(v[k].is_null(), "{k} should be null on silence: {v}");
    }
    assert_eq!(v["silences"], json!([[0.0, 1.0]]));
    assert_eq!(v["onsets"], json!([]));
    assert_eq!(v["duration"].as_f64().unwrap(), 1.0);
    assert_eq!(
        v["bands"]["center_hz"].as_array().unwrap().len(),
        10,
        "band centers reported once"
    );
    // The JSON is always finite — serialize and check no NaN/inf
    // slipped in anywhere.
    let s = serde_json::to_string(&v).unwrap();
    assert!(!s.contains("NaN") && !s.contains("inf"), "{s}");
}

#[test]
fn analyze_options_validate_their_ranges() {
    let e = analyze_features(
        &[0.0f32; 100],
        48_000,
        &[],
        AnalyzeOpts {
            threshold_db: -200.0,
            ..AnalyzeOpts::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("threshold_db"), "{}", e.message);

    let e = analyze_features(
        &[0.0f32; 100],
        48_000,
        &[],
        AnalyzeOpts {
            sensitivity: 1.5,
            ..AnalyzeOpts::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("sensitivity"), "{}", e.message);

    let e = analyze_features(
        &[0.0f32; 100],
        48_000,
        &[],
        AnalyzeOpts {
            min_silence_ms: 0.0,
            ..AnalyzeOpts::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("min_silence_ms"), "{}", e.message);
}

#[test]
fn render_and_analyze_in_core_says_engine_required() {
    let core = Core::new();
    let e = core
        .query(Query::RenderAndAnalyze {
            range: None,
            tracks: None,
            features: None,
            threshold_db: None,
            min_silence_ms: None,
            sensitivity: None,
            per_track: None,
            moment: None,
            branch: None,
            compare_to: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "engine_required");
    assert!(e.message.contains("headless"), "{}", e.message);
}

#[test]
fn hear_in_core_says_engine_required() {
    let core = Core::new();
    let e = core
        .query(Query::Hear {
            range: None,
            tracks: None,
            moment: None,
            branch: None,
            compare_moment: None,
            compare_branch: None,
            include_hits: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "engine_required");
    assert!(e.message.contains("headless"), "{}", e.message);
    let q: Query = serde_json::from_value(json!({"query":"hear","args":{}})).unwrap();
    assert_eq!(q.name(), "hear");
}

#[test]
fn listen_in_core_says_engine_required() {
    let core = Core::new();
    let e = core
        .query(Query::Listen {
            range: None,
            tracks: None,
            moment: None,
            branch: None,
            sample_rate: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "engine_required");
    assert!(e.message.contains("headless"), "{}", e.message);
    let q: Query = serde_json::from_value(json!({"query":"listen","args":{}})).unwrap();
    assert_eq!(q.name(), "listen");
}

#[test]
fn wire_names_are_the_tool_names() {
    let a = Query::AnalyzeAudio {
        source: "x".to_string(),
        range: None,
        features: None,
        threshold_db: None,
        min_silence_ms: None,
        sensitivity: None,
    };
    let r = Query::RenderAndAnalyze {
        range: None,
        tracks: None,
        features: None,
        threshold_db: None,
        min_silence_ms: None,
        sensitivity: None,
        per_track: None,
        moment: None,
        branch: None,
        compare_to: None,
    };
    assert_eq!(a.name(), "analyze_audio");
    assert_eq!(r.name(), "render_and_analyze");
    // Round-trip the wire shape so the doc-comment example stays true.
    let q: Query = serde_json::from_value(
        json!({"query":"analyze_audio","args":{"source":"x","features":["peak_db"]}}),
    )
    .unwrap();
    assert!(matches!(q, Query::AnalyzeAudio { .. }));
}
