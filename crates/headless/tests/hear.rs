//! End-to-end validation of the top-level `hear` query:
//! - T1a: planted MIDI snare delays across tempos, dry/reverb/limiter
//! - T1b: acoustic-only snare lag (leading silence on sample, MIDI on grid)
//! - T1c: intentional 50% swing control (not flagged as timing error)
//! - Cross-track flam detection (kick vs late 808 bass)
//! - History `moment` hearing without touching the live document

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

fn call(d: &mut Dispatcher, name: &str, args: Value) -> Value {
    d.call(name, args)
        .unwrap_or_else(|e| panic!("{name} failed: {e:?}"))
        .value
}

/// Build a 2-bar boom-bap beat (kick 36, snare 38 on beats 2 & 4 shifted by
/// `snare_shift_ticks`, 16th hats 42) at `bpm`, with optional `swing` and
/// optional reverb send.
fn setup_beat(
    bpm: f64,
    snare_shift_ticks: i64,
    swing: f64,
    reverb_send_db: Option<f64>,
) -> (Dispatcher, String, String, String) {
    let core = Core::new();
    let project = core.project();
    let drums_id = project.tracks[0].id.clone();
    let snare_pad_id = match &project.tracks[0].kind {
        rdaw_core::TrackKind::Instrument {
            instrument:
                rdaw_core::Instrument::Sampler {
                    mode: rdaw_core::SamplerMode::Kit { pads },
                    ..
                },
        } => pads
            .iter()
            .find(|p| p.key == 38)
            .expect("starter kit snare pad 38")
            .id
            .clone(),
        _ => panic!("expected starter kit on track 0"),
    };
    let pat_id = project.patterns.keys().next().unwrap().clone();
    let clip_id = match &project.tracks[0].clips[0] {
        rdaw_core::Clip::PatternClip { id, .. } | rdaw_core::Clip::AudioClip { id, .. } => {
            id.clone()
        }
    };
    let reverb_ret_id = project.returns.first().map(|r| r.id.clone());

    let mut d = Dispatcher::new(core, None, OriginKind::User);
    call(&mut d, "set_tempo", json!({ "bpm": bpm }));

    // Expand clip on track 0 to 2 bars so LUFS and timing span 4 snare hits.
    call(
        &mut d,
        "trim_clip",
        json!({ "clip": clip_id, "len": 3840 * 2 }),
    );
    if swing > 0.0 {
        call(
            &mut d,
            "set_swing",
            json!({ "pattern": pat_id, "amount": swing }),
        );
    }

    // Kick on beats 1 & 3; 16th closed hats across the bar; snare on beats 2 & 4
    // shifted by `snare_shift_ticks`.
    let mut notes = vec![
        json!({ "key": 36, "start": 0, "len": 240, "vel": 0.95 }),
        json!({ "key": 36, "start": 1920, "len": 240, "vel": 0.90 }),
    ];
    for step in 0..16u64 {
        notes.push(json!({
            "key": 42,
            "start": step * 240,
            "len": 120,
            "vel": if step % 2 == 0 { 0.70 } else { 0.50 },
        }));
    }
    for beat_tick in [960i64, 2880i64] {
        let start = (beat_tick + snare_shift_ticks).max(0) as u64;
        notes.push(json!({ "key": 38, "start": start, "len": 240, "vel": 0.92 }));
    }
    call(
        &mut d,
        "add_notes",
        json!({ "pattern": pat_id, "notes": notes }),
    );

    if let Some(db) = reverb_send_db {
        if let Some(ret_id) = reverb_ret_id {
            call(
                &mut d,
                "set_send",
                json!({ "track": drums_id, "return_id": ret_id, "level_db": db }),
            );
        }
    }
    (d, drums_id, pat_id, snare_pad_id)
}

fn find_pad(heard: &Value, key: u64) -> &Value {
    heard["timing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["pad_key"].as_u64() == Some(key))
        .unwrap_or_else(|| panic!("pad key {key} missing from hear timing: {heard}"))
}

#[test]
fn hear_leaves_doc_and_history_untouched() {
    let (mut d, _, _, _) = setup_beat(90.0, 0, 0.0, None);
    let hist_before = call(&mut d, "list_history", json!({}));
    let heard = call(&mut d, "hear", json!({}));
    let hist_after = call(&mut d, "list_history", json!({}));

    assert_eq!(hist_before, hist_after, "hear must never write history");
    assert!(heard["loudness"]["mix_lufs"].as_f64().is_some());
    assert!(heard["summary"].as_str().unwrap().contains("LUFS"));
}

#[test]
fn hear_t1a_planted_midi_snare_delays_across_tempos() {
    // Grid across tempos (70, 90, 120, 174 BPM) + dry vs reverb + limiter.
    let cases = [
        (70.0, None),
        (90.0, Some(-10.0)),
        (120.0, None),
        (174.0, Some(-12.0)),
    ];
    let mut abs_errors_ms: Vec<f64> = Vec::new();

    for (bpm, reverb_db) in cases {
        let ticks_per_ms = bpm * 960.0 / 60_000.0;

        // Baseline 0-shift render for this tempo/FX combo.
        let (mut d0, _, _, _) = setup_beat(bpm, 0, 0.0, reverb_db);
        let h0 = call(&mut d0, "hear", json!({}));
        let snare0 = find_pad(&h0, 38);
        let base_ms = snare0["mean_offset_ms"].as_f64().unwrap();
        assert_eq!(
            snare0["tier"].as_str().unwrap(),
            "imperceptible",
            "0-shift snare at {bpm} BPM must be imperceptible, got {snare0}"
        );

        for &target_ms in &[3.0f64, 6.0, 10.0, 15.0, 22.0, 35.0] {
            // Stay under half a 16th step at high tempo (174 BPM -> 43 ms half-step).
            let half_step_ms = 60_000.0 / (bpm * 8.0);
            if target_ms >= half_step_ms - 4.0 {
                continue;
            }
            let shift_ticks = (target_ms * ticks_per_ms).round() as i64;
            let planted_tick_ms = shift_ticks as f64 / ticks_per_ms;

            let (mut d, _, _, _) = setup_beat(bpm, shift_ticks, 0.0, reverb_db);
            let h = call(&mut d, "hear", json!({}));
            let snare = find_pad(&h, 38);
            let measured_ms = snare["mean_offset_ms"].as_f64().unwrap();
            let err = ((measured_ms - base_ms) - planted_tick_ms).abs();
            abs_errors_ms.push(err);

            if target_ms <= 3.0 {
                assert_ne!(
                    snare["tier"].as_str().unwrap(),
                    "clear",
                    "3 ms shift at {bpm} BPM must not false-alarm as clear: {snare}"
                );
            }
            if target_ms >= 15.0 {
                let tier = snare["tier"].as_str().unwrap();
                assert!(
                    tier == "clear" || tier == "obvious",
                    "{target_ms} ms shift at {bpm} BPM should be clear/obvious, got {snare}"
                );
                assert_eq!(snare["pattern"].as_str().unwrap(), "consistent_offset");
            }
        }
    }

    // 95th percentile measurement error across the entire tempo/FX grid must be <= 1.0 ms.
    abs_errors_ms.sort_by(f64::total_cmp);
    let p95_idx = ((abs_errors_ms.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(abs_errors_ms.len() - 1);
    let p95 = abs_errors_ms[p95_idx];
    assert!(
        p95 <= 1.0,
        "p95 timing error across grid = {p95:.3} ms (all: {abs_errors_ms:?})"
    );
}

#[test]
fn hear_t1b_acoustic_only_snare_lag_with_on_grid_midi() {
    let (mut d, drums_id, _pat_id, snare_pad_id) = setup_beat(90.0, 0, 0.0, None);

    // Synthesize a snare WAV with 18 ms leading silence, import it, and assign
    // it to pad 38 while MIDI notes stay strictly on beats 2 & 4 (0 ticks offset).
    let sr = 48_000u32;
    let pre_samples = (sr as f64 * 0.018).round() as usize;
    let body_samples = (sr as f64 * 0.140).round() as usize;
    let mut samples = vec![0.0f32; pre_samples + body_samples];
    let mut rng: u64 = 0x1234_5678_9ABC_DEF0;
    for i in 0..body_samples {
        let t = i as f64 / f64::from(sr);
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let noise = ((rng >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
        let tone = (2.0 * std::f64::consts::PI * 200.0 * t).sin() * (-t * 25.0).exp();
        samples[pre_samples + i] = (0.4 * tone + 0.6 * noise * (-t * 32.0).exp()) as f32;
    }

    let tmp = tempfile::tempdir().unwrap();
    let wav_path = tmp.path().join("lagged_snare.wav");
    {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&wav_path, spec).unwrap();
        for &s in &samples {
            w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)
                .unwrap();
        }
        w.finalize().unwrap();
    }

    let imported = call(
        &mut d,
        "import_audio",
        json!({ "path": wav_path.to_str().unwrap() }),
    );
    let audio_id = imported["audio_id"].as_str().unwrap().to_owned();
    call(
        &mut d,
        "update_pad",
        json!({ "track": drums_id, "pad": snare_pad_id, "sample": audio_id }),
    );

    let heard = call(&mut d, "hear", json!({}));
    let snare = find_pad(&heard, 38);
    let midi_ms = snare["decomposition"]["midi_ms"].as_f64().unwrap();
    let phys_ms = snare["decomposition"]["physical_lag_ms"].as_f64().unwrap();
    let acoustic_ms = snare["decomposition"]["acoustic_ms"].as_f64().unwrap();

    assert!(midi_ms.abs() < 0.01, "MIDI must read 0.0 ms: {snare}");
    assert!(
        (phys_ms - 18.0).abs() < 2.0,
        "physical lag should catch ~18 ms pre-silence: {snare}"
    );
    assert!(
        (acoustic_ms - 18.0).abs() < 3.0,
        "acoustic PAT should catch ~18 ms lag: {snare}"
    );
    assert_eq!(snare["tier"].as_str().unwrap(), "obvious");
    assert!(
        heard["summary"]
            .as_str()
            .unwrap()
            .contains("sample pre-silence or FX latency"),
        "summary should pinpoint sample/FX latency: {}",
        heard["summary"]
    );
}

#[test]
fn hear_t1c_intentional_swing_not_flagged_as_error() {
    let (mut d, _, _, _) = setup_beat(90.0, 0, 0.5, None);
    let heard = call(&mut d, "hear", json!({}));

    let snare = find_pad(&heard, 38);
    assert_eq!(
        snare["tier"].as_str().unwrap(),
        "imperceptible",
        "on-grid snare under 50% swing must stay imperceptible: {snare}"
    );

    let hats = find_pad(&heard, 42);
    let swing_ms = hats["decomposition"]["swing_ms"].as_f64().unwrap();
    let midi_ms = hats["decomposition"]["midi_ms"].as_f64().unwrap();
    assert!(
        swing_ms > 10.0,
        "swung 16th hats should report positive intentional swing_ms: {hats}"
    );
    assert!(midi_ms.abs() < 0.1, "swung hats have 0 MIDI error: {hats}");
    assert_eq!(
        hats["tier"].as_str().unwrap(),
        "imperceptible",
        "intentional 50% swing must not be flagged as timing error: {hats}"
    );
}

#[test]
fn hear_detects_cross_track_flam_and_history_moment() {
    let (mut d, _, _, _) = setup_beat(120.0, 0, 0.0, None);
    let hist = call(&mut d, "list_history", json!({}));
    let tight_moment = hist["entries"][0]["id"].as_str().unwrap().to_owned();

    // Add an 808 bass track whose beat-1 hit sits 24 ms late (46 ticks @ 120 BPM).
    let bass = call(
        &mut d,
        "add_track",
        json!({ "kind": "instrument", "instrument_preset": "808", "name": "Bass" }),
    );
    let bass_id = bass["track_id"].as_str().unwrap().to_owned();
    let pat = call(
        &mut d,
        "create_pattern",
        json!({ "track": bass_id, "name": "Bass", "length_ticks": 3840 }),
    );
    let bass_pat = pat["pattern_id"].as_str().unwrap().to_owned();
    let bass_slot = pat["slot_id"].as_str().unwrap().to_owned();
    call(
        &mut d,
        "add_notes",
        json!({
            "pattern": bass_pat,
            "notes": [
                { "key": 40, "start": 46, "len": 480, "vel": 0.9 },
                { "key": 40, "start": 1966, "len": 480, "vel": 0.9 }
            ]
        }),
    );
    call(
        &mut d,
        "add_pattern_clip",
        json!({ "track": bass_id, "slot": bass_slot, "start": 0, "len": 3840 * 2 }),
    );

    let live = call(&mut d, "hear", json!({}));
    let flams = live["flams"].as_array().unwrap();
    assert!(
        !flams.is_empty(),
        "expected flam between Drums:Kick and Bass: {live}"
    );
    assert!(
        flams[0]["delta_ms"].as_f64().unwrap().abs() >= 15.0,
        "flam should measure ~24 ms: {:?}",
        flams[0]
    );

    // Hearing the earlier `tight_moment` sees only the tight beat with no flams.
    let past = call(&mut d, "hear", json!({ "moment": tight_moment }));
    assert!(
        past["flams"].as_array().unwrap().is_empty(),
        "tight moment should have no flams: {past}"
    );
}
