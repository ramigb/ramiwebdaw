//! C-175 acceptance tests: mixer strips live in the Loro doc — every
//! track carries a `Strip` (its `mute`/`solo` mirroring the track
//! fields), the project has "Reverb"/"Delay" return buses and a master
//! strip with the stock −0.3 dBFS limiter, `get_context` exposes all
//! of it, materialize repairs missing or hostile strip data without
//! panic, and `merge_branch` carries strip changes (docs/milestones.md
//! M9 groundwork — the strip commands are card C-187).

use loro::{Container, LoroMap, LoroMovableList, LoroValue, ValueOrContainer};
use rdaw_core::{
    Command, Core, EffectKind, Origin, ProjectDoc, Query, Strip, MASTER_LIMITER_CEILING_DB,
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
    assert_eq!(e.params.len(), 1, "NaN param dropped: {:?}", e.params);
    assert_eq!(e.params["size"], 0.7);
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
