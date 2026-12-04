//! C-101 M5-1 acceptance test: `set_track_mute` / `set_track_solo` change
//! what the engine renders. Two kit tracks — A plays kicks in bar 1, B
//! plays snares in bar 2 of a 2-bar clip, all built through commands —
//! and each scenario asserts which track's hits reach the mix:
//!
//!   (a) mute A          → only B's onsets
//!   (b) solo B          → only B's onsets
//!   (c) solo A + B      → both
//!   (d) unmute + unsolo → both
//!
//! Bars are 96 000 frames apart (3840 ticks × 25 fpt at 120 BPM / 48 kHz)
//! and the kick tail ends ~4 800 frames before the first snare, so every
//! hit sits in its own clean window.

use rdaw_core::{Command, Core, NewNote, Origin, BAR_TICKS};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: f64 = 25.0;
/// Clip length: two bars.
const CLIP_TICKS: u64 = 2 * BAR_TICKS;
/// Kick on the four beats of bar 1.
const A_HIT_TICKS: [u64; 4] = [0, 960, 1920, 2880];
/// Snare on the four beats of bar 2.
const B_HIT_TICKS: [u64; 4] = [
    BAR_TICKS,
    BAR_TICKS + 960,
    BAR_TICKS + 1920,
    BAR_TICKS + 2880,
];
/// Render length: the whole 2-bar clip in frames.
const FRAMES: usize = (CLIP_TICKS as f64 * SPT) as usize; // 192 000

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// Track A: kicks in bar 1. Track B: snares in bar 2. One 2-bar pattern
/// and one full-length clip each, all through real commands.
/// Returns `(core, track_a, track_b)`.
fn two_track_project() -> (Core, String, String) {
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");

    let mut tracks = Vec::new();
    for (key, starts) in [(36u64, A_HIT_TICKS), (38u64, B_HIT_TICKS)] {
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
                    length_ticks: Some(CLIP_TICKS),
                },
                user(),
            )
            .expect("create_pattern");
        let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
        let slot = r.value["slot_id"].as_str().unwrap().to_string();

        core.dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: starts
                    .iter()
                    .map(|&start| NewNote {
                        key,
                        start,
                        len: 240,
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
                track: track.clone(),
                slot: Some(slot),
                pattern: None,
                start: 0,
                len: None,
            },
            user(),
        )
        .expect("add_pattern_clip");
        tracks.push(track);
    }

    let [a, b] = <[String; 2]>::try_from(tracks).unwrap();
    (core, a, b)
}

/// Offline render through the real engine process path → mono mixdown.
fn render(core: &Core) -> Vec<f32> {
    let ep = compile(&core.project(), SR);
    let stereo = render_offline(&ep, SR, FRAMES, 333);
    stereo.chunks_exact(2).map(|f| f[0]).collect()
}

/// Peak |x| in `[frame - before, frame + after]` (clamped to the buffer).
fn peak_near(x: &[f32], frame: u64, before: u64, after: u64) -> f32 {
    let lo = frame.saturating_sub(before) as usize;
    let hi = ((frame + after) as usize).min(x.len());
    x[lo..hi].iter().fold(0.0f32, |a, b| a.max(b.abs()))
}

/// Assert every tick in `audible` produced a hit (>25% of the render
/// peak within [−600, +4000] frames — generous on purpose: this is
/// "was the hit scheduled", not a timing test) and every tick in
/// `silent` stayed under 3% (a skipped track renders literal zeros;
/// the tolerance covers any stray denormal).
fn assert_hits(x: &[f32], audible: &[u64], silent: &[u64], scenario: &str) {
    let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    for &t in audible {
        let p = peak_near(x, (t as f64 * SPT).round() as u64, 600, 4000);
        assert!(
            p > 0.25 * peak,
            "{scenario}: expected a hit at tick {t}, window peak {p:.4} vs render peak {peak:.4}"
        );
    }
    for &t in silent {
        let p = peak_near(x, (t as f64 * SPT).round() as u64, 600, 4000);
        assert!(
            p < 0.03 * peak,
            "{scenario}: tick {t} must be silent, window peak {p:.4} vs render peak {peak:.4}"
        );
    }
}

fn dispatch(core: &mut Core, cmd: Command) {
    core.dispatch(cmd, user()).expect("command");
}

#[test]
fn mute_and_solo_gate_the_render() {
    let (mut core, a, b) = two_track_project();

    // (a) Mute A → only B's snares render.
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: a.clone(),
            mute: true,
        },
    );
    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 4, "(a) only B's notes scheduled");
    let x = render(&core);
    assert_hits(&x, &B_HIT_TICKS, &A_HIT_TICKS, "(a) mute A");

    // (b) Unmute A, solo B → still only B.
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: a.clone(),
            mute: false,
        },
    );
    dispatch(
        &mut core,
        Command::SetTrackSolo {
            track: b.clone(),
            solo: true,
        },
    );
    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 4, "(b) only soloed B scheduled");
    let x = render(&core);
    assert_hits(&x, &B_HIT_TICKS, &A_HIT_TICKS, "(b) solo B");

    // (c) Solo A as well → both tracks render.
    dispatch(
        &mut core,
        Command::SetTrackSolo {
            track: a.clone(),
            solo: true,
        },
    );
    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 8, "(c) both soloed tracks scheduled");
    let x = render(&core);
    assert_hits(&x, &A_HIT_TICKS, &[], "(c) solo both A");
    assert_hits(&x, &B_HIT_TICKS, &[], "(c) solo both B");

    // (d) Unsolo both (nothing muted) → both render.
    dispatch(
        &mut core,
        Command::SetTrackSolo {
            track: a.clone(),
            solo: false,
        },
    );
    dispatch(
        &mut core,
        Command::SetTrackSolo {
            track: b.clone(),
            solo: false,
        },
    );
    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 8, "(d) everything scheduled");
    let x = render(&core);
    assert_hits(&x, &A_HIT_TICKS, &[], "(d) unmute/unsolo A");
    assert_hits(&x, &B_HIT_TICKS, &[], "(d) unmute/unsolo B");
}

#[test]
fn solo_silences_already_sounding_audio_track_mid_playback() {
    use rdaw_core::{AudioFile, Clip, Take, TrackKind, TrackRole};
    use rdaw_engine::{compile_with_audio, Engine};
    use std::collections::HashMap;
    use std::sync::Arc;

    // Build a project with an audio track (1-second steady 440 Hz tone)
    // and a silent instrument track B. Start playback so the audio clip
    // is actively sounding, then solo track B mid-playback — track A's
    // already-sounding audio voice must go silent immediately, and resume
    // when B is unsoloed.
    let mut core = Core::new_empty();
    let track_b = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some("synth_basic".into()),
                name: Some("Synth B".into()),
                index: None,
            },
            user(),
        )
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut proj = core.project();
    let audio_buf: Arc<[f32]> = (0..SR as usize)
        .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR as f32).sin() * 0.5)
        .collect::<Vec<_>>()
        .into();
    proj.audio.insert(
        "aud1".into(),
        AudioFile {
            id: "aud1".into(),
            name: "tone".into(),
            hash: "h_tone".into(),
            sample_rate: SR,
            channels: 1,
            frames: SR as u64,
            derived_from: None,
            order: 0,
        },
    );
    proj.tracks.insert(
        0,
        rdaw_core::Track {
            id: "aud_tr".into(),
            name: "Audio A".into(),
            kind: TrackKind::Audio {
                arm: false,
                monitor: false,
            },
            clips: vec![Clip::AudioClip {
                id: "ac1".into(),
                takes: vec![Take {
                    audio: "aud1".into(),
                    src_offset_sec: 0.0,
                }],
                active: 0,
                start: 0,
                len: 3840,
                gain_db: 0.0,
                fade_in: 0,
                fade_out: 0,
                fade_curve: "linear".into(),
                muted: false,
            }],
            mute: false,
            solo: false,
            color: 0,
            role: TrackRole::default(),
            strip: rdaw_core::Strip::default(),
            automation: Vec::new(),
        },
    );
    let mut audio_map = HashMap::new();
    audio_map.insert("h_tone".to_string(), audio_buf);

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(compile_with_audio(&proj, SR, &audio_map)));
    engine.play();

    // Render 2 blocks (1024 frames): Audio A must be sounding.
    let mut buf = vec![0.0f32; 512 * 2];
    engine.process(&mut buf);
    engine.process(&mut buf);
    let peak_before = buf.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        peak_before > 0.2,
        "audio track must be sounding before solo: {peak_before}"
    );

    // Solo track B while playback is running: Audio A must go completely silent!
    let mut soloed = proj.clone();
    for t in &mut soloed.tracks {
        if t.id == track_b {
            t.solo = true;
        }
    }
    engine.set_project(Arc::new(compile_with_audio(&soloed, SR, &audio_map)));
    engine.process(&mut buf);
    let peak_soloed = buf.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert_eq!(
        peak_soloed, 0.0,
        "non-soloed audio track must be completely silent when another track is soloed"
    );

    // Unsolo track B while still mid-clip: Audio A must resume immediately!
    engine.set_project(Arc::new(compile_with_audio(&proj, SR, &audio_map)));
    engine.process(&mut buf);
    let peak_after = buf.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        peak_after > 0.2,
        "audio track must resume after unsolo: {peak_after}"
    );
}
