//! Validation tests for Step 3 perceptual hearing:
//! - Ground-truth pitch/tuning accuracy across registers (32 Hz – 1046 Hz) and
//!   planted detunes (0, 2, 5, 10, 20, 30 cents)
//! - 808 pitch-envelope droop, polyphonic chord tone isolation, step-sequencer
//!   integer semitone detune, audio-clip fallback, and cross-track unison beating
//! - Stereo correlation, width, L/R balance, negative-correlation phase
//!   cancellation, and low-end (<150 Hz) mono compatibility
//! - Digital clipping, Hann-windowed DC offset, and 3rd-order click detection
//!   with false-positive immunity on clean sawtooths, noise bursts, and low sines

use std::f64::consts::PI;

use rdaw_analysis::{
    analyze_artifacts, analyze_artifacts_except, analyze_audio_clip_tuning, analyze_stem_tuning,
    analyze_stereo, detect_unison_beating, midi_to_hz, AudibilityTier, BeatingRelation,
    ExpectedNote,
};

const SR: u32 = 48_000;

fn synth_harmonic_note(
    buf: &mut [f32],
    start_sec: f64,
    dur_sec: f64,
    hz: f64,
    amp: f64,
    n_harmonics: usize,
) {
    let s0 = (start_sec * f64::from(SR)).round() as usize;
    let s1 = ((start_sec + dur_sec) * f64::from(SR)).round() as usize;
    let fade = (0.005 * f64::from(SR)) as usize;
    let end = s1.min(buf.len());
    for (i, slot) in buf.iter_mut().enumerate().take(end).skip(s0) {
        let local = i - s0;
        let rem = end - 1 - i;
        let env = if local < fade {
            local as f64 / fade.max(1) as f64
        } else if rem < fade {
            rem as f64 / fade.max(1) as f64
        } else {
            1.0
        };
        let t = local as f64 / f64::from(SR);
        let mut v = 0.0;
        for k in 1..=n_harmonics {
            let fk = hz * k as f64;
            if fk >= 0.45 * f64::from(SR) {
                break;
            }
            v += (2.0 * PI * fk * t).sin() / k as f64;
        }
        *slot += (amp * env * v) as f32;
    }
}

#[test]
fn tuning_accuracy_grid_under_one_cent_across_registers_and_detunes() {
    let registers: &[u8] = &[24, 33, 45, 57, 69, 81, 84]; // C1 (32.7 Hz) .. C6 (1046.5 Hz)
    let planted_cents: &[f64] = &[0.0, 2.0, -5.0, -7.0, 10.0, -20.0, 30.0];

    for &midi_key in registers {
        for &detune_c in planted_cents {
            let dur = 0.40;
            let mut mono = vec![0.0_f32; (0.50 * f64::from(SR)) as usize];
            let true_hz = midi_to_hz(f64::from(midi_key) + detune_c / 100.0);
            synth_harmonic_note(&mut mono, 0.02, dur, true_hz, 0.5, 6);

            let exp = [ExpectedNote {
                start_sec: 0.02,
                end_sec: 0.02 + dur,
                tick: 0,
                key: midi_key,
                detune_semis: 0.0,
            }];
            let rep = analyze_stem_tuning(&mono, SR, &exp);
            assert_eq!(
                rep.notes.len(),
                1,
                "failed to measure midi={midi_key} detune={detune_c}"
            );
            let err = (rep.mean_cents - detune_c).abs();
            assert!(
                err <= 1.0,
                "midi={midi_key} planted={detune_c}c measured={:.2}c (err={err:.2}c > 1.0c)",
                rep.mean_cents
            );

            // Check tier calibration against TUNING_JND_CENTS = 10.0 (allowing
            // ±1c boundary tolerance right at the 5c / 10c / 25c edges).
            if detune_c.abs() <= 3.0 {
                assert_eq!(rep.tier, AudibilityTier::Imperceptible);
            } else if (6.5..=8.5).contains(&detune_c.abs()) {
                assert_eq!(rep.tier, AudibilityTier::Borderline);
            } else if (12.0..=23.0).contains(&detune_c.abs()) {
                assert_eq!(rep.tier, AudibilityTier::Clear);
            } else if detune_c.abs() >= 27.0 {
                assert_eq!(rep.tier, AudibilityTier::Obvious);
            }
        }
    }
}

#[test]
fn tuning_handles_808_pitch_droop_chords_step_semis_and_audio_clips() {
    // 1. 808 with +12-semitone 35 ms pitch-envelope droop settling to A1 + 15 cents.
    let mut bass = vec![0.0_f32; SR as usize];
    let target_hz = midi_to_hz(33.15); // A1 + 15 cents
    let mut phase = 0.0_f64;
    for (i, slot) in bass
        .iter_mut()
        .enumerate()
        .take((0.60 * f64::from(SR)) as usize)
    {
        let t = i as f64 / f64::from(SR);
        let env_semis = 12.0 * (-t / 0.015).exp();
        let inst_hz = target_hz * (env_semis / 12.0).exp2();
        phase += 2.0 * PI * inst_hz / f64::from(SR);
        *slot = (0.6 * phase.sin()) as f32;
    }
    let rep_808 = analyze_stem_tuning(
        &bass,
        SR,
        &[ExpectedNote {
            start_sec: 0.0,
            end_sec: 0.60,
            tick: 0,
            key: 33,
            detune_semis: 0.0,
        }],
    );
    assert_eq!(rep_808.notes.len(), 1);
    assert!(
        (rep_808.mean_cents - 15.0).abs() <= 1.0,
        "808 with pitch droop should settle to +15c, got {:.2}c",
        rep_808.mean_cents
    );

    // 2. Polyphonic C major triad where ONLY E4 (64) is +22 cents sharp.
    let mut chord = vec![0.0_f32; (0.60 * f64::from(SR)) as usize];
    synth_harmonic_note(&mut chord, 0.02, 0.50, midi_to_hz(60.0), 0.30, 5);
    synth_harmonic_note(&mut chord, 0.02, 0.50, midi_to_hz(64.22), 0.30, 5);
    synth_harmonic_note(&mut chord, 0.02, 0.50, midi_to_hz(67.0), 0.30, 5);
    let chord_exp = [
        ExpectedNote {
            start_sec: 0.02,
            end_sec: 0.52,
            tick: 0,
            key: 60,
            detune_semis: 0.0,
        },
        ExpectedNote {
            start_sec: 0.02,
            end_sec: 0.52,
            tick: 0,
            key: 64,
            detune_semis: 0.0,
        },
        ExpectedNote {
            start_sec: 0.02,
            end_sec: 0.52,
            tick: 0,
            key: 67,
            detune_semis: 0.0,
        },
    ];
    let rep_chord = analyze_stem_tuning(&chord, SR, &chord_exp);
    assert_eq!(rep_chord.notes.len(), 3);
    let c4 = rep_chord
        .notes
        .iter()
        .find(|n| n.expected_midi == 60)
        .unwrap();
    let e4 = rep_chord
        .notes
        .iter()
        .find(|n| n.expected_midi == 64)
        .unwrap();
    let g4 = rep_chord
        .notes
        .iter()
        .find(|n| n.expected_midi == 67)
        .unwrap();
    assert!(c4.total_cents.abs() <= 1.5, "C4 err: {:.2}", c4.total_cents);
    assert!(
        (e4.total_cents - 22.0).abs() <= 1.5,
        "E4 err: {:.2}",
        e4.total_cents
    );
    assert!(g4.total_cents.abs() <= 1.5, "G4 err: {:.2}", g4.total_cents);

    // 3. Step-sequencer integer semitone detune (+7.0 semis from C4 = G4 in tune).
    let mut step_mel = vec![0.0_f32; (0.50 * f64::from(SR)) as usize];
    synth_harmonic_note(&mut step_mel, 0.02, 0.40, midi_to_hz(67.0), 0.5, 4);
    let rep_step = analyze_stem_tuning(
        &step_mel,
        SR,
        &[ExpectedNote {
            start_sec: 0.02,
            end_sec: 0.42,
            tick: 0,
            key: 60,
            detune_semis: 7.0,
        }],
    );
    assert_eq!(rep_step.notes.len(), 1);
    assert_eq!(rep_step.notes[0].expected_midi, 67);
    assert!(rep_step.mean_cents.abs() <= 0.5);
    assert_eq!(rep_step.tier, AudibilityTier::Imperceptible);

    // 4. Audio-clip fallback (+18 cents sharp melody, no MIDI).
    let mut clip = vec![0.0_f32; SR as usize];
    synth_harmonic_note(&mut clip, 0.02, 0.42, midi_to_hz(60.18), 0.5, 4);
    synth_harmonic_note(&mut clip, 0.50, 0.42, midi_to_hz(64.18), 0.5, 4);
    let rep_clip = analyze_audio_clip_tuning(&clip, SR);
    assert!(
        (rep_clip.mean_cents - 18.0).abs() <= 1.5,
        "audio clip should read +18c, got {:.2}c",
        rep_clip.mean_cents
    );
    assert_eq!(rep_clip.tier, AudibilityTier::Clear);
}

#[test]
fn unison_and_octave_beating_detection() {
    let mut stem_a = vec![0.0_f32; SR as usize];
    let mut stem_b = vec![0.0_f32; SR as usize];
    let mut stem_oct = vec![0.0_f32; SR as usize];

    synth_harmonic_note(&mut stem_a, 0.02, 0.80, midi_to_hz(57.0), 0.5, 4); // A3 = 220.0 Hz
    synth_harmonic_note(&mut stem_b, 0.02, 0.80, midi_to_hz(57.15), 0.5, 4); // A3 + 15c
    synth_harmonic_note(&mut stem_oct, 0.02, 0.80, midi_to_hz(69.12), 0.5, 4); // A4 + 12c

    let exp_a = [ExpectedNote {
        start_sec: 0.02,
        end_sec: 0.82,
        tick: 0,
        key: 57,
        detune_semis: 0.0,
    }];
    let exp_oct = [ExpectedNote {
        start_sec: 0.02,
        end_sec: 0.82,
        tick: 0,
        key: 69,
        detune_semis: 0.0,
    }];
    let ra = analyze_stem_tuning(&stem_a, SR, &exp_a);
    let rb = analyze_stem_tuning(&stem_b, SR, &exp_a);
    let ro = analyze_stem_tuning(&stem_oct, SR, &exp_oct);

    // Same pitch in tune → zero beating.
    assert!(detect_unison_beating(&[("A", &ra.notes), ("A2", &ra.notes)]).is_empty());

    // Unison beating (~15 cents, ~1.9 Hz).
    let beats = detect_unison_beating(&[("Bass", &ra.notes), ("Lead", &rb.notes)]);
    assert_eq!(beats.len(), 1);
    assert_eq!(beats[0].relation, BeatingRelation::Unison);
    assert!((beats[0].delta_cents - 15.0).abs() <= 1.0);
    assert_eq!(beats[0].tier, AudibilityTier::Obvious);

    // Octave beating (~12 cents).
    let oct_beats = detect_unison_beating(&[("Bass", &ra.notes), ("High", &ro.notes)]);
    assert_eq!(oct_beats.len(), 1);
    assert_eq!(oct_beats[0].relation, BeatingRelation::Octave);
    assert!((oct_beats[0].delta_cents - 12.0).abs() <= 1.0);
    assert_eq!(oct_beats[0].tier, AudibilityTier::Clear);
}

#[test]
fn stereo_phase_balance_and_low_end_mono_compatibility() {
    let n = SR as usize;

    // 1. Pure mono → r = +1, width = 0, phase_cancel_db = 0, all Imperceptible.
    let mut mono_lr = vec![0.0_f32; n * 2];
    for i in 0..n {
        let s = (0.4 * (2.0 * PI * 220.0 * i as f64 / f64::from(SR)).sin()) as f32;
        mono_lr[2 * i] = s;
        mono_lr[2 * i + 1] = s;
    }
    let st_mono = analyze_stereo(&mono_lr, SR);
    assert!((st_mono.correlation - 1.0).abs() < 0.01);
    assert!(st_mono.width < 0.01);
    assert!(st_mono.phase_cancel_db < 0.01);
    assert_eq!(st_mono.phase_tier, AudibilityTier::Imperceptible);
    assert_eq!(st_mono.balance_tier, AudibilityTier::Imperceptible);

    // 2. Hard-panned track (L only) → NOT flagged as phase cancellation!
    let mut hard_l = vec![0.0_f32; n * 2];
    for i in 0..n {
        hard_l[2 * i] = (0.4 * (2.0 * PI * 440.0 * i as f64 / f64::from(SR)).sin()) as f32;
    }
    let st_pan = analyze_stereo(&hard_l, SR);
    assert_eq!(st_pan.phase_cancel_db, 0.0);
    assert_eq!(st_pan.phase_tier, AudibilityTier::Imperceptible);
    assert!(st_pan.lr_balance_db < -20.0);
    assert_eq!(st_pan.balance_tier, AudibilityTier::Obvious);

    // 3. Inverted polarity (R = -L) → r = -1, severe phase cancellation.
    let mut anti_lr = vec![0.0_f32; n * 2];
    for i in 0..n {
        let s = (0.4 * (2.0 * PI * 220.0 * i as f64 / f64::from(SR)).sin()) as f32;
        anti_lr[2 * i] = s;
        anti_lr[2 * i + 1] = -s;
    }
    let st_anti = analyze_stereo(&anti_lr, SR);
    assert!((st_anti.correlation + 1.0).abs() < 0.01);
    assert!(st_anti.phase_cancel_db > 20.0);
    assert_eq!(st_anti.phase_tier, AudibilityTier::Obvious);

    // 4. Out-of-phase sub-bass (80 Hz inverted) under mono 2 kHz lead.
    let mut bad_sub = vec![0.0_f32; n * 2];
    for i in 0..n {
        let t = i as f64 / f64::from(SR);
        let sub = 0.35 * (2.0 * PI * 80.0 * t).sin();
        let lead = 0.35 * (2.0 * PI * 2000.0 * t).sin();
        bad_sub[2 * i] = (lead + sub) as f32;
        bad_sub[2 * i + 1] = (lead - sub) as f32;
    }
    let st_sub = analyze_stereo(&bad_sub, SR);
    assert!(st_sub.low_end.active);
    assert!(
        st_sub.low_end.correlation < -0.9,
        "expected anti-phase sub, got r={:.2}",
        st_sub.low_end.correlation
    );
    assert_eq!(st_sub.low_end.tier, AudibilityTier::Obvious);

    // 5. High-frequency-only stereo (8 kHz) → low_end inactive.
    let mut hi_only = vec![0.0_f32; n * 2];
    for i in 0..n {
        let t = i as f64 / f64::from(SR);
        let s = (0.3 * (2.0 * PI * 8000.0 * t).sin()) as f32;
        hi_only[2 * i] = s;
        hi_only[2 * i + 1] = -s;
    }
    let st_hi = analyze_stereo(&hi_only, SR);
    assert!(!st_hi.low_end.active);
    assert_eq!(st_hi.low_end.tier, AudibilityTier::Imperceptible);
}

#[test]
fn artifacts_detects_clipping_dc_and_clicks_without_false_positives() {
    let n = SR as usize;

    // 1. Clean complex signal: 40 Hz non-integer-cycle sine + 440 Hz sawtooth
    //    + 60 ms broadband noise burst (hi-hat/snare) → ZERO false positives.
    let mut clean_lr = vec![0.0_f32; n * 2];
    let mut rng = 0x1234_5678_9abc_def0_u64;
    for i in 0..n {
        let t = i as f64 / f64::from(SR);
        // 40.3 Hz sine (non-integer cycles over 1 s)
        let bass = 0.25 * (2.0 * PI * 40.3 * t).sin();
        // Band-limited 440 Hz sawtooth (12 harmonics)
        let mut saw = 0.0;
        for k in 1..=12 {
            saw += (2.0 * PI * 440.0 * k as f64 * t).sin() / k as f64;
        }
        saw *= 0.22;
        // 60 ms noise burst at t = 0.50 s (simulates hi-hat/snare)
        let noise = if (0.50..0.56).contains(&t) {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let u = ((rng >> 32) as f64 / u32::MAX as f64) * 2.0 - 1.0;
            0.25 * u * (-(t - 0.50) / 0.025).exp()
        } else {
            0.0
        };
        let s = (bass + saw + noise) as f32;
        clean_lr[2 * i] = s;
        clean_lr[2 * i + 1] = s;
    }
    let art_clean = analyze_artifacts(&clean_lr, SR);
    assert_eq!(art_clean.clipping.clipped_samples, 0);
    assert_eq!(art_clean.clipping.tier, AudibilityTier::Imperceptible);
    assert!(
        art_clean.dc_offset.linear < 0.001,
        "Hann DC should reject 40.3 Hz leakage, got {}",
        art_clean.dc_offset.linear
    );
    assert_eq!(art_clean.dc_offset.tier, AudibilityTier::Imperceptible);
    assert_eq!(
        art_clean.clicks.count, 0,
        "clean saw + noise burst must not trigger clicks: {:?}",
        art_clean.clicks.events
    );

    // 2. Hard-clipped sine (1.5x clamped to ±1.0).
    let mut clipped = vec![0.0_f32; n * 2];
    for i in 0..n {
        let s = (1.5 * (2.0 * PI * 220.0 * i as f64 / f64::from(SR)).sin()).clamp(-1.0, 1.0) as f32;
        clipped[2 * i] = s;
        clipped[2 * i + 1] = s;
    }
    let art_clip = analyze_artifacts(&clipped, SR);
    assert!(art_clip.clipping.clipped_samples > 1000);
    assert!(art_clip.clipping.max_clip_run >= 10);
    assert_eq!(art_clip.clipping.tier, AudibilityTier::Obvious);

    // 3. DC offset (+0.05 on a 100 Hz sine).
    let mut dc_lr = vec![0.0_f32; n * 2];
    for i in 0..n {
        let s = (0.05 + 0.3 * (2.0 * PI * 100.0 * i as f64 / f64::from(SR)).sin()) as f32;
        dc_lr[2 * i] = s;
        dc_lr[2 * i + 1] = s;
    }
    let art_dc = analyze_artifacts(&dc_lr, SR);
    assert!((art_dc.dc_offset.linear - 0.05).abs() < 0.001);
    assert_eq!(art_dc.dc_offset.tier, AudibilityTier::Obvious);

    // 4. Un-faded splice cut at t = 0.25 s (0.6 -> 0.0) + 1-sample pop at t = 0.60 s.
    let mut click_lr = vec![0.0_f32; n * 2];
    let cut_idx = (0.25 * f64::from(SR)) as usize;
    let pop_idx = (0.60 * f64::from(SR)) as usize;
    for i in 0..n {
        // Choose phase so sin = 1.0 (0.6 amplitude) right at cut_idx.
        let mut s = if i < cut_idx {
            0.6 * (2.0 * PI * 440.0 * (i as f64 - cut_idx as f64) / f64::from(SR) + PI / 2.0).sin()
        } else {
            0.0
        };
        if i == pop_idx {
            s += 0.35;
        }
        click_lr[2 * i] = s as f32;
        click_lr[2 * i + 1] = s as f32;
    }
    let art_clicks = analyze_artifacts(&click_lr, SR);
    assert_eq!(
        art_clicks.clicks.count, 2,
        "expected exactly 2 click events, got {:?}",
        art_clicks.clicks.events
    );
    assert_eq!(art_clicks.clicks.tier, AudibilityTier::Obvious);
    let mut times: Vec<f64> = art_clicks
        .clicks
        .events
        .iter()
        .map(|e| e.time_sec)
        .collect();
    times.sort_by(f64::total_cmp);
    assert!((times[0] - 0.25).abs() < 0.003, "cut time: {:.4}", times[0]);
    assert!((times[1] - 0.60).abs() < 0.003, "pop time: {:.4}", times[1]);

    // A drum hit's onset at the pop hides only the pop; the cut is still a click.
    let art_hit = analyze_artifacts_except(&click_lr, SR, &[0.60]);
    assert_eq!(art_hit.clicks.count, 1, "{:?}", art_hit.clicks.events);
    assert!((art_hit.clicks.events[0].time_sec - 0.25).abs() < 0.003);
}
