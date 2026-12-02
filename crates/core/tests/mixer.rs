//! C-175 acceptance tests: mixer strips live in the Loro doc — every
//! track carries a `Strip` (its `mute`/`solo` mirroring the track
//! fields), the project has "Reverb"/"Delay" return buses and a master
//! strip with the stock −0.3 dBFS limiter, `get_context` exposes all
//! of it, materialize repairs missing or hostile strip data without
//! panic, and `merge_branch` carries strip changes (docs/milestones.md
//! M9 groundwork — the strip commands are card C-187).
//!
//! C-176 adds the effect commands (`add_effect` …
//! `set_compressor_sidechain`), the `list_effect_kinds` query, the
//! `effect_params` descriptor table materialize clamps/fills against,
//! and the materialize pass that breaks merged sidechain cycles.

use loro::{Container, LoroMap, LoroMovableList, LoroValue, ValueOrContainer};
use rdaw_core::{
    AutomationTarget, Command, Core, EffectKind, Origin, PluginInfo, PreviewParamTarget,
    ProjectDoc, Query, Strip, MASTER_LIMITER_CEILING_DB,
};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, user()).expect("dispatch").value
}

fn context(core: &Core) -> Value {
    core.query(Query::GetContext { full: None })
        .expect("get_context")
}

/// A minimal hand-written instrument track (synth) inside `tracks`,
/// like the other materialize fixtures.
fn raw_track(tracks: &LoroMovableList, id: &str, pos: usize) -> LoroMap {
    let tm = tracks.insert_container(pos, LoroMap::new()).unwrap();
    tm.insert("id", id).unwrap();
    tm.insert("name", id).unwrap();
    tm.insert("kind", "instrument").unwrap();
    let im = tm.insert_container("instrument", LoroMap::new()).unwrap();
    im.insert("type", "synth").unwrap();
    im.insert_container("params", LoroMap::new()).unwrap();
    tm
}

/// Writes `key = value` on `track`'s strip map through the raw doc —
/// the strip commands land in C-187; this stands in for them.
fn set_track_strip_f64(core: &Core, track: &str, key: &str, value: f64) {
    let raw = core.doc().raw_doc();
    let project = raw.get_map("project");
    let tracks = project.ensure_mergeable_movable_list("tracks").unwrap();
    for i in 0..tracks.len() {
        let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) else {
            continue;
        };
        let is_track = matches!(
            tm.get("id"),
            Some(ValueOrContainer::Value(LoroValue::String(id))) if id.as_str() == track
        );
        if is_track {
            let sm = tm.ensure_mergeable_map("strip").unwrap();
            sm.insert(key, value).unwrap();
        }
    }
    raw.commit();
}

#[test]
fn context_shows_strip_returns_and_master() {
    let mut core = Core::new();

    // A track added later carries a default strip too.
    dispatch(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: Some("Vox".to_string()),
            index: None,
        },
    );

    let ctx = context(&core);
    let p = &ctx["project"];
    let default_strip = json!({
        "volume_db": 0.0,
        "pan": 0.0,
        "sends": {},
        "fx": [],
        "mute": false,
        "solo": false,
    });
    for t in p["tracks"].as_array().expect("tracks") {
        assert_eq!(&t["strip"], &default_strip, "track {}", t["id"]);
    }

    // Two stock returns, already loaded and fully wet.
    let returns = p["returns"].as_array().expect("returns array");
    assert_eq!(returns.len(), 2, "returns: {returns:?}");
    assert_eq!(returns[0]["name"], json!("Reverb"));
    assert_eq!(returns[0]["strip"]["fx"][0]["kind"], json!("reverb"));
    assert_eq!(returns[0]["strip"]["fx"][0]["params"]["mix"], json!(1.0));
    assert_eq!(returns[1]["name"], json!("Delay"));
    assert_eq!(returns[1]["strip"]["fx"][0]["kind"], json!("delay"));
    assert_eq!(returns[1]["strip"]["fx"][0]["params"]["sync"], json!(1.0));
    assert_eq!(returns[1]["strip"]["fx"][0]["params"]["mix"], json!(1.0));
    assert_ne!(returns[0]["id"], returns[1]["id"]);

    // The master strip carries the stock limiter at −0.3 dBFS.
    assert_eq!(p["master"]["fx"][0]["kind"], json!("limiter"));
    assert_eq!(
        p["master"]["fx"][0]["params"]["ceiling_db"],
        json!(MASTER_LIMITER_CEILING_DB)
    );
}

#[test]
fn preview_param_validates_without_writing_the_doc() {
    let mut core = Core::new_empty();
    let added = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    );
    let track = added["track_id"].as_str().expect("track_id").to_string();

    let ok = core
        .dispatch(
            Command::PreviewParam {
                target: PreviewParamTarget::TrackVolume {
                    track: track.clone(),
                },
                value: -12.0,
            },
            user(),
        )
        .expect("preview validates like set_track_volume");
    assert!(!ok.changed, "a preview must never report a document change");
    assert_eq!(
        core.project().tracks[0].strip.volume_db,
        0.0,
        "the document strip keeps its committed value"
    );

    let err = core
        .dispatch(
            Command::PreviewParam {
                target: PreviewParamTarget::TrackVolume { track },
                value: 42.0,
            },
            user(),
        )
        .expect_err("preview uses the committed setter's range validation");
    assert_eq!(err.code.as_str(), "invalid_args");
}

#[test]
fn materialize_repairs_hostile_strip_data() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");

    // One return so sends have a valid target.
    let returns = root.ensure_mergeable_movable_list("returns").unwrap();
    let rm = returns.insert_container(0, LoroMap::new()).unwrap();
    rm.insert("id", "r1").unwrap();
    rm.insert("name", "Verb").unwrap();
    let rs = rm.insert_container("strip", LoroMap::new()).unwrap();
    rs.insert("mute", true).unwrap(); // return strips own mute/solo

    // A track whose strip is hostile on every axis.
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = raw_track(&tracks, "t1", 0);
    tm.insert("mute", true).unwrap();
    let sm = tm.insert_container("strip", LoroMap::new()).unwrap();
    sm.insert("volume_db", 42.0_f64).unwrap(); // > +6 → clamp
    sm.insert("pan", -7.0_f64).unwrap(); // < −1 → clamp
    sm.insert("mute", false).unwrap(); // ignored: the track field wins
    let sends = sm.insert_container("sends", LoroMap::new()).unwrap();
    sends.insert("r1", 9.0_f64).unwrap(); // > +6 → clamp
    sends.insert("ghost", -3.0_f64).unwrap(); // no such return → drop
    let fx = sm.insert_container("fx", LoroMovableList::new()).unwrap();
    let e1 = fx.insert_container(0, LoroMap::new()).unwrap();
    e1.insert("id", "e1").unwrap();
    e1.insert("kind", "flanger").unwrap(); // unknown kind → drop
    let e2 = fx.insert_container(1, LoroMap::new()).unwrap();
    e2.insert("id", "e2").unwrap();
    e2.insert("kind", "reverb").unwrap();
    let pm = e2.insert_container("params", LoroMap::new()).unwrap();
    pm.insert("mix", f64::NAN).unwrap(); // non-finite → drop
    pm.insert("size", 0.7_f64).unwrap();
    e2.insert("sidechain", "ghost-track").unwrap(); // no such track → None

    // A hand-written master with an out-of-range pan and no fx.
    let mm = root.ensure_mergeable_map("master").unwrap();
    mm.insert("pan", 99.0_f64).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert!(!m.warnings.is_empty(), "repairs must warn");

    let t = &m.project.tracks[0];
    assert_eq!(t.strip.volume_db, 6.0, "volume_db clamped to +6");
    assert_eq!(t.strip.pan, -1.0, "pan clamped to −1");
    assert!(t.strip.mute, "the strip mirrors track.mute");
    assert!(!t.strip.solo);
    assert_eq!(t.strip.sends.len(), 1, "sends: {:?}", t.strip.sends);
    assert_eq!(t.strip.sends["r1"], 6.0, "send clamped to +6");

    assert_eq!(
        t.strip.fx.len(),
        1,
        "unknown kind dropped: {:?}",
        t.strip.fx
    );
    let e = &t.strip.fx[0];
    assert_eq!(e.id, "e2");
    assert_eq!(e.kind, EffectKind::Reverb);
    // C-176: the NaN "mix" drops and every missing id fills from the
    // reverb table's defaults; "size" keeps its stored value.
    assert_eq!(e.params.len(), 5, "params: {:?}", e.params);
    assert_eq!(e.params["size"], 0.7);
    assert_eq!(e.params["mix"], 0.3);
    assert_eq!(e.params["decay_s"], 1.8);
    assert_eq!(e.sidechain, None, "dangling sidechain cleared");

    // Return strips own their mute/solo.
    assert!(m.project.returns[0].strip.mute);
    // A hand-written master clamps like any strip; an absent fx list
    // stays empty (the stock limiter is only the *missing*-master
    // default).
    assert_eq!(m.project.master.pan, 1.0);
    assert!(m.project.master.fx.is_empty());
}

#[test]
fn old_project_without_mixer_loads_defaults() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    let tm = raw_track(&tracks, "t1", 0); // no "strip" key at all
    tm.insert("mute", true).unwrap();
    // No "returns", no "master" — a pre-M9 doc.
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert!(
        m.warnings.is_empty(),
        "an old doc loads silently: {:?}",
        m.warnings
    );
    let t = &m.project.tracks[0];
    assert_eq!(
        t.strip,
        Strip {
            mute: true,
            ..Strip::default()
        },
        "missing strip defaults and mirrors track.mute"
    );
    assert!(m.project.returns.is_empty(), "missing returns → []");
    assert_eq!(
        m.project.master,
        Strip::default_master(),
        "missing master → stock master"
    );
    assert_eq!(m.project.master.fx[0].kind, EffectKind::Limiter);
    assert_eq!(
        m.project.master.fx[0].params["ceiling_db"],
        MASTER_LIMITER_CEILING_DB
    );
}

#[test]
fn merge_carries_strip_changes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let b = dispatch(
        &mut core,
        Command::CreateBranch {
            name: "b".to_string(),
            from_moment: None,
        },
    )["branch_id"]
        .as_str()
        .expect("branch_id")
        .to_string();

    // On main: strip volume to −6.
    set_track_strip_f64(&core, &track, "volume_db", -6.0);

    // On b: the same strip's pan to 0.5 — a different field, so Loro
    // merges both cleanly; the semantic pass still flags the strip as
    // one clashing field.
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    set_track_strip_f64(&core, &track, "pan", 0.5);

    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b,
            into: None,
        },
    );
    let strip = &core.project().tracks[0].strip;
    assert_eq!(strip.volume_db, -6.0, "main's strip change survived");
    assert_eq!(strip.pan, 0.5, "b's strip change survived");

    let conflicts = v["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1, "one strip conflict: {conflicts:?}");
    let c = &conflicts[0];
    assert_eq!(c["entity"], json!("track"));
    assert_eq!(c["entity_id"], json!(track));
    assert_eq!(c["fields"], json!(["strip"]));

    // Picking ours writes our whole strip back — volume −6, pan 0.
    let r = dispatch(
        &mut core,
        Command::ResolveConflict {
            conflict_id: c["id"].as_str().expect("id").to_string(),
            pick: "ours".to_string(),
        },
    );
    assert_eq!(r["resolved"], c["id"]);
    let strip = &core.project().tracks[0].strip;
    assert_eq!(strip.volume_db, -6.0);
    assert_eq!(strip.pan, 0.0);
    let m = core.doc().materialize();
    assert!(m.warnings.is_empty(), "warnings: {:?}", m.warnings);
}

// --- C-187: the five mixer strip commands -------------------------------

/// `strip` of the materialized track with `track_id` inside a
/// get_context result.
fn ctx_track_strip<'a>(ctx: &'a Value, track_id: &str) -> &'a Value {
    &ctx["project"]["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .find(|t| t["id"] == json!(track_id))
        .unwrap_or_else(|| panic!("track {track_id} in ctx"))["strip"]
}

/// `strip` of the materialized return bus with `return_id` inside a
/// get_context result.
fn ctx_return_strip<'a>(ctx: &'a Value, return_id: &str) -> &'a Value {
    &ctx["project"]["returns"]
        .as_array()
        .expect("returns")
        .iter()
        .find(|r| r["id"] == json!(return_id))
        .unwrap_or_else(|| panic!("return {return_id} in ctx"))["strip"]
}

#[test]
fn set_track_volume_and_pan_roundtrip_and_undo() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();

    let v = dispatch(
        &mut core,
        Command::SetTrackVolume {
            track: track.clone(),
            volume_db: -6.0,
        },
    );
    assert_eq!(v, json!({ "track": track, "volume_db": -6.0 }));
    assert_eq!(
        ctx_track_strip(&context(&core), &track)["volume_db"],
        json!(-6.0),
        "volume_db round-trips through get_context"
    );

    let p = dispatch(
        &mut core,
        Command::SetTrackPan {
            track: track.clone(),
            pan: -0.5,
        },
    );
    assert_eq!(p, json!({ "track": track, "pan": -0.5 }));
    assert_eq!(ctx_track_strip(&context(&core), &track)["pan"], json!(-0.5));

    // Same-value sets are no-ops (no undo step).
    let ok = core
        .dispatch(
            Command::SetTrackPan {
                track: track.clone(),
                pan: -0.5,
            },
            user(),
        )
        .expect("same-value pan");
    assert!(!ok.changed, "same-value set is a no-op");

    // One undo per command restores each field.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(ctx_track_strip(&context(&core), &track)["pan"], json!(0.0));
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        ctx_track_strip(&context(&core), &track)["volume_db"],
        json!(0.0)
    );
}

#[test]
fn volume_and_pan_address_master_and_returns() {
    let mut core = Core::new();
    let reverb = core.project().returns[0].id.clone();

    dispatch(
        &mut core,
        Command::SetTrackVolume {
            track: "master".to_string(),
            volume_db: -3.0,
        },
    );
    dispatch(
        &mut core,
        Command::SetTrackPan {
            track: "master".to_string(),
            pan: 0.25,
        },
    );
    let ctx = context(&core);
    assert_eq!(ctx["project"]["master"]["volume_db"], json!(-3.0));
    assert_eq!(ctx["project"]["master"]["pan"], json!(0.25));
    // The stock limiter survives scalar writes on the master strip.
    assert_eq!(ctx["project"]["master"]["fx"][0]["kind"], json!("limiter"));

    dispatch(
        &mut core,
        Command::SetTrackVolume {
            track: reverb.clone(),
            volume_db: -9.0,
        },
    );
    dispatch(
        &mut core,
        Command::SetTrackPan {
            track: reverb.clone(),
            pan: 1.0,
        },
    );
    let ctx = context(&core);
    assert_eq!(ctx_return_strip(&ctx, &reverb)["volume_db"], json!(-9.0));
    assert_eq!(ctx_return_strip(&ctx, &reverb)["pan"], json!(1.0));
}

#[test]
fn volume_and_pan_errors_guide_the_call() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let reverb = core.project().returns[0].id.clone();

    let e = core
        .dispatch(
            Command::SetTrackVolume {
                track: track.clone(),
                volume_db: 12.0,
            },
            user(),
        )
        .expect_err("+12 is out of range");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("-120"), "range stated: {}", e.message);
    assert!(e.message.contains("6"), "range stated: {}", e.message);

    let e = core
        .dispatch(
            Command::SetTrackPan {
                track: track.clone(),
                pan: -2.0,
            },
            user(),
        )
        .expect_err("-2 is out of range");
    assert!(e.message.contains("-1"), "range stated: {}", e.message);

    let e = core
        .dispatch(
            Command::SetTrackVolume {
                track: "ghost".to_string(),
                volume_db: -3.0,
            },
            user(),
        )
        .expect_err("unknown target");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&track), "lists track ids: {}", e.message);
    assert!(
        e.message.contains(&reverb),
        "lists return ids: {}",
        e.message
    );
    assert!(e.message.contains("master"), "names master: {}", e.message);
}

#[test]
fn set_send_sets_removes_and_undoes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let reverb = core.project().returns[0].id.clone();
    let delay = core.project().returns[1].id.clone();

    let v = dispatch(
        &mut core,
        Command::SetSend {
            track: track.clone(),
            return_id: reverb.clone(),
            level_db: Some(-12.0),
        },
    );
    assert_eq!(
        v,
        json!({ "track": track, "return_id": reverb, "level_db": -12.0 })
    );
    let ctx = context(&core);
    assert_eq!(
        ctx_track_strip(&ctx, &track)["sends"][&reverb],
        json!(-12.0),
        "the send round-trips through get_context"
    );

    // An unknown return errors listing the valid ids.
    let e = core
        .dispatch(
            Command::SetSend {
                track: track.clone(),
                return_id: "ghost".to_string(),
                level_db: Some(-6.0),
            },
            user(),
        )
        .expect_err("unknown return");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&reverb), "lists returns: {}", e.message);
    assert!(e.message.contains(&delay), "lists returns: {}", e.message);

    // Only tracks send: returns and "master" error.
    for src in [reverb.clone(), "master".to_string()] {
        let e = core
            .dispatch(
                Command::SetSend {
                    track: src.clone(),
                    return_id: reverb.clone(),
                    level_db: Some(-6.0),
                },
                user(),
            )
            .expect_err("non-track source");
        assert!(e.message.contains(&track), "lists tracks: {}", e.message);
    }

    // Out-of-range level errors stating the range.
    let e = core
        .dispatch(
            Command::SetSend {
                track: track.clone(),
                return_id: reverb.clone(),
                level_db: Some(60.0),
            },
            user(),
        )
        .expect_err("+60 is out of range");
    assert!(e.message.contains("-120"), "range stated: {}", e.message);

    // null removes the send; one undo brings it back.
    let v = dispatch(
        &mut core,
        Command::SetSend {
            track: track.clone(),
            return_id: reverb.clone(),
            level_db: None,
        },
    );
    assert_eq!(v["level_db"], Value::Null);
    assert_eq!(ctx_track_strip(&context(&core), &track)["sends"], json!({}));
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        ctx_track_strip(&context(&core), &track)["sends"][&reverb],
        json!(-12.0)
    );
}

#[test]
fn add_and_remove_return_roundtrip_and_undo() {
    let mut core = Core::new();
    let before = core.project().returns.len();

    let v = dispatch(
        &mut core,
        Command::AddReturn {
            name: "Chamber".to_string(),
        },
    );
    let rid = v["return_id"].as_str().expect("return_id").to_string();
    let ctx = context(&core);
    let returns = ctx["project"]["returns"].as_array().expect("returns");
    assert_eq!(returns.len(), before + 1);
    // The new bus is an empty strip.
    let strip = ctx_return_strip(&ctx, &rid);
    assert_eq!(strip["volume_db"], json!(0.0));
    assert_eq!(strip["sends"], json!({}));
    assert_eq!(strip["fx"], json!([]));

    // An unknown return id errors listing the valid ones.
    let e = core
        .dispatch(
            Command::RemoveReturn {
                return_id: "ghost".to_string(),
            },
            user(),
        )
        .expect_err("unknown return");
    assert!(e.message.contains(&rid), "lists returns: {}", e.message);

    dispatch(
        &mut core,
        Command::RemoveReturn {
            return_id: rid.clone(),
        },
    );
    let ctx = context(&core);
    let returns = ctx["project"]["returns"].as_array().expect("returns");
    assert_eq!(returns.len(), before);
    assert!(!returns.iter().any(|r| r["id"] == json!(rid)));

    // One undo brings the bus back.
    dispatch(&mut core, Command::Undo {});
    let ctx = context(&core);
    let returns = ctx["project"]["returns"].as_array().expect("returns");
    assert_eq!(returns.len(), before + 1);
    assert_eq!(returns[before]["name"], json!("Chamber"));
}

#[test]
fn remove_return_drops_sends_and_undo_restores_all() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    dispatch(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: Some("Vox".to_string()),
            index: None,
        },
    );
    let vox = core.project().tracks[1].id.clone();
    let reverb = core.project().returns[0].id.clone();
    let returns_before = core.project().returns.len();

    for (tr, db) in [(&track, -12.0), (&vox, -6.0)] {
        dispatch(
            &mut core,
            Command::SetSend {
                track: tr.clone(),
                return_id: reverb.clone(),
                level_db: Some(db),
            },
        );
    }

    dispatch(
        &mut core,
        Command::RemoveReturn {
            return_id: reverb.clone(),
        },
    );
    let ctx = context(&core);
    assert_eq!(
        ctx["project"]["returns"].as_array().expect("returns").len(),
        returns_before - 1
    );
    for tr in [&track, &vox] {
        assert_eq!(
            ctx_track_strip(&ctx, tr)["sends"],
            json!({}),
            "send to the removed bus dropped"
        );
    }

    // ONE undo restores the bus AND both sends — the drops shared the
    // remove commit.
    dispatch(&mut core, Command::Undo {});
    let ctx = context(&core);
    assert_eq!(
        ctx["project"]["returns"].as_array().expect("returns").len(),
        returns_before
    );
    assert_eq!(ctx["project"]["returns"][0]["id"], json!(reverb));
    assert_eq!(
        ctx_track_strip(&ctx, &track)["sends"][&reverb],
        json!(-12.0)
    );
    assert_eq!(ctx_track_strip(&ctx, &vox)["sends"][&reverb], json!(-6.0));
}

// --- C-176: the six effect commands + list_effect_kinds -----------------

/// `add_effect`'s reply `effect_id` on a strip — the shorthand the
/// tests reach for.
fn add_fx(core: &mut Core, track: &str, kind: &str) -> String {
    dispatch(
        core,
        Command::AddEffect {
            track: track.to_string(),
            kind: kind.to_string(),
            index: None,
        },
    )["effect_id"]
        .as_str()
        .expect("add_effect returns effect_id")
        .to_string()
}

/// `strip.fx` of the materialized track inside a get_context result.
fn ctx_fx<'a>(ctx: &'a Value, track_id: &str) -> &'a Value {
    &ctx_track_strip(ctx, track_id)["fx"]
}

/// A second track for sidechain/multi-strip tests.
fn add_track(core: &mut Core, name: &str) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: Some(name.to_string()),
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("add_track returns track_id")
        .to_string()
}

#[test]
fn add_effect_roundtrips_and_undoes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();

    let v = dispatch(
        &mut core,
        Command::AddEffect {
            track: track.clone(),
            kind: "compressor".to_string(),
            index: None,
        },
    );
    let cid = v["effect_id"].as_str().expect("effect_id").to_string();
    let ctx = context(&core);
    let fx = ctx_fx(&ctx, &track).as_array().expect("fx");
    assert_eq!(fx.len(), 1);
    assert_eq!(fx[0]["id"], json!(cid));
    assert_eq!(fx[0]["kind"], json!("compressor"));
    assert_eq!(fx[0]["bypass"], json!(false));
    assert_eq!(fx[0]["sidechain"], Value::Null);
    // Stock params from the compressor table — visible in get_context.
    let params = fx[0]["params"].as_object().expect("params");
    assert_eq!(params.len(), 6, "params: {params:?}");
    assert_eq!(params["threshold_db"], json!(-18.0));
    assert_eq!(params["knee_db"], json!(6.0));

    // An unknown kind errors listing every valid kind.
    let e = core
        .dispatch(
            Command::AddEffect {
                track: track.clone(),
                kind: "flanger".to_string(),
                index: None,
            },
            user(),
        )
        .expect_err("flanger is not a kind");
    assert_eq!(e.code, "invalid_args");
    for k in ["eq", "reverb", "delay", "compressor", "limiter"] {
        assert!(e.message.contains(k), "lists {k}: {}", e.message);
    }

    // An out-of-range index states the valid range 0..=len.
    let e = core
        .dispatch(
            Command::AddEffect {
                track: track.clone(),
                kind: "eq".to_string(),
                index: Some(9),
            },
            user(),
        )
        .expect_err("index past the chain");
    assert!(e.message.contains("0"), "states the range: {}", e.message);
    assert!(e.message.contains("1"), "states the range: {}", e.message);

    // An explicit index inserts at that position.
    let v = dispatch(
        &mut core,
        Command::AddEffect {
            track: track.clone(),
            kind: "eq".to_string(),
            index: Some(0),
        },
    );
    let eqid = v["effect_id"].as_str().expect("effect_id").to_string();
    assert_eq!(v["index"], json!(0));
    let ctx = context(&core);
    let fx = ctx_fx(&ctx, &track);
    assert_eq!(fx[0]["id"], json!(eqid), "inserted at index 0");
    assert_eq!(fx[1]["id"], json!(cid));

    // Each add is one undo step.
    dispatch(&mut core, Command::Undo {});
    let ctx = context(&core);
    let fx = ctx_fx(&ctx, &track);
    assert_eq!(fx.as_array().expect("fx").len(), 1);
    assert_eq!(fx[0]["id"], json!(cid));
    dispatch(&mut core, Command::Undo {});
    assert_eq!(ctx_fx(&context(&core), &track), &json!([]));
}

#[test]
fn add_effect_ninth_errors_mentioning_the_cap() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    for _ in 0..8 {
        add_fx(&mut core, &track, "eq");
    }
    let e = core
        .dispatch(
            Command::AddEffect {
                track: track.clone(),
                kind: "eq".to_string(),
                index: None,
            },
            user(),
        )
        .expect_err("the strip is full");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("8"), "mentions the max: {}", e.message);
    assert!(
        e.message.contains("remove_effect"),
        "says how to free a slot: {}",
        e.message
    );
}

#[test]
fn remove_and_move_effect_roundtrip_and_undo() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let e1 = add_fx(&mut core, &track, "eq");
    let e2 = add_fx(&mut core, &track, "reverb");
    let e3 = add_fx(&mut core, &track, "delay");

    // Move the delay to the front; it round-trips through get_context.
    let v = dispatch(
        &mut core,
        Command::MoveEffect {
            track: track.clone(),
            effect: e3.clone(),
            index: 0,
            to_track: None,
            copy: None,
        },
    );
    assert_eq!(v["index"], json!(0));
    let ctx = context(&core);
    let ids: Vec<&str> = ctx_fx(&ctx, &track)
        .as_array()
        .expect("fx")
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [e3.as_str(), e1.as_str(), e2.as_str()]);

    // One undo restores the order.
    dispatch(&mut core, Command::Undo {});
    let ctx = context(&core);
    let ids: Vec<&str> = ctx_fx(&ctx, &track)
        .as_array()
        .expect("fx")
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [e1.as_str(), e2.as_str(), e3.as_str()]);

    // Out-of-range index states the range.
    let e = core
        .dispatch(
            Command::MoveEffect {
                track: track.clone(),
                effect: e3.clone(),
                index: 3,
                to_track: None,
                copy: None,
            },
            user(),
        )
        .expect_err("index 3 out of range on a 3-slot chain");
    assert!(e.message.contains("2"), "states 0..=2: {}", e.message);

    // An unknown effect id lists the chain's ids with kinds.
    let e = core
        .dispatch(
            Command::RemoveEffect {
                track: track.clone(),
                effect: "ghost".to_string(),
            },
            user(),
        )
        .expect_err("unknown effect");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&e1), "lists ids: {}", e.message);
    assert!(e.message.contains("reverb"), "lists kinds: {}", e.message);

    // Remove the reverb; one undo brings it back in place.
    let v = dispatch(
        &mut core,
        Command::RemoveEffect {
            track: track.clone(),
            effect: e2.clone(),
        },
    );
    assert_eq!(v["removed"], json!(true));
    let ctx = context(&core);
    let ids: Vec<&str> = ctx_fx(&ctx, &track)
        .as_array()
        .expect("fx")
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [e1.as_str(), e3.as_str()]);
    dispatch(&mut core, Command::Undo {});
    let ctx = context(&core);
    let ids: Vec<&str> = ctx_fx(&ctx, &track)
        .as_array()
        .expect("fx")
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [e1.as_str(), e2.as_str(), e3.as_str()]);
}

#[test]
fn move_plugin_effect_to_master_preserves_state_and_undoes() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let uid = "0123456789ABCDEF0123456789ABCDEF".to_string();
    core.set_plugins(vec![PluginInfo {
        uid: uid.clone(),
        name: "Testverb".to_string(),
        vendor: "RamiWebDAW".to_string(),
        instrument: false,
    }]);
    let fx = dispatch(
        &mut core,
        Command::AddPluginEffect {
            track: track.clone(),
            plugin: uid,
            index: None,
        },
    )["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    core.store_plugin_state(&fx, "plugin-state", &user())
        .expect("store plugin state");
    dispatch(
        &mut core,
        Command::SetPluginParam {
            id: fx.clone(),
            param: "7".to_string(),
            value: 0.25,
        },
    );

    let v = dispatch(
        &mut core,
        Command::MoveEffect {
            track: track.clone(),
            effect: fx.clone(),
            index: 0,
            to_track: Some("master".to_string()),
            copy: None,
        },
    );
    assert_eq!(v["track"], json!("master"));
    assert_eq!(v["effect"], json!(fx));

    let project = core.project();
    let source = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("source track");
    assert!(
        !source.strip.fx.iter().any(|e| e.id == fx),
        "the move removes the source slot"
    );
    let moved = &project.master.fx[0];
    assert_eq!(moved.id, fx);
    assert_eq!(moved.params.get("7"), Some(&0.25));
    assert_eq!(
        moved.plugin.as_ref().and_then(|p| p.state.as_deref()),
        Some("plugin-state"),
        "the hosted plugin's saved state travels with the slot"
    );

    dispatch(&mut core, Command::Undo {});
    let project = core.project();
    let source = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("source track");
    assert!(source.strip.fx.iter().any(|e| e.id == fx));
    assert!(!project.master.fx.iter().any(|e| e.id == fx));
}

#[test]
fn copy_plugin_effect_leaves_source_and_clones_state() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let uid = "FEDCBA9876543210FEDCBA9876543210".to_string();
    core.set_plugins(vec![PluginInfo {
        uid: uid.clone(),
        name: "Testcho".to_string(),
        vendor: "RamiWebDAW".to_string(),
        instrument: false,
    }]);
    let fx = dispatch(
        &mut core,
        Command::AddPluginEffect {
            track: track.clone(),
            plugin: uid,
            index: None,
        },
    )["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    core.store_plugin_state(&fx, "copy-me", &user())
        .expect("store plugin state");
    let master_len = core.project().master.fx.len() as u64;

    let v = dispatch(
        &mut core,
        Command::MoveEffect {
            track: track.clone(),
            effect: fx.clone(),
            index: master_len,
            to_track: Some("master".to_string()),
            copy: Some(true),
        },
    );
    assert_eq!(v["copied"], json!(true));
    assert_eq!(v["source_effect"], json!(fx));
    let copied = v["effect"].as_str().expect("new effect id").to_string();
    assert_ne!(copied, fx);
    assert_eq!(v["index"], json!(master_len));

    let project = core.project();
    let source = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("source track");
    assert!(source.strip.fx.iter().any(|e| e.id == fx));
    let copy = project
        .master
        .fx
        .iter()
        .find(|e| e.id == copied)
        .expect("copied effect on master");
    assert_eq!(
        copy.plugin.as_ref().and_then(|p| p.state.as_deref()),
        Some("copy-me")
    );
}

#[test]
fn cross_track_move_drops_effect_lanes_and_undo_restores_them() {
    let mut core = Core::new();
    let source = core.project().tracks[0].id.clone();
    let dest = add_track(&mut core, "Keys");
    let comp = add_fx(&mut core, &source, "compressor");
    let lane = dispatch(
        &mut core,
        Command::AddAutomationLane {
            track: source.clone(),
            target: AutomationTarget::EffectParam {
                effect: comp.clone(),
                param: "threshold_db".to_string(),
            },
        },
    )["lane_id"]
        .as_str()
        .expect("lane_id")
        .to_string();

    dispatch(
        &mut core,
        Command::MoveEffect {
            track: source.clone(),
            effect: comp.clone(),
            index: 0,
            to_track: Some(dest.clone()),
            copy: None,
        },
    );
    let project = core.project();
    let source_track = project
        .tracks
        .iter()
        .find(|t| t.id == source)
        .expect("source track");
    assert!(
        source_track.automation.is_empty(),
        "lanes cannot follow an effect across strips: {:?}",
        source_track.automation
    );
    assert!(project
        .tracks
        .iter()
        .find(|t| t.id == dest)
        .expect("dest track")
        .strip
        .fx
        .iter()
        .any(|e| e.id == comp));

    // The lane drop shared the move's commit: one undo restores the
    // effect on the source strip and the lane targeting it.
    dispatch(&mut core, Command::Undo {});
    let source_track = core
        .project()
        .tracks
        .into_iter()
        .find(|t| t.id == source)
        .expect("source track");
    assert!(source_track.strip.fx.iter().any(|e| e.id == comp));
    assert!(source_track.automation.iter().any(|l| l.id == lane));
}

#[test]
fn moving_sidechained_compressor_onto_its_source_is_rejected() {
    let mut core = Core::new();
    let t1 = core.project().tracks[0].id.clone();
    let t2 = add_track(&mut core, "Bass");
    let comp = add_fx(&mut core, &t1, "compressor");
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: t1.clone(),
            effect: comp.clone(),
            source: Some(t2.clone()),
        },
    );

    let e = core
        .dispatch(
            Command::MoveEffect {
                track: t1.clone(),
                effect: comp.clone(),
                index: 0,
                to_track: Some(t2.clone()),
                copy: None,
            },
            user(),
        )
        .expect_err("moving the compressor onto its own sidechain source closes a cycle");
    assert_eq!(e.code, "sidechain_cycle");
    assert!(e.message.contains(&t2), "names the cycle: {}", e.message);
    assert!(
        ctx_fx(&context(&core), &t1)
            .as_array()
            .expect("fx")
            .iter()
            .any(|f| f["id"] == json!(comp)),
        "the rejected move changes nothing"
    );
}

#[test]
fn set_effect_bypass_and_param_roundtrip_and_undo() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let comp = add_fx(&mut core, &track, "compressor");

    let v = dispatch(
        &mut core,
        Command::SetEffectBypass {
            track: track.clone(),
            effect: comp.clone(),
            bypass: true,
        },
    );
    assert_eq!(v["bypass"], json!(true));
    let ctx = context(&core);
    let fx = &ctx_fx(&ctx, &track)[0];
    assert_eq!(fx["bypass"], json!(true), "bypass round-trips");

    // Same-state is a no-op (no undo step).
    let ok = core
        .dispatch(
            Command::SetEffectBypass {
                track: track.clone(),
                effect: comp.clone(),
                bypass: true,
            },
            user(),
        )
        .expect("same-value bypass");
    assert!(!ok.changed);

    let v = dispatch(
        &mut core,
        Command::SetEffectParam {
            track: track.clone(),
            effect: comp.clone(),
            param: "threshold_db".to_string(),
            value: -30.0,
        },
    );
    assert_eq!(v["value"], json!(-30.0));
    assert_eq!(
        ctx_fx(&context(&core), &track)[0]["params"]["threshold_db"],
        json!(-30.0),
        "param round-trips through get_context"
    );

    // One undo per command restores each write.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        ctx_fx(&context(&core), &track)[0]["params"]["threshold_db"],
        json!(-18.0),
        "undo restores the default"
    );
    dispatch(&mut core, Command::Undo {});
    assert_eq!(ctx_fx(&context(&core), &track)[0]["bypass"], json!(false));
}

#[test]
fn set_effect_param_errors_guide_the_call() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let comp = add_fx(&mut core, &track, "compressor");
    let delay = add_fx(&mut core, &track, "delay");

    // Out of range → rejected (not clamped) stating min–max.
    let e = core
        .dispatch(
            Command::SetEffectParam {
                track: track.clone(),
                effect: comp.clone(),
                param: "ratio".to_string(),
                value: 25.0,
            },
            user(),
        )
        .expect_err("ratio 25 out of range");
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("1"), "states min: {}", e.message);
    assert!(e.message.contains("20"), "states max: {}", e.message);

    // An unknown param lists that kind's param ids with ranges.
    let e = core
        .dispatch(
            Command::SetEffectParam {
                track: track.clone(),
                effect: comp.clone(),
                param: "gain".to_string(),
                value: 0.0,
            },
            user(),
        )
        .expect_err("compressor has no gain param");
    assert!(e.message.contains("threshold_db"), "{}", e.message);
    assert!(e.message.contains("knee_db"), "{}", e.message);
    assert!(e.message.contains("-60"), "with ranges: {}", e.message);

    // An int param rejects a fractional value.
    let e = core
        .dispatch(
            Command::SetEffectParam {
                track: track.clone(),
                effect: delay.clone(),
                param: "sync".to_string(),
                value: 0.5,
            },
            user(),
        )
        .expect_err("sync is an int");
    assert!(e.message.contains("whole number"), "{}", e.message);
}

#[test]
fn sidechain_cycle_rejected_with_helpful_error() {
    let mut core = Core::new();
    let t1 = core.project().tracks[0].id.clone();
    let t2 = add_track(&mut core, "Bass");
    let t3 = add_track(&mut core, "Vox");
    let c1 = add_fx(&mut core, &t1, "compressor");
    let c2 = add_fx(&mut core, &t2, "compressor");

    // t1's compressor ducks to t2 — accepted, round-trips.
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: t1.clone(),
            effect: c1.clone(),
            source: Some(t2.clone()),
        },
    );
    assert_eq!(
        ctx_fx(&context(&core), &t1)[0]["sidechain"],
        json!(t2),
        "sidechain round-trips through get_context"
    );

    // Closing the loop t2 → t1 is refused: the error names both ids,
    // the cycle path and the fix.
    let e = core
        .dispatch(
            Command::SetCompressorSidechain {
                track: t2.clone(),
                effect: c2.clone(),
                source: Some(t1.clone()),
            },
            user(),
        )
        .expect_err("t2 → t1 closes a cycle");
    assert_eq!(e.code, "sidechain_cycle");
    assert!(e.message.contains(&t1), "names t1: {}", e.message);
    assert!(e.message.contains(&t2), "names t2: {}", e.message);
    assert!(
        e.message.contains("set_compressor_sidechain"),
        "names the fix: {}",
        e.message
    );
    assert!(
        e.message.contains(&t3),
        "lists valid sources: {}",
        e.message
    );

    // Self-sidechain is a cycle too.
    let e = core
        .dispatch(
            Command::SetCompressorSidechain {
                track: t2.clone(),
                effect: c2.clone(),
                source: Some(t2.clone()),
            },
            user(),
        )
        .expect_err("self-sidechain");
    assert_eq!(e.code, "sidechain_cycle");
    assert!(e.message.contains(&t2), "names the track: {}", e.message);

    // A non-compressor effect has no sidechain input.
    let rev = add_fx(&mut core, &t2, "reverb");
    let e = core
        .dispatch(
            Command::SetCompressorSidechain {
                track: t2.clone(),
                effect: rev.clone(),
                source: Some(t1.clone()),
            },
            user(),
        )
        .expect_err("reverb takes no sidechain");
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("reverb"),
        "names the kind: {}",
        e.message
    );

    // Clearing the sidechain undoes the ducking; undo restores it.
    let v = dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: t1.clone(),
            effect: c1.clone(),
            source: None,
        },
    );
    assert_eq!(v["source"], Value::Null);
    assert_eq!(ctx_fx(&context(&core), &t1)[0]["sidechain"], Value::Null);
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        ctx_fx(&context(&core), &t1)[0]["sidechain"],
        json!(t2),
        "undo restores the sidechain"
    );
}

#[test]
fn return_and_master_compressors_take_track_sources() {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let reverb_bus = core.project().returns[0].id.clone();

    // Returns and the master render after all tracks, so a track
    // source can never close a cycle there.
    let cr = add_fx(&mut core, &reverb_bus, "compressor");
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: reverb_bus.clone(),
            effect: cr.clone(),
            source: Some(track.clone()),
        },
    );
    // The bus's stock reverb sits at fx[0]; find the compressor by id.
    let ctx = context(&core);
    let fx = ctx_return_strip(&ctx, &reverb_bus)["fx"]
        .as_array()
        .expect("fx")
        .iter()
        .find(|e| e["id"] == json!(cr))
        .expect("the compressor");
    assert_eq!(
        fx["sidechain"],
        json!(track),
        "return compressor sidechains to the track"
    );

    let cm = add_fx(&mut core, "master", "compressor");
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: "master".to_string(),
            effect: cm.clone(),
            source: Some(track.clone()),
        },
    );
    assert_eq!(
        context(&core)["project"]["master"]["fx"][1]["sidechain"],
        json!(track),
        "master compressor sidechains to the track"
    );

    // But a master/return SOURCE is not a track — the error lists the
    // valid track ids.
    for bad in ["master".to_string(), reverb_bus.clone()] {
        let c = add_fx(&mut core, &track, "compressor");
        let e = core
            .dispatch(
                Command::SetCompressorSidechain {
                    track: track.clone(),
                    effect: c,
                    source: Some(bad.clone()),
                },
                user(),
            )
            .expect_err("non-track source");
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains(&track), "lists tracks: {}", e.message);
    }
}

/// Writes a compressor `fx` entry whose `sidechain` is `source` on
/// `tm`'s strip — a raw doc write, so cycles commands would reject
/// can exist (a merge produces them).
fn raw_compressor(tm: &LoroMap, fx_id: &str, source: &str) {
    let sm = tm.ensure_mergeable_map("strip").unwrap();
    let fx = sm.ensure_mergeable_movable_list("fx").unwrap();
    let em = fx.insert_container(fx.len(), LoroMap::new()).unwrap();
    em.insert("id", fx_id).unwrap();
    em.insert("kind", "compressor").unwrap();
    em.insert_container("params", LoroMap::new()).unwrap();
    em.insert("bypass", false).unwrap();
    em.insert("sidechain", source).unwrap();
}

#[test]
fn materialize_breaks_merged_sidechain_cycles() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let tracks = root.ensure_mergeable_movable_list("tracks").unwrap();
    raw_compressor(&raw_track(&tracks, "t1", 0), "c1", "t2");
    raw_compressor(&raw_track(&tracks, "t2", 1), "c2", "t1"); // t1 ⇄ t2
    raw_compressor(&raw_track(&tracks, "t3", 2), "c3", "t3"); // self-loop
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert!(
        m.warnings.iter().any(|w| w.contains("cycle")),
        "the break warns: {:?}",
        m.warnings
    );
    // The later track in project.tracks order loses its sidechain.
    assert_eq!(
        m.project.tracks[0].strip.fx[0].sidechain.as_deref(),
        Some("t2"),
        "the earlier track keeps its sidechain"
    );
    assert_eq!(m.project.tracks[1].strip.fx[0].sidechain, None);
    assert_eq!(m.project.tracks[2].strip.fx[0].sidechain, None);
}

#[test]
fn remove_track_clears_dangling_sidechains() {
    let mut core = Core::new();
    let t1 = core.project().tracks[0].id.clone();
    let t2 = add_track(&mut core, "Bass");
    let c2 = add_fx(&mut core, &t2, "compressor");
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: t2.clone(),
            effect: c2.clone(),
            source: Some(t1.clone()),
        },
    );

    dispatch(&mut core, Command::RemoveTrack { track: t1.clone() });
    assert_eq!(
        ctx_fx(&context(&core), &t2)[0]["sidechain"],
        Value::Null,
        "the sidechain to the removed track clears"
    );
    // …and materialize reports it repaired a dangling source.
    let m = core.doc().materialize();
    assert!(
        m.warnings.iter().any(|w| w.contains("sidechain")),
        "warnings: {:?}",
        m.warnings
    );
}

#[test]
fn list_effect_kinds_describes_every_kind() {
    let core = Core::new();
    let v = core.query(Query::ListEffectKinds {}).expect("query");
    let kinds = v["kinds"].as_array().expect("kinds");
    let names: Vec<&str> = kinds.iter().map(|k| k["kind"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["eq", "reverb", "delay", "compressor", "limiter", "pandora"]
    );

    let eq = &kinds[0];
    assert_eq!(eq["name"], json!("EQ"));
    let params = eq["params"].as_array().expect("params");
    assert_eq!(params.len(), 12, "eq params: {params:?}");
    let hpf = &params[0];
    assert_eq!(hpf["name"], json!("hpf_hz"));
    assert_eq!(hpf["kind"], json!("float"));
    assert_eq!(hpf["min"], json!(20.0));
    assert_eq!(hpf["max"], json!(20000.0));
    assert_eq!(hpf["default"], json!(20.0));
    assert_eq!(hpf["unit"], json!("Hz"));

    // Delay's int switches serialize their kind.
    let delay = &kinds[2];
    let sync = delay["params"]
        .as_array()
        .expect("params")
        .iter()
        .find(|p| p["name"] == json!("sync"))
        .expect("sync");
    assert_eq!(sync["kind"], json!("int"));

    // The compressor table matches the documented ranges.
    let comp = &kinds[3];
    let threshold = comp["params"]
        .as_array()
        .expect("params")
        .iter()
        .find(|p| p["name"] == json!("threshold_db"))
        .expect("threshold_db");
    assert_eq!(threshold["default"], json!(-18.0));
}
