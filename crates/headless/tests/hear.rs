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

fn add_synth_track(
    d: &mut Dispatcher,
    preset: &str,
    name: &str,
    notes: Value,
    bars: u64,
) -> String {
    let tr = call(
        d,
        "add_track",
        json!({ "kind": "instrument", "instrument_preset": preset, "name": name }),
    );
    let track_id = tr["track_id"].as_str().unwrap().to_owned();
    let pat = call(
        d,
        "create_pattern",
        json!({ "track": track_id, "name": name, "length_ticks": 3840 }),
    );
    let pat_id = pat["pattern_id"].as_str().unwrap().to_owned();
    let slot_id = pat["slot_id"].as_str().unwrap().to_owned();
    call(d, "add_notes", json!({ "pattern": pat_id, "notes": notes }));
    call(
        d,
        "add_pattern_clip",
        json!({ "track": track_id, "slot": slot_id, "start": 0, "len": 3840 * bars }),
    );
    track_id
}

#[test]
fn hear_m1_masking_tracks_pad_burial_and_culprit_attribution() {
    let (mut d, drums_id, _, _) = setup_beat(90.0, 0, 0.0, None);
    // Mute drums so we test pure Lead vs Chords masking cleanly.
    call(
        &mut d,
        "set_track_mute",
        json!({ "track": drums_id, "mute": true }),
    );

    let lead_id = add_synth_track(
        &mut d,
        "synth_basic",
        "Lead",
        json!([
            { "key": 64, "start": 0, "len": 960, "vel": 0.65 },
            { "key": 67, "start": 960, "len": 960, "vel": 0.65 },
            { "key": 69, "start": 1920, "len": 960, "vel": 0.65 },
            { "key": 67, "start": 2880, "len": 960, "vel": 0.65 }
        ]),
        2,
    );
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": lead_id, "volume_db": -12.0 }),
    );

    let pad_id = add_synth_track(
        &mut d,
        "osmium_pad",
        "Chords",
        json!([
            { "key": 60, "start": 0, "len": 3840, "vel": 0.9 },
            { "key": 64, "start": 0, "len": 3840, "vel": 0.9 },
            { "key": 67, "start": 0, "len": 3840, "vel": 0.9 }
        ]),
        2,
    );

    let mut prev_survival = 101.0f64;
    for &pad_db in &[-24.0, -12.0, -2.0, 6.0] {
        call(
            &mut d,
            "set_track_volume",
            json!({ "track": pad_id, "volume_db": pad_db }),
        );
        let heard = call(&mut d, "hear", json!({}));
        let lead_mask = heard["masking"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["track"].as_str() == Some(lead_id.as_str()))
            .unwrap_or_else(|| panic!("lead missing from masking: {heard}"));
        let surv = lead_mask["survival_pct"].as_f64().unwrap();
        assert!(
            surv <= prev_survival + 0.5,
            "lead survival should drop as Chords rises (pad_db={pad_db}, surv={surv}, prev={prev_survival})"
        );
        prev_survival = surv;
        if pad_db >= 6.0 {
            let tier = lead_mask["tier"].as_str().unwrap();
            assert!(
                tier == "clear" || tier == "obvious",
                "loud Chords should clearly mask Lead: {lead_mask}"
            );
            assert_eq!(
                lead_mask["culprits"][0]["label"].as_str().unwrap(),
                "Chords"
            );
        }
    }
}

#[test]
fn hear_m1_eq_low_mid_mud_boost_and_reverb_masking_attribution() {
    let (mut d, _, _, _) = setup_beat(90.0, 0, 0.0, None);
    let chords_id = add_synth_track(
        &mut d,
        "osmium",
        "Chords",
        json!([
            { "key": 55, "start": 0, "len": 3840, "vel": 0.85 },
            { "key": 60, "start": 0, "len": 3840, "vel": 0.85 },
            { "key": 62, "start": 0, "len": 3840, "vel": 0.85 }
        ]),
        2,
    );
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": -10.0 }),
    );

    // Add EQ to Chords at 280 Hz (Q=1.2) and measure baseline vs +12 dB mud boost.
    let eq = call(
        &mut d,
        "add_effect",
        json!({ "track": chords_id, "kind": "eq" }),
    );
    let eq_id = eq["effect_id"].as_str().unwrap().to_owned();
    call(
        &mut d,
        "set_effect_param",
        json!({ "track": chords_id, "effect": eq_id, "param": "peak1_hz", "value": 280.0 }),
    );
    call(
        &mut d,
        "set_effect_param",
        json!({ "track": chords_id, "effect": eq_id, "param": "peak1_q", "value": 1.2 }),
    );

    let clean = call(&mut d, "hear", json!({}));
    let base_mud = clean["tonal_balance"]["mud"]["excess_db"].as_f64().unwrap();

    call(
        &mut d,
        "set_effect_param",
        json!({ "track": chords_id, "effect": eq_id, "param": "peak1_db", "value": 12.0 }),
    );
    let muddy = call(&mut d, "hear", json!({}));
    let boosted_mud = muddy["tonal_balance"]["mud"]["excess_db"].as_f64().unwrap();
    assert!(
        boosted_mud > base_mud + 3.0,
        "280 Hz +12 dB EQ boost must raise mud excess_db (base={base_mud}, boosted={boosted_mud})"
    );
    let mud_culprits = muddy["tonal_balance"]["mud"]["culprits"]
        .as_array()
        .unwrap();
    assert!(
        mud_culprits
            .iter()
            .any(|c| c["label"].as_str() == Some("Chords")),
        "mud culprits should include Chords: {mud_culprits:?}"
    );

    // Send Chords hot into Return:Reverb and verify wet return appears in masking culprits.
    let ctx = call(&mut d, "get_context", json!({}));
    if let Some(ret_id) = ctx["project"]["returns"][0]["id"].as_str() {
        call(
            &mut d,
            "set_send",
            json!({ "track": chords_id, "return_id": ret_id, "level_db": 0.0 }),
        );
        let wet = call(&mut d, "hear", json!({}));
        let any_reverb_culprit = wet["masking"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["culprits"].as_array().into_iter().flatten())
            .any(|c| {
                c["label"]
                    .as_str()
                    .is_some_and(|l| l.starts_with("Return:"))
            });
        assert!(
            any_reverb_culprit,
            "hot reverb send should attribute wet masking to Return:Reverb: {}",
            wet["masking"]
        );
    }
}

#[test]
fn hear_l1_buried_snare_scales_mix_timing_and_detects_hot_limiter() {
    // Plant a +20 ms late snare at 90 BPM (~29 ticks), then bury drums under a
    // hot sustained 808 bass driving the stock master limiter.
    let (mut d, drums_id, _, _) = setup_beat(90.0, 29, 0.0, None);
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": drums_id, "volume_db": -12.0 }),
    );

    let bass_id = add_synth_track(
        &mut d,
        "808",
        "Bass",
        json!([
            { "key": 43, "start": 0, "len": 1920, "vel": 1.0 },
            { "key": 45, "start": 1920, "len": 1920, "vel": 1.0 }
        ]),
        2,
    );
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": bass_id, "volume_db": 6.0 }),
    );
    // Push master fader +6 dB into the stock -0.3 dBFS master limiter so the
    // limiter actively trims the hot 808.
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": "master", "volume_db": 6.0 }),
    );

    let heard = call(&mut d, "hear", json!({}));
    let drums_mask = heard["masking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["track"].as_str() == Some(drums_id.as_str()))
        .unwrap();
    assert!(
        drums_mask["masked_pct"].as_f64().unwrap() > 20.0,
        "buried drums should register masking loss: {drums_mask}"
    );
    assert_eq!(drums_mask["culprits"][0]["label"].as_str().unwrap(), "Bass");

    // Snare timing on the stem is clearly +20 ms late, while mix_audibility_ratio
    // scales down by the track's partial-loudness survival.
    let snare = find_pad(&heard, 38);
    let stem_ratio = snare["audibility_ratio"].as_f64().unwrap();
    let mix_ratio = snare["mix_audibility_ratio"].as_f64().unwrap();
    assert!(
        mix_ratio < stem_ratio,
        "masked snare mix_audibility_ratio ({mix_ratio}) must be scaled below stem ratio ({stem_ratio}): {snare}"
    );

    // Hot 808 driving the stock -0.3 dBFS master limiter produces measurable GR.
    assert!(
        heard["loudness"]["pumping"]["max_gr_db"].as_f64().unwrap() > 1.0,
        "hot 808 into master limiter should register max_gr_db > 1 dB: {}",
        heard["loudness"]
    );
}
