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

/// C-140: `get_transport` reports what the ENGINE was last sent — the
/// previewed moment's id while previewing, null for the live project —
/// plus `pending_switch_ticks`: the tick a queued quantized
/// alternative switch lands on.
#[test]
fn get_transport_reports_engine_preview_and_pending_switch() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let (handle, mut renderer) = rdaw_engine::channel(48_000);
    d.attach_engine(handle, 48_000);
    let mut buf = vec![0.0f32; 512];

    // 120 BPM: one bar is exactly 96 000 frames, so a mid-bar flip's
    // landing tick is a clean 3 840.
    call(&mut d, "set_tempo", json!({"bpm": 120}));
    let track = call(&mut d, "add_track", json!({"kind": "instrument"}))["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = call(&mut d, "create_pattern", json!({"track": track}));
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    call(
        &mut d,
        "add_notes",
        json!({"pattern": pattern, "notes": [{"key":36,"start":0,"len":240}]}),
    );
    let a = newest_moment_id(&mut d);
    // Move the live project past A so the preview differs from live.
    call(
        &mut d,
        "add_alternative",
        json!({"slot": slot, "from": "empty"}),
    );

    // Live project: nothing previewed, nothing pending.
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["previewing"], json!(null), "{t:?}");
    assert_eq!(t["pending_switch_ticks"], json!(null), "{t:?}");

    // Previewing A: the send landed inside the preview_moment dispatch,
    // so the next get_transport reports A — the engine's truth, read
    // off the EngineLink recording (with that recording skipped this
    // assertion goes red: the link still reads "live").
    call(&mut d, "preview_moment", json!({"moment": a}));
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["previewing"], json!(a), "{t:?}");

    // Play, then flip the stack bar-quantized: pending_switch_ticks is
    // the next bar's tick until the swap lands. The flip lands ops on
    // the live doc, so the preview ends and the engine is sent live.
    call(&mut d, "play", json!({}));
    renderer.render(&mut buf, 2); // engine rolling, mid-bar
    call(
        &mut d,
        "set_active_alternative",
        json!({"slot": slot, "index": 0, "quantize": "bar"}),
    );
    renderer.render(&mut buf, 2); // drains the send + publishes
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["pending_switch_ticks"], json!(3840), "{t:?}");
    assert_eq!(t["previewing"], json!(null), "{t:?}");

    // Render across the boundary: the swap lands, the read clears and
    // the playhead is already past the landing tick.
    let mut big = vec![0.0f32; 200_000];
    renderer.render(&mut big, 2);
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["pending_switch_ticks"], json!(null), "{t:?}");
    assert!(t["playhead_ticks"].as_u64().unwrap() >= 3840, "{t:?}");

    // Exiting a preview sends the live project again.
    call(&mut d, "preview_moment", json!({"moment": a}));
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["previewing"], json!(a), "{t:?}");
    call(&mut d, "preview_moment", json!({"moment": null}));
    let t = call(&mut d, "get_transport", json!({}));
    assert_eq!(t["previewing"], json!(null), "{t:?}");
}
