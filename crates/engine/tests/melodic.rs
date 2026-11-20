//! C-86 / M4-5 acceptance tests: a melodic-sampler track plays its
//! sample pitched per note — `rate = 2^((key − root)/12)` — through the
//! same voices kit pads use, gated at the note end (docs/milestones.md
//! M4 "Sampler Melodic"). Also covers C-64: a kit step's `note.detune`
//! shifts the pad's rate by `2^(detune/12)`.
//!
//! Projects are built through real `Core` commands (`add_track` with
//! the `sampler_melodic` preset → `kit:kick_808` at root 35) and
//! rendered with `render_offline` at 120 BPM / 48 kHz, where one tick
//! is exactly 25 frames and one 16th step (240 ticks) is 6 000 frames.
//! kick_808 is 62 400 frames (1.3 s), so a one-bar note (96 000
//! frames) always outlasts the buffer.

use rdaw_core::{Command, Core, NewNote, Origin, BAR_TICKS, STEP_TICKS};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: u64 = 25;
/// The `sampler_melodic` preset's root key (kit:kick_808 unpitched).
const ROOT: u64 = 35;
/// Starter-kit GM key for the open hat (C-64 detune test: 28 800
/// frames — long enough to measure a halved ringing length).
const HAT_OPEN: u64 = 46;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// One `NewNote` row: (key, start ticks, len ticks, vel, detune).
type NoteSpec = (u64, u64, u64, Option<f64>, Option<f32>);

/// One `sampler_melodic` track (kit:kick_808, root 35), one pattern
/// carrying `notes`, one clip at tick 0 playing the pattern once — all
/// through real commands at 120 BPM.
fn melodic_project(notes: &[NoteSpec]) -> Core {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("sampler_melodic".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();
    // Pattern length = the clip length → each note plays exactly once.
    let clip_ticks = BAR_TICKS;
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(clip_ticks),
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
                .map(|&(key, start, len, vel, detune)| NewNote {
                    key,
                    start,
                    len,
                    vel,
                    detune,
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
            len: Some(clip_ticks),
        },
        user(),
    )
    .expect("add_pattern_clip");
    core
}

/// One starter-kit track, one pattern carrying `notes`, one clip of
/// one bar from tick 0 — for the C-64 per-step-detune coverage.
fn kit_project(notes: &[NoteSpec]) -> Core {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("starter_kit".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: None,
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
                .map(|&(key, start, len, vel, detune)| NewNote {
                    key,
                    start,
                    len,
                    vel,
                    detune,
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
            len: Some(BAR_TICKS),
        },
        user(),
    )
    .expect("add_pattern_clip");
    core
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// RMS of `x` over `range`.
fn rms(x: &[f32], range: std::ops::Range<usize>) -> f64 {
    let slice = &x[range];
    (slice
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        / slice.len().max(1) as f64)
        .sqrt()
}

/// Frames of audible signal from 0: index after the last sample above
/// threshold (0 when silent).
fn sounding_len(x: &[f32]) -> usize {
    x.iter()
        .rposition(|v| v.abs() > 1e-6)
        .map(|i| i + 1)
        .unwrap_or(0)
}

/// M4 "Sampler Melodic": a note at the preset root plays the buffer at
/// rate 1 — rendered output is the decoded kick_808 verbatim on both
/// channels, then silence.
#[test]
fn melodic_root_plays_unpitched() {
    let core = melodic_project(&[(ROOT, 0, BAR_TICKS, Some(1.0), None)]);
    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 1);
    let event = &ep.events[0];
    let buffer = &ep.samples[event.sample as usize];
    assert_eq!(event.rate, 1.0);
    assert_eq!((event.start, event.end), (0, buffer.len() as u32));
    // Always gated: the note-off lands at `len` ticks through the same
    // rounding — here past the buffer end, so it never fires.
    assert_eq!(event.off_frame, Some(BAR_TICKS * SPT));

    let audio = render_offline(&ep, SR, buffer.len() + 1_024, 512);
    for (i, &want) in buffer.iter().enumerate() {
        assert_eq!(audio[2 * i], want, "left frame {i}");
        assert_eq!(audio[2 * i + 1], want, "right frame {i}");
    }
    assert!(
        audio[2 * buffer.len()..].iter().all(|&s| s == 0.0),
        "melodic note kept sounding past the buffer end"
    );
}

/// M4: a note one octave above root plays the sample at rate 2 — the
/// ringing length halves (±2%).
#[test]
fn melodic_root_plus_12_plays_2x_rate() {
    let flat_core = melodic_project(&[(ROOT, 0, BAR_TICKS, Some(1.0), None)]);
    let up_core = melodic_project(&[(ROOT + 12, 0, BAR_TICKS, Some(1.0), None)]);

    let ep_up = compile(&up_core.project(), SR);
    assert_eq!(
        ep_up.events[0].rate, 2.0,
        "root+12 should compile to rate 2"
    );

    let flat = mono(&render_offline(
        &compile(&flat_core.project(), SR),
        SR,
        80_000,
        512,
    ));
    let up = mono(&render_offline(&ep_up, SR, 80_000, 512));
    let len_flat = sounding_len(&flat);
    let len_up = sounding_len(&up);
    assert!(len_flat > 30_000, "root note should ring: {len_flat}");

    let half = len_flat as f64 / 2.0;
    assert!(
        (len_up as f64 - half).abs() / half <= 0.02,
        "rate-2 note length {len_up} vs half of {len_flat}"
    );
}

/// A short note gates the sample: energy stops at the note-off plus
/// the release fade — the rest of the 1.3 s buffer never plays.
#[test]
fn melodic_note_len_gates() {
    let core = melodic_project(&[(ROOT, 0, STEP_TICKS, Some(1.0), None)]);
    let ep = compile(&core.project(), SR);
    let off = (STEP_TICKS * SPT) as usize; // 6 000 frames
    assert_eq!(ep.events[0].off_frame, Some(off as u64));

    let audio = mono(&render_offline(&ep, SR, 30_000, 512));
    assert!(
        rms(&audio, 0..off) > 1e-3,
        "melodic note should sound during the note"
    );
    // release 0 → the engine's fixed 64-frame fade: silent after it.
    let tail = rms(&audio, off + 64 + 2..30_000);
    assert!(
        tail < 1e-6,
        "melodic note still sounding after note-off: RMS {tail}"
    );
}

/// C-64: a kit step's `note.detune` multiplies the pad rate by
/// `2^(detune/12)` — detune 12 plays the open hat twice as fast, so it
/// rings ~half as long (±2%).
#[test]
fn kit_step_detune_12_plays_2x_fast() {
    let flat_core = kit_project(&[(HAT_OPEN, 0, STEP_TICKS, Some(1.0), None)]);
    let det_core = kit_project(&[(HAT_OPEN, 0, STEP_TICKS, Some(1.0), Some(12.0))]);

    let ep_det = compile(&det_core.project(), SR);
    assert_eq!(
        ep_det.events[0].rate, 2.0,
        "detune 12 should double the pad rate"
    );

    let flat = mono(&render_offline(
        &compile(&flat_core.project(), SR),
        SR,
        40_000,
        512,
    ));
    let det = mono(&render_offline(&ep_det, SR, 40_000, 512));
    let len_flat = sounding_len(&flat);
    let len_det = sounding_len(&det);
    assert!(len_flat > 14_000, "open hat should ring: {len_flat}");

    let half = len_flat as f64 / 2.0;
    assert!(
        (len_det as f64 - half).abs() / half <= 0.02,
        "detune-12 hat length {len_det} vs half of {len_flat}"
    );
}
