//! C-177 acceptance tests (M9-3): per-track automation lanes —
//! `Track.automation` of linear breakpoints targeting the track's
//! volume/pan, a send by return id, an instrument param, or an effect
//! param; three undoable commands (`add_automation_lane`,
//! `set_automation_points`, `remove_automation_lane`); lane cleanup in
//! the same commit when a targeted effect/return/instrument-param
//! vanishes; materialize repairs hostile lane data without panic
//! (docs/milestones.md:146, docs/product.md §6.7).

use loro::{LoroMap, LoroValue};
use rdaw_core::{
    AutomationPoint, AutomationTarget, Command, Core, Origin, ProjectDoc, Query,
    AUTOMATION_POINTS_MAX,
};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, user()).expect("dispatch").value
}

fn dispatch_err(core: &mut Core, cmd: Command) -> String {
    core.dispatch(cmd, user())
        .expect_err("dispatch must fail")
        .message
        .to_string()
}

fn context(core: &Core) -> Value {
    core.query(Query::GetContext { full: None })
        .expect("get_context")
}

/// `tracks[].automation` of the track `track` inside a get_context
/// result.
fn ctx_lanes<'a>(ctx: &'a Value, track: &str) -> &'a Value {
    let t = ctx["project"]["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .find(|t| t["id"] == json!(track))
        .expect("track in context");
    &t["automation"]
}

/// `track`'s materialized lanes.
fn lanes_of(core: &Core, track: &str) -> Vec<rdaw_core::AutomationLane> {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .automation
        .clone()
}

/// A second track — the synth preset so `instrument_param` targets
/// resolve.
fn add_synth_track(core: &mut Core) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("synth_basic".to_string()),
            name: Some("Keys".to_string()),
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

fn add_lane(core: &mut Core, track: &str, target: AutomationTarget) -> String {
    dispatch(
        core,
        Command::AddAutomationLane {
            track: track.to_string(),
            target,
        },
    )["lane_id"]
        .as_str()
        .expect("lane_id")
        .to_string()
}

fn set_points(core: &mut Core, track: &str, lane: &str, points: &[(u64, f64)]) -> Value {
    dispatch(
        core,
        Command::SetAutomationPoints {
            track: track.to_string(),
            lane: lane.to_string(),
            points: points
                .iter()
                .map(|&(ticks, value)| AutomationPoint { ticks, value })
                .collect(),
        },
    )
}

#[test]
fn add_lane_for_each_target_kind() {
    let mut core = Core::new();
    let track = add_synth_track(&mut core);
    let reverb = core.project().returns[0].id.clone();
    let comp = dispatch(
        &mut core,
        Command::AddEffect {
            track: track.clone(),
            kind: "compressor".to_string(),
            index: None,
        },
    )["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();

    let targets = [
        AutomationTarget::Volume,
        AutomationTarget::Pan,
        AutomationTarget::Send {
            return_id: reverb.clone(),
        },
        AutomationTarget::InstrumentParam {
            param: "cutoff_hz".to_string(),
        },
        AutomationTarget::EffectParam {
            effect: comp.clone(),
            param: "threshold_db".to_string(),
        },
    ];
    let mut ids = Vec::new();
    for t in &targets {
        let v = dispatch(
            &mut core,
            Command::AddAutomationLane {
                track: track.clone(),
                target: t.clone(),
            },
        );
        assert_eq!(v["track"], json!(track));
        ids.push(v["lane_id"].as_str().expect("lane_id").to_string());
    }

    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 5, "lanes: {lanes:?}");
    for (i, t) in targets.iter().enumerate() {
        assert_eq!(lanes[i].id, ids[i]);
        assert_eq!(&lanes[i].target, t);
        assert!(lanes[i].points.is_empty());
    }
}

#[test]
fn add_lane_errors_list_valid_targets() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone(); // kit "Drums"
    let reverb = core.project().returns[0].id.clone();

    // A send to a return that does not exist errors and lists the
    // track's valid targets: volume, pan, the returns — but no
    // instrument params (a kit has none).
    let e = dispatch_err(
        &mut core,
        Command::AddAutomationLane {
            track: track.clone(),
            target: AutomationTarget::Send {
                return_id: "ghost".to_string(),
            },
        },
    );
    assert!(e.contains("\"kind\":\"volume\""), "{e}");
    assert!(e.contains("\"kind\":\"pan\""), "{e}");
    assert!(e.contains(&reverb), "{e}");
    assert!(e.contains("\"kind\":\"send\""), "{e}");
    // A kit has no numeric instrument params, so none are offered.
    assert!(!e.contains("{\"kind\":\"instrument_param\""), "{e}");

    // instrument_param on a kit — no automatable params.
    let e = dispatch_err(
        &mut core,
        Command::AddAutomationLane {
            track: track.clone(),
            target: AutomationTarget::InstrumentParam {
                param: "cutoff_hz".to_string(),
            },
        },
    );
    assert!(e.contains("\"kind\":\"volume\""), "{e}");

    // effect_param naming an effect that is not on the strip.
    let e = dispatch_err(
        &mut core,
        Command::AddAutomationLane {
            track: track.clone(),
            target: AutomationTarget::EffectParam {
                effect: "ghost".to_string(),
                param: "threshold_db".to_string(),
            },
        },
    );
    assert!(e.contains("Valid targets"), "{e}");

    // A return id or "master" is not a track.
    let e = dispatch_err(
        &mut core,
        Command::AddAutomationLane {
            track: reverb.clone(),
            target: AutomationTarget::Volume,
        },
    );
    assert!(e.contains(&track), "{e}");
}

#[test]
fn duplicate_lane_rejected_with_existing_id() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);

    let e = dispatch_err(
        &mut core,
        Command::AddAutomationLane {
            track: track.clone(),
            target: AutomationTarget::Volume,
        },
    );
    assert!(e.contains(&lane), "error names the existing lane: {e}");
    assert!(e.contains("already automates"), "{e}");
}

#[test]
fn set_points_sorts_and_rejects_out_of_range() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);

    // Out of order on the wire — stored sorted.
    let v = set_points(
        &mut core,
        &track,
        &lane,
        &[(3840, -12.0), (0, 0.0), (1920, -6.0)],
    );
    assert_eq!(v["points"], json!(3));
    let lanes = lanes_of(&core, &track);
    assert_eq!(
        lanes[0].points,
        vec![
            AutomationPoint {
                ticks: 0,
                value: 0.0
            },
            AutomationPoint {
                ticks: 1920,
                value: -6.0
            },
            AutomationPoint {
                ticks: 3840,
                value: -12.0
            },
        ]
    );

    // Out-of-range value rejected, naming the min–max — no clamping.
    let e = dispatch_err(
        &mut core,
        Command::SetAutomationPoints {
            track: track.clone(),
            lane: lane.clone(),
            points: vec![AutomationPoint {
                ticks: 0,
                value: -999.0,
            }],
        },
    );
    assert!(e.contains("-120"), "{e}");
    assert!(e.contains("6"), "{e}");

    // Non-finite rejected the same way.
    let e = dispatch_err(
        &mut core,
        Command::SetAutomationPoints {
            track: track.clone(),
            lane: lane.clone(),
            points: vec![AutomationPoint {
                ticks: 0,
                value: f64::NAN,
            }],
        },
    );
    assert!(e.contains("-120"), "{e}");

    // Duplicate ticks rejected.
    let e = dispatch_err(
        &mut core,
        Command::SetAutomationPoints {
            track: track.clone(),
            lane: lane.clone(),
            points: vec![
                AutomationPoint {
                    ticks: 240,
                    value: -1.0,
                },
                AutomationPoint {
                    ticks: 240,
                    value: -2.0,
                },
            ],
        },
    );
    assert!(e.contains("240"), "{e}");

    // The cap rejects with its number.
    let e = dispatch_err(
        &mut core,
        Command::SetAutomationPoints {
            track: track.clone(),
            lane: lane.clone(),
            points: (0..=AUTOMATION_POINTS_MAX as u64)
                .map(|t| AutomationPoint {
                    ticks: t,
                    value: 0.0,
                })
                .collect(),
        },
    );
    assert!(e.contains(&AUTOMATION_POINTS_MAX.to_string()), "{e}");

    // Same points again → changed:false, no undo step.
    let ok = core
        .dispatch(
            Command::SetAutomationPoints {
                track: track.clone(),
                lane: lane.clone(),
                points: vec![
                    AutomationPoint {
                        ticks: 0,
                        value: 0.0,
                    },
                    AutomationPoint {
                        ticks: 1920,
                        value: -6.0,
                    },
                    AutomationPoint {
                        ticks: 3840,
                        value: -12.0,
                    },
                ],
            },
            user(),
        )
        .expect("same points");
    assert!(!ok.changed);

    // Unknown lane lists the valid ids.
    let e = dispatch_err(
        &mut core,
        Command::SetAutomationPoints {
            track: track.clone(),
            lane: "ghost".to_string(),
            points: vec![],
        },
    );
    assert!(e.contains(&lane), "{e}");
}

#[test]
fn set_points_is_one_undo_step() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);

    set_points(&mut core, &track, &lane, &[(0, 0.0), (3840, -12.0)]);
    assert_eq!(lanes_of(&core, &track)[0].points.len(), 2);

    // ONE undo restores the empty lane — the whole gesture was one
    // commit.
    dispatch(&mut core, Command::Undo {});
    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 1);
    assert!(lanes[0].points.is_empty(), "one undo cleared the gesture");

    // And the lane itself came from its own undoable commit.
    dispatch(&mut core, Command::Undo {});
    assert!(lanes_of(&core, &track).is_empty());
}

#[test]
fn remove_lane_works_and_lists_valid_ids() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();

    // remove_automation_lane works and lists valid ids on a miss.
    let vol = add_lane(&mut core, &track, AutomationTarget::Volume);
    let e = dispatch_err(
        &mut core,
        Command::RemoveAutomationLane {
            track: track.clone(),
            lane: "ghost".to_string(),
        },
    );
    assert!(e.contains(&vol), "{e}");
    let v = dispatch(
        &mut core,
        Command::RemoveAutomationLane {
            track: track.clone(),
            lane: vol.clone(),
        },
    );
    assert_eq!(v["removed"], json!(true));
    assert!(lanes_of(&core, &track).is_empty());
}

#[test]
fn remove_effect_drops_its_lanes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let comp = dispatch(
        &mut core,
        Command::AddEffect {
            track: track.clone(),
            kind: "compressor".to_string(),
            index: None,
        },
    )["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();

    let fx_lane = add_lane(
        &mut core,
        &track,
        AutomationTarget::EffectParam {
            effect: comp.clone(),
            param: "threshold_db".to_string(),
        },
    );
    let keep = add_lane(&mut core, &track, AutomationTarget::Volume);
    set_points(&mut core, &track, &fx_lane, &[(0, -20.0)]);

    dispatch(
        &mut core,
        Command::RemoveEffect {
            track: track.clone(),
            effect: comp.clone(),
        },
    );
    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 1, "lanes: {lanes:?}");
    assert_eq!(lanes[0].id, keep, "the unrelated lane survives");

    // The drop shared the remove commit: one undo restores effect AND
    // lane.
    dispatch(&mut core, Command::Undo {});
    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 2);
    assert!(lanes.iter().any(|l| l.id == fx_lane));
}

#[test]
fn remove_return_drops_send_lanes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let reverb = core.project().returns[0].id.clone();
    let delay = core.project().returns[1].id.clone();

    let doomed = add_lane(
        &mut core,
        &track,
        AutomationTarget::Send {
            return_id: reverb.clone(),
        },
    );
    let keep = add_lane(
        &mut core,
        &track,
        AutomationTarget::Send {
            return_id: delay.clone(),
        },
    );

    dispatch(
        &mut core,
        Command::RemoveReturn {
            return_id: reverb.clone(),
        },
    );
    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 1, "lanes: {lanes:?}");
    assert_eq!(lanes[0].id, keep);

    // One undo restores bus, sends and the lane together.
    dispatch(&mut core, Command::Undo {});
    let lanes = lanes_of(&core, &track);
    assert!(lanes.iter().any(|l| l.id == doomed));
}

#[test]
fn set_instrument_drops_vanished_param_lanes() {
    let mut core = Core::new();
    let track = add_synth_track(&mut core);
    let doomed = add_lane(
        &mut core,
        &track,
        AutomationTarget::InstrumentParam {
            param: "cutoff_hz".to_string(),
        },
    );
    let keep = add_lane(&mut core, &track, AutomationTarget::Volume);

    // A kit has no numeric instrument params — the synth param lane
    // must go, the volume lane stays.
    dispatch(
        &mut core,
        Command::SetInstrument {
            track: track.clone(),
            preset: "starter_kit".to_string(),
            audio: None,
        },
    );
    let lanes = lanes_of(&core, &track);
    assert_eq!(lanes.len(), 1, "lanes: {lanes:?}");
    assert_eq!(lanes[0].id, keep);

    dispatch(&mut core, Command::Undo {});
    assert!(lanes_of(&core, &track).iter().any(|l| l.id == doomed));
}

/// Writes a raw `automation` lane map on `tm` — the hostile-doc
/// fixture, mirroring the layout commands write.
fn raw_lane(tm: &LoroMap, pos: usize, id: &str, target: LoroValue, points: LoroValue) {
    let lanes = tm.ensure_mergeable_movable_list("automation").unwrap();
    let lm = lanes.insert_container(pos, LoroMap::new()).unwrap();
    lm.insert("id", id).unwrap();
    lm.insert("target", target).unwrap();
    lm.insert("points", points).unwrap();
}

fn vmap(fields: &[(&str, &str)]) -> LoroValue {
    LoroValue::Map(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), LoroValue::String((*v).into())))
            .collect::<Vec<_>>()
            .into(),
    )
}

fn vpoints(points: &[(i64, f64)]) -> LoroValue {
    LoroValue::List(
        points
            .iter()
            .map(|(t, v)| {
                LoroValue::Map(
                    vec![
                        ("ticks".to_string(), LoroValue::I64(*t)),
                        ("value".to_string(), LoroValue::Double(*v)),
                    ]
                    .into(),
                )
            })
            .collect(),
    )
}

#[test]
fn materialize_drops_dangling_and_clamps_points() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");

    // One return so the send target can be checked both ways.
    let returns = root.ensure_mergeable_movable_list("returns").unwrap();
    let rm = returns.insert_container(0, LoroMap::new()).unwrap();
    rm.insert("id", "r1").unwrap();
    rm.insert("name", "Verb").unwrap();
    rm.insert_container("strip", LoroMap::new()).unwrap();

    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T1").unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "synth").unwrap();
    im.insert_container("params", LoroMap::new()).unwrap();
    let sm = tm.insert_container("strip", LoroMap::new()).unwrap();
    let fx = sm
        .insert_container("fx", loro::LoroMovableList::new())
        .unwrap();
    let em = fx.insert_container(0, LoroMap::new()).unwrap();
    em.insert("id", "e1").unwrap();
    em.insert("kind", "reverb").unwrap();

    // The keeper: a valid volume lane whose points are unsorted,
    // out-of-range, duplicated at a tick and partly non-finite.
    raw_lane(
        &tm,
        0,
        "good",
        vmap(&[("kind", "volume")]),
        vpoints(&[
            (3840, -999.0), // > min → clamp to −120, then dedupe
            (0, 0.0),
            (960, f64::NAN), // non-finite → drop the point
            (3840, -6.0),    // same tick, later → wins
        ]),
    );
    // Unknown target kind → drop.
    raw_lane(&tm, 1, "weird", vmap(&[("kind", "warp")]), vpoints(&[]));
    // Send to a return that does not exist → drop.
    raw_lane(
        &tm,
        2,
        "ghost-send",
        vmap(&[("kind", "send"), ("return_id", "nope")]),
        vpoints(&[]),
    );
    // A send that DOES resolve → keep.
    raw_lane(
        &tm,
        3,
        "send",
        vmap(&[("kind", "send"), ("return_id", "r1")]),
        vpoints(&[(0, -12.0)]),
    );
    // effect_param on an effect that is not on the strip → drop.
    raw_lane(
        &tm,
        4,
        "ghost-fx",
        vmap(&[
            ("kind", "effect_param"),
            ("effect", "nope"),
            ("param", "mix"),
        ]),
        vpoints(&[]),
    );
    // A param the named effect does not have → drop.
    raw_lane(
        &tm,
        5,
        "ghost-param",
        vmap(&[
            ("kind", "effect_param"),
            ("effect", "e1"),
            ("param", "nope"),
        ]),
        vpoints(&[]),
    );
    // instrument_param the synth does not have → drop.
    raw_lane(
        &tm,
        6,
        "ghost-ins",
        vmap(&[("kind", "instrument_param"), ("param", "nope")]),
        vpoints(&[]),
    );
    // A second lane for an already automated target → drop.
    raw_lane(&tm, 7, "vol2", vmap(&[("kind", "volume")]), vpoints(&[]));
    // No id at all → drop.
    {
        let lanes = tm.ensure_mergeable_movable_list("automation").unwrap();
        lanes.insert_container(8, LoroMap::new()).unwrap();
    }
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert!(!m.warnings.is_empty(), "repairs must warn");
    let t = &m.project.tracks[0];
    assert_eq!(t.automation.len(), 2, "lanes: {:?}", t.automation);
    assert_eq!(t.automation[0].id, "good");
    assert_eq!(
        t.automation[0].points,
        vec![
            AutomationPoint {
                ticks: 0,
                value: 0.0
            },
            AutomationPoint {
                ticks: 3840,
                value: -6.0
            },
        ],
        "sorted, deduped (last wins), clamped, non-finite dropped"
    );
    assert_eq!(t.automation[1].id, "send");
}

#[test]
fn automation_shows_in_get_context() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);
    set_points(&mut core, &track, &lane, &[(0, 0.0), (3840, -12.0)]);

    let ctx = context(&core);
    let lanes = ctx_lanes(&ctx, &track);
    assert_eq!(
        lanes,
        &json!([{
            "id": lane,
            "target": {"kind": "volume"},
            "points": [{"ticks": 0, "value": 0.0}, {"ticks": 3840, "value": -12.0}],
        }]),
        "lanes: {lanes}"
    );
}

#[test]
fn hostile_automation_never_panics() {
    // An automation field that is not a list, and a lane that is not a
    // map — materialize must warn, not panic.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = tracks.insert_container(0, LoroMap::new()).unwrap();
    tm.insert("id", "t1").unwrap();
    tm.insert("name", "T1").unwrap();
    tm.insert("kind", "audio").unwrap();
    tm.insert("automation", 42.0_f64).unwrap();
    doc.raw_doc().commit();
    let m = doc.materialize();
    assert!(m.project.tracks[0].automation.is_empty());
    assert!(!m.warnings.is_empty());
}
