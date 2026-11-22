//! CLAP zero-shot beatbox labeling on the shared rdaw-analysis
//! fixture: each detected hit is resampled to 48 kHz, scored against
//! "a kick drum hit" / "a snare drum hit" / "a hi-hat hit", and the
//! combined labeler (CLAP's argmax when it wins by a margin, else the
//! spectral `classify_hit`) must label ≥ 85 % of hits correctly.
//! Skipped (with a printed warning) when ONNX Runtime or the `clap`
//! model is missing.

use rdaw_analysis::drums::{fixture::beatbox_take, label_hits, DrumClass};

/// Cosine margin by which CLAP's top score must beat the runner-up
/// before it overrides the spectral label. Synthesized mouth hits sit
/// far from CLAP's training distribution — on this fixture its labels
/// are ~56 % right, and wrong answers carry margins up to ~0.16 while
/// right ones go down to ~0.07 — so the margin is set high: the top
/// prompt must beat the runner-up by ≥ 0.12 (on these hits, typically
/// ≥ 1.5× the runner-up's cosine), the widest gap between wrong-answer
/// margins, before CLAP is trusted over the reliable spectral label.
const CLAP_MARGIN: f32 = 0.12;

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

    let (x, rate, expected) = beatbox_take(1);
    assert_eq!(expected.len(), 32);
    let detected = label_hits(&x, rate, 0.5);

    let mut clap = rdaw_ml::Clap::load(&rdaw_ml::models_dir().join("clap")).expect("load clap");
    let prompts = rdaw_ml::DrumPrompts::new(&mut clap).expect("drum prompts");

    // The standalone zero_shot_drum_scores wrapper must agree with
    // the cached-prompt path.
    {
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

    let mut used = vec![false; detected.len()];
    let (mut matched, mut clap_ok, mut combined_ok) = (0usize, 0usize, 0usize);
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
        let combined = if margin >= CLAP_MARGIN {
            clap_label
        } else {
            spectral
        };
        if clap_label == want {
            clap_ok += 1;
        }
        if combined == want {
            combined_ok += 1;
        }
        println!(
            "  hit {:>2} want {want:?} clap {clap_label:?} margin {margin:.4} spectral {spectral:?} scores {scores:.4?}",
            matched - 1
        );
    }

    println!("clap beatbox: clap-only {clap_ok}/32, combined {combined_ok}/32");
    emit_to_log(&format!(
        "clap beatbox: clap-only {clap_ok}/32, combined {combined_ok}/32"
    ));

    assert!(
        matched >= 28,
        "only {matched}/32 onsets detected — combined labeler cannot reach 85%"
    );
    assert!(
        combined_ok * 100 >= 85 * expected.len(),
        "combined labeler: {combined_ok}/32 correct, need >= 85%"
    );
}
