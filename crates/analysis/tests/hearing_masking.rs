//! Psychoacoustic reference and validation tests for the ERB / ISO 532-2
//! auditory frontend, partial-loudness masking, tonal balance (mud/harshness),
//! pumping, and EBU LRA.

use rdaw_analysis::{
    analyze_masking, analyze_pumping, analyze_tonal_balance, lra_stereo, AudibilityTier,
    AuditoryConfig, AuditoryModel, FreqRegion, StemAuditory, NOMINAL_SPL_AT_0DBFS,
};
use std::f64::consts::PI;

const SR: u32 = 48_000;

/// Pure sine at `hz` with RMS level `spl_db` dB SPL (relative to `NOMINAL_SPL_AT_0DBFS`).
fn synth_tone_stereo(hz: f64, spl_db: f64, dur_sec: f64) -> Vec<f32> {
    let rms = 10f64.powf((spl_db - NOMINAL_SPL_AT_0DBFS) / 20.0);
    let peak = rms * 2.0f64.sqrt();
    let n = (dur_sec * f64::from(SR)).round() as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let s = (peak * (2.0 * PI * hz * i as f64 / f64::from(SR)).sin()) as f32;
        out.push(s);
        out.push(s);
    }
    out
}

/// Deterministic pink noise (Voss-McCartney / Kellet 3-pole filter) normalized
/// to `spl_db` dB SPL RMS.
fn synth_pink_stereo(spl_db: f64, dur_sec: f64, seed: u64) -> Vec<f32> {
    let n = (dur_sec * f64::from(SR)).round() as usize;
    let mut state = seed;
    let mut b0 = 0.0f64;
    let mut b1 = 0.0f64;
    let mut b2 = 0.0f64;
    let mut b3 = 0.0f64;
    let mut b4 = 0.0f64;
    let mut b5 = 0.0f64;
    let mut b6 = 0.0f64;
    let mut raw = Vec::with_capacity(n);
    for _ in 0..n {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let white = ((state >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
        b0 = 0.99886 * b0 + white * 0.0555179;
        b1 = 0.99332 * b1 + white * 0.0750759;
        b2 = 0.96900 * b2 + white * 0.1538520;
        b3 = 0.86650 * b3 + white * 0.3104856;
        b4 = 0.55000 * b4 + white * 0.5329522;
        b5 = -0.7616 * b5 - white * 0.0168980;
        let pink = b0 + b1 + b2 + b3 + b4 + b5 + b6 + white * 0.5362;
        b6 = white * 0.115926;
        raw.push(pink);
    }
    let cur_rms = (raw.iter().map(|v| v * v).sum::<f64>() / raw.len() as f64).sqrt();
    let target_rms = 10f64.powf((spl_db - NOMINAL_SPL_AT_0DBFS) / 20.0);
    let g = if cur_rms > 1e-12 {
        target_rms / cur_rms
    } else {
        0.0
    };
    let mut out = Vec::with_capacity(n * 2);
    for v in raw {
        let s = (v * g) as f32;
        out.push(s);
        out.push(s);
    }
    out
}

#[test]
fn iso532_loudness_growth_and_equal_loudness_contour() {
    let model = AuditoryModel::new(SR, AuditoryConfig::default());

    // 1 kHz pure tone at 40, 60, 80 dB SPL:
    // ISO 532-2 reference: 40 dB -> 1.0 sone (40 phons), 60 dB -> ~4.0 sones, 80 dB -> ~16 sones.
    let rep40 = model.analyze_stereo(&synth_tone_stereo(1000.0, 40.0, 0.5));
    let rep60 = model.analyze_stereo(&synth_tone_stereo(1000.0, 60.0, 0.5));
    let rep80 = model.analyze_stereo(&synth_tone_stereo(1000.0, 80.0, 0.5));

    assert!(
        (rep40.mean_active_sones - 1.0).abs() < 0.20,
        "40 dB SPL 1 kHz should be ~1.0 sone, got {:.3}",
        rep40.mean_active_sones
    );
    assert!(
        (rep60.mean_active_sones - 4.0).abs() < 1.2,
        "60 dB SPL 1 kHz should be ~4.0 sones, got {:.3}",
        rep60.mean_active_sones
    );
    assert!(
        rep80.mean_active_sones > 11.0 && rep80.mean_active_sones < 24.0,
        "80 dB SPL 1 kHz should be ~16 sones, got {:.3}",
        rep80.mean_active_sones
    );
    assert!(
        (rep40.mean_active_phons - 40.0).abs() < 4.0,
        "40 dB SPL 1 kHz phons = {:.1}",
        rep40.mean_active_phons
    );

    // ISO 226 equal-loudness: 100 Hz at 60 dB SPL is noticeably quieter than 1 kHz at 60 dB SPL,
    // while 3.15 kHz (ear canal resonance) is louder.
    let rep100 = model.analyze_stereo(&synth_tone_stereo(100.0, 60.0, 0.5));
    let rep3k = model.analyze_stereo(&synth_tone_stereo(3150.0, 60.0, 0.5));
    assert!(
        rep100.mean_active_sones < rep60.mean_active_sones * 0.65,
        "100 Hz @ 60 dB ({:.2} sones) must read quieter than 1 kHz @ 60 dB ({:.2} sones)",
        rep100.mean_active_sones,
        rep60.mean_active_sones
    );
    assert!(
        rep3k.mean_active_sones > rep60.mean_active_sones * 1.3,
        "3.15 kHz @ 60 dB ({:.2} sones) must read louder than 1 kHz @ 60 dB ({:.2} sones)",
        rep3k.mean_active_sones,
        rep60.mean_active_sones
    );
}

#[test]
fn upward_spread_of_masking_is_asymmetric() {
    let model = AuditoryModel::new(SR, AuditoryConfig::default());

    // Case A: Loud 200 Hz masker (84 dB SPL) masking a quieter 450 Hz probe (58 dB SPL).
    let low_masker = model.analyze_stereo(&synth_tone_stereo(200.0, 84.0, 0.5));
    let hi_probe = model.analyze_stereo(&synth_tone_stereo(450.0, 58.0, 0.5));
    let res_up = analyze_masking(
        &model,
        &[
            StemAuditory {
                id: "probe".into(),
                label: "Probe".into(),
                is_return: false,
                rep: &hi_probe,
            },
            StemAuditory {
                id: "masker".into(),
                label: "Masker".into(),
                is_return: false,
                rep: &low_masker,
            },
        ],
    );
    let probe_up = res_up.iter().find(|r| r.id == "probe").unwrap();

    // Case B (reversed): Loud 450 Hz masker (84 dB SPL) masking a 200 Hz probe (58 dB SPL).
    // Note: calibrate probes to equal unmasked SPL above ear filter; upward masking
    // from 200 Hz -> 450 Hz should still produce significant masking loss on the 450 Hz probe.
    let hi_masker = model.analyze_stereo(&synth_tone_stereo(450.0, 84.0, 0.5));
    let low_probe = model.analyze_stereo(&synth_tone_stereo(200.0, 58.0, 0.5));
    let res_down = analyze_masking(
        &model,
        &[
            StemAuditory {
                id: "probe".into(),
                label: "Probe".into(),
                is_return: false,
                rep: &low_probe,
            },
            StemAuditory {
                id: "masker".into(),
                label: "Masker".into(),
                is_return: false,
                rep: &hi_masker,
            },
        ],
    );
    let probe_down = res_down.iter().find(|r| r.id == "probe").unwrap();

    assert!(
        probe_up.masked_pct > probe_down.masked_pct + 10.0,
        "upward masking ({:.1}%) must exceed downward masking ({:.1}%)",
        probe_up.masked_pct,
        probe_down.masked_pct
    );
}

#[test]
fn partial_loudness_tracks_pad_masker_monotonically_and_names_culprit() {
    let model = AuditoryModel::new(SR, AuditoryConfig::default());
    let vocal = model.analyze_stereo(&synth_tone_stereo(880.0, 68.0, 0.5));
    let sub = model.analyze_stereo(&synth_tone_stereo(60.0, 65.0, 0.5));

    let mut prev_survival = 1.01;
    for &pad_spl in &[50.0, 62.0, 70.0, 78.0, 86.0] {
        let pad = model.analyze_stereo(&synth_tone_stereo(850.0, pad_spl, 0.5));
        let reps = analyze_masking(
            &model,
            &[
                StemAuditory {
                    id: "vocal".into(),
                    label: "Vocal".into(),
                    is_return: false,
                    rep: &vocal,
                },
                StemAuditory {
                    id: "pad".into(),
                    label: "Pad".into(),
                    is_return: false,
                    rep: &pad,
                },
                StemAuditory {
                    id: "sub".into(),
                    label: "Sub".into(),
                    is_return: false,
                    rep: &sub,
                },
            ],
        );
        let v = reps.iter().find(|r| r.id == "vocal").unwrap();
        assert!(
            v.survival <= prev_survival + 1e-6,
            "survival should decrease monotonically with pad level (pad={pad_spl}, cur={:.3}, prev={:.3})",
            v.survival,
            prev_survival
        );
        prev_survival = v.survival;
        if pad_spl >= 78.0 {
            assert!(
                matches!(v.tier, AudibilityTier::Clear | AudibilityTier::Obvious),
                "heavy pad masking at {pad_spl} dB should be clear/obvious: {v:?}"
            );
            assert_eq!(v.culprits[0].id, "pad");
            assert!(v.culprits[0].share_pct > 80.0);
            assert_eq!(v.top_masked_region, Some(FreqRegion::Mid));
        }
    }
}

#[test]
fn tonal_balance_pink_noise_is_neutral_and_mud_boost_is_detected() {
    let model = AuditoryModel::new(SR, AuditoryConfig::default());
    let pink = synth_pink_stereo(74.0, 1.5, 42);
    let pink_rep = model.analyze_stereo(&pink);
    let base = analyze_tonal_balance(
        &model,
        &pink_rep,
        &[StemAuditory {
            id: "mix".into(),
            label: "Mix".into(),
            is_return: false,
            rep: &pink_rep,
        }],
    );
    assert!(
        base.mud_excess_db.abs() < 2.5,
        "pink noise should read near neutral in low-mid, got {:.2} dB",
        base.mud_excess_db
    );

    // Add a strong 280 Hz low-mid buildup ("mud") on top of pink noise.
    let mud = synth_tone_stereo(280.0, 78.0, 1.5);
    let mix_mud: Vec<f32> = pink.iter().zip(&mud).map(|(a, b)| a + b).collect();
    let mix_rep = model.analyze_stereo(&mix_mud);
    let mud_rep = model.analyze_stereo(&mud);
    let muddy = analyze_tonal_balance(
        &model,
        &mix_rep,
        &[
            StemAuditory {
                id: "bed".into(),
                label: "Bed".into(),
                is_return: false,
                rep: &pink_rep,
            },
            StemAuditory {
                id: "chords".into(),
                label: "Chords".into(),
                is_return: false,
                rep: &mud_rep,
            },
        ],
    );
    assert!(
        muddy.mud_excess_db > base.mud_excess_db + 3.0,
        "280 Hz buildup must raise mud_excess_db (base={:.2}, muddy={:.2})",
        base.mud_excess_db,
        muddy.mud_excess_db
    );
    assert!(matches!(
        muddy.mud_tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ));
    assert_eq!(muddy.mud_culprits[0].id, "chords");
}

#[test]
fn pumping_detector_distinguishes_clean_headroom_from_4hz_pumping() {
    let dur = 3.5;
    let pre = synth_pink_stereo(80.0, dur, 99);
    // Clean headroom: post == pre -> 0 dB pumping, imperceptible.
    let clean = analyze_pumping(&pre, &pre, SR);
    assert_eq!(clean.tier, AudibilityTier::Imperceptible);
    assert!(clean.pumping_depth_db < 0.1);

    // Plant 4 Hz periodic 5 dB limiter pumping on post_master.
    let mut post = pre.clone();
    let frames = post.len() / 2;
    for i in 0..frames {
        let t = i as f64 / f64::from(SR);
        let gr_db = 2.5 * (1.0 - (2.0 * PI * 4.0 * t).cos()); // 0..5 dB @ 4 Hz
        let g = 10f64.powf(-gr_db / 20.0) as f32;
        post[i * 2] *= g;
        post[i * 2 + 1] *= g;
    }
    let pumped = analyze_pumping(&pre, &post, SR);
    assert!(
        (pumped.pumping_depth_db - 5.0).abs() < 1.0,
        "expected ~5 dB pumping depth, got {:.2} dB",
        pumped.pumping_depth_db
    );
    assert!(matches!(
        pumped.tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ));
    assert!(
        (pumped.dominant_rate_hz.unwrap_or(0.0) - 4.0).abs() < 0.6,
        "expected ~4 Hz pumping rate, got {:?}",
        pumped.dominant_rate_hz
    );

    // EBU LRA sanity check on 3.5 s clip.
    let lra = lra_stereo(&pre, SR);
    assert!(lra.is_some(), "3.5 s clip should produce an LRA value");
}

/// Moore, Glasberg & Baer (1997): a broadband sound against an independent
/// masker of equal level keeps roughly a third of its loudness, and most of
/// it 10 dB up. The old N(s+m) - N(m) rule kept ~15% and ~40%, which buried
/// every part of a normal mix.
#[test]
fn partial_loudness_of_equal_level_noise_follows_mgb97() {
    let model = AuditoryModel::new(SR, AuditoryConfig::default());
    let survival = |target_db: f64| {
        let target = model.analyze_stereo(&synth_pink_stereo(target_db, 1.0, 7));
        let masker = model.analyze_stereo(&synth_pink_stereo(70.0, 1.0, 99));
        let res = analyze_masking(
            &model,
            &[
                StemAuditory {
                    id: "t".into(),
                    label: "T".into(),
                    is_return: false,
                    rep: &target,
                },
                StemAuditory {
                    id: "m".into(),
                    label: "M".into(),
                    is_return: false,
                    rep: &masker,
                },
            ],
        );
        res.iter().find(|r| r.id == "t").unwrap().survival
    };
    let equal = survival(70.0);
    let louder = survival(80.0);
    assert!((0.2..0.5).contains(&equal), "equal level survival {equal}");
    assert!(louder > 0.6, "+10 dB survival {louder}");
}
