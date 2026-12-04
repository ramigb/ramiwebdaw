//! M4-1 tests (C-82): synth and melodic-sampler instruments — the
//! `synth_basic`/`808`/`sampler_melodic` presets, synth param defaults
//! and descriptors, doc round-trips, untrusted remote-op repair, and
//! pad commands erroring on non-kit tracks.

use loro::LoroMap;
use rdaw_core::{
    Command, Core, Instrument, Origin, PreviewParamTarget, ProjectDoc, Query, SamplerMode,
    TrackKind, TrackRole, SYNTH_PARAMS,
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
    let TrackKind::Instrument { instrument } = &t.kind else {
        panic!("expected an instrument track")
    };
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
fn preview_instrument_param_validates_without_writing() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let before = core.project();
    let Instrument::Synth { params } = track_instrument(&before, &tid) else {
        panic!("synth track")
    };
    let committed = params["cutoff_hz"];

    let ok = core
        .dispatch(
            Command::PreviewParam {
                target: PreviewParamTarget::InstrumentParam {
                    track: tid.clone(),
                    param: "cutoff_hz".to_string(),
                },
                value: 400.0,
            },
            user(),
        )
        .expect("synth param preview validates");
    assert!(!ok.changed);
    let after = core.project();
    let Instrument::Synth { params } = track_instrument(&after, &tid) else {
        panic!("synth track")
    };
    assert_eq!(params["cutoff_hz"], committed, "no document write");
}

#[test]
fn synth_params_are_default_filled_to_the_registry() {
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
    for d in SYNTH_PARAMS.iter().filter(|d| {
        ![
            "wave",
            "gain_db",
            "cutoff_hz",
            "resonance",
            "filter_env_oct",
        ]
        .contains(&d.id)
    }) {
        assert_eq!(
            params[d.id], d.default,
            "un-overridden param {} must default",
            d.id
        );
    }
}

#[test]
fn list_param_descriptors_on_basic_synth_lists_the_compact_controls() {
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
    let want: Vec<&str> = SYNTH_PARAMS
        .iter()
        .filter(|d| d.id != "synth_model" && !d.id.starts_with("os_"))
        .map(|d| d.id)
        .collect();
    assert_eq!(names, want);
    let by = |n: &str| params.iter().find(|p| p["name"] == n).unwrap();
    assert_eq!(by("wave")["kind"], json!("int"));
    assert_eq!(by("wave")["min"], json!(0.0));
    assert_eq!(by("wave")["max"], json!(3.0));
    assert_eq!(by("wave")["default"], json!(1.0));
    assert_eq!(by("cutoff_hz")["min"], json!(20.0));
    assert_eq!(by("cutoff_hz")["max"], json!(20_000.0));
    assert_eq!(by("cutoff_hz")["unit"], json!("Hz"));
    assert_eq!(by("glide_ms")["default"], json!(0.0));
}

#[test]
fn osmium_preset_materializes_model_and_lists_osmium_controls() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "osmium");
    let p = core.project();
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("expected a synth")
    };
    assert_eq!(params["synth_model"], 1.0);
    assert_eq!(params["os_osc2_detune"], 9.0);
    assert_eq!(params.len(), SYNTH_PARAMS.len());

    let v = core
        .query(Query::ListParamDescriptors {
            track: tid,
            pad: None,
        })
        .unwrap();
    let listed = v["params"].as_array().unwrap();
    assert!(
        listed.len() > 30,
        "Osmium exposes its full panel: {listed:?}"
    );
    assert!(listed.iter().all(|p| p["name"] != "synth_model"));
    assert!(listed.iter().any(|p| p["name"] == "os_osc1_level"));
    assert!(listed.iter().any(|p| p["name"] == "os_mod3_amt"));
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
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind else {
        panic!("expected an instrument track")
    };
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
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind else {
        panic!("expected an instrument track")
    };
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
                mute: None,
                solo: None,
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

// -------------------------------------------------------------------
// M4-2 tests (C-83): set_instrument + set_instrument_param.
// -------------------------------------------------------------------

fn create_pattern(core: &mut Core, track: &str) -> String {
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.to_string(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern");
    r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string()
}

#[test]
fn set_instrument_kit_to_808_keeps_name_and_patterns_one_undo_restores() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "starter_kit");
    let pat = create_pattern(&mut core, &tid);
    let undo_before = core.undo_count();

    let r = core
        .dispatch(
            Command::SetInstrument {
                track: tid.clone(),
                preset: "808".to_string(),
                audio: None,
            },
            user(),
        )
        .expect("set_instrument");
    assert!(r.changed);
    assert_eq!(r.value["track_id"], json!(tid));
    assert_eq!(r.value["instrument"]["type"], json!("synth"));

    let p = core.project();
    let t = p.tracks.iter().find(|t| t.id == tid).expect("track");
    assert_eq!(t.name, "Drums", "the track keeps its name");
    assert!(
        matches!(track_instrument(&p, &tid), Instrument::Synth { .. }),
        "the instrument swapped to the 808 synth"
    );
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("the instrument swapped to the 808 synth")
    };
    assert_eq!(params["wave"], 0.0, "the 808 preset wrote its params");
    assert!(
        p.patterns.contains_key(&pat),
        "the track's patterns survive the swap"
    );
    assert_eq!(core.undo_count(), undo_before + 1, "one undo step");

    core.dispatch(Command::Undo {}, user()).unwrap();
    let p = core.project();
    let instr = track_instrument(&p, &tid);
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instr
    else {
        panic!("undo must restore the kit, got {instr:?}")
    };
    assert_eq!(pads.len(), 12, "undo restores the starter kit's pads");
    let t = p.tracks.iter().find(|t| t.id == tid).expect("track");
    assert_eq!(t.name, "Drums");
}

#[test]
fn set_instrument_unknown_preset_lists_presets() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "starter_kit");
    let e = core
        .dispatch(
            Command::SetInstrument {
                track: tid,
                preset: "tb303".to_string(),
                audio: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for preset in [
        "starter_kit",
        "synth_basic",
        "808",
        "osmium",
        "osmium_bass",
        "osmium_pad",
        "sampler_melodic",
    ] {
        assert!(
            e.message.contains(preset),
            "the error must list preset {preset}: {}",
            e.message
        );
    }
}

#[test]
fn set_instrument_unknown_track_lists_track_ids() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let e = core
        .dispatch(
            Command::SetInstrument {
                track: "nope".to_string(),
                preset: "808".to_string(),
                audio: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains(&tid),
        "the error must list the valid track id {tid}: {}",
        e.message
    );
}

#[test]
fn set_instrument_param_synth_persists_and_undoes() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let r = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "cutoff_hz".to_string(),
                value: json!(1200),
            },
            user(),
        )
        .expect("set_instrument_param");
    assert!(r.changed);
    assert_eq!(r.value["param"], json!("cutoff_hz"));
    assert_eq!(r.value["value"], json!(1200.0));

    let p = core.project();
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("synth")
    };
    assert_eq!(params["cutoff_hz"], 1200.0, "the param persists");
    assert_eq!(params.len(), SYNTH_PARAMS.len(), "all params filled");

    core.dispatch(Command::Undo {}, user()).unwrap();
    let p = core.project();
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("synth")
    };
    assert_eq!(
        params["cutoff_hz"], 3_000.0,
        "undo restores the preset's value"
    );
}

#[test]
fn set_instrument_param_out_of_range_names_min_and_max() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let undo_before = core.undo_count();
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "cutoff_hz".to_string(),
                value: json!(99_999),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("20"), "names the min: {}", e.message);
    assert!(e.message.contains("20000"), "names the max: {}", e.message);
    // Nothing was written — out of range never clamps at the command layer.
    let p = core.project();
    let Instrument::Synth { params } = track_instrument(&p, &tid) else {
        panic!("synth")
    };
    assert_eq!(params["cutoff_hz"], 3_000.0);
    assert_eq!(core.undo_count(), undo_before, "no undo step on error");
}

#[test]
fn set_instrument_param_unknown_param_lists_all_ids_with_ranges() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid,
                param: "wobble".to_string(),
                value: json!(1),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for d in SYNTH_PARAMS {
        assert!(
            e.message.contains(d.id),
            "the error must list param id {}: {}",
            d.id,
            e.message
        );
    }
    assert!(
        e.message.contains("20000"),
        "the error carries ranges: {}",
        e.message
    );
}

#[test]
fn set_instrument_param_int_param_rejects_fraction() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid,
                param: "wave".to_string(),
                value: json!(0.5),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("int") || e.message.contains("whole"),
        "the error must explain wave is an int param: {}",
        e.message
    );
}

#[test]
fn set_instrument_param_melodic_root_and_sample() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "sampler_melodic");

    let r = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "root".to_string(),
                value: json!(48),
            },
            user(),
        )
        .expect("set root");
    assert!(r.changed);
    let p = core.project();
    let Instrument::Sampler {
        mode: SamplerMode::Melodic { root, .. },
    } = track_instrument(&p, &tid)
    else {
        panic!("melodic")
    };
    assert_eq!(*root, 48, "root persists");

    let r = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "sample".to_string(),
                value: json!("kit:snare"),
            },
            user(),
        )
        .expect("set sample");
    assert!(r.changed);
    let p = core.project();
    let Instrument::Sampler {
        mode: SamplerMode::Melodic { sample, .. },
    } = track_instrument(&p, &tid)
    else {
        panic!("melodic")
    };
    assert_eq!(sample, "kit:snare", "sample persists");

    // A bad sample ref errors listing the kit refs.
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "sample".to_string(),
                value: json!("kit:nope"),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("kit:kick"),
        "the error lists valid kit refs: {}",
        e.message
    );

    // Unknown param on a melodic sampler lists root + sample.
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid.clone(),
                param: "cutoff_hz".to_string(),
                value: json!(1),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("root"), "{}", e.message);
    assert!(e.message.contains("sample"), "{}", e.message);
}

#[test]
fn set_instrument_param_kit_track_points_at_update_pad() {
    let mut core = Core::new_empty();
    let kit = add_track(&mut core, "starter_kit");
    let synth = add_track(&mut core, "synth_basic");
    let e = core
        .dispatch(
            Command::SetInstrumentParam {
                track: kit,
                param: "cutoff_hz".to_string(),
                value: json!(1000),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("update_pad"),
        "kit params are per pad — the error must point at update_pad: {}",
        e.message
    );
    assert!(
        e.message.contains(&synth),
        "the error must list synth/melodic track {synth}: {}",
        e.message
    );
}

#[test]
fn set_instrument_param_same_value_is_changed_false_no_undo() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "synth_basic");
    // synth_basic already has cutoff_hz 3000.
    let undo_before = core.undo_count();
    let r = core
        .dispatch(
            Command::SetInstrumentParam {
                track: tid,
                param: "cutoff_hz".to_string(),
                value: json!(3000),
            },
            user(),
        )
        .expect("same-value set");
    assert!(!r.changed, "setting the current value is a no-op");
    assert_eq!(
        core.undo_count(),
        undo_before,
        "a same-value set pushes no undo entry"
    );
}

// -------------------------------------------------------------------
// General MIDI identity tests.
// -------------------------------------------------------------------

#[test]
fn gm_presets_are_discoverable_and_materialize_stable_identities() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "gm_000");
    let drums = add_track(&mut core, "gm_percussion_standard");

    let p = core.project();
    let t = p.tracks.iter().find(|t| t.id == tid).expect("gm track");
    assert_eq!(t.name, "Acoustic Grand Piano");
    let Instrument::Gm {
        program,
        percussion,
    } = track_instrument(&p, &tid)
    else {
        panic!("gm_000 must materialize as a GM instrument")
    };
    assert_eq!(*program, 0);
    assert!(!percussion);

    let Instrument::Gm {
        program,
        percussion,
    } = track_instrument(&p, &drums)
    else {
        panic!("gm_percussion_standard must materialize as GM percussion")
    };
    assert_eq!(*program, 0);
    assert!(*percussion);

    let listed = core.query(Query::ListInstrumentsAndPresets {}).unwrap();
    let instruments = listed["instruments"].as_array().unwrap();
    let gm = instruments
        .iter()
        .find(|g| g["kind"] == json!("gm"))
        .expect("gm group");
    let presets = gm["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 128);
    assert_eq!(presets[0]["id"], json!("gm_000"));
    assert_eq!(presets[0]["name"], json!("Acoustic Grand Piano"));
    assert_eq!(presets[127]["id"], json!("gm_127"));
    assert_eq!(presets[127]["name"], json!("Gunshot"));
    let perc = instruments
        .iter()
        .find(|g| g["kind"] == json!("gm_percussion"))
        .expect("gm percussion group");
    assert_eq!(perc["presets"][0]["id"], json!("gm_percussion_standard"));
    assert!(perc["presets"][0]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k["key"] == json!(36) && k["name"] == json!("Bass Drum 1")));
}

#[test]
fn set_instrument_to_gm_and_doc_round_trip_preserve_program() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core, "starter_kit");
    core.dispatch(
        Command::SetInstrument {
            track: tid.clone(),
            preset: "gm_039".to_string(),
            audio: None,
        },
        user(),
    )
    .expect("set gm instrument");
    let project_now = core.project();
    let Instrument::Gm { program, .. } = track_instrument(&project_now, &tid) else {
        panic!("must become a GM instrument")
    };
    assert_eq!(*program, 39);

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("gm-song").to_string_lossy().into_owned();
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
    let loaded_project = loaded.project();
    let Instrument::Gm {
        program,
        percussion,
    } = track_instrument(&loaded_project, &tid)
    else {
        panic!("the reloaded track must remain a stable GM identity")
    };
    assert_eq!(*program, 39);
    assert!(!percussion);
}

#[test]
fn hostile_gm_program_is_clamped_without_dropping_the_track() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "GM").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "gm").unwrap();
    im.insert("program", 999_i64).unwrap();
    im.insert("percussion", false).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.tracks.len(), 1);
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Gm {
        program,
        percussion,
    } = instrument
    else {
        panic!("expected a GM instrument")
    };
    assert_eq!(*program, 127);
    assert!(!percussion);
    assert!(m.warnings.iter().any(|w| w.contains("program")));
}
