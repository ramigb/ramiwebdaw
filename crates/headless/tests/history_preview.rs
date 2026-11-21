//! C-128 M6-4: while `preview_moment` is active the headless bridge
//! compiles the previewed snapshot for the engine
//! ([`Dispatcher::project_for_engine`]), and `preview_moment(null)`
//! returns it to the live project (docs/milestones.md M6).

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

fn call(d: &mut Dispatcher, name: &str, args: Value) -> Value {
    d.call(name, args).expect(name).value
}

fn build_beat(d: &mut Dispatcher) -> String {
    let track = call(d, "add_track", json!({"kind": "instrument"}))["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = call(d, "create_pattern", json!({"track": track}));
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    call(
        d,
        "add_notes",
        json!({"pattern": pattern, "notes": [{"key":36,"start":0,"len":240}]}),
    );
    call(
        d,
        "add_pattern_clip",
        json!({"track": track, "slot": slot, "start": 0}),
    );
    pattern
}

fn newest_moment_id(d: &mut Dispatcher) -> String {
    call(d, "list_history", json!({}))["entries"][0]["id"]
        .as_str()
        .expect("id")
        .to_string()
}

#[test]
fn engine_gets_preview_snapshot_then_live_again() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let pattern = build_beat(&mut d);
    let project_at_a = d.project_for_engine();
    let a = newest_moment_id(&mut d);

    // Move the live project past A.
    call(&mut d, "set_tempo", json!({"bpm": 140.0}));
    call(
        &mut d,
        "add_notes",
        json!({"pattern": pattern, "notes": [{"key":38,"start":480,"len":240}]}),
    );
    call(
        &mut d,
        "set_swing",
        json!({"pattern": pattern, "amount": 0.3}),
    );
    let live = d.project_for_engine();
    assert_ne!(live, project_at_a);

    // Previewing A hands the engine the snapshot …
    call(&mut d, "preview_moment", json!({"moment": a}));
    assert_eq!(d.project_for_engine(), project_at_a);

    // … and exiting hands the live project back.
    call(&mut d, "preview_moment", json!({"moment": null}));
    assert_eq!(d.project_for_engine(), live);
}
