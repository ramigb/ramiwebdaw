//! CLAP rank test: text "kick drum" must rank synthesized kicks above hats,
//! a shaker and a pad; "hi-hat" must rank both hats above both kicks.
//! Skipped (with a printed warning) when ONNX Runtime or the `clap` model
//! files are missing. Also covers the audio frontend without models.

use std::f32::consts::TAU;
use std::path::Path;

fn clap_ready() -> bool {
    rdaw_ml::runtime_available() && rdaw_ml::model_ready("clap", &rdaw_ml::models_dir())
}

/// Reads a mono 24-bit int WAV to f32 in [-1, 1).
fn read_wav(path: &Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).expect("open wav");
    let spec = reader.spec();
    assert_eq!(spec.channels, 1, "kit wavs are mono");
    assert_eq!(spec.sample_rate, 48_000, "kit wavs are 48 kHz");
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
    assert_eq!(spec.bits_per_sample, 24);
    reader
        .samples::<i32>()
        .map(|s| s.expect("sample") as f32 / 8_388_608.0)
        .collect()
}

/// A sustained pad: 3 s of three mildly detuned saws around C3/E3/G3 with a
/// 0.8 s attack, a short release, and a gentle one-pole low-pass.
fn synth_pad() -> Vec<f32> {
    const SR: f32 = 48_000.0;
    let n = (3.0 * SR) as usize;
    // C3/E3/G3 with a few cents of detune.
    let freqs = [130.81 * 0.995, 164.81 * 1.004, 196.00 * 0.997];
    let lp_a = 1.0 - (-TAU * 3_000.0 / SR).exp(); // one-pole LP ~3 kHz
    let mut lp_y = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let mut s = 0.0f32;
            for &f in &freqs {
                let ph = (f * t).fract();
                s += 2.0 * ph - 1.0;
            }
            s /= freqs.len() as f32;
            lp_y += lp_a * (s - lp_y);
            let attack = (t / 0.8).min(1.0);
            let release = ((3.0 - t) / 0.2).min(1.0);
            lp_y * attack * release * 0.5
        })
        .collect()
}

#[test]
fn clap_text_kick_drum_ranks_kicks_above_hats_and_pads() {
    if !clap_ready() {
        eprintln!(
            "warning: skipping clap rank test: ONNX Runtime or the clap model is missing — run scripts/fetch-models.sh"
        );
        return;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    rdaw_kit_gen::generate(dir.path()).expect("generate kit");
    let samples: Vec<(&str, Vec<f32>)> = ["kick", "kick_808", "hat_closed", "hat_open", "shaker"]
        .iter()
        .map(|name| (*name, read_wav(&dir.path().join(format!("{name}.wav")))))
        .chain(std::iter::once(("pad", synth_pad())))
        .collect();

    let mut clap = rdaw_ml::Clap::load(&rdaw_ml::models_dir().join("clap")).expect("load clap");

    let queries = ["kick drum", "hi-hat"];
    let mut table: Vec<(&str, [f32; 6])> = Vec::new();
    for &q in &queries {
        let text = clap.embed_text(q).expect("embed_text");
        let mut row = [0.0f32; 6];
        for (i, (_name, wav)) in samples.iter().enumerate() {
            let emb = clap.embed_audio(wav).expect("embed_audio");
            row[i] = rdaw_ml::cosine(&text, &emb);
        }
        table.push((q, row));
    }

    println!("CLAP cosine similarity (query x sample):");
    let mut line = format!("{:>12}", "query");
    for (name, _) in &samples {
        line.push_str(&format!(" {name:>11}"));
    }
    println!("{line}");
    for (q, row) in &table {
        let mut line = format!("{q:>12}");
        for v in row {
            line.push_str(&format!(" {v:>11.4}"));
        }
        println!("{line}");
    }
    // libtest captures print!/println! (the capture buffer is even inherited
    // by spawned threads), so mirror the table to the real stdout via
    // /dev/stdout — C-214 greps the raw `cargo test` log for it.
    emit_to_log(&captured_table(&samples, &table));

    let kick = &table[0].1;
    let (kick1, kick2, hc, ho, sh, pd) = (kick[0], kick[1], kick[2], kick[3], kick[4], kick[5]);
    for other in [hc, ho, sh, pd] {
        assert!(
            kick1 > other,
            "\"kick drum\": kick {kick1} must beat {other}"
        );
        assert!(
            kick2 > other,
            "\"kick drum\": kick_808 {kick2} must beat {other}"
        );
    }

    let hat = &table[1].1;
    let (hk1, hk2, hhc, hho) = (hat[0], hat[1], hat[2], hat[3]);
    for k in [hk1, hk2] {
        assert!(hhc > k, "\"hi-hat\": hat_closed {hhc} must beat {k}");
        assert!(hho > k, "\"hi-hat\": hat_open {hho} must beat {k}");
    }

    emit_to_log("CLAP_RANK_TEST_RAN\n");
}

fn captured_table(samples: &[(&str, Vec<f32>)], table: &[(&str, [f32; 6])]) -> String {
    let mut s = String::from("CLAP cosine similarity (query x sample):\n");
    s.push_str(&format!("{:>12}", "query"));
    for (name, _) in samples {
        s.push_str(&format!(" {name:>11}"));
    }
    s.push('\n');
    for (q, row) in table {
        s.push_str(&format!("{q:>12}"));
        for v in row {
            s.push_str(&format!(" {v:>11.4}"));
        }
        s.push('\n');
    }
    s
}

/// Writes `s` to the process's real stdout, bypassing libtest's in-process
/// output capture (which is also inherited by spawned threads) so C-214 can
/// grep the raw `cargo test` log. A child `echo` inherits fd 1 — writes
/// through it advance the shared file offset, so nothing later clobbers
/// them (writing via a fresh /dev/stdout handle would be overwritten by
/// cargo's own buffered fd-1 writes). Falls back to plain println! where
/// echo can't spawn (asserts still run; the line is just captured).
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
fn frontend_repeatpad_and_mel_peak() {
    // repeatpad: tile floor(480000/len) times, zero-pad to exactly 480000.
    let short = vec![0.25f32; 3_001];
    let padded = rdaw_ml::pad_to_max_len(&short);
    assert_eq!(padded.len(), 480_000);
    assert_eq!(padded[0], 0.25);
    assert_eq!(padded[3_001], 0.25, "clip is tiled");
    // floor(480000/3001) = 159 tiles -> 477159 samples, rest zeros.
    assert_eq!(padded[159 * 3_001 - 1], 0.25);
    assert!(padded[159 * 3_001..].iter().all(|&s| s == 0.0));

    // A 1 kHz sine must put its max log-mel energy in the band whose
    // triangular filter edges contain 1 kHz.
    let sr = 48_000f32;
    let sine: Vec<f32> = (0..24_000)
        .map(|i| 0.5 * (TAU * 1_000.0 * i as f32 / sr).sin())
        .collect();
    let feats = rdaw_ml::log_mel_features(&sine);
    assert_eq!(feats.len(), rdaw_ml::CLAP_FRAMES * rdaw_ml::CLAP_MELS);
    let argmax = feats
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .unwrap()
        .0;
    let band = argmax % rdaw_ml::CLAP_MELS;
    let edges = rdaw_ml::mel_filter_edges();
    assert!(
        edges[band] <= 1_000.0 && 1_000.0 <= edges[band + 2],
        "peak mel band {band} edges [{}, {}] must contain 1000 Hz",
        edges[band],
        edges[band + 2]
    );
}
