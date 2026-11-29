//! Sound sculpt Phase 2 tests:
//! - Playing an `Instrument::Resynth` 7 semitones up produces the right f0
//!   AND preserves the source's spectral envelope (formant shape).
//! - Attack splice crossfades the derived first ~30 ms into the rebuilt body.

use std::collections::BTreeMap;
use std::sync::Arc;

use rdaw_core::{
    Clip, Instrument, Note, Pattern, PatternOrigin, Project, ResynthModel, ResynthPartial, Slot,
    Strip, Track, TrackKind, TrackRole, BAR_TICKS,
};
use rdaw_engine::{compile_with_audio, render_offline, AudioBuffers};

const SR: u32 = 48_000;

fn project_with_resynth(model: ResynthModel, key: u8, len_ticks: u64) -> Project {
    let mut patterns = BTreeMap::new();
    patterns.insert(
        "p1".to_string(),
        Pattern {
            id: "p1".to_string(),
            name: "P1".to_string(),
            length_ticks: BAR_TICKS,
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes: vec![Note {
                id: "n1".to_string(),
                key,
                start: 0,
                len: len_ticks,
                vel: 0.9,
                detune: 0.0,
            }],
            origin: PatternOrigin::Manual,
        },
    );
    let mut slots = BTreeMap::new();
    slots.insert(
        "s1".to_string(),
        Slot {
            id: "s1".to_string(),
            track: "t1".to_string(),
            variants: vec!["p1".to_string()],
            active: 0,
            keeper: None,
        },
    );
    Project {
        tempo_bpm: 120.0,
        tracks: vec![Track {
            id: "t1".to_string(),
            name: "Resynth".to_string(),
            color: 0,
            role: TrackRole::Lead,
            kind: TrackKind::Instrument {
                instrument: Instrument::Resynth { model },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: BAR_TICKS,
                offset: 0,
                muted: false,
            }],
            strip: Strip::default(),
            automation: Vec::new(),
            mute: false,
            solo: false,
        }],
        patterns,
        slots,
        ..Project::default()
    }
}

#[test]
fn transposed_seven_semitones_keeps_f0_and_formant_shape() {
    // Build a C4 (261.63 Hz, MIDI 60) model with a strong resonant formant peak
    // centered at 1000 Hz (partial 4 ≈ 1046 Hz is loud; 500 Hz & 2000 Hz quiet).
    let f0 = 261.6256f32;
    let partials: Vec<ResynthPartial> = (1..=10)
        .map(|k| {
            let fk = k as f32 * f0;
            // Gaussian formant in log-frequency centered at 1000 Hz.
            let dist_oct = (fk / 1000.0).log2();
            let formant = (-0.5 * (dist_oct / 0.35).powi(2)).exp();
            // Keep fundamental audible enough for pitch detection + strong formant at 1kHz.
            let amp = (0.12 + 0.75 * formant).min(0.9);
            ResynthPartial {
                freq_ratio: k as f32,
                gain: 1.0,
                env: vec![amp, amp * 0.9, amp * 0.8, amp * 0.6],
            }
        })
        .collect();

    let model = ResynthModel {
        source_name: "formant_c4".to_string(),
        f0_hz: f0,
        root_key: 60,
        duration_sec: 1.0,
        partials,
        noise_bands: Vec::new(),
        attack_audio: None,
        attack_ms: 0.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    };

    // Play 7 semitones up: G4 (MIDI 67, 391.995 Hz).
    let project = project_with_resynth(model, 67, 1920);
    let ep = compile_with_audio(&project, SR, &AudioBuffers::default());
    let stereo = render_offline(&ep, SR, (SR / 2) as usize, 256);
    let mono: Vec<f32> = stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect();

    // 1. Check fundamental pitch is G4 (392.0 Hz) within 1%.
    let p = rdaw_analysis::pitch(&mono, SR).expect("pitch detected on G4");
    let expected_f0 = f64::from(f0) * 2.0f64.powf(7.0 / 12.0);
    let err = (p.hz - expected_f0).abs() / expected_f0;
    assert!(
        err < 0.01,
        "expected G4 ({expected_f0:.2} Hz), got {:.2} Hz (err {:.2}%)",
        p.hz,
        err * 100.0
    );

    // 2. Check spectral envelope: 1 kHz band (index 5) still dominates 2 kHz band (index 6)
    // and 500 Hz band (index 4), proving the formant stayed at ~1000 Hz.
    let bands = rdaw_analysis::spectrum_bands(&mono, SR);
    assert!(
        bands[5] > bands[6] + 4.0,
        "expected 1kHz formant ({:.1} dB) to dominate 2kHz ({:.1} dB); bands={bands:?}",
        bands[5],
        bands[6]
    );
    assert!(
        bands[5] > bands[4] + 3.0,
        "expected 1kHz formant ({:.1} dB) to dominate 500Hz ({:.1} dB); bands={bands:?}",
        bands[5],
        bands[4]
    );
}

#[test]
fn attack_splice_plays_real_attack_then_crossfades_into_body() {
    let model = ResynthModel {
        source_name: "spliced".to_string(),
        f0_hz: 261.6256,
        root_key: 60,
        duration_sec: 0.5,
        partials: vec![ResynthPartial {
            freq_ratio: 1.0,
            gain: 1.0,
            env: vec![0.4, 0.4, 0.4, 0.4],
        }],
        noise_bands: Vec::new(),
        attack_audio: Some("atk1".to_string()),
        attack_ms: 30.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    };

    // Distinctive constant +0.6 pulse for the 30 ms attack blob.
    let atk_len = (0.030 * SR as f32) as usize;
    let atk_buf: Arc<[f32]> = Arc::from(vec![0.6f32; atk_len]);
    let mut audio = AudioBuffers::default();
    audio.insert("atk1".to_string(), atk_buf);

    let project = project_with_resynth(model, 60, 1920);
    let ep = compile_with_audio(&project, SR, &audio);
    let stereo = render_offline(&ep, SR, (SR / 4) as usize, 256);
    let mono: Vec<f32> = stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect();

    // During the first 10 ms (well before crossfade), output should be positive attack transient.
    let early_mean: f32 = mono[10..400].iter().sum::<f32>() / 390.0;
    assert!(
        early_mean > 0.3,
        "expected attack splice in first 10 ms, got mean {early_mean:.3}"
    );

    // After 50 ms, output should be pure pitched C4 body (zero DC, clear pitch).
    let body = &mono[2400..];
    let body_dc: f32 = body.iter().sum::<f32>() / body.len() as f32;
    assert!(
        body_dc.abs() < 0.05,
        "expected zero-DC body, got {body_dc:.3}"
    );
    let p = rdaw_analysis::pitch(body, SR).expect("body pitch");
    assert!((p.hz - 261.6256).abs() < 3.0, "body pitch={:.2}", p.hz);
}
