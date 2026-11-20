//! M4-1 tests (C-82): synth and melodic-sampler instruments — the
//! `synth_basic`/`808`/`sampler_melodic` presets, synth param defaults
//! and descriptors, doc round-trips, untrusted remote-op repair, and
//! pad commands erroring on non-kit tracks.

use loro::LoroMap;
use rdaw_core::{
    Command, Core, Instrument, Origin, ProjectDoc, Query, SamplerMode, TrackKind, TrackRole,
    SYNTH_PARAMS,
};
use serde_json::json;
use tempfile::TempDir;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_track(core: &mut Core, preset: &str) -> String {
    let r = core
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
    r.value["track_id"].as_str().expect("track_id").to_string()
}

/// The instrument of the project's `track`-id track.
fn track_instrument<'p>(project: &'p rdaw_core::Project, track: &str) -> &'p Instrument {
    let t = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track exists");
    let TrackKind::Instrument { instrument } = &t.kind;
    instrument
}

#[test]
fn add_track_synth_basic_materializes_synth_track() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");

    let p = core.project();
    let t = p.tracks.iter().find(|t| t.id == tid).expect("track");
    assert_eq!(t.name, "Synth");
    assert_eq!(t.role, TrackRole::Lead);
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("synth_basic must build a synth, got {:?}", t.kind)
    };
    // Preset overrides…
    assert_eq!(params["wave"], 1.0);
    assert_eq!(params["cutoff_hz"], 3_000.0);
    assert_eq!(params["resonance"], 0.2);
    assert_eq!(params["filter_env_oct"], 2.0);
}

#[test]
fn add_track_808_materializes_808_synth_track() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "808");

    let p = core.project();
    let t = p.tracks.iter().find(|t| t.id == tid).expect("track");
    assert_eq!(t.name, "808");
    assert_eq!(t.role, TrackRole::Bass);
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("808 must build a synth, got {:?}", t.kind)
    };
    assert_eq!(params["wave"], 0.0, "808 is a sine");
    assert_eq!(params["mono"], 1.0);
    assert_eq!(params["glide_ms"], 80.0);
    assert_eq!(params["pitch_env_semis"], 12.0);
    assert_eq!(params["pitch_env_decay_ms"], 40.0);
    assert_eq!(params["amp_decay_ms"], 2_500.0);
    assert_eq!(params["drive"], 0.3);
}

#[test]
fn add_track_sampler_melodic_materializes_melodic_track() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "sampler_melodic");

    let p = core.project();
    let t = p.tracks.iter().find(|t| t.id == tid).expect("track");
    assert_eq!(t.name, "Sampler");
    let Instrument::Sampler {
        mode: SamplerMode::Melodic { sample, root },
    } = track_instrument(&p, &tid)
    else {
        panic!(
            "sampler_melodic must build a melodic sampler, got {:?}",
            t.kind
        )
    };
    assert_eq!(sample, "kit:kick_808");
    assert_eq!(*root, 35);
}

#[test]
fn add_track_per_preset_default_names_suffix() {
    let mut core = Core::new_empty();
    add_track(&mut core, "synth_basic");
    add_track(&mut core, "synth_basic");
    add_track(&mut core, "sampler_melodic");
    let p = core.project();
    let names: Vec<&str> = p.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Synth", "Synth 2", "Sampler"]);
}

#[test]
fn synth_params_are_default_filled_to_all_18() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let p = core.project();
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("expected a synth")
    };
    assert_eq!(params.len(), SYNTH_PARAMS.len());
    for d in SYNTH_PARAMS {
        let v = params
            .get(d.id)
            .unwrap_or_else(|| panic!("param {} must be filled", d.id));
        assert!(
            (d.min..=d.max).contains(v),
            "param {} = {v} outside {}–{}",
            d.id,
            d.min,
            d.max
        );
    }
    // Params the preset does not override sit at their registry default.
    for d in SYNTH_PARAMS
        .iter()
        .filter(|d| !["wave", "cutoff_hz", "resonance", "filter_env_oct"].contains(&d.id))
    {
        assert_eq!(
            params[d.id], d.default,
            "un-overridden param {} must default",
            d.id
        );
    }
}

#[test]
fn list_param_descriptors_on_synth_lists_all_18() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let v = core
        .query(Query::ListParamDescriptors {
            track: tid,
            pad: None,
        })
        .unwrap();
    let params = v["params"].as_array().unwrap();
    assert_eq!(params.len(), 18, "{params:?}");
    let names: Vec<&str> = params.iter().map(|p| p["name"].as_str().unwrap()).collect();
    let want: Vec<&str> = SYNTH_PARAMS.iter().map(|d| d.id).collect();
    assert_eq!(names, want);
    let by = |n: &str| params.iter().find(|p| p["name"] == n).unwrap();
    assert_eq!(by("wave")["kind"], json!("int"));
    assert_eq!(by("wave")["min"], json!(0.0));
    assert_eq!(by("wave")["max"], json!(2.0));
    assert_eq!(by("wave")["default"], json!(1.0));
    assert_eq!(by("cutoff_hz")["min"], json!(20.0));
    assert_eq!(by("cutoff_hz")["max"], json!(20_000.0));
    assert_eq!(by("cutoff_hz")["unit"], json!("Hz"));
    assert_eq!(by("glide_ms")["default"], json!(0.0));
}

#[test]
fn list_param_descriptors_on_melodic_lists_sample_and_root() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "sampler_melodic");
    let v = core
        .query(Query::ListParamDescriptors {
            track: tid,
            pad: None,
        })
        .unwrap();
    let params = v["params"].as_array().unwrap();
    let names: Vec<&str> = params.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["sample", "root"]);
    let by = |n: &str| params.iter().find(|p| p["name"] == n).unwrap();
    assert_eq!(by("sample")["kind"], json!("enum"));
    assert!(by("sample")["values"]
        .as_array()
        .unwrap()
        .contains(&json!("kit:kick_808")));
    assert_eq!(by("root")["kind"], json!("int"));
    assert_eq!(by("root")["min"], json!(0));
    assert_eq!(by("root")["max"], json!(127));
}

#[test]
fn list_param_descriptors_pad_arg_on_synth_errors() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let e = core
        .query(Query::ListParamDescriptors {
            track: tid.clone(),
            pad: Some("p1".to_string()),
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("omit \"pad\""),
        "the error must say to omit pad: {}",
        e.message
    );
}

#[test]
fn save_load_round_trip_keeps_synth_params_and_melodic_root() {
    let mut core = Core::new_empty();
    let synth = add_track(&mut core, "808");
    let melodic = add_track(&mut core, "sampler_melodic");

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("song").to_string_lossy().into_owned();
    core.dispatch(
        Command::SaveProject {
            path: Some(path.clone()),
        },
        user(),
    )
    .unwrap();

    let mut loaded = Core::new_empty();
    loaded
        .dispatch(Command::OpenProject { path }, user())
        .unwrap();
    let p = loaded.project();
    assert_eq!(p.tracks.len(), 2);

    let Instrument::Synth { params } = track_instrument(&p, &synth) else {
        panic!("the 808 track must reload as a synth")
    };
    assert_eq!(params["mono"], 1.0);
    assert_eq!(params["glide_ms"], 80.0);
    assert_eq!(params["drive"], 0.3);
    assert_eq!(params["pitch_env_semis"], 12.0);
    assert_eq!(params.len(), SYNTH_PARAMS.len());

    let Instrument::Sampler {
        mode: SamplerMode::Melodic { sample, root },
    } = track_instrument(&p, &melodic)
    else {
        panic!("the melodic track must reload as a melodic sampler")
    };
    assert_eq!(sample, "kit:kick_808");
    assert_eq!(*root, 35);
}

#[test]
fn hostile_synth_params_clamp_and_default_without_panic() {
    // A broken/hostile peer writes a synth whose params map contains an
    // unknown id, an out-of-range value, a fractional int, a
    // wrong-typed value and a NaN: materialize repairs each with a
    // warning — never a panic, never a dropped track.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "synth").unwrap();
    let pm = im.insert_container("params", LoroMap::new()).unwrap();
    pm.insert("bogus_param", 1.0_f64).unwrap();
    pm.insert("cutoff_hz", 99_999.0_f64).unwrap();
    pm.insert("wave", 1.7_f64).unwrap();
    pm.insert("drive", "loud").unwrap();
    pm.insert("resonance", f64::NAN).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.tracks.len(), 1, "the track must not drop");
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind;
    let Instrument::Synth { params } = instrument else {
        panic!("the track must be a synth")
    };
    assert_eq!(params.len(), SYNTH_PARAMS.len(), "all defaults filled");
    assert!(!params.contains_key("bogus_param"), "unknown id dropped");
    assert_eq!(params["cutoff_hz"], 20_000.0, "out-of-range clamped");
    assert_eq!(params["wave"], 2.0, "fractional int rounded");
    assert_eq!(params["drive"], 0.0, "wrong type defaults");
    assert_eq!(params["resonance"], 0.1, "NaN defaults");
    for needle in ["bogus_param", "cutoff_hz", "wave", "drive", "resonance"] {
        assert!(
            m.warnings.iter().any(|w| w.contains(needle)),
            "a warning must name {needle}: {:?}",
            m.warnings
        );
    }
}

#[test]
fn hostile_melodic_root_clamps_and_missing_sample_drops() {
    // Out-of-range root clamps into 0–127 with a warning.
    let doc = ProjectDoc::new();
    let root_map = doc.raw_doc().get_map("project");
    let tracks = root_map.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "sampler").unwrap();
    let mode = im.insert_container("mode", LoroMap::new()).unwrap();
    mode.insert("type", "melodic").unwrap();
    mode.insert("sample", "kit:snare").unwrap();
    mode.insert("root", 999_i64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.tracks.len(), 1);
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind;
    let Instrument::Sampler {
        mode: SamplerMode::Melodic { sample, root },
    } = instrument
    else {
        panic!("the track must be a melodic sampler")
    };
    assert_eq!(sample, "kit:snare");
    assert_eq!(*root, 127, "root 999 clamps to 127");
    assert!(m.warnings.iter().any(|w| w.contains("root")));

    // A melodic mode with no usable sample drops the track (structural
    // failure), still without a panic.
    let doc = ProjectDoc::new();
    let root_map = doc.raw_doc().get_map("project");
    let tracks = root_map.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "sampler").unwrap();
    let mode = im.insert_container("mode", LoroMap::new()).unwrap();
    mode.insert("type", "melodic").unwrap();
    mode.insert("root", 60_i64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert!(
        m.project.tracks.is_empty(),
        "a melodic sampler without a sample drops the track"
    );
    assert!(!m.warnings.is_empty());
}

#[test]
fn update_pad_on_synth_track_errors_listing_kit_tracks() {
    let mut core = Core::new_empty();
    let kit = add_track(&mut core, "starter_kit");
    let synth = add_track(&mut core, "synth_basic");

    let e = core
        .dispatch(
            Command::UpdatePad {
                track: synth.clone(),
                pad: "any".to_string(),
                key: None,
                sample: None,
                gain_db: Some(3.0),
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
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("synth"),
        "the error must name the instrument: {}",
        e.message
    );
    assert!(
        e.message.contains(&kit),
        "the error must list the kit track id {kit}: {}",
        e.message
    );
}
