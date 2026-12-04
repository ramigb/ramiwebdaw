//! M2-3a acceptance tests: `add_pad` / `update_pad` / `remove_pad`, the
//! full pad model (ranges, defaults, choke groups, modes), and pad
//! materialize repair for untrusted doc data
//! (docs/milestones.md:59-67, docs/product.md:135).

use loro::{LoroList, LoroMap};
use rdaw_core::{
    Command, Core, Instrument, Origin, Pad, PadMode, ProjectDoc, SamplerMode, TrackKind,
};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_track(core: &mut Core) -> String {
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    r.value["track_id"].as_str().expect("track_id").to_string()
}

fn kit_pads(core: &Core, track: &str) -> Vec<Pad> {
    let project = core.project();
    let t = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track exists");
    let TrackKind::Instrument { instrument } = &t.kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("track {track} is not a kit sampler")
    };
    pads.clone()
}

/// The optional fields `add_pad`/`update_pad` share. A plain struct so
/// tests can use functional record update (`..PadOpts::default()`) —
/// FRU is not allowed on enum variants.
#[derive(Default)]
struct PadOpts {
    key: Option<u64>,
    sample: Option<String>,
    gain_db: Option<f64>,
    pan: Option<f64>,
    pitch: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
    attack_ms: Option<f64>,
    decay_ms: Option<f64>,
    sustain: Option<f64>,
    release_ms: Option<f64>,
    choke: Option<u64>,
    mode: Option<PadMode>,
}

impl PadOpts {
    fn add(self, track: &str, key: u64, sample: &str) -> Command {
        Command::AddPad {
            track: track.to_string(),
            key,
            sample: sample.to_string(),
            gain_db: self.gain_db,
            pan: self.pan,
            pitch: self.pitch,
            start: self.start,
            end: self.end,
            attack_ms: self.attack_ms,
            decay_ms: self.decay_ms,
            sustain: self.sustain,
            release_ms: self.release_ms,
            choke: self.choke,
            mode: self.mode,
            mute: None,
            solo: None,
        }
    }

    fn update(self, track: &str, pad: &str) -> Command {
        Command::UpdatePad {
            track: track.to_string(),
            pad: pad.to_string(),
            key: self.key,
            sample: self.sample,
            gain_db: self.gain_db,
            pan: self.pan,
            pitch: self.pitch,
            start: self.start,
            end: self.end,
            attack_ms: self.attack_ms,
            decay_ms: self.decay_ms,
            sustain: self.sustain,
            release_ms: self.release_ms,
            choke: self.choke,
            mode: self.mode,
            mute: None,
            solo: None,
        }
    }
}

/// `add_pad` with only the required fields.
fn add_pad(track: &str, key: u64, sample: &str) -> Command {
    PadOpts::default().add(track, key, sample)
}

/// `update_pad` with no fields set.
fn update_pad(track: &str, pad: &str) -> Command {
    PadOpts::default().update(track, pad)
}

fn remove_pad(track: &str, pad: &str) -> Command {
    Command::RemovePad {
        track: track.to_string(),
        pad: pad.to_string(),
    }
}

#[test]
fn add_pad_adds_and_undoes() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let before = kit_pads(&core, &track).len();

    // Required fields only → every other field is the documented default.
    let r = core
        .dispatch(add_pad(&track, 50, "kit:rim"), user())
        .expect("add_pad");
    let pad_id = r.value["pad_id"].as_str().expect("pad_id").to_string();
    let pads = kit_pads(&core, &track);
    assert_eq!(pads.len(), before + 1);
    let p = pads.iter().find(|p| p.id == pad_id).expect("new pad");
    assert_eq!(p.key, 50);
    assert_eq!(p.sample, "kit:rim");
    assert_eq!(p.gain_db, 0.0);
    assert_eq!(p.pan, 0.0);
    assert_eq!(p.pitch, 0.0);
    assert_eq!(p.start, 0.0);
    assert_eq!(p.end, 1.0);
    assert_eq!(p.attack_ms, 0.0);
    assert_eq!(p.decay_ms, 0.0);
    assert_eq!(p.sustain, 1.0);
    assert_eq!(p.release_ms, 5.0);
    assert_eq!(p.choke, 0);
    assert_eq!(p.mode, PadMode::OneShot);

    // All optional fields written on add land on the pad.
    let r = core
        .dispatch(
            PadOpts {
                gain_db: Some(-6.0),
                pan: Some(-0.5),
                pitch: Some(-2.0),
                start: Some(0.1),
                end: Some(0.9),
                attack_ms: Some(10.0),
                decay_ms: Some(200.0),
                sustain: Some(0.7),
                release_ms: Some(300.0),
                choke: Some(4),
                mode: Some(PadMode::Gated),
                ..PadOpts::default()
            }
            .add(&track, 51, "kit:clap"),
            user(),
        )
        .expect("add_pad with all fields");
    let full_id = r.value["pad_id"].as_str().unwrap().to_string();
    let pads = kit_pads(&core, &track);
    let p = pads.iter().find(|p| p.id == full_id).expect("full pad");
    assert_eq!(p.gain_db, -6.0);
    assert_eq!(p.pan, -0.5);
    assert_eq!(p.pitch, -2.0);
    assert_eq!(p.start, 0.1);
    assert_eq!(p.end, 0.9);
    assert_eq!(p.attack_ms, 10.0);
    assert_eq!(p.decay_ms, 200.0);
    assert_eq!(p.sustain, 0.7);
    assert_eq!(p.release_ms, 300.0);
    assert_eq!(p.choke, 4);
    assert_eq!(p.mode, PadMode::Gated);

    // One undo per add_pad removes each pad (whole command = one step).
    core.dispatch(Command::Undo {}, user()).unwrap();
    assert!(kit_pads(&core, &track).iter().all(|p| p.id != full_id));
    core.dispatch(Command::Undo {}, user()).unwrap();
    let pads = kit_pads(&core, &track);
    assert_eq!(pads.len(), before);
    assert!(pads.iter().all(|p| p.id != pad_id));

    // Redo brings the first pad back.
    core.dispatch(Command::Redo {}, user()).unwrap();
    assert!(kit_pads(&core, &track).iter().any(|p| p.id == pad_id));
}

#[test]
fn update_pad_partial_keeps_other_fields() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let r = core
        .dispatch(
            PadOpts {
                gain_db: Some(-3.0),
                pan: Some(0.25),
                pitch: Some(1.0),
                choke: Some(2),
                ..PadOpts::default()
            }
            .add(&track, 50, "kit:tom"),
            user(),
        )
        .expect("add_pad");
    let pad_id = r.value["pad_id"].as_str().unwrap().to_string();

    // Update only pitch + mode: every other field must keep its value.
    core.dispatch(
        PadOpts {
            pitch: Some(-5.0),
            mode: Some(PadMode::Gated),
            ..PadOpts::default()
        }
        .update(&track, &pad_id),
        user(),
    )
    .expect("update_pad");
    let pads = kit_pads(&core, &track);
    let p = pads.iter().find(|p| p.id == pad_id).expect("pad");
    assert_eq!(p.pitch, -5.0);
    assert_eq!(p.mode, PadMode::Gated);
    assert_eq!(p.gain_db, -3.0, "untouched gain");
    assert_eq!(p.pan, 0.25, "untouched pan");
    assert_eq!(p.choke, 2, "untouched choke");
    assert_eq!(p.key, 50, "untouched key");
    assert_eq!(p.sample, "kit:tom", "untouched sample");
    assert_eq!(p.release_ms, 5.0, "untouched release");

    // key and sample are updatable too.
    core.dispatch(
        PadOpts {
            key: Some(52),
            sample: Some("kit:shaker".to_string()),
            ..PadOpts::default()
        }
        .update(&track, &pad_id),
        user(),
    )
    .expect("update key+sample");
    let pads = kit_pads(&core, &track);
    let p = pads.iter().find(|p| p.id == pad_id).expect("pad");
    assert_eq!(p.key, 52);
    assert_eq!(p.sample, "kit:shaker");

    // A call with no fields errors and names the valid field names.
    let e = core
        .dispatch(update_pad(&track, &pad_id), user())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for field in ["key", "sample", "gain_db", "pan", "choke", "mode"] {
        assert!(e.message.contains(field), "{field}: {}", e.message);
    }

    // Undo reverts the last update only (one update = one undo step).
    core.dispatch(Command::Undo {}, user()).unwrap();
    let pads = kit_pads(&core, &track);
    let p = pads.iter().find(|p| p.id == pad_id).expect("pad");
    assert_eq!(p.key, 50);
    assert_eq!(p.sample, "kit:tom");
    assert_eq!(p.pitch, -5.0);
}

#[test]
fn update_pad_rejects_out_of_range_and_names_range() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let r = core
        .dispatch(add_pad(&track, 50, "kit:rim"), user())
        .expect("add_pad");
    let pad_id = r.value["pad_id"].as_str().unwrap().to_string();

    // Each bad field errors with invalid_args naming the field + range.
    for (opts, field, range) in [
        (
            PadOpts {
                pan: Some(9.0),
                ..PadOpts::default()
            },
            "pan",
            "-1 and 1",
        ),
        (
            PadOpts {
                gain_db: Some(30.0),
                ..PadOpts::default()
            },
            "gain_db",
            "-60 and 12",
        ),
        (
            PadOpts {
                pitch: Some(30.0),
                ..PadOpts::default()
            },
            "pitch",
            "-24 and 24",
        ),
        (
            PadOpts {
                attack_ms: Some(6000.0),
                ..PadOpts::default()
            },
            "attack_ms",
            "0 and 5000",
        ),
        (
            PadOpts {
                sustain: Some(1.5),
                ..PadOpts::default()
            },
            "sustain",
            "0 and 1",
        ),
        (
            PadOpts {
                release_ms: Some(20000.0),
                ..PadOpts::default()
            },
            "release_ms",
            "0 and 10000",
        ),
        (
            PadOpts {
                choke: Some(99),
                ..PadOpts::default()
            },
            "choke",
            "0–16",
        ),
        (
            PadOpts {
                key: Some(200),
                ..PadOpts::default()
            },
            "key",
            "0–127",
        ),
    ] {
        let cmd = opts.update(&track, &pad_id);
        let e = core.dispatch(cmd, user()).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{field}");
        assert!(e.message.contains(field), "{field}: {}", e.message);
        assert!(e.message.contains(range), "{field}: {}", e.message);
    }

    // start >= end is a pair error naming both sides.
    for (start, end) in [(Some(1.0), None), (None, Some(0.0)), (Some(0.8), Some(0.2))] {
        let e = core
            .dispatch(
                PadOpts {
                    start,
                    end,
                    ..PadOpts::default()
                }
                .update(&track, &pad_id),
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("start"), "{}", e.message);
        assert!(e.message.contains("end"), "{}", e.message);
    }

    // Rejected calls wrote nothing: the pad is unchanged.
    let p = kit_pads(&core, &track)
        .into_iter()
        .find(|p| p.id == pad_id)
        .expect("pad");
    assert_eq!(
        p,
        Pad {
            id: pad_id.clone(),
            key: 50,
            sample: "kit:rim".to_string(),
            ..Pad::default()
        }
    );
}

#[test]
fn add_pad_duplicate_key_lists_used_keys() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);

    // Key 36 is the starter kit's kick: the error names the used keys
    // and points at update_pad.
    let e = core
        .dispatch(add_pad(&track, 36, "kit:snare"), user())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("Used keys"), "{}", e.message);
    for k in ["36", "42", "49"] {
        assert!(e.message.contains(k), "key {k}: {}", e.message);
    }
    assert!(e.message.contains("update_pad"), "{}", e.message);

    // update_pad can move a pad's key — but not onto a used one: the
    // pad that owns the moved key gets excluded from the conflict.
    let r = core
        .dispatch(add_pad(&track, 50, "kit:rim"), user())
        .expect("add_pad");
    let pad_id = r.value["pad_id"].as_str().unwrap().to_string();
    let e = core
        .dispatch(
            PadOpts {
                key: Some(38),
                ..PadOpts::default()
            }
            .update(&track, &pad_id),
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("Used keys"), "{}", e.message);
    assert!(e.message.contains("38"), "{}", e.message);

    // Keeping the pad's own key is not a conflict.
    core.dispatch(
        PadOpts {
            key: Some(50),
            ..PadOpts::default()
        }
        .update(&track, &pad_id),
        user(),
    )
    .expect("update key to itself");
}

#[test]
fn remove_pad_unknown_lists_valid_pads() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);

    // Unknown pad id: the error lists this kit's pad ids with keys and
    // samples.
    let e = core
        .dispatch(remove_pad(&track, "ghost"), user())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("kit:kick"), "{}", e.message);
    assert!(e.message.contains("key 36"), "{}", e.message);

    // A real pad id removes exactly that pad (one undo step restores it).
    let pads = kit_pads(&core, &track);
    let snare = pads
        .iter()
        .find(|p| p.sample == "kit:snare")
        .expect("snare");
    let snare_id = snare.id.clone();
    let r = core
        .dispatch(remove_pad(&track, &snare_id), user())
        .expect("remove_pad");
    assert_eq!(r.value, json!({ "removed": true }));
    let pads = kit_pads(&core, &track);
    assert!(pads.iter().all(|p| p.id != snare_id));
    assert_eq!(pads.len(), 11);
    core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(kit_pads(&core, &track).len(), 12);
}

#[test]
fn unknown_sample_lists_kit_refs() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);

    for bad in [
        "kit:nope",
        "kit:",
        "snare",
        "/home/me/snare.wav",
        "audio:xyz",
    ] {
        let e = core.dispatch(add_pad(&track, 50, bad), user()).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{bad}");
        // The error lists every valid kit ref.
        for valid in ["kit:kick", "kit:snare", "kit:hat_open", "kit:crash"] {
            assert!(e.message.contains(valid), "{bad} → {valid}: {}", e.message);
        }
    }

    // Same validation on update_pad's sample field.
    let r = core
        .dispatch(add_pad(&track, 50, "kit:rim"), user())
        .expect("add_pad");
    let pad_id = r.value["pad_id"].as_str().unwrap().to_string();
    let e = core
        .dispatch(
            PadOpts {
                sample: Some("kit:nope".to_string()),
                ..PadOpts::default()
            }
            .update(&track, &pad_id),
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("kit:kick"), "{}", e.message);
}

#[test]
fn starter_kit_hats_share_choke_group() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pads = kit_pads(&core, &track);
    assert_eq!(pads.len(), 12);

    let closed = pads
        .iter()
        .find(|p| p.sample == "kit:hat_closed")
        .expect("closed hat");
    let open = pads
        .iter()
        .find(|p| p.sample == "kit:hat_open")
        .expect("open hat");
    assert_eq!(closed.choke, 1);
    assert_eq!(open.choke, 1, "open and closed hats share a choke group");
    for p in &pads {
        if p.sample != "kit:hat_closed" && p.sample != "kit:hat_open" {
            assert_eq!(p.choke, 0, "{} must not be choked", p.sample);
        }
    }
}

#[test]
fn garbage_pad_fields_are_clamped_not_dropped() {
    // A hostile/broken peer writes a pad whose optional fields are all
    // out of range or mistyped: the pad must survive materialize with
    // clamped/defaulted values and warnings — never a panic, never a drop.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "sampler").unwrap();
    let mode = im.insert_container("mode", LoroMap::new()).unwrap();
    mode.insert("type", "kit").unwrap();
    let pads = mode.insert_container("pads", LoroList::new()).unwrap();
    let bad = pads.push_container(LoroMap::new()).unwrap();
    bad.insert("id", "p1").unwrap();
    bad.insert("key", 40_i64).unwrap();
    bad.insert("sample", "kit:snare").unwrap();
    bad.insert("pan", 9.0_f64).unwrap();
    bad.insert("sustain", f64::NAN).unwrap();
    bad.insert("start", 0.8_f64).unwrap();
    bad.insert("end", 0.2_f64).unwrap();
    bad.insert("mode", "loud").unwrap();
    bad.insert("choke", 99_i64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    let TrackKind::Instrument { instrument } = &m.project.tracks[0].kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("the track must be a kit sampler")
    };
    assert_eq!(pads.len(), 1, "the pad must not be dropped");
    let p = &pads[0];
    assert_eq!(p.id, "p1");
    assert_eq!(p.key, 40);
    assert_eq!(p.sample, "kit:snare");
    assert_eq!(p.pan, 1.0, "pan 9 clamps to the +1 bound");
    assert_eq!(p.sustain, 1.0, "NaN sustain defaults to 1");
    assert_eq!((p.start, p.end), (0.0, 1.0), "start >= end resets both");
    assert_eq!(p.choke, 16, "choke 99 clamps to the 16 bound");
    assert_eq!(p.mode, PadMode::OneShot, "unknown mode defaults");
    assert!(!m.warnings.is_empty(), "repairs must warn");
    for needle in ["pan", "sustain", "start", "mode", "choke"] {
        assert!(
            m.warnings.iter().any(|w| w.contains(needle)),
            "a warning must name {needle}: {:?}",
            m.warnings
        );
    }
}

/// A pad can play an imported file: `update_pad`/`add_pad` take an
/// `import_audio` id, name the pad after the file in History, and an
/// unknown ref lists both kit refs and the imported ids.
#[test]
fn pad_takes_an_imported_audio_id() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = dir.path().join("Snare Tight.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    for i in 0..4800 {
        w.write_sample(((i % 100) * 50) as i16).unwrap();
    }
    w.finalize().unwrap();

    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let audio = core
        .dispatch(
            Command::ImportAudio {
                path: wav.to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("import_audio")
        .value["audio_id"]
        .as_str()
        .unwrap()
        .to_string();

    let pad = kit_pads(&core, &track)[0].id.clone();
    core.dispatch(
        PadOpts {
            sample: Some(audio.clone()),
            ..PadOpts::default()
        }
        .update(&track, &pad),
        user(),
    )
    .expect("update_pad with an audio id");
    let p = kit_pads(&core, &track)
        .into_iter()
        .find(|p| p.id == pad)
        .unwrap();
    assert_eq!(p.sample, audio);
    let hist = core
        .query(rdaw_core::Query::UndoHistory { limit: None })
        .unwrap()
        .to_string();
    assert!(hist.contains("Snare Tight.wav"), "{hist}");

    core.dispatch(add_pad(&track, 90, &audio), user())
        .expect("add_pad with an audio id");

    let e = core
        .dispatch(add_pad(&track, 91, "nope"), user())
        .unwrap_err();
    assert!(e.message.contains("kit:kick"), "{}", e.message);
    assert!(e.message.contains(&audio), "{}", e.message);
}
