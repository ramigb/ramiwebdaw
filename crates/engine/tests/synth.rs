//! C-84 / M4-3: notes on a Synth track (`Instrument::Synth`) sound
//! through the polyphonic synth voice in the engine — live and in
//! `render_offline` (docs/milestones.md:88: "synth A4 → 440 Hz ±1").

use rdaw_core::{Command, Core, Instrument, NewNote, Origin, Project, TrackKind, BAR_TICKS};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// One `synth_basic` track with `param_overrides` applied onto the
/// materialized params map (`set_instrument_param` doesn't exist yet —
/// the materialized `Project` is edited directly), one pattern holding
/// `notes` as `(key, start, len)`, one clip of `clip_len` ticks at
/// 120 BPM.
fn synth_project(
    param_overrides: &[(&str, f64)],
    notes: &[(u8, u64, u64)],
    clip_len: u64,
) -> Project {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("synth_basic".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();

    // Pattern length = clip length → each listed note plays exactly once.
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(clip_len),
            },
            user(),
        )
        .expect("create_pattern");
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();

    core.dispatch(
        Command::AddNotes {
            pattern,
            notes: notes
                .iter()
                .map(|&(key, start, len)| NewNote {
                    key: u64::from(key),
                    start,
                    len,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");

    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(clip_len),
        },
        user(),
    )
    .expect("add_pattern_clip");

    let mut project = core.project();
    for track in &mut project.tracks {
        let TrackKind::Instrument { instrument } = &mut track.kind;
        let Instrument::Synth { params } = instrument else {
            continue;
        };
        for &(id, v) in param_overrides {
            params.insert(id.to_string(), v);
        }
    }
    project
}

/// A plain sine through a wide-open filter: the cleanest possible pitch
/// source for the ±1 Hz measurement.
fn sine_project(notes: &[(u8, u64, u64)], clip_len: u64) -> Project {
    synth_project(
        &[
            ("wave", 0.0),
            ("cutoff_hz", 20_000.0),
            ("resonance", 0.0),
            ("filter_env_oct", 0.0),
            ("pitch_env_semis", 0.0),
            ("drive", 0.0),
        ],
        notes,
        clip_len,
    )
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// Fundamental frequency from interpolated upward zero crossings.
fn freq_from_zero_crossings(x: &[f32], sr: u32) -> f64 {
    let mut crossings: Vec<f64> = Vec::new();
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            let t = -f64::from(x[i - 1]) / (f64::from(x[i]) - f64::from(x[i - 1]));
            crossings.push(i as f64 - 1.0 + t);
        }
    }
    assert!(crossings.len() > 2, "not enough zero crossings");
    let mean =
        crossings.windows(2).map(|w| w[1] - w[0]).sum::<f64>() / (crossings.len() - 1) as f64;
    f64::from(sr) / mean
}

/// Fundamental frequency from the autocorrelation peak in
/// `min_hz`..=`max_hz`, with parabolic interpolation around the peak
/// lag for sub-sample resolution.
fn freq_from_autocorr(x: &[f32], sr: u32, min_hz: f64, max_hz: f64) -> f64 {
    let lo = (f64::from(sr) / max_hz).floor() as usize;
    let hi = ((f64::from(sr) / min_hz).ceil() as usize).min(x.len() / 2);
    let mut r = vec![0.0f64; hi + 2];
    for (lag, slot) in r.iter_mut().enumerate().take(hi + 1).skip(lo) {
        let mut s = 0.0;
        for i in 0..x.len() - lag {
            s += f64::from(x[i]) * f64::from(x[i + lag]);
        }
        *slot = s;
    }
    let best = (lo..=hi).max_by(|&a, &b| r[a].total_cmp(&r[b])).unwrap();
    // Parabolic interpolation around the peak lag.
    let delta = 0.5 * (r[best - 1] - r[best + 1]) / (r[best - 1] - 2.0 * r[best] + r[best + 1]);
    f64::from(sr) / (best as f64 + delta)
}

/// Normalized DFT magnitude at `freq` Hz (Goertzel-style direct
/// evaluation — O(N) is plenty for test windows).
fn magnitude_at(x: &[f32], sr: u32, freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / f64::from(sr);
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, &s) in x.iter().enumerate() {
        let ph = w * i as f64;
        re += f64::from(s) * ph.cos();
        im -= f64::from(s) * ph.sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len() as f64
}

/// Peak |x| over `x[start..]`.
fn peak_from(x: &[f32], start: usize) -> f32 {
    x[start.min(x.len())..]
        .iter()
        .fold(0.0f32, |a, b| a.max(b.abs()))
}

/// M4 done-when: a sine A4 renders at 440 Hz ±1.
#[test]
fn synth_a4_is_440_hz() {
    let project = sine_project(&[(69, 0, BAR_TICKS * 2)], BAR_TICKS * 2);
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_events.len(), 1);
    assert_eq!(ep.synth_patches.len(), 1);
    // 4 s at 120 BPM covers the whole two-bar note.
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    // Steady window: the second second — attack and decay are long over,
    // the note sustains at 0.8.
    let f = freq_from_zero_crossings(&x[SR as usize..SR as usize * 2], SR);
    assert!((f - 440.0).abs() <= 1.0, "measured {f} Hz, want 440 ±1");
}

/// The `synth_basic` preset (saw through the env-modulated filter)
/// keeps its pitch: 440 Hz ±1 by autocorrelation.
#[test]
fn synth_basic_saw_a4_is_440_hz() {
    let project = synth_project(&[], &[(69, 0, BAR_TICKS * 2)], BAR_TICKS * 2);
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    let f = freq_from_autocorr(&x[SR as usize..SR as usize * 2], SR, 100.0, 1_200.0);
    assert!((f - 440.0).abs() <= 1.0, "measured {f} Hz, want 440 ±1");
}

/// After `off_frame` plus the amp release time the voice frees and the
/// output is silence (< −80 dBFS → amplitude < 1e-4).
#[test]
fn synth_note_off_releases_to_silence() {
    // One-beat note (960 ticks = 0.5 s → off_frame 24 000); default
    // release 200 ms = 9 600 frames. 20 ms of margin past that.
    let project = sine_project(&[(69, 0, 960)], BAR_TICKS);
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let x = mono(&audio);
    let tail = peak_from(&x, 24_000 + 9_600 + 960);
    assert!(tail < 1e-4, "tail peak {tail} should be < 1e-4 (−80 dBFS)");
    // …and the note itself did sound.
    assert!(
        x[..24_000].iter().any(|&s| s.abs() > 0.5),
        "the note never sounded"
    );
}

/// Two simultaneous notes are both present in the mix: A4 (440 Hz) and
/// E5 (659.26 Hz) each show strong spectral energy.
#[test]
fn synth_polyphony_two_notes() {
    let project = sine_project(&[(69, 0, BAR_TICKS), (76, 0, BAR_TICKS)], BAR_TICKS);
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_events.len(), 2);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let x = mono(&audio);
    let window = &x[SR as usize / 2..SR as usize]; // steady sustain
    let a4 = magnitude_at(window, SR, 440.0);
    let e5 = magnitude_at(window, SR, 659.255);
    let mid = magnitude_at(window, SR, 550.0);
    assert!(a4 > 0.15, "A4 magnitude {a4} too small");
    assert!(e5 > 0.15, "E5 magnitude {e5} too small");
    assert!(a4 > 4.0 * mid, "A4 {a4} vs mid-band {mid}");
    assert!(e5 > 4.0 * mid, "E5 {e5} vs mid-band {mid}");
}

/// Offline render is deterministic: two renders are bit-identical.
#[test]
fn synth_render_is_deterministic() {
    let project = synth_project(&[], &[(69, 0, BAR_TICKS), (76, 240, BAR_TICKS)], BAR_TICKS);
    let ep = compile(&project, SR);
    let a = render_offline(&ep, SR, SR as usize * 2, 333);
    let b = render_offline(&ep, SR, SR as usize * 2, 333);
    assert_eq!(a, b, "two offline renders must be bit-identical");
}
