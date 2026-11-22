//! Basic Pitch transcription test: the shared "hero 6" synthesized
//! vowel-tone fixture (16 C-major notes, "ah" formant harmonics with
//! vibrato and noise) must come back with >= 90% of notes transcribed
//! correctly (same MIDI pitch, onset within 62.5 ms) and at most 4 extra
//! notes. Skipped (with a printed warning) when ONNX Runtime or the
//! `basic-pitch` model is missing.
//!
//! The synth below is THE shared hero 6 recipe — C-247 mirrors it in
//! TypeScript, so it must be implemented exactly as specified:
//!
//! - 44100 Hz mono, file length 9.0 s.
//! - 16 notes MIDI [60,62,64,65,67,65,64,62,60,64,67,72,71,69,67,60];
//!   note k starts at 0.5 + 0.5*k s and lasts 0.4 s.
//! - Each note sums harmonics h = 1..=20 of f0 = 440*2^((m-69)/12).
//!   Vibrato: instantaneous frequency of every harmonic is multiplied by
//!   2^(15/1200 * sin(2*pi*5.5*t)), i.e. phase is accumulated per sample
//!   as phase_h += 2*pi*h*f0*ratio / SR, with t = note-local seconds.
//! - Harmonic amplitude = "ah" formant gain: sum over (F,BW,gain) of
//!   gain / (1 + ((h*f0 - F)/BW)^2) for
//!   (800,80,1.0), (1150,90,0.5), (2900,120,0.25).
//! - The raw note is normalized to peak 0.5, then a linear envelope is
//!   applied: 20 ms attack, 60 ms release at the end of the note.
//! - White noise at -50 dBFS (uniform in [-1,1] * 10^(-50/20)) is added
//!   over the whole file, from xorshift32 seeded with 0x6d2b79f5.

use std::f32::consts::TAU;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

const SR: usize = 44_100;
const SECONDS: usize = 9;
const LEN: usize = SR * SECONDS;
const NOTE_DUR: f64 = 0.4;
const NOTE_LEN: usize = (SR as f64 * NOTE_DUR) as usize; // 17640
const ATTACK: usize = SR / 50; // 20 ms
const RELEASE: usize = (SR as f64 * 0.06) as usize; // 60 ms
const MIDIS: [u8; 16] = [
    60, 62, 64, 65, 67, 65, 64, 62, 60, 64, 67, 72, 71, 69, 67, 60,
];
/// One 16th step at 120 BPM.
const ONSET_TOL_S: f64 = 0.0625;

const FORMANTS: [(f32, f32, f32); 3] = [
    (800.0, 80.0, 1.0),
    (1150.0, 90.0, 0.5),
    (2900.0, 120.0, 0.25),
];

fn note_start(k: usize) -> f64 {
    0.5 + 0.5 * k as f64
}

fn formant_gain(freq: f32) -> f32 {
    FORMANTS
        .iter()
        .map(|&(f, bw, g)| g / (1.0 + ((freq - f) / bw).powi(2)))
        .sum()
}

/// One 0.4 s vowel note (before envelope), normalized to peak 0.5.
fn vowel_note(midi: u8) -> Vec<f32> {
    let f0 = 440.0f32 * 2f32.powf((f32::from(midi) - 69.0) / 12.0);
    let gains: Vec<f32> = (1..=20).map(|h| formant_gain(h as f32 * f0)).collect();
    let mut phase = [0.0f64; 21];
    let mut note = Vec::with_capacity(NOTE_LEN);
    for n in 0..NOTE_LEN {
        let t = n as f32 / SR as f32;
        let ratio = 2f32.powf(15.0 / 1200.0 * (TAU * 5.5 * t).sin());
        let mut v = 0.0f32;
        for h in 1..=20usize {
            phase[h] += f64::from(TAU * h as f32 * f0 * ratio / SR as f32);
            v += gains[h - 1] * (phase[h] as f32).sin();
        }
        note.push(v);
    }
    let peak = note.iter().fold(0.0f32, |p, &s| p.max(s.abs()));
    if peak > 0.0 {
        for s in &mut note {
            *s *= 0.5 / peak;
        }
    }
    for (n, s) in note.iter_mut().enumerate() {
        let attack = (n as f32 / ATTACK as f32).min(1.0);
        let release = ((NOTE_LEN - n) as f32 / RELEASE as f32).min(1.0);
        *s *= attack.min(release);
    }
    note
}

/// Deterministic xorshift32 uniform noise at -50 dBFS over `out`.
fn add_noise(out: &mut [f32]) {
    let mut state: u32 = 0x6d2b79f5;
    let amp = 10f32.powf(-50.0 / 20.0);
    for s in out.iter_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *s += ((state as f64 / u32::MAX as f64) as f32 * 2.0 - 1.0) * amp;
    }
}

fn synth_hero6() -> Vec<f32> {
    let mut out = vec![0.0f32; LEN];
    for (k, &midi) in MIDIS.iter().enumerate() {
        let note = vowel_note(midi);
        let at = (note_start(k) * SR as f64) as usize;
        for (i, &s) in note.iter().enumerate() {
            if let Some(d) = out.get_mut(at + i) {
                *d += s;
            }
        }
    }
    add_noise(&mut out);
    out
}

/// Writes `s` to the process's real stdout, bypassing libtest's in-process
/// output capture so the orchestrator can grep the raw `cargo test` log.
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

/// `load` on a dir without `nmp.onnx` must fail with an actionable error
/// (runs even without the model or runtime).
#[test]
fn basic_pitch_load_missing_model_is_actionable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = match rdaw_ml::BasicPitch::load(dir.path()) {
        Ok(_) => panic!("load must fail without nmp.onnx"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(
        msg.contains("basic-pitch") && msg.contains("download_model"),
        "unexpected error: {msg}"
    );
}

#[test]
fn basic_pitch_transcribes_vowel_tones() {
    let model_file = rdaw_ml::models_dir().join("basic-pitch").join("nmp.onnx");
    if !rdaw_ml::model_ready("basic-pitch", &rdaw_ml::models_dir()) {
        eprintln!(
            "warning: skipping basic_pitch_transcribes_vowel_tones: model missing at {} (run download_model basic-pitch)",
            model_file.display()
        );
        return;
    }
    if !rdaw_ml::runtime_available() {
        eprintln!(
            "warning: skipping basic_pitch_transcribes_vowel_tones: ONNX Runtime not found, run scripts/fetch-models.sh"
        );
        return;
    }

    let audio = synth_hero6();
    let mut bp = rdaw_ml::BasicPitch::load(&rdaw_ml::models_dir().join("basic-pitch"))
        .expect("load basic-pitch");
    let cancel = AtomicBool::new(false);

    // Input validation must be actionable errors, never panics.
    assert!(bp
        .transcribe(&[0.0; 8], 0, &Default::default(), &mut |_| {}, &cancel)
        .is_err());
    assert!(bp
        .transcribe(
            &[f32::NAN; 8],
            44_100,
            &Default::default(),
            &mut |_| {},
            &cancel
        )
        .is_err());
    assert_eq!(
        bp.transcribe(&[], 44_100, &Default::default(), &mut |_| {}, &cancel)
            .expect("empty input")
            .len(),
        0
    );

    let mut last_progress = 0.0f32;
    let t0 = Instant::now();
    let events = bp
        .transcribe(
            &audio,
            SR as u32,
            &rdaw_ml::TranscribeOptions::default(),
            &mut |p| last_progress = p,
            &cancel,
        )
        .expect("transcribe");
    let elapsed = t0.elapsed();
    assert_eq!(last_progress, 1.0);

    // Match each expected note to an unused detected note with the same
    // MIDI pitch and an onset within ONSET_TOL_S.
    let mut used = vec![false; events.len()];
    let mut matched = 0usize;
    let mut misses = String::new();
    for (k, &midi) in MIDIS.iter().enumerate() {
        let want = note_start(k);
        let hit = events
            .iter()
            .enumerate()
            .find(|(i, e)| !used[*i] && e.midi == midi && (e.start_s - want).abs() <= ONSET_TOL_S);
        match hit {
            Some((i, _)) => {
                used[i] = true;
                matched += 1;
            }
            None => {
                misses.push_str(&format!(
                    "  miss: note {k} midi {midi} at {want:.3} s — closest same-pitch onsets: {:?}\n",
                    events
                        .iter()
                        .filter(|e| e.midi == midi)
                        .map(|e| format!("{:.3}", e.start_s))
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    let extras = events.len() - matched;

    let mut report = format!(
        "basic pitch vowel tones: matched {matched}/16, {extras} extra notes, {} events total, {elapsed:.2?}\n",
        events.len()
    );
    for e in &events {
        report.push_str(&format!(
            "  event: {:.3}–{:.3} s midi {} amp {:.2}\n",
            e.start_s, e.end_s, e.midi, e.amplitude
        ));
    }
    if !misses.is_empty() {
        report.push_str(&misses);
    }
    println!("{report}");
    emit_to_log(&report);
    emit_to_log("BASIC_PITCH_TEST_RAN\n");

    assert!(matched >= 15, "matched {matched}/16, need >= 15\n{misses}");
    assert!(extras <= 4, "{extras} extra notes, need <= 4");
}
