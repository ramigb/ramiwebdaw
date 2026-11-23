//! CLAP zero-shot beatbox labeling on the shared rdaw-analysis
//! fixture, graded on seeds 1–3: each detected hit is resampled to
//! 48 kHz, scored against "a kick drum hit" / "a snare drum hit" /
//! "a hi-hat hit", and the combined labeler (CLAP's argmax when it
//! wins by [`rdaw_ml::CLAP_DRUM_MARGIN`], else the spectral
//! `classify_hit`) must label ≥ 85 % of hits correctly per seed — and
//! never worse than the spectral-only labeler on any seed. Skipped
//! (with a printed warning) when ONNX Runtime or the `clap` model is
//! missing.

use rdaw_analysis::drums::{fixture::beatbox_take, label_hits, DrumClass};

const CLASSES: [DrumClass; 3] = [DrumClass::Kick, DrumClass::Snare, DrumClass::Hat];

/// Writes `s` to the process's real stdout, bypassing libtest's
/// output capture so the orchestrator can grep the raw test log.
fn emit_to_log(s: &str) {
    for line in s.lines() {
        let status = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", "echo", line])
                .status()
        } else {
            std::process::Command::new("echo").arg(line).status()
        };
        if !matches!(status, Ok(st) if st.success()) {
            println!("{line}");
        }
    }
}

#[test]
fn clap_zero_shot_beatbox_fixture() {
    if !rdaw_ml::runtime_available() {
        eprintln!(
            "warning: skipping clap_zero_shot_beatbox_fixture: ONNX Runtime not found, run scripts/fetch-models.sh"
        );
        return;
    }
    if !rdaw_ml::model_ready("clap", &rdaw_ml::models_dir()) {
        eprintln!(
            "warning: skipping clap_zero_shot_beatbox_fixture: clap model missing (run download_model clap or scripts/fetch-models.sh)"
        );
        return;
    }

    let mut clap = rdaw_ml::Clap::load(&rdaw_ml::models_dir().join("clap")).expect("load clap");
    let prompts = rdaw_ml::DrumPrompts::new(&mut clap).expect("drum prompts");

    // The standalone zero_shot_drum_scores wrapper must agree with
    // the cached-prompt path.
    {
        let (x, rate, expected) = beatbox_take(1);
        let s0 = (expected[0].0 * f64::from(rate)) as usize;
        let s1 = (s0 + (f64::from(rate) * 0.5) as usize).min(x.len());
        let hit = rdaw_ml::resample_linear(&x[s0..s1], rate, 48_000);
        let a = rdaw_ml::zero_shot_drum_scores(&mut clap, &hit).expect("zero-shot scores");
        let b = prompts.scores(&mut clap, &hit).expect("prompt scores");
        for i in 0..3 {
            assert!(
                (a[i] - b[i]).abs() < 1e-5,
                "zero_shot_drum_scores disagrees with DrumPrompts: {a:?} vs {b:?}"
            );
        }
    }

    for seed in 1..=3u64 {
        let (x, rate, expected) = beatbox_take(seed);
        assert_eq!(expected.len(), 32);
        let detected = label_hits(&x, rate, 0.5);

        let mut used = vec![false; detected.len()];
        let (mut matched, mut spectral_ok, mut clap_ok, mut combined_ok) =
            (0usize, 0usize, 0usize, 0usize);
        for &(t, want) in &expected {
            let Some((di, &(dt, spectral, _))) = detected
                .iter()
                .enumerate()
                .find(|(i, (dt, _, _))| !used[*i] && (*dt - t).abs() <= 0.030)
            else {
                continue; // a missed onset counts as an incorrect label
            };
            used[di] = true;
            matched += 1;

            // 0.5 s window from the detected onset, resampled to 48 kHz.
            let s0 = (dt.max(0.0) * f64::from(rate)) as usize;
            let s1 = (s0 + (f64::from(rate) * 0.5) as usize).min(x.len());
            let hit = rdaw_ml::resample_linear(&x[s0..s1], rate, 48_000);
            let scores = prompts.scores(&mut clap, &hit).expect("scores");
            let mut order = [0usize, 1, 2];
            order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
            let clap_label = CLASSES[order[0]];
            let margin = scores[order[0]] - scores[order[1]];
            let combined = if margin >= rdaw_ml::CLAP_DRUM_MARGIN {
                clap_label
            } else {
                spectral
            };
            if spectral == want {
                spectral_ok += 1;
            }
            if clap_label == want {
                clap_ok += 1;
            }
            if combined == want {
                combined_ok += 1;
            }
            println!(
                "seed {seed} hit {:>2} want {want:?} spectral {spectral:?} clap {clap_label:?} margin {margin:.4} scores {scores:.4?}",
                matched - 1
            );
        }

        emit_to_log(&format!(
            "clap beatbox seed {seed}: spectral {spectral_ok}/32, clap-only {clap_ok}/32, combined {combined_ok}/32"
        ));

        assert!(
            matched >= 28,
            "seed {seed}: only {matched}/32 onsets detected — combined labeler cannot reach 85%"
        );
        assert!(
            combined_ok * 100 >= 85 * expected.len(),
            "seed {seed}: combined labeler {combined_ok}/32 correct, need >= 85%"
        );
        assert!(
            combined_ok >= spectral_ok,
            "seed {seed}: combined {combined_ok}/32 < spectral-only {spectral_ok}/32 — CLAP made labels worse"
        );
    }
}
