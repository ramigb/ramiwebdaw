//! C-62: the preview voice — `preview_sample` and `audition_note`
//! sounding through `Engine::process`, stopped and playing
//! (docs/milestones.md M2: browser preview, PC keyboard as piano).

use std::sync::Arc;

use rdaw_core::{Command, Core, Origin, Pad, Project, DEFAULT_VELOCITY};
use rdaw_engine::{audition, compile, kit_sample, wav_file, Engine, Preview};

const SR: u32 = 48_000;
/// Frames in the 5 ms choke fade at 48 kHz — a replaced preview keeps
/// sounding (fading) for this long after the next one triggers.
const CHOKE_FADE: usize = 240;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A starter-kit track's track id via the real command path.
fn kit_track(core: &mut Core) -> String {
    let ok = core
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
    ok.value["track_id"].as_str().expect("track_id").to_string()
}

#[test]
fn preview_kit_sample_renders_the_sample() {
    let mut engine = Engine::new(SR);
    let mut buf = vec![0.0f32; 4096 * 2];

    // Stopped, no project, no preview → silence.
    engine.process(&mut buf);
    assert!(
        buf.iter().all(|s| *s == 0.0),
        "a stopped engine with no preview must be silent"
    );

    // A kit preview plays the kit buffer verbatim from frame 0: flat
    // envelope, unity gain, centered pan → both channels = the buffer.
    let p = kit_sample("snare", 0.0).expect("kit:snare");
    let onset: Vec<f32> = p.buffer[..2048].to_vec();
    assert!(
        onset.iter().any(|s| s.abs() > 1e-3),
        "the kit snare has real onset energy"
    );
    engine.preview(p);
    engine.process(&mut buf);
    for (i, s) in onset.iter().enumerate() {
        assert_eq!(buf[2 * i], *s, "L at frame {i}");
        assert_eq!(buf[2 * i + 1], *s, "R at frame {i}");
    }

    // A new preview cuts the previous one: past the choke fade only
    // the second sample sounds.
    let p2 = kit_sample("kick", 0.0).expect("kit:kick");
    let kick: Vec<f32> = p2.buffer[..2048].to_vec();
    engine.preview(p2);
    buf.fill(0.0);
    engine.process(&mut buf);
    for (i, s) in kick.iter().enumerate().skip(CHOKE_FADE) {
        assert_eq!(
            buf[2 * i],
            *s,
            "past the cut only the kick sounds (frame {i})"
        );
    }
}

/// `audition_note` on a stopped engine: the resolved pad plays its
/// sample through the preview voice — "PC keyboard as piano".
#[test]
fn audition_note_plays_pad_for_key() {
    // Resolve key 36 the same way the command does.
    let mut core = Core::new();
    let track = kit_track(&mut core);
    let pad = core.audition_pad(&track, 36).expect("key 36 has a pad");
    assert_eq!(pad.sample, "kit:kick");

    let mut engine = Engine::new(SR);
    let mut buf = vec![0.0f32; 4096 * 2];
    engine.process(&mut buf);
    assert!(
        buf.iter().all(|s| *s == 0.0),
        "a stopped engine must be silent before the audition"
    );

    // Pad defaults (gain_db 0, centered, no trims/ADSR) → buffer ×
    // velocity on both channels.
    let p = audition(&pad, DEFAULT_VELOCITY, SR).expect("audition resolves");
    let onset: Vec<f32> = p.buffer[..1024].to_vec();
    engine.preview(p);
    engine.process(&mut buf);
    for (i, s) in onset.iter().enumerate() {
        let want = s * DEFAULT_VELOCITY as f32;
        assert_eq!(buf[2 * i], want, "L at frame {i}");
        assert_eq!(buf[2 * i + 1], want, "R at frame {i}");
    }
}

/// `audition` resolves the pad the way compile does: gain_db ×
/// velocity, equal-power pan, pitch → rate, and `None` for refs a
/// scheduled note would also skip.
#[test]
fn audition_resolves_pad_params() {
    let pad = Pad {
        key: 36,
        sample: "kit:kick".to_string(),
        gain_db: -6.0,
        pitch: 12.0,
        pan: 1.0,
        ..Pad::default()
    };
    let p = audition(&pad, 0.5, SR).expect("kit pad resolves");
    let gain = 10f64.powf(-6.0 / 20.0) as f32 * 0.5;
    assert!((p.gain - gain).abs() < 1e-6, "gain_db × vel: {}", p.gain);
    assert!((p.rate - 2.0).abs() < 1e-6, "+12 semitones: {}", p.rate);
    assert!(p.pan_l < 1e-4, "hard-right pan mutes the left channel");
    assert!((p.pan_r - std::f32::consts::SQRT_2).abs() < 1e-4);

    // Refs compile would skip never produce a preview.
    let bad = Pad {
        sample: "audio:123".to_string(),
        ..Pad::default()
    };
    assert!(audition(&bad, 1.0, SR).is_none());
    let bad = Pad {
        sample: "kit:triangle".to_string(),
        ..Pad::default()
    };
    assert!(audition(&bad, 1.0, SR).is_none());
}

/// A preview mixes over a rolling transport: an empty playing project
/// advances its playhead and the preview still lands in the block.
#[test]
fn preview_mixes_over_the_transport() {
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(compile(&Project::default(), SR)));
    engine.play();

    let p = kit_sample("kick", 0.0).expect("kit:kick");
    let onset: Vec<f32> = p.buffer[..512].to_vec();
    engine.preview(p);
    let mut buf = vec![0.0f32; 1024 * 2];
    engine.process(&mut buf);
    for (i, s) in onset.iter().enumerate() {
        assert_eq!(buf[2 * i], *s, "L at frame {i}");
    }
    assert!(engine.playhead_ticks() > 0, "the transport really rolled");
}

/// A `.wav` file previewed at a different sample rate plays time-
/// correct: `rate` is src_rate/out_rate, so a 24 kHz file takes twice
/// as many output frames.
#[test]
fn wav_preview_plays_file_at_right_rate() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("blip.wav");
    // 100-sample constant block at 24 kHz.
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 24_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for _ in 0..100 {
        writer.write_sample::<i16>(8_000).unwrap();
    }
    writer.finalize().unwrap();

    let p = wav_file(&path, 0.0, SR).expect("decodes");
    assert!((p.rate - 0.5).abs() < 1e-6, "24 kHz on 48 kHz: {}", p.rate);

    let mut engine = Engine::new(SR);
    let mut buf = vec![0.0f32; 400 * 2];
    engine.preview(p);
    engine.process(&mut buf);
    // At rate 0.5 each source sample spans ~2 output frames; the
    // output is a near-constant ~0.244 plateau (8000/32768) for the
    // first ~200 frames — it would already be over at rate 1.
    assert!(
        buf[..398].iter().all(|s| s.abs() > 0.1),
        "a 24 kHz wav sounds for ~200 output frames"
    );
    assert!(
        buf[420..].iter().all(|s| *s == 0.0),
        "100 samples at rate 0.5 end around output frame 200"
    );
}

/// A replaced preview slot hands its old buffer back instead of
/// dropping it inside `process`-time code — the retire path the live
/// renderer feeds.
#[test]
fn preview_returns_replaced_buffer() {
    let mut engine = Engine::new(SR);
    // Four unpinned buffers fill the pool (each cut fades out but
    // stays active long enough to hold a slot); the fifth must steal
    // — and return — a still-referenced buffer.
    let held: Vec<Arc<[f32]>> = (0..5)
        .map(|i| Arc::from(vec![i as f32; 2048].as_slice()))
        .collect();
    let mut retired = Vec::new();
    for buf in &held {
        let p = Preview {
            buffer: Arc::clone(buf),
            gain: 1.0,
            pan_l: 1.0,
            pan_r: 1.0,
            rate: 1.0,
            start: 0,
            end: 2048,
            attack: 0,
            decay: 0,
            sustain: 1.0,
            release: 0,
        };
        if let Some(old) = engine.preview(p) {
            retired.push(old);
        }
        assert!(
            retired.len() <= 1,
            "at most one slot is replaced per preview"
        );
    }
    // No renders: every voice stays active, so the 5th preview steals
    // and returns the oldest slot's buffer.
    assert_eq!(retired.len(), 1, "the steal returned a buffer");
    assert_eq!(retired[0].as_ref(), held[0].as_ref());
}
