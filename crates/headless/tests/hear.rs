//! End-to-end validation of the top-level `hear` query:
//! - T1a: planted MIDI snare delays across tempos, dry/reverb/limiter
//! - T1b: acoustic-only snare lag (leading silence on sample, MIDI on grid)
//! - T1c: intentional 50% swing control (not flagged as timing error)
//! - Cross-track flam detection (kick vs late 808 bass)
//! - History `moment` hearing without touching the live document
//! - A kit kick's own attack is not a click (swung + shifted)

use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

fn fresh() -> Dispatcher {
    Dispatcher::new(Core::new(), None, OriginKind::User)
}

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

#[test]
fn hear_p1_tuning_grid_and_decomposition() {
    let mut d = fresh();
    call(&mut d, "set_tempo", json!({ "bpm": 120.0 }));

    // Add an Osmium lead track with zero osc drift/detune so we can plant exact
    // instrument-level cents offsets via `os_osc1_detune` + `os_osc2_detune`.
    let lead_id = add_synth_track(
        &mut d,
        "osmium",
        "Lead",
        json!([
            { "key": 60, "start": 0, "len": 1440, "vel": 0.85 },
            { "key": 64, "start": 1920, "len": 1440, "vel": 0.85 }
        ]),
        1,
    );
    for (param, val) in [
        ("os_spread", 0.0),
        ("os_osc2_level", 0.0),
        ("os_osc1_detune", 0.0),
        ("os_osc2_detune", 0.0),
    ] {
        call(
            &mut d,
            "set_instrument_param",
            json!({ "track": lead_id, "param": param, "value": val }),
        );
    }

    for &planted in &[0.0_f64, 5.0, 10.0, 25.0] {
        call(
            &mut d,
            "set_instrument_param",
            json!({ "track": lead_id, "param": "os_osc1_detune", "value": planted }),
        );
        let heard = call(&mut d, "hear", json!({ "tracks": [lead_id] }));
        let row = heard["tuning"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["track"].as_str() == Some(lead_id.as_str()))
            .expect("Lead tuning row");
        let measured = row["mean_cents"].as_f64().unwrap();
        assert!(
            (measured - planted).abs() <= 2.0,
            "planted={planted}c measured={measured}c: {row}"
        );
        assert!(
            row["decomposition"]["midi_detune_cents"]
                .as_f64()
                .unwrap()
                .abs()
                < 0.1
        );
        assert!(
            (row["decomposition"]["instrument_cents"].as_f64().unwrap() - planted).abs() <= 2.0
        );
    }

    // Reset instrument detune to 0, then verify MIDI detune (+0.20 semis = +20c)
    // vs. whole-semitone step pitch (+7.0 semis = G4 in tune).
    call(
        &mut d,
        "set_instrument_param",
        json!({ "track": lead_id, "param": "os_osc1_detune", "value": 0.0 }),
    );
    let midi_detuned = add_synth_track(
        &mut d,
        "synth_basic",
        "DetunedMidi",
        json!([
            { "key": 60, "start": 0, "len": 1440, "vel": 0.85, "detune": 0.20 },
            { "key": 64, "start": 1920, "len": 1440, "vel": 0.85, "detune": 0.20 }
        ]),
        1,
    );
    let step_mel = add_synth_track(
        &mut d,
        "synth_basic",
        "StepMel",
        json!([
            { "key": 60, "start": 0, "len": 1440, "vel": 0.85, "detune": 7.0 }
        ]),
        1,
    );
    let heard = call(
        &mut d,
        "hear",
        json!({ "tracks": [midi_detuned, step_mel] }),
    );
    let dm = heard["tuning"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["track"].as_str() == Some(midi_detuned.as_str()))
        .unwrap();
    assert!(
        (dm["mean_cents"].as_f64().unwrap() - 20.0).abs() <= 2.0,
        "MIDI +0.20 semis should read +20c: {dm}"
    );
    assert!((dm["decomposition"]["midi_detune_cents"].as_f64().unwrap() - 20.0).abs() <= 0.1);
    assert!(
        dm["decomposition"]["instrument_cents"]
            .as_f64()
            .unwrap()
            .abs()
            <= 2.0
    );
    assert_eq!(dm["tier"].as_str().unwrap(), "clear");

    let sm = heard["tuning"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["track"].as_str() == Some(step_mel.as_str()))
        .unwrap();
    assert!(
        sm["mean_cents"].as_f64().unwrap().abs() <= 1.5,
        "whole-semitone +7.0 step offset should read in tune: {sm}"
    );
    assert_eq!(sm["tier"].as_str().unwrap(), "imperceptible");
}

#[test]
fn hear_p2_unison_beating_across_tracks() {
    let mut d = fresh();
    call(&mut d, "set_tempo", json!({ "bpm": 120.0 }));

    let a_id = add_synth_track(
        &mut d,
        "synth_basic",
        "SynthA",
        json!([{ "key": 57, "start": 0, "len": 2880, "vel": 0.85 }]),
        1,
    );
    let b_id = add_synth_track(
        &mut d,
        "synth_basic",
        "SynthB",
        json!([{ "key": 57, "start": 0, "len": 2880, "vel": 0.85, "detune": 0.15 }]),
        1,
    );

    let heard = call(&mut d, "hear", json!({ "tracks": [a_id, b_id] }));
    let beats = heard["unison_beating"].as_array().unwrap();
    assert!(
        !beats.is_empty(),
        "sustained 15-cent unison clash must be flagged: {heard}"
    );
    assert_eq!(beats[0]["relation"].as_str().unwrap(), "unison");
    assert!(
        (beats[0]["delta_cents"].as_f64().unwrap() - 15.0).abs() <= 2.0,
        "expected ~15c delta: {}",
        beats[0]
    );
    assert_eq!(beats[0]["tier"].as_str().unwrap(), "obvious");
    assert!(
        heard["summary"].as_str().unwrap().contains("beating"),
        "summary should mention unison beating: {}",
        heard["summary"]
    );
}

#[test]
fn hear_s1_clean_beat_no_false_artifacts_and_phase_inversion_via_pandora() {
    let (mut d, _, _, _) = setup_beat(90.0, 0, 0.0, None);
    let bass_id = add_synth_track(
        &mut d,
        "808",
        "Bass",
        json!([
            { "key": 43, "start": 0, "len": 1920, "vel": 0.85 },
            { "key": 45, "start": 1920, "len": 1920, "vel": 0.85 }
        ]),
        2,
    );

    // 1. Clean starter kit + 808 must have zero phase issues and zero false artifacts.
    let clean = call(&mut d, "hear", json!({}));
    assert_eq!(clean["stereo"]["phase_tier"], json!("imperceptible"));
    assert_eq!(clean["stereo"]["low_end"]["tier"], json!("imperceptible"));
    assert_eq!(
        clean["artifacts"]["clipping"]["tier"],
        json!("imperceptible")
    );
    assert_eq!(
        clean["artifacts"]["dc_offset"]["tier"],
        json!("imperceptible")
    );
    assert_eq!(
        clean["artifacts"]["clicks"]["count"].as_u64().unwrap(),
        0,
        "clean starter kit + 808 must not false-trigger clicks: {}",
        clean["artifacts"]["clicks"]
    );

    // 2. Hard-panning Bass right shifts L/R balance without causing phase cancellation.
    call(
        &mut d,
        "set_track_pan",
        json!({ "track": bass_id, "pan": 1.0 }),
    );
    let panned = call(&mut d, "hear", json!({ "tracks": [bass_id] }));
    assert_eq!(panned["stereo"]["phase_tier"], json!("imperceptible"));
    assert_eq!(panned["stereo"]["balance_tier"], json!("obvious"));
    assert!(panned["stereo"]["lr_balance_db"].as_f64().unwrap() > 10.0);

    // 3. Center Bass and invert R polarity via Pandora → caught as obvious phase
    //    cancellation AND low-end mono collapse attributed to Bass!
    call(
        &mut d,
        "set_track_pan",
        json!({ "track": bass_id, "pan": 0.0 }),
    );
    let fx = call(
        &mut d,
        "add_effect",
        json!({ "track": bass_id, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &mut d,
        "set_pandora_code",
        json!({
            "track": bass_id,
            "effect": fx,
            "source": "name \"InvertR\"; fn process(in_l, in_r) { out_l = in_l; out_r = -in_r; }"
        }),
    );

    let inverted = call(&mut d, "hear", json!({ "tracks": [bass_id] }));
    assert!(
        inverted["stereo"]["correlation"].as_f64().unwrap() < -0.9,
        "inverted Bass should have r < -0.9: {}",
        inverted["stereo"]
    );
    assert_eq!(inverted["stereo"]["phase_tier"], json!("obvious"));
    assert_eq!(inverted["stereo"]["low_end"]["tier"], json!("obvious"));
    assert_eq!(
        inverted["stereo"]["per_track"][0]["name"].as_str().unwrap(),
        "Bass"
    );
    assert!(
        inverted["summary"]
            .as_str()
            .unwrap()
            .contains("phase cancellation"),
        "summary should flag phase cancellation: {}",
        inverted["summary"]
    );
}

#[test]
fn hear_a1_artifacts_dc_clipping_and_clicks_via_pandora() {
    let mut d = fresh();
    call(&mut d, "set_tempo", json!({ "bpm": 120.0 }));
    let track_id = add_synth_track(
        &mut d,
        "synth_basic",
        "Lead",
        json!([{ "key": 60, "start": 0, "len": 3840, "vel": 0.85 }]),
        1,
    );

    // Bypass the stock master limiter so clipping/overshoot reaches master cleanly.
    let ctx = call(&mut d, "get_context", json!({ "full": true }));
    let lim_id = ctx["project"]["master"]["fx"][0]["id"]
        .as_str()
        .expect("stock master limiter id");
    call(
        &mut d,
        "set_effect_bypass",
        json!({ "track": "master", "effect": lim_id, "bypass": true }),
    );

    let fx = call(
        &mut d,
        "add_effect",
        json!({ "track": track_id, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. DC offset +0.08
    call(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track_id,
            "effect": fx,
            "source": "name \"AddDC\"; fn process(in_l, in_r) { out_l = in_l * 0.2 + 0.08; out_r = in_r * 0.2 + 0.08; }"
        }),
    );
    let dc_heard = call(&mut d, "hear", json!({ "tracks": [track_id] }));
    assert!(
        (dc_heard["artifacts"]["dc_offset"]["linear"]
            .as_f64()
            .unwrap()
            - 0.08)
            .abs()
            < 0.005,
        "expected ~0.08 DC: {}",
        dc_heard["artifacts"]["dc_offset"]
    );
    assert_eq!(dc_heard["artifacts"]["dc_offset"]["tier"], json!("obvious"));
    assert_eq!(
        dc_heard["artifacts"]["dc_offset"]["culprits"][0]["name"],
        json!("Lead")
    );

    // 2. Hard digital clipping
    call(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track_id,
            "effect": fx,
            "source": "name \"HardClip\"; fn process(in_l, in_r) { out_l = clamp(in_l * 40.0, -1.0, 1.0); out_r = clamp(in_r * 40.0, -1.0, 1.0); }"
        }),
    );
    let clip_heard = call(&mut d, "hear", json!({ "tracks": [track_id] }));
    assert!(
        clip_heard["artifacts"]["clipping"]["clipped_samples"]
            .as_u64()
            .unwrap()
            > 100
    );
    assert_eq!(
        clip_heard["artifacts"]["clipping"]["tier"],
        json!("obvious")
    );
    assert_eq!(
        clip_heard["artifacts"]["clipping"]["culprits"][0]["name"],
        json!("Lead")
    );

    // 3. Sample-level click pop injected mid-note
    call(
        &mut d,
        "set_pandora_code",
        json!({
            "track": track_id,
            "effect": fx,
            "source": "name \"Pop\"; state n = 0.0; fn process(in_l, in_r) { n = n + 1.0; let p = 0.0; if n == 24000.0 { p = 0.4; } out_l = in_l * 0.15 + p; out_r = in_r * 0.15 + p; }"
        }),
    );
    let click_heard = call(&mut d, "hear", json!({ "tracks": [track_id] }));
    assert!(
        click_heard["artifacts"]["clicks"]["count"]
            .as_u64()
            .unwrap()
            >= 1,
        "expected injected 0.4 pop to be caught: {}",
        click_heard["artifacts"]["clicks"]
    );
    assert_eq!(click_heard["artifacts"]["clicks"]["tier"], json!("obvious"));
    assert_eq!(
        click_heard["artifacts"]["clicks"]["culprits"][0]["name"],
        json!("Lead")
    );
}

fn latest_moment_id(d: &mut Dispatcher) -> String {
    let hist = call(d, "list_history", json!({ "limit": 5 }));
    hist["entries"][0]["id"]
        .as_str()
        .expect("history entry id")
        .to_owned()
}

/// Helper: 2-track harmonic mix (Chords pad + Lead synth, 1 bar @ 120 BPM) for
/// Suite E1 before/after edit diff tests.
fn two_track_mix(d: &mut Dispatcher, chords_vol_db: f64, lead_vol_db: f64) -> (String, String) {
    call(d, "set_tempo", json!({ "bpm": 120.0 }));

    let chords = call(
        d,
        "add_track",
        json!({ "kind": "instrument", "name": "Chords" }),
    );
    let chords_id = chords["track_id"].as_str().unwrap().to_owned();
    call(
        d,
        "set_instrument",
        json!({ "track": chords_id, "preset": "osmium_pad" }),
    );
    let cp = call(
        d,
        "create_pattern",
        json!({ "track": chords_id, "name": "Pad", "length_ticks": 3840 }),
    );
    let cpat = cp["pattern_id"].as_str().unwrap().to_owned();
    let cslot = cp["slot_id"].as_str().unwrap().to_owned();
    call(
        d,
        "add_notes",
        json!({
            "pattern": cpat,
            "notes": [
                { "key": 60, "start": 0, "len": 3600, "vel": 0.9 },
                { "key": 64, "start": 0, "len": 3600, "vel": 0.9 },
                { "key": 67, "start": 0, "len": 3600, "vel": 0.9 }
            ]
        }),
    );
    call(
        d,
        "add_pattern_clip",
        json!({ "track": chords_id, "slot": cslot, "start": 0, "len": 3840 }),
    );
    call(
        d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": chords_vol_db }),
    );

    let lead = call(
        d,
        "add_track",
        json!({ "kind": "instrument", "name": "Lead" }),
    );
    let lead_id = lead["track_id"].as_str().unwrap().to_owned();
    call(
        d,
        "set_instrument",
        json!({ "track": lead_id, "preset": "synth_basic" }),
    );
    let lp = call(
        d,
        "create_pattern",
        json!({ "track": lead_id, "name": "Melody", "length_ticks": 3840 }),
    );
    let lpat = lp["pattern_id"].as_str().unwrap().to_owned();
    let lslot = lp["slot_id"].as_str().unwrap().to_owned();
    call(
        d,
        "add_notes",
        json!({
            "pattern": lpat,
            "notes": [
                { "key": 72, "start": 0, "len": 1800, "vel": 0.85 },
                { "key": 76, "start": 1920, "len": 1800, "vel": 0.85 }
            ]
        }),
    );
    call(
        d,
        "add_pattern_clip",
        json!({ "track": lead_id, "slot": lslot, "start": 0, "len": 3840 }),
    );
    call(
        d,
        "set_track_volume",
        json!({ "track": lead_id, "volume_db": lead_vol_db }),
    );

    (chords_id, lead_id)
}

#[test]
fn hear_e1_placebo_and_helpful_edit_diff_via_moment() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let (chords_id, lead_id) = two_track_mix(&mut d, 2.0, -10.0);
    let baseline = latest_moment_id(&mut d);

    // 1. Sub-JND placebo edit (-0.15 dB on Chords) -> imperceptible, no collateral.
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": 1.85 }),
    );
    let placebo = call(&mut d, "hear", json!({ "compare_moment": baseline }));
    assert_eq!(placebo["diff"]["baseline"]["moment"], json!(baseline));
    assert_eq!(
        placebo["diff"]["verdict"]["audible"],
        json!(false),
        "0.15 dB tweak should be imperceptible: {}",
        placebo["diff"]
    );
    assert_eq!(
        placebo["diff"]["verdict"]["tier"],
        json!("imperceptible"),
        "expected imperceptible tier: {}",
        placebo["diff"]
    );
    assert!(
        placebo["diff"]["collateral"].as_array().unwrap().is_empty(),
        "placebo tweak should have no collateral: {}",
        placebo["diff"]["collateral"]
    );

    // 2. Helpful edit: pull Chords down 12 dB to unmask Lead -> clearly audible,
    //    Lead survival improves strongly, zero collateral.
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": -10.0 }),
    );
    let helpful = call(&mut d, "hear", json!({ "compare_moment": baseline }));
    assert_eq!(helpful["diff"]["verdict"]["audible"], json!(true));
    let lead_row = helpful["diff"]["per_track"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["track"] == json!(lead_id))
        .expect("Lead row in per_track diff");
    assert!(
        lead_row["survival_delta_pct"].as_f64().unwrap() > 5.0,
        "pulling Chords down should unmask Lead: {lead_row}"
    );
    assert!(
        helpful["diff"]["collateral"].as_array().unwrap().is_empty(),
        "unmasking edit should not flag collateral: {}",
        helpful["diff"]["collateral"]
    );
}

#[test]
fn hear_e1_collateral_masking_and_artifact_regressions() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let (chords_id, lead_id) = two_track_mix(&mut d, -14.0, -6.0);
    let clean_moment = latest_moment_id(&mut d);

    // 1. Harmful edit: boost Chords by +18 dB -> buries Lead (collateral masking).
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": 4.0 }),
    );
    let buried = call(&mut d, "hear", json!({ "compare_moment": clean_moment }));
    assert_eq!(buried["diff"]["verdict"]["audible"], json!(true));
    let coll = buried["diff"]["collateral"].as_array().unwrap();
    assert!(
        coll.iter()
            .any(|c| c["kind"] == json!("masking") && c["target"] == json!("Lead")),
        "expected collateral masking on Lead, got: {}",
        buried["diff"]["collateral"]
    );

    // 2. Collateral artifact regression: restore Chords, bypass stock master limiter,
    //    and add hard-clipping Pandora FX on Lead.
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": chords_id, "volume_db": -14.0 }),
    );
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": lead_id, "volume_db": 0.0 }),
    );
    let ctx = call(&mut d, "get_context", json!({ "full": true }));
    let lim_id = ctx["project"]["master"]["fx"][0]["id"]
        .as_str()
        .expect("stock master limiter id")
        .to_owned();
    call(
        &mut d,
        "set_effect_bypass",
        json!({ "track": "master", "effect": lim_id, "bypass": true }),
    );
    let fx = call(
        &mut d,
        "add_effect",
        json!({ "track": lead_id, "kind": "pandora" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &mut d,
        "set_pandora_code",
        json!({
            "track": lead_id,
            "effect": fx,
            "source": "name \"Clip\"; fn process(in_l, in_r) { out_l = clamp(in_l * 40.0, -1.0, 1.0); out_r = clamp(in_r * 40.0, -1.0, 1.0); }"
        }),
    );
    let clipped = call(&mut d, "hear", json!({ "compare_moment": clean_moment }));
    let coll_clip = clipped["diff"]["collateral"].as_array().unwrap();
    assert!(
        coll_clip.iter().any(|c| c["kind"] == json!("clipping")),
        "expected collateral clipping flag, got: {}",
        clipped["diff"]["collateral"]
    );
}

#[test]
fn hear_e1_compare_branch_and_validation_errors() {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let (chords_id, _lead_id) = two_track_mix(&mut d, -6.0, -6.0);
    let main_branch = call(&mut d, "list_branches", json!({}))["current"]
        .as_str()
        .unwrap()
        .to_owned();

    let alt = call(&mut d, "create_branch", json!({ "name": "muddy-alt" }));
    let alt_id = alt["branch_id"].as_str().unwrap().to_owned();
    call(&mut d, "switch_branch", json!({ "branch": alt_id }));

    // Add a +9 dB low-mid EQ boost at 280 Hz on Chords in the alt branch.
    let eq = call(
        &mut d,
        "add_effect",
        json!({ "track": chords_id, "kind": "eq" }),
    )["effect_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &mut d,
        "set_effect_param",
        json!({ "track": chords_id, "effect": eq, "param": "peak1_hz", "value": 280.0 }),
    );
    call(
        &mut d,
        "set_effect_param",
        json!({ "track": chords_id, "effect": eq, "param": "peak1_db", "value": 9.0 }),
    );

    let compared = call(&mut d, "hear", json!({ "compare_branch": main_branch }));
    assert_eq!(compared["diff"]["baseline"]["branch"], json!(main_branch));
    assert_eq!(compared["diff"]["verdict"]["audible"], json!(true));
    assert!(
        compared["diff"]["spectral"]["regions_delta_db"]["low_mid"]
            .as_f64()
            .unwrap()
            > 1.5,
        "expected positive low_mid delta vs main: {}",
        compared["diff"]["spectral"]
    );

    // Passing both compare_moment and compare_branch must return invalid_args.
    let err = d
        .call(
            "hear",
            json!({ "compare_moment": "m1", "compare_branch": main_branch }),
        )
        .unwrap_err();
    assert_eq!(err.code, "invalid_args");
    assert!(err.message.contains("not both"), "{}", err.message);
}

/// R1 (2026-12-01 review): built-in synths played exactly on the grid must
/// read on time. Low notes used to read 17–25 ms "late" (carrier ripple +
/// uncompensated low-channel delay), a legato pad got a fake -34 ms and
/// 100+ ms "flams", and the pad's chord tones read as 300 cents off.
#[test]
fn hear_r1_builtin_synths_on_grid_read_on_time() {
    let (mut d, _drums, _pat, _snare) = setup_beat(90.0, 0, 0.0, None);
    let quarters = |base: u64| {
        json!([0u64, 3, 5, 7]
            .iter()
            .enumerate()
            .map(
                |(i, k)| json!({ "key": base + k, "start": i as u64 * 960, "len": 720, "vel": 0.8 })
            )
            .collect::<Vec<_>>())
    };
    let bass = add_synth_track(&mut d, "808", "Bass", quarters(36), 2);
    let lead = add_synth_track(&mut d, "osmium", "Lead", quarters(72), 2);
    let pad = add_synth_track(
        &mut d,
        "osmium_pad",
        "Pad",
        json!([60, 63, 67]
            .iter()
            .map(|k| json!({ "key": k, "start": 0, "len": 3840, "vel": 0.6 }))
            .collect::<Vec<_>>()),
        2,
    );
    let ctx = call(&mut d, "get_context", json!({}));
    let returns: Vec<String> = ctx["project"]["returns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    for t in [&bass, &lead, &pad] {
        for r in &returns {
            call(
                &mut d,
                "set_send",
                json!({ "track": t, "return_id": r, "level_db": -12.0 }),
            );
        }
    }

    let heard = call(&mut d, "hear", json!({}));
    let timing = heard["timing"].as_array().unwrap();
    let voice = |name: &str| timing.iter().find(|v| v["label"] == name);
    for name in ["Bass", "Lead"] {
        let v = voice(name).unwrap_or_else(|| panic!("{name} missing: {heard}"));
        let mean = v["mean_offset_ms"].as_f64().unwrap();
        assert!(mean.abs() < 3.0, "{name} on grid reads {mean} ms: {v}");
        assert_eq!(v["tier"], "imperceptible", "{name}: {v}");
    }
    if let Some(p) = voice("Pad") {
        assert_eq!(
            p["tier"], "imperceptible",
            "legato pad must not be judged: {p}"
        );
    }
    assert!(
        heard["flams"].as_array().unwrap().is_empty(),
        "no flams: {}",
        heard["flams"]
    );
    let pad_tuning = heard["tuning"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Pad");
    if let Some(t) = pad_tuning {
        assert!(
            t["mean_cents"].as_f64().unwrap().abs() < 10.0,
            "pad tuning: {t}"
        );
    }
    assert!(heard["tonal_balance"]["mud"].get("tier").is_none());
    let summary = heard["summary"].as_str().unwrap();
    assert!(
        !summary.contains("mud"),
        "pink-noise mud is context, not a finding: {summary}"
    );
    assert!(
        !heard["unison_beating"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["a"] == "Pad" || b["b"] == "Pad"),
        "osmium_pad detunes osc2 by design; its beating is the chorus: {}",
        heard["unison_beating"]
    );

    // Diff: an untimed pad must not show a fake timing change.
    let before = latest_moment_id(&mut d);
    call(
        &mut d,
        "set_track_volume",
        json!({ "track": pad, "volume_db": -6.0 }),
    );
    let diffed = call(&mut d, "hear", json!({ "compare_moment": before }));
    let pad_row = diffed["diff"]["per_track"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "Pad")
        .unwrap_or_else(|| panic!("Pad row: {}", diffed["diff"]));
    assert!(pad_row["timing_delta_ms"].is_null(), "{pad_row}");
}

/// A span whose stem buffers would pass ~1 GB is refused before rendering,
/// and the message names a range that fits.
#[test]
fn hear_refuses_spans_over_the_memory_budget_with_a_range_that_fits() {
    let mut d = fresh();
    call(&mut d, "set_tempo", json!({ "bpm": 120.0 }));
    // 590 s at 120 BPM: under the 10-min cap, over the stem-buffer budget.
    let err = d
        .call(
            "hear",
            json!({ "range": { "start": 0, "end": 590 * 2 * 960 } }),
        )
        .expect_err("590 s with every track and return tapped must not fit");
    assert_eq!(err.code, "invalid_args");
    assert!(err.message.contains("fits"), "{}", err.message);
}

/// The starter kick starts at full level by design. Its attack, on a swung
/// 16th and shifted early by the performance layer, is a hit, not a click.
#[test]
fn hear_kit_attack_is_not_a_click() {
    let core = Core::new();
    let pat_id = core.project().patterns.keys().next().unwrap().clone();
    let mut d = Dispatcher::new(core, None, OriginKind::User);
    call(
        &mut d,
        "set_swing",
        json!({ "pattern": pat_id, "amount": 0.5 }),
    );
    let added = call(
        &mut d,
        "add_notes",
        json!({ "pattern": pat_id, "notes": [
            { "key": 36, "start": 0, "len": 240 },
            { "key": 36, "start": 1200, "len": 240 },
            { "key": 36, "start": 1920, "len": 240 },
        ] }),
    );
    let swung_kick = added["note_ids"][1].as_str().expect("note_ids").to_string();
    call(
        &mut d,
        "set_performance",
        json!({ "pattern": pat_id, "notes": [{ "id": swung_kick, "gestures": { "shift_ms": -20 } }] }),
    );
    let heard = call(&mut d, "hear", json!({}));
    let clicks = &heard["artifacts"]["clicks"];
    assert_eq!(
        clicks["count"], 0,
        "kick attacks reported as clicks: {clicks}"
    );
}
