//! M1-1 acceptance tests: `add_track` / `create_pattern` against the
//! materialized model, undo, and materialize dropping dangling clips.

use loro::{LoroList, LoroMap};
use rdaw_core::{
    Clip, Command, Core, Instrument, Origin, PatternOrigin, ProjectDoc, SamplerMode, TrackKind,
    TrackRole, BAR_TICKS,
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

/// A structurally valid slot+pattern pair written as raw doc ops, so the
/// materialize tests can reference a *live* slot.
fn write_slot_and_pattern(root: &LoroMap, track: &str) -> (String, String) {
    let patterns = root.ensure_mergeable_map("patterns").unwrap();
    let p = patterns.insert_container("p1", LoroMap::new()).unwrap();
    p.insert("id", "p1").unwrap();
    p.insert("name", "P").unwrap();
    p.insert("length_ticks", 3840_i64).unwrap();
    p.insert("swing", 0.0_f64).unwrap();
    p.insert("origin", "manual").unwrap();
    p.insert_container("notes", LoroList::new()).unwrap();
    let slots = root.ensure_mergeable_map("slots").unwrap();
    let s = slots.insert_container("s1", LoroMap::new()).unwrap();
    s.insert("id", "s1").unwrap();
    s.insert("track", track).unwrap();
    let v = s.insert_container("variants", LoroList::new()).unwrap();
    v.push("p1").unwrap();
    s.insert("active", 0_i64).unwrap();
    ("p1".to_string(), "s1".to_string())
}

/// Writes a clip map into a track's `"clips"` list.
fn write_clip(clips: &LoroList, id: &str, slot: &str, len: i64) {
    let c = clips.push_container(LoroMap::new()).unwrap();
    c.insert("type", "pattern_clip").unwrap();
    c.insert("id", id).unwrap();
    c.insert("slot", slot).unwrap();
    c.insert("start", 0_i64).unwrap();
    c.insert("len", len).unwrap();
    c.insert("muted", false).unwrap();
}

#[test]
fn add_track_starter_kit_has_12_gm_pads() {
    let mut core = Core::new_empty();
    let track_id = add_track(&mut core);

    let p = core.project();
    assert_eq!(p.tracks.len(), 1);
    let t = &p.tracks[0];
    assert_eq!(t.id, track_id);
    assert_eq!(t.name, "Drums");
    assert_eq!(t.role, TrackRole::Drums);
    assert!(!t.mute && !t.solo);
    assert!(t.clips.is_empty());

    let pads = match &t.kind {
        TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Kit { pads },
                },
        } => pads,
        _ => panic!("the track must be a kit sampler"),
    };
    // C-296 stages each preset pad's gain_db; add_pad's own pads still
    // default to 0 dB.
    let want: &[(u8, &str, f64)] = &[
        (36, "kit:kick", -6.0),
        (35, "kit:kick_808", -6.0),
        (38, "kit:snare", -18.0),
        (39, "kit:clap", -16.0),
        (37, "kit:rim", -18.0),
        (42, "kit:hat_closed", -18.0),
        (46, "kit:hat_open", -16.0),
        (70, "kit:shaker", -16.0),
        (45, "kit:tom", -14.0),
        (60, "kit:perc_1", -16.0),
        (61, "kit:perc_2", -16.0),
        (49, "kit:crash", -16.0),
    ];
    assert_eq!(pads.len(), 12, "starter kit must have 12 pads");
    for (pad, (key, sample, gain_db)) in pads.iter().zip(want.iter()) {
        assert_eq!(pad.key, *key, "pad {} key", pad.id);
        assert_eq!(pad.sample, *sample, "pad {} sample", pad.id);
        assert_eq!(pad.gain_db, *gain_db);
        assert!(!pad.id.is_empty());
    }
    let ids: std::collections::HashSet<&str> = pads.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), 12, "pad ids must be unique");

    // Second track auto-names "Drums 2"; a custom name passes through.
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
        .unwrap();
    let t2 = r.value["track_id"].as_str().unwrap().to_string();
    assert_eq!(core.project().tracks[1].name, "Drums 2");
    assert_ne!(t2, track_id);

    core.dispatch(
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: Some("  Hats  ".to_string()),
            index: Some(0),
        },
        user(),
    )
    .unwrap();
    let p = core.project();
    assert_eq!(p.tracks[0].name, "Hats", "index:0 must insert first");
    assert_eq!(p.tracks.len(), 3);

    // Errors are LLM-friendly.
    let e = core
        .dispatch(
            Command::AddTrack {
                kind: "midi".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("instrument"), "{}", e.message);
    assert!(e.message.contains("audio"), "{}", e.message);
    let e = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("mega_kit".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("starter_kit"), "{}", e.message);
}

#[test]
fn create_pattern_unknown_track_lists_tracks() {
    let mut core = Core::new_empty();

    // No tracks at all: the error explains to call add_track first.
    let e = core
        .dispatch(
            Command::CreatePattern {
                track: "ghost".to_string(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("add_track"), "{}", e.message);

    // With tracks: the error lists every track id + name.
    let tid = add_track(&mut core);
    let e = core
        .dispatch(
            Command::CreatePattern {
                track: "ghost".to_string(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&tid), "{}", e.message);
    assert!(e.message.contains("Drums"), "{}", e.message);

    // A failed command writes nothing.
    assert!(core.project().patterns.is_empty());
    assert!(core.project().slots.is_empty());
}

#[test]
fn create_pattern_default_one_bar() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core);

    let r = core
        .dispatch(
            Command::CreatePattern {
                track: tid.clone(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .unwrap();
    let pid = r.value["pattern_id"].as_str().unwrap().to_string();
    let sid = r.value["slot_id"].as_str().unwrap().to_string();

    let p = core.project();
    let pat = p.patterns.get(&pid).expect("pattern materialized");
    assert_eq!(pat.id, pid);
    assert_eq!(pat.length_ticks, BAR_TICKS, "default is one bar (3840)");
    assert_eq!(pat.swing, 0.0);
    assert_eq!(pat.origin, PatternOrigin::Manual);
    assert!(pat.notes.is_empty());
    assert_eq!(pat.name, "Pattern 1");

    let slot = p.slots.get(&sid).expect("slot materialized");
    assert_eq!(slot.id, sid);
    assert_eq!(slot.track, tid);
    assert_eq!(slot.variants, vec![pid.clone()]);
    assert_eq!(slot.active, 0);
    assert_eq!(slot.keeper, None);

    // Second pattern: auto name "Pattern 2", valid custom lengths pass.
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: tid.clone(),
                name: None,
                length_ticks: Some(240),
            },
            user(),
        )
        .unwrap();
    let pid2 = r.value["pattern_id"].as_str().unwrap().to_string();
    assert_eq!(core.project().patterns[&pid2].length_ticks, 240);
    assert_eq!(core.project().patterns[&pid2].name, "Pattern 2");

    // Bad lengths error with the valid range in the message.
    for bad in [0, 239, 241, 245_761] {
        let e = core
            .dispatch(
                Command::CreatePattern {
                    track: tid.clone(),
                    name: None,
                    length_ticks: Some(bad),
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "bad={bad}");
        assert!(e.message.contains("240"), "bad={bad}: {}", e.message);
    }
}

#[test]
fn undo_add_track_removes_it() {
    let mut core = Core::new_empty();
    add_track(&mut core);
    assert_eq!(core.project().tracks.len(), 1);

    let r = core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(r.value, json!({ "undone": true }));
    assert_eq!(core.project().tracks.len(), 0, "undo must remove the track");

    let r = core.dispatch(Command::Redo {}, user()).unwrap();
    assert_eq!(r.value, json!({ "redone": true }));
    let p = core.project();
    assert_eq!(p.tracks.len(), 1);
    let t = &p.tracks[0];
    let TrackKind::Instrument {
        instrument: Instrument::Sampler {
            mode: SamplerMode::Kit { pads },
        },
    } = &t.kind
    else {
        panic!("the track must be a kit sampler")
    };
    assert_eq!(pads.len(), 12, "redo must restore the pads too");
}

#[test]
fn undo_create_pattern_removes_pattern_and_slot() {
    let mut core = Core::new_empty();
    let tid = add_track(&mut core);
    core.dispatch(
        Command::CreatePattern {
            track: tid,
            name: None,
            length_ticks: None,
        },
        user(),
    )
    .unwrap();
    assert_eq!(core.project().patterns.len(), 1);
    assert_eq!(core.project().slots.len(), 1);

    core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(core.project().patterns.len(), 0);
    assert_eq!(core.project().slots.len(), 0);

    core.dispatch(Command::Redo {}, user()).unwrap();
    assert_eq!(core.project().patterns.len(), 1);
    assert_eq!(core.project().slots.len(), 1);
}

#[test]
fn materialize_drops_dangling_clip() {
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
    mode.insert_container("pads", LoroList::new()).unwrap();
    let clips = tm.insert_container("clips", LoroList::new()).unwrap();

    let (_pat, slot) = write_slot_and_pattern(&root, "t1");
    // A live clip, a dangling-slot clip, and a zero-length clip.
    write_clip(&clips, "c-ok", &slot, 3840);
    write_clip(&clips, "c-dangling", "ghost-slot", 3840);
    write_clip(&clips, "c-zerolen", &slot, 0);
    doc.raw_doc().commit();

    let m = doc.materialize();
    let track = &m.project.tracks[0];
    let ids: Vec<&str> = track
        .clips
        .iter()
        .map(|c| {
            let Clip::PatternClip { id, .. } = c else {
                panic!("expected pattern clip")
            };
            id.as_str()
        })
        .collect();
    assert_eq!(ids, vec!["c-ok"], "dangling and len<=0 clips must drop");
    assert!(m.warnings.len() >= 2, "warnings: {:?}", m.warnings);
    assert!(
        m.warnings.iter().any(|w| w.contains("c-dangling")),
        "warnings: {:?}",
        m.warnings
    );
    assert!(
        m.warnings.iter().any(|w| w.contains("c-zerolen")),
        "warnings: {:?}",
        m.warnings
    );
    // The live slot and pattern survive.
    assert!(m.project.slots.contains_key("s1"));
    assert!(m.project.patterns.contains_key("p1"));
}
