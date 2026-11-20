//! M0 data-safety property tests (docs/milestones.md, M0 done-when).
//!
//! Everything here goes through the public API only — `Core`, `Command`,
//! `Query`, `ProjectDoc`. `ProjectDoc::raw_doc()` is used solely to build
//! the "garbage ops" peer doc that a malicious/buggy remote could send.

use std::collections::{BTreeMap, HashSet};

use loro::{Container, ExportMode, LoroDoc, LoroList, LoroMap, LoroValue, ValueOrContainer};
use proptest::prelude::*;
use rdaw_core::{
    Clip, Command, Core, Instrument, Origin, Project, ProjectDoc, Query, SamplerMode, TrackKind,
    NAME_MAX_CHARS, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB, PATTERN_LEN_MAX, PATTERN_LEN_MIN,
    PATTERN_LEN_STEP, TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};
use serde_json::Value;
use tempfile::TempDir;

fn cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 64,
        ..ProptestConfig::default()
    }
}

fn user() -> Origin {
    Origin::User("prop".to_string())
}

/// One step in a random command sequence: either a single command, a
/// `begin_tx` … commands … `end_tx` block (the "pair" the brief asks for),
/// or a `create_pattern` resolved at apply time against the tracks the
/// core actually has (plus a deliberate bogus id to hit the error path).
#[derive(Debug, Clone)]
enum Step {
    // Boxed: Command's pad variants are large (clippy::large_enum_variant).
    Cmd(Box<Command>),
    Tx(Vec<Command>),
    CreatePattern {
        pick: usize,
        name: Option<String>,
        length_ticks: Option<u64>,
    },
}

/// `set_tempo` with ANY f64 (incl. NaN/inf/out-of-range), `rename_project`
/// with ANY string (incl. empty/whitespace/long/unicode), `set_key` with
/// mostly-valid roots/scales plus garbage, or `add_track`
/// with mostly-valid args and the occasional bogus kind/preset. Invalid
/// inputs just make `dispatch` return `Err`; the caller ignores failures.
fn arb_mutation() -> impl Strategy<Value = Command> {
    prop_oneof![
        3 => any::<f64>().prop_map(|bpm| Command::SetTempo { bpm }),
        2 => any::<String>().prop_map(|name| Command::RenameProject { name }),
        2 => (
            prop_oneof![
                4 => prop::sample::select(vec![
                    "C", "C#", "Db", "eb", "F#", "a", "Bb", "G#",
                ])
                    .prop_map(String::from),
                1 => any::<String>(),
            ],
            prop_oneof![
                4 => prop::sample::select(vec![
                    "major", "minor", "dorian", "lydian", "harmonic_minor",
                    "minor_pentatonic", "blues", "CHROMATIC",
                ])
                    .prop_map(String::from),
                1 => any::<String>(),
            ],
        )
            .prop_map(|(root, scale)| Command::SetKey { root, scale }),
        2 => (
            prop_oneof![4 => Just("instrument".to_string()), 1 => any::<String>()],
            prop::option::of(prop_oneof![
                3 => Just("starter_kit".to_string()),
                1 => any::<String>()
            ]),
            prop::option::of(any::<String>()),
            prop::option::of(any::<u32>()),
        )
            .prop_map(|(kind, instrument_preset, name, index)| Command::AddTrack {
                kind,
                instrument_preset,
                name,
                index,
            }),
    ]
}

/// Mostly a valid `length_ticks` (a multiple of 240 in range), sometimes
/// raw u64 garbage that must error.
fn arb_length_ticks() -> impl Strategy<Value = Option<u64>> {
    prop::option::of(prop_oneof![
        3 => (1u64..=1024).prop_map(|n| n * 240),
        1 => any::<u64>(),
    ])
}

fn arb_create_pattern_step() -> impl Strategy<Value = Step> {
    (
        any::<usize>(),
        prop::option::of(any::<String>()),
        arb_length_ticks(),
    )
        .prop_map(|(pick, name, length_ticks)| Step::CreatePattern {
            pick,
            name,
            length_ticks,
        })
}

/// Full sequence space: mutations, create_pattern, undo, redo, and tx pairs.
fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => arb_mutation().prop_map(|c| Step::Cmd(Box::new(c))),
        2 => arb_create_pattern_step(),
        1 => Just(Step::Cmd(Box::new(Command::Undo {}))),
        1 => Just(Step::Cmd(Box::new(Command::Redo {}))),
        2 => prop::collection::vec(arb_mutation(), 0..6).prop_map(Step::Tx),
    ]
}

/// Mutations and tx pairs only — no bare undo/redo, so the number of undo
/// steps applied is exact (needed by `undo_round_trip`).
fn arb_undoable_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => arb_mutation().prop_map(|c| Step::Cmd(Box::new(c))),
        2 => arb_create_pattern_step(),
        1 => prop::collection::vec(arb_mutation(), 0..4).prop_map(Step::Tx),
    ]
}

/// Applies `steps` to `core`, ignoring `Err` results (invalid commands write
/// nothing). Returns the exact undo-stack depth afterwards — a command that
/// succeeds but records no ops (e.g. a same-value set) leaves no undo step,
/// so the stack, not the dispatch result, is the source of truth. A tx whose
/// ops net out to zero still records one "phantom" item, so the depth is an
/// upper bound on the number of `undo` calls that report `undone:true`.
/// Every
/// `changed` undoable command must grow the depth by EXACTLY one step — a
/// two-commit command or a lost recording is a bug this asserts, not
/// something the returned count should hide.
fn apply(core: &mut Core, steps: &[Step]) -> usize {
    let assert_step = |core: &Core, before: usize, ok: &rdaw_core::DispatchOk, cmd: &Command| {
        if ok.changed && cmd.undoable() {
            assert_eq!(
                core.undo_count(),
                before + 1,
                "{cmd:?} reported changed but the undo depth did not grow by exactly 1"
            );
        }
    };
    for step in steps {
        match step {
            Step::Cmd(cmd) => {
                let before = core.undo_count();
                if let Ok(ok) = core.dispatch(cmd.as_ref().clone(), user()) {
                    assert_step(core, before, &ok, cmd);
                }
            }
            Step::Tx(inner) => {
                let before = core.undo_count();
                if core
                    .dispatch(
                        Command::BeginTx {
                            label: "prop tx".to_string(),
                        },
                        user(),
                    )
                    .is_err()
                {
                    continue;
                }
                let mut recorded = false;
                for cmd in inner {
                    if let Ok(ok) = core.dispatch(cmd.clone(), user()) {
                        if ok.changed && cmd.undoable() {
                            recorded = true;
                        }
                    }
                }
                core.dispatch(Command::EndTx {}, user()).ok();
                // The whole tx is one grouped undo step — exactly one
                // when any of its commands recorded, zero otherwise.
                assert_eq!(
                    core.undo_count(),
                    before + usize::from(recorded),
                    "tx must grow the undo depth by exactly one grouped step"
                );
            }
            Step::CreatePattern {
                pick,
                name,
                length_ticks,
            } => {
                // Pick a real track id, or (deliberately, ~1/(n+1) of the
                // time) a bogus one to exercise the error path.
                let ids: Vec<String> = core.project().tracks.iter().map(|t| t.id.clone()).collect();
                let track = match pick % (ids.len() + 1) {
                    i if i < ids.len() => ids[i].clone(),
                    _ => "bogus-track-id".to_string(),
                };
                let cmd = Command::CreatePattern {
                    track,
                    name: name.clone(),
                    length_ticks: *length_ticks,
                };
                let before = core.undo_count();
                if let Ok(ok) = core.dispatch(cmd.clone(), user()) {
                    assert_step(core, before, &ok, &cmd);
                }
            }
        }
    }
    core.undo_count()
}

/// `list_history` output as an id→entry map: a *set* of changes, so peers
/// can be compared regardless of merge order.
fn history_set(core: &mut Core) -> BTreeMap<String, Value> {
    let r = core
        .dispatch(Command::ListHistory { limit: Some(1000) }, user())
        .expect("list_history");
    r.value["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .map(|e| (e["id"].as_str().expect("id").to_string(), e.clone()))
        .collect()
}

fn fresh_peer(other: &Core) -> Core {
    let mut core = Core::new_empty();
    // Random u64 peer ids; collision is ~impossible, but never rely on it.
    while core.peer_id() == other.peer_id() {
        core = Core::new_empty();
    }
    core
}

fn assert_valid_project(p: &Project) {
    assert!(
        (TEMPO_MIN..=TEMPO_MAX).contains(&p.tempo_bpm),
        "tempo out of range: {}",
        p.tempo_bpm
    );
    assert!(!p.name.trim().is_empty(), "name must be non-empty");
    assert!(
        p.name.chars().count() <= NAME_MAX_CHARS,
        "name too long: {} chars",
        p.name.chars().count()
    );
    // The key is always a valid root + scale (canonicalized at
    // materialize; garbage falls back to the default).
    assert!(
        rdaw_core::theory::parse_root(&p.key.root).is_some(),
        "key root {}",
        p.key.root
    );
    assert!(
        rdaw_core::theory::parse_scale(&p.key.scale).is_some(),
        "key scale {}",
        p.key.scale
    );

    // Tracks: unique ids, valid names/colors, pads with unique keys and
    // finite gains in range, clips with positive len and live slots.
    let track_ids: HashSet<&str> = p.tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(track_ids.len(), p.tracks.len(), "duplicate track ids");
    for t in &p.tracks {
        assert!(!t.id.is_empty());
        assert!(!t.name.trim().is_empty(), "track {} name", t.id);
        assert!(
            t.color < TRACK_COLOR_COUNT,
            "track {} color {}",
            t.id,
            t.color
        );
        match &t.kind {
            TrackKind::Audio { .. } => {}
            TrackKind::Instrument { instrument } => {
                if let Instrument::Sampler {
                    mode: SamplerMode::Kit { pads },
                } = instrument
                {
                    let keys: HashSet<u8> = pads.iter().map(|p| p.key).collect();
                    assert_eq!(keys.len(), pads.len(), "duplicate pad keys on {}", t.id);
                    for pad in pads {
                        assert!(!pad.id.is_empty());
                        assert!(!pad.sample.is_empty());
                        assert!(pad.gain_db.is_finite());
                        assert!(
                            (PAD_GAIN_MIN_DB..=PAD_GAIN_MAX_DB).contains(&pad.gain_db),
                            "pad gain {}",
                            pad.gain_db
                        );
                    }
                }
            }
        }
        for c in &t.clips {
            let Clip::PatternClip { id, slot, len, .. } = c else {
                panic!("expected pattern clip")
            };
            assert!(!id.is_empty());
            assert!(*len > 0, "clip {id} len");
            assert!(
                p.slots.contains_key(slot),
                "clip {id} on {} → missing slot {slot}",
                t.id
            );
        }
    }

    // Patterns: quantized in-range length, bounded swing, notes with
    // unique ids, positive len and bounded vel/finite detune.
    for (pid, pat) in &p.patterns {
        assert_eq!(&pat.id, pid);
        assert!(!pat.name.trim().is_empty());
        assert!(
            (PATTERN_LEN_MIN..=PATTERN_LEN_MAX).contains(&pat.length_ticks),
            "pattern {pid} length {}",
            pat.length_ticks
        );
        assert_eq!(pat.length_ticks % PATTERN_LEN_STEP, 0);
        assert!((0.0..=1.0).contains(&pat.swing), "pattern {pid} swing");
        let note_ids: HashSet<&str> = pat.notes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            note_ids.len(),
            pat.notes.len(),
            "duplicate note ids in {pid}"
        );
        for n in &pat.notes {
            assert!(!n.id.is_empty());
            assert!(n.len > 0, "note {} len", n.id);
            assert!((0.0..=1.0).contains(&n.vel), "note {} vel", n.id);
            assert!(n.detune.is_finite(), "note {} detune", n.id);
        }
    }

    // Slots: live track, live non-empty variants, in-range active/keeper.
    for (sid, s) in &p.slots {
        assert_eq!(&s.id, sid);
        assert!(
            track_ids.contains(s.track.as_str()),
            "slot {sid} → missing track {}",
            s.track
        );
        assert!(!s.variants.is_empty(), "slot {sid} has no variants");
        for v in &s.variants {
            assert!(
                p.patterns.contains_key(v),
                "slot {sid} → missing pattern {v}"
            );
        }
        assert!(
            s.active < s.variants.len(),
            "slot {sid} active out of range"
        );
        if let Some(k) = s.keeper {
            assert!(k < s.variants.len(), "slot {sid} keeper out of range");
        }
    }

    if let Some(lr) = &p.loop_region {
        assert!(lr.end > lr.start, "loop region end <= start");
    }
}

/// Kinds of garbage a remote peer can write into the project schema.
#[derive(Debug, Clone)]
enum Garbage {
    TempoString,
    TempoNan,
    TempoNeg,
    TempoHuge,
    TempoMissing,
    NameNumber,
    NameEmpty,
    NameHuge,
    TempoContainer,
    SchemaBad,
    UnknownKey,
    NoProject,
    ProjectNotMap,
    TracksNotList,
    TrackNotMap,
    TrackBadFields,
    BadPad,
    BadClip,
    BadPattern,
    BadSlot,
    BadLoop,
    BadMetronome,
}

fn arb_garbage() -> impl Strategy<Value = Garbage> {
    prop_oneof![
        Just(Garbage::TempoString),
        Just(Garbage::TempoNan),
        Just(Garbage::TempoNeg),
        Just(Garbage::TempoHuge),
        Just(Garbage::TempoMissing),
        Just(Garbage::NameNumber),
        Just(Garbage::NameEmpty),
        Just(Garbage::NameHuge),
        Just(Garbage::TempoContainer),
        Just(Garbage::SchemaBad),
        Just(Garbage::UnknownKey),
        Just(Garbage::NoProject),
        Just(Garbage::ProjectNotMap),
        Just(Garbage::TracksNotList),
        Just(Garbage::TrackNotMap),
        Just(Garbage::TrackBadFields),
        Just(Garbage::BadPad),
        Just(Garbage::BadClip),
        Just(Garbage::BadPattern),
        Just(Garbage::BadSlot),
        Just(Garbage::BadLoop),
        Just(Garbage::BadMetronome),
    ]
}

/// Whether this garbage kind must produce at least one materialize warning.
/// (Missing keys fall back silently and unknown keys are ignored by design.)
fn warns(g: &Garbage) -> bool {
    !matches!(
        g,
        Garbage::TempoMissing | Garbage::UnknownKey | Garbage::NoProject | Garbage::ProjectNotMap
    )
}

/// Builds a Loro update blob containing ops a hostile peer could send.
///
/// For value-level garbage we make the peer *import the target doc first* so
/// its bad writes causally follow ours and deterministically win the map
/// merge, whatever the random peer ids are.
fn garbage_updates(core: &Core, g: &Garbage) -> Vec<u8> {
    match g {
        Garbage::ProjectNotMap => {
            // A doc whose "project" root is a LIST, not a map.
            let peer = LoroDoc::new();
            peer.get_list("project")
                .insert(0, "not a project")
                .expect("write garbage");
            peer.commit();
            peer.export(ExportMode::all_updates())
                .expect("export garbage")
        }
        Garbage::NoProject => {
            // A doc that only writes to an unrelated root container.
            let peer = LoroDoc::new();
            peer.get_text("notes").insert(0, "hi").expect("write");
            peer.commit();
            peer.export(ExportMode::all_updates())
                .expect("export garbage")
        }
        _ => {
            let peer = ProjectDoc::new();
            peer.import_updates(&core.export_updates(&[]).expect("export"))
                .expect("peer imports target doc");
            let root = peer.raw_doc().get_map("project");
            match g {
                Garbage::TempoString => root.insert("tempo_bpm", "fast").unwrap(),
                Garbage::TempoNan => root.insert("tempo_bpm", f64::NAN).unwrap(),
                Garbage::TempoNeg => root.insert("tempo_bpm", -5.0).unwrap(),
                Garbage::TempoHuge => root.insert("tempo_bpm", 1e9).unwrap(),
                Garbage::TempoMissing => root.delete("tempo_bpm").unwrap(),
                Garbage::NameNumber => root.insert("name", 42_i64).unwrap(),
                Garbage::NameEmpty => root.insert("name", "").unwrap(),
                Garbage::NameHuge => root.insert("name", "x".repeat(10 * 1024)).unwrap(),
                Garbage::TempoContainer => {
                    root.insert_container("tempo_bpm", LoroMap::new()).unwrap();
                }
                Garbage::SchemaBad => root.insert("schema_version", "one").unwrap(),
                Garbage::UnknownKey => root.insert("mystery_field", "???").unwrap(),
                Garbage::NoProject | Garbage::ProjectNotMap => unreachable!(),
                Garbage::TracksNotList => root.insert("tracks", "nope").unwrap(),
                Garbage::TrackNotMap => {
                    let tl = root.ensure_mergeable_movable_list("tracks").unwrap();
                    tl.push("not a track").unwrap();
                }
                Garbage::TrackBadFields => {
                    let tl = root.ensure_mergeable_movable_list("tracks").unwrap();
                    let tm = garbage_track(&tl, "t1");
                    tm.insert("role", "xylophone").unwrap();
                    tm.insert("color", 99_i64).unwrap();
                    tm.insert("mute", "loud").unwrap();
                }
                Garbage::BadPad => {
                    let tl = root.ensure_mergeable_movable_list("tracks").unwrap();
                    let tm = garbage_track(&tl, "t1");
                    let pads = map_get(&tm, "instrument")
                        .and_then(|m| map_get(&m, "mode"))
                        .and_then(|m| list_get(&m, "pads"))
                        .expect("pads list");
                    let bad = pads.push_container(LoroMap::new()).unwrap();
                    bad.insert("id", "bp1").unwrap();
                    bad.insert("key", 999_i64).unwrap();
                    bad.insert("sample", "kit:kick").unwrap();
                    bad.insert("gain_db", f64::NAN).unwrap();
                    let incomplete = pads.push_container(LoroMap::new()).unwrap();
                    incomplete.insert("id", "bp2").unwrap();
                    // no key, no sample: structurally invalid pad.
                }
                Garbage::BadClip => {
                    let tl = root.ensure_mergeable_movable_list("tracks").unwrap();
                    let tm = garbage_track(&tl, "t1");
                    let clips = list_get(&tm, "clips").expect("clips list");
                    // Dangling slot.
                    let c = clips.push_container(LoroMap::new()).unwrap();
                    c.insert("type", "pattern_clip").unwrap();
                    c.insert("id", "c1").unwrap();
                    c.insert("slot", "ghost-slot").unwrap();
                    c.insert("start", 0_i64).unwrap();
                    c.insert("len", 240_i64).unwrap();
                    c.insert("muted", false).unwrap();
                    // Non-positive length.
                    let c = clips.push_container(LoroMap::new()).unwrap();
                    c.insert("type", "pattern_clip").unwrap();
                    c.insert("id", "c2").unwrap();
                    c.insert("slot", "ghost-slot").unwrap();
                    c.insert("len", 0_i64).unwrap();
                    // Unknown clip type.
                    let c = clips.push_container(LoroMap::new()).unwrap();
                    c.insert("type", "hologram_clip").unwrap();
                    c.insert("id", "c3").unwrap();
                    c.insert("len", 240_i64).unwrap();
                }
                Garbage::BadPattern => {
                    let pm = root.ensure_mergeable_map("patterns").unwrap();
                    let p = pm.insert_container("pat1", LoroMap::new()).unwrap();
                    p.insert("id", "pat1").unwrap();
                    p.insert("name", "X").unwrap();
                    p.insert("length_ticks", -5_i64).unwrap();
                    p.insert("swing", 9.0_f64).unwrap();
                    p.insert("origin", "alien").unwrap();
                    let notes = p.insert_container("notes", LoroList::new()).unwrap();
                    // Out-of-range key: clamped, not dropped.
                    let n = notes.push_container(LoroMap::new()).unwrap();
                    n.insert("id", "n1").unwrap();
                    n.insert("key", 200_i64).unwrap();
                    n.insert("start", 0_i64).unwrap();
                    n.insert("len", 240_i64).unwrap();
                    // Non-positive len: dropped.
                    let n = notes.push_container(LoroMap::new()).unwrap();
                    n.insert("id", "n2").unwrap();
                    n.insert("key", 60_i64).unwrap();
                    n.insert("len", 0_i64).unwrap();
                    // Negative start / out-of-range vel / NaN detune: clamped.
                    let n = notes.push_container(LoroMap::new()).unwrap();
                    n.insert("id", "n3").unwrap();
                    n.insert("key", 60_i64).unwrap();
                    n.insert("start", -10_i64).unwrap();
                    n.insert("len", 240_i64).unwrap();
                    n.insert("vel", 4.0_f64).unwrap();
                    n.insert("detune", f64::NAN).unwrap();
                }
                Garbage::BadSlot => {
                    let sm = root.ensure_mergeable_map("slots").unwrap();
                    let s = sm.insert_container("slot1", LoroMap::new()).unwrap();
                    s.insert("id", "slot1").unwrap();
                    s.insert("track", "ghost-track").unwrap();
                    let v = s.insert_container("variants", LoroList::new()).unwrap();
                    v.push("ghost-pat").unwrap();
                    s.insert("active", 9_i64).unwrap();
                    s.insert("keeper", -3_i64).unwrap();
                }
                Garbage::BadLoop => {
                    root.insert(
                        "loop_region",
                        LoroValue::Map(
                            vec![
                                ("start".to_string(), LoroValue::I64(100)),
                                ("end".to_string(), LoroValue::I64(50)),
                            ]
                            .into(),
                        ),
                    )
                    .unwrap();
                }
                Garbage::BadMetronome => root.insert("metronome", 42_i64).unwrap(),
            }
            peer.raw_doc().commit();
            peer.export_updates(&core.version())
                .expect("export garbage")
        }
    }
}

/// Extracts a `LoroMap` container field (for building structured garbage).
fn map_get(m: &LoroMap, key: &str) -> Option<LoroMap> {
    match m.get(key) {
        Some(ValueOrContainer::Container(Container::Map(mm))) => Some(mm),
        _ => None,
    }
}

/// Extracts a `LoroList` container field (for building structured garbage).
fn list_get(m: &LoroMap, key: &str) -> Option<LoroList> {
    match m.get(key) {
        Some(ValueOrContainer::Container(Container::List(l))) => Some(l),
        _ => None,
    }
}

/// Writes a structurally valid kit track into a `tracks` movable list so a
/// garbage case can then corrupt individual fields on top of it.
fn garbage_track(tracks: &loro::LoroMovableList, id: &str) -> LoroMap {
    let tm = tracks
        .insert_container(tracks.len(), LoroMap::new())
        .expect("insert track map");
    tm.insert("id", id).expect("id");
    tm.insert("name", "T").expect("name");
    tm.insert("color", 0_i64).expect("color");
    tm.insert("role", "drums").expect("role");
    tm.insert("kind", "instrument").expect("kind");
    let im = tm
        .insert_container("instrument", LoroMap::new())
        .expect("instr");
    im.insert("type", "sampler").expect("type");
    let mode = im.insert_container("mode", LoroMap::new()).expect("mode");
    mode.insert("type", "kit").expect("kit");
    mode.insert_container("pads", LoroList::new())
        .expect("pads");
    tm.insert_container("clips", LoroList::new())
        .expect("clips");
    tm.insert("mute", false).expect("mute");
    tm.insert("solo", false).expect("solo");
    tm
}

proptest! {
    #![proptest_config(cfg())]

    /// N applied commands, undo all → starting project; redo all → the
    /// end project. Undo/redo leave history append-only. A tx whose ops
    /// net out to zero records a "phantom" undo item whose inverse is
    /// empty: `undo` consumes it inside the same call, so `undone:false`
    /// means the stack is drained and the `undone:true` count — the real
    /// steps, one per call — is at most the stack depth `steps`.
    #[test]
    fn undo_round_trip(seq in prop::collection::vec(arb_undoable_step(), 0..15)) {
        let mut core = Core::new_empty();
        let start = core.project();
        let steps = apply(&mut core, &seq);
        let end = core.project();

        let mut undos = 0;
        while undos < steps {
            let r = core.dispatch(Command::Undo {}, user()).expect("undo");
            if r.value["undone"] == serde_json::json!(false) {
                break;
            }
            undos += 1;
        }
        prop_assert_eq!(core.project(), start, "undoing all steps must restore the start");
        // The undo stack is drained exactly: the next undo is a no-op.
        let r = core.dispatch(Command::Undo {}, user()).expect("undo");
        prop_assert!(r.value["undone"] == serde_json::json!(false));

        // Only real undo steps push a redo item — phantoms never reach
        // the redo stack — so exactly `undos` redos replay, then it drains.
        for i in 0..undos {
            let r = core.dispatch(Command::Redo {}, user()).expect("redo");
            prop_assert!(r.value["redone"] == serde_json::json!(true), "redo #{} of {}", i, undos);
        }
        prop_assert_eq!(core.project(), end, "redoing all steps must restore the end");
        let r = core.dispatch(Command::Redo {}, user()).expect("redo");
        prop_assert!(r.value["redone"] == serde_json::json!(false));
    }

    /// save_project → open_project in a new Core preserves both the
    /// materialized project and the full change history.
    #[test]
    fn save_load_round_trip(seq in prop::collection::vec(arb_step(), 0..15)) {
        let mut core = Core::new_empty();
        apply(&mut core, &seq);

        let tmp = TempDir::new().expect("tempdir");
        let dir = tmp.path().join("song");
        let dir_s = dir.to_string_lossy().into_owned();
        core.dispatch(
            Command::SaveProject {
                path: Some(dir_s.clone()),
            },
            user(),
        )
        .expect("save_project");

        let mut loaded = Core::new_empty();
        loaded
            .dispatch(Command::OpenProject { path: dir_s }, user())
            .expect("open_project");

        prop_assert_eq!(loaded.project(), core.project());
        prop_assert_eq!(history_set(&mut loaded), history_set(&mut core));
    }

    /// Two peers (distinct peer ids) edit concurrently, then exchange
    /// version vectors + update blobs both ways → identical projects and
    /// identical history sets. The import order must not matter: a forked
    /// copy of the same pair replays the exchange in the opposite order.
    #[test]
    fn two_peers_converge(
        seq_a in prop::collection::vec(arb_step(), 0..15),
        seq_b in prop::collection::vec(arb_step(), 0..15),
    ) {
        let mut a = Core::new_empty();
        let mut b = fresh_peer(&a);
        apply(&mut a, &seq_a);
        apply(&mut b, &seq_b);

        let va = a.version();
        let vb = b.version();
        let to_b = a.export_updates(&vb).expect("export a->b");
        let to_a = b.export_updates(&va).expect("export b->a");

        // Forks replay the same pre-exchange state in the opposite order.
        let mut a2 = a.fork();
        let mut b2 = b.fork();

        // Order 1: a receives b's ops first.
        prop_assert!(a.import_remote(&to_a).expect("a imports"));
        prop_assert!(b.import_remote(&to_b).expect("b imports"));
        // Order 2: b receives a's ops first.
        prop_assert!(b2.import_remote(&to_b).expect("b2 imports"));
        prop_assert!(a2.import_remote(&to_a).expect("a2 imports"));

        let p = a.project();
        prop_assert_eq!(b.project(), p.clone());
        prop_assert_eq!(a2.project(), p.clone());
        prop_assert_eq!(b2.project(), p.clone());

        let h = history_set(&mut a);
        prop_assert_eq!(history_set(&mut b), h.clone());
        prop_assert_eq!(history_set(&mut a2), h.clone());
        prop_assert_eq!(history_set(&mut b2), h);
    }

    /// Fork a Core, edit both sides, merge fork→orig then orig→fork: the
    /// merged project stays valid and both sides converge to it.
    #[test]
    fn fork_edit_both_merge_valid(
        seq_orig in prop::collection::vec(arb_step(), 0..15),
        seq_fork in prop::collection::vec(arb_step(), 0..15),
    ) {
        let mut orig = Core::new_empty();
        let mut f = orig.fork();
        while f.peer_id() == orig.peer_id() {
            f = orig.fork();
        }
        prop_assert_ne!(orig.peer_id(), f.peer_id(), "fork must get a new peer id");

        // The oplog both sides share at fork time (each side's own base).
        let v_base_orig = orig.version();
        let v_base_f = f.version();
        apply(&mut orig, &seq_orig);
        let orig_added = orig.version() != v_base_orig;
        apply(&mut f, &seq_fork);
        let fork_added = f.version() != v_base_f;

        let v_orig = orig.version();
        let v_f = f.version();

        // Merge the fork's edits into the original — `changed` iff the fork
        // actually wrote ops beyond the base (empty sequences legitimately
        // export an empty update blob).
        let fork_ops = f.export_updates(&v_orig).expect("export fork");
        prop_assert_eq!(
            orig.import_remote(&fork_ops).expect("orig imports fork"),
            fork_added,
            "import must report changed iff the fork had new ops"
        );
        let merged = orig.project();
        assert_valid_project(&merged);

        // Merge back the other way: both sides end up identical.
        let orig_ops = orig.export_updates(&v_f).expect("export orig");
        prop_assert_eq!(
            f.import_remote(&orig_ops).expect("fork imports orig"),
            orig_added,
            "import must report changed iff orig had new ops"
        );
        prop_assert_eq!(f.project(), merged);
        prop_assert_eq!(history_set(&mut f), history_set(&mut orig));
    }

    /// (a) Random bytes into import_remote → Err, no panic, project
    /// untouched. (b) Real Loro ops carrying schema-breaking values → Ok,
    /// and materialize still yields a valid project (with warnings where
    /// the bad value is observable).
    #[test]
    fn garbage_ops_survive(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        g in arb_garbage(),
    ) {
        let mut core = Core::new_empty();
        core.dispatch(Command::SetTempo { bpm: 150.0 }, user()).unwrap();
        core.dispatch(
            Command::RenameProject {
                name: "Base".to_string(),
            },
            user(),
        )
        .unwrap();
        let before = core.project();
        let v_before = core.version();

        prop_assert!(core.import_remote(&bytes).is_err(), "random bytes must be rejected");
        prop_assert_eq!(core.project(), before, "rejected blob must not change the project");
        prop_assert_eq!(core.version(), v_before, "rejected blob must not change the oplog");

        let blob = garbage_updates(&core, &g);
        prop_assert!(core.import_remote(&blob).expect("import garbage ops"), "blob must add ops");
        let p = core.project();
        assert_valid_project(&p);

        if warns(&g) {
            let ctx = core.query(Query::GetContext { full: None }).expect("get_context");
            let w = ctx["warnings"].as_array().expect("warnings array");
            prop_assert!(!w.is_empty(), "garbage {:?} must produce materialize warnings", g);
        }
    }

    /// Every command that actually changes state adds exactly one history
    /// entry. A same-value set is a no-op: `changed:false`, no entry, no
    /// undo step (an undo item with an empty inverse would undo/redo
    /// nothing).
    #[test]
    fn history_counts_each_command(
        seq in prop::collection::vec(arb_mutation(), 0..20),
    ) {
        let mut core = Core::new_empty();
        let mut ok = 0usize;
        for cmd in &seq {
            if let Ok(r) = core.dispatch(cmd.clone(), user()) {
                if r.changed {
                    ok += 1;
                }
            }
        }
        // 100 BPM differs from the default: one entry. The identical
        // repeat is a no-op: no entry.
        core.dispatch(Command::SetTempo { bpm: 100.0 }, user())
            .expect("set_tempo");
        let r = core
            .dispatch(Command::SetTempo { bpm: 100.0 }, user())
            .expect("set_tempo again");
        prop_assert!(!r.changed, "same-value set_tempo must be a no-op");
        ok += 1;

        let entries = history_set(&mut core);
        prop_assert_eq!(entries.len(), 1 + ok, "history = \"New project\" + one entry per changing command");
    }
}
