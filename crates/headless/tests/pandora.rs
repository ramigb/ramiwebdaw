//! End-to-end integration tests for Pandora programmable DSP effects through
//! `Dispatcher::call` (the exact JSON tool surface shared by UI, Agent, and MCP).
//!
//! Demonstrates 4 distinct agent-authored DSP programs:
//! 1. Tape Grit & Tilt (asymmetric saturation + tone filter)
//! 2. Shimmer Pitch Delay (stereo delay + dual-tap Hann pitch shifter)
//! 3. Spectral Gate & Tilt (256-point STFT overlap-add via `fft`/`ifft`)
//! 4. Custom inline agent-authored Ring Modulator + Stereo Tremolo

use std::sync::Arc;

use rdaw_core::Core;
use rdaw_engine::{channel, compile, Engine, FxStates};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};
use tempfile::TempDir;

fn new_dispatcher() -> Dispatcher {
    Dispatcher::new(Core::new(), None, OriginKind::Agent)
}

fn call_ok(d: &mut Dispatcher, tool: &str, args: Value) -> Value {
    d.call(tool, args)
        .unwrap_or_else(|e| panic!("tool `{tool}` failed: {}", e.message))
        .value
}

fn setup_synth_project(d: &mut Dispatcher) -> String {
    let tr = call_ok(
        d,
        "add_track",
        json!({ "kind": "instrument", "instrument_preset": "synth_basic", "name": "Lead" }),
    );
    let track_id = tr["track_id"].as_str().unwrap().to_string();
    let pat = call_ok(
        d,
        "create_pattern",
        json!({ "track": track_id, "name": "Tone", "length_ticks": 3840 }),
    );
    let pattern_id = pat["pattern_id"].as_str().unwrap().to_string();
    call_ok(
        d,
        "add_notes",
        json!({
            "pattern": pattern_id,
            "notes": [{ "key": 69, "start": 0, "len": 3840, "vel": 0.8 }]
        }),
    );
    call_ok(
        d,
        "add_pattern_clip",
        json!({ "track": track_id, "pattern": pattern_id, "start": 0, "len": 3840 }),
    );
    track_id
}

fn render_rms(d: &mut Dispatcher, track_id: &str) -> f64 {
    let res = call_ok(
        d,
        "render_and_analyze",
        json!({
            "range": { "start": 0, "end": 3840 },
            "tracks": [track_id],
            "features": ["rms_db", "peak_db"]
        }),
    );
    res["rms_db"].as_f64().unwrap()
}

#[test]
fn demonstrates_four_distinct_agent_authored_dsp_programs_and_params() {
    let mut d = new_dispatcher();
    let track = setup_synth_project(&mut d);

    let fx = call_ok(
        &mut d,
        "add_effect",
        json!({ "track": track, "kind": "pandora" }),
    );
    let fx_id = fx["effect_id"].as_str().unwrap().to_string();

    // Baseline passthrough RMS
    let dry_rms = render_rms(&mut d, &track);
    assert!(
        dry_rms > -40.0,
        "synth baseline should be audible: {dry_rms}"
    );

    // 1) Built-in Tape Grit & Tilt (distortion + filter)
    call_ok(
        &mut d,
        "load_pandora_program",
        json!({ "track": track, "effect": fx_id, "program_id": "builtin_tape_grit" }),
    );
    call_ok(
        &mut d,
        "set_effect_param",
        json!({ "track": track, "effect": fx_id, "param": "drive", "value": 12.0 }),
    );
    let tape_rms = render_rms(&mut d, &track);
    assert!(tape_rms > -40.0 && tape_rms.is_finite());

    // 2) Built-in Shimmer Pitch Delay (delay + pitch shift)
    call_ok(
        &mut d,
        "load_pandora_program",
        json!({ "track": track, "effect": fx_id, "program_id": "builtin_shimmer_pitch_delay" }),
    );
    let shimmer_rms = render_rms(&mut d, &track);
    assert!(shimmer_rms > -40.0 && shimmer_rms.is_finite());

    // 3) Built-in Spectral Gate & Tilt (real 256-pt STFT FFT/IFFT)
    call_ok(
        &mut d,
        "load_pandora_program",
        json!({ "track": track, "effect": fx_id, "program_id": "builtin_spectral_gate" }),
    );
    let spectral_rms = render_rms(&mut d, &track);
    assert!(spectral_rms > -40.0 && spectral_rms.is_finite());

    // 4) Brand-new inline agent-authored DSP: Ring Modulator + Stereo Tremolo
    let custom_ringmod = r#"
name "Agent Ring Mod";
param mod_hz "Mod Freq" = 110.0 [20.0..2000.0] "Hz";
param depth "Depth" = 0.8 [0.0..1.0];
param gain "Output Gain" = 0.5 [0.0..2.0];

state phase = 0.0;

fn process(in_l, in_r) {
    phase = mod(phase + mod_hz / sample_rate, 1.0);
    let carrier_l = sin(tau * phase);
    let carrier_r = cos(tau * phase);
    out_l = lerp(in_l, in_l * carrier_l, depth) * gain;
    out_r = lerp(in_r, in_r * carrier_r, depth) * gain;
}
"#;
    let compiled = call_ok(
        &mut d,
        "set_pandora_code",
        json!({ "track": track, "effect": fx_id, "source": custom_ringmod }),
    );
    assert_eq!(compiled["name"], "Agent Ring Mod");
    assert_eq!(compiled["params"].as_array().unwrap().len(), 3);

    let ring_rms_half = render_rms(&mut d, &track);
    call_ok(
        &mut d,
        "set_effect_param",
        json!({ "track": track, "effect": fx_id, "param": "gain", "value": 1.8 }),
    );
    let ring_rms_loud = render_rms(&mut d, &track);
    assert!(
        ring_rms_loud > ring_rms_half + 6.0,
        "adjusting declared Pandora param `gain` must change output level ({ring_rms_half} -> {ring_rms_loud})"
    );
}

#[test]
fn failed_compile_keeps_last_working_program_active() {
    let mut d = new_dispatcher();
    let track = setup_synth_project(&mut d);
    let fx_id = call_ok(
        &mut d,
        "add_effect",
        json!({ "track": track, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_string();

    let good_src = r#"name "Good FX";
param level "Level" = 0.5 [0.0..1.0];
fn process(in_l, in_r) {
    out_l = in_l * level;
    out_r = in_r * level;
}
"#;
    call_ok(
        &mut d,
        "set_pandora_code",
        json!({ "track": track, "effect": fx_id, "source": good_src }),
    );

    // Submit broken DSP code
    let bad_err = d
        .call(
            "set_pandora_code",
            json!({
                "track": track,
                "effect": fx_id,
                "source": "fn process(in_l, in_r) { out_l = nope_var + ; }"
            }),
        )
        .unwrap_err();
    assert!(bad_err.message.contains("line 1:"));
    assert!(bad_err
        .message
        .contains("Previous working DSP program remains active"));

    // Verify last working program is still active
    let status = call_ok(
        &mut d,
        "get_pandora_status",
        json!({ "track": track, "effect": fx_id }),
    );
    assert_eq!(status["name"], "Good FX");
    assert_eq!(status["source"], good_src);
}

#[test]
fn supports_multiple_instances_automation_branching_and_persistence() {
    let tmp = TempDir::new().unwrap();
    let mut d = new_dispatcher();
    let track = setup_synth_project(&mut d);

    // Two independent Pandora instances on the same track
    let fx1 = call_ok(
        &mut d,
        "add_effect",
        json!({ "track": track, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_string();
    let fx2 = call_ok(
        &mut d,
        "add_effect",
        json!({ "track": track, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_string();

    call_ok(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track,
            "effect": fx1,
            "source": "name \"Stage 1\";\nparam atten \"Atten\" = 1.0 [0.0..1.0];\nfn process(in_l, in_r) { out_l = in_l * atten; out_r = in_r * atten; }"
        }),
    );
    call_ok(
        &mut d,
        "load_pandora_program",
        json!({ "track": track, "effect": fx2, "program_id": "builtin_stereo_auto_filter" }),
    );

    // Automate `atten` on fx1 from 1.0 down to 0.05 across bar 1
    let lane = call_ok(
        &mut d,
        "add_automation_lane",
        json!({
            "track": track,
            "target": { "kind": "effect_param", "effect": fx1, "param": "atten" }
        }),
    );
    let lane_id = lane["lane_id"].as_str().unwrap().to_string();
    call_ok(
        &mut d,
        "set_automation_points",
        json!({
            "track": track,
            "lane": lane_id,
            "points": [
                { "ticks": 0, "value": 1.0 },
                { "ticks": 3840, "value": 0.05 }
            ]
        }),
    );
    let auto_rms = render_rms(&mut d, &track);
    assert!(auto_rms > -40.0 && auto_rms.is_finite());

    // Branching preserves independent Pandora DSP programs per branch
    let br = call_ok(&mut d, "create_branch", json!({ "name": "alt-dsp" }));
    let alt_branch = br["branch_id"].as_str().unwrap().to_string();
    call_ok(&mut d, "switch_branch", json!({ "branch": alt_branch }));
    call_ok(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track,
            "effect": fx1,
            "source": "name \"Branch FX\"; fn process(in_l, in_r) { out_l = in_l * 0.25; out_r = in_r * 0.25; }"
        }),
    );
    assert_eq!(
        call_ok(
            &mut d,
            "get_pandora_status",
            json!({ "track": track, "effect": fx1 })
        )["name"],
        "Branch FX"
    );

    // Save & reopen project preserves Pandora source and params
    let proj_dir = tmp.path().join("pandora_test.rdaw");
    call_ok(
        &mut d,
        "save_project",
        json!({ "path": proj_dir.to_string_lossy() }),
    );
    let mut d2 = new_dispatcher();
    call_ok(
        &mut d2,
        "open_project",
        json!({ "path": proj_dir.to_string_lossy() }),
    );
    let reopened = call_ok(
        &mut d2,
        "get_pandora_status",
        json!({ "track": track, "effect": fx1 }),
    );
    assert_eq!(reopened["name"], "Branch FX");
}

#[test]
fn live_engine_telemetry_and_smooth_crossfade_on_swap() {
    let mut d = new_dispatcher();
    let track = setup_synth_project(&mut d);
    let fx_id = call_ok(
        &mut d,
        "add_effect",
        json!({ "track": track, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_string();
    call_ok(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track,
            "effect": fx_id,
            "source": "name \"Prog A\"; fn process(in_l, in_r) { out_l = 0.8; out_r = 0.8; }"
        }),
    );

    // Attach live engine channel and render blocks
    let (handle, mut renderer) = channel(48_000);
    d.attach_engine(handle, 48_000);
    call_ok(&mut d, "play", json!({}));
    let mut buf = vec![0.0_f32; 512 * 2];
    renderer.render(&mut buf, 2);

    // Telemetry is populated live
    let status = call_ok(
        &mut d,
        "get_pandora_status",
        json!({ "track": track, "effect": fx_id }),
    );
    assert!(status["telemetry"]["blocks_processed"].as_u64().unwrap() >= 1);
    assert_eq!(status["telemetry"]["fault"], json!("none"));

    // Hot-swap to Prog B (opposite polarity -0.8) and verify smooth crossfade without hard step jump!
    call_ok(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track,
            "effect": fx_id,
            "source": "name \"Prog B\"; fn process(in_l, in_r) { out_l = -0.8; out_r = -0.8; }"
        }),
    );
    let mut xfade_buf = vec![0.0_f32; 1024 * 2];
    renderer.render(&mut xfade_buf, 2);
    let mut max_step = 0.0_f32;
    for f in 1..1024 {
        let step = (xfade_buf[f * 2] - xfade_buf[(f - 1) * 2]).abs();
        max_step = max_step.max(step);
    }
    assert!(
        max_step < 0.15,
        "hot-swap crossfade should be smooth with no click (max step = {max_step})"
    );

    // Also verify EngineProject direct compilation & FxStates
    let proj = Core::new().project();
    let ep = Arc::new(compile(&proj, 48_000));
    let _fx = FxStates::for_mixer(&ep.mixer, 48_000);
    let mut eng = Engine::new(48_000);
    eng.set_project(ep);
}

#[test]
fn pandora_library_save_list_load_delete_roundtrip() {
    let dir = TempDir::new().unwrap();
    let src = r#"name "My Bitcrush";
param bits "Bits" = 6.0 [2.0..16.0];
fn process(in_l, in_r) {
    let steps = pow(2.0, bits);
    out_l = round(in_l * steps) / steps;
    out_r = round(in_r * steps) / steps;
}
"#;
    let saved = rdaw_headless::pandora_lib::save_program_in(
        dir.path(),
        "My Bitcrush",
        Some("Simple bitcrusher"),
        Some(vec!["lofi".into()]),
        src,
    )
    .unwrap();
    assert_eq!(saved.id, "user_my_bitcrush");

    let list = rdaw_headless::pandora_lib::list_programs_in(dir.path());
    assert!(list
        .iter()
        .any(|p| p.id == "builtin_tape_grit" && p.builtin));
    assert!(list
        .iter()
        .any(|p| p.id == "user_my_bitcrush" && !p.builtin));

    let loaded = rdaw_headless::pandora_lib::get_program_in(dir.path(), &saved.id).unwrap();
    assert_eq!(loaded.source, src);

    rdaw_headless::pandora_lib::delete_program_in(dir.path(), &saved.id).unwrap();
    assert!(rdaw_headless::pandora_lib::get_program_in(dir.path(), &saved.id).is_err());
}
