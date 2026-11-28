//! C-62: the preview voice — `preview_sample` and `audition_note`
//! sounding through `Engine::process`, stopped and playing
//! (docs/milestones.md M2: browser preview, PC keyboard as piano).

use std::sync::Arc;

use rdaw_core::{
    Command, Core, Instrument, Origin, Pad, Project, SamplerMode, TrackKind, DEFAULT_VELOCITY,
};
use rdaw_engine::{audition, audition_instrument, compile, kit_sample, wav_file, Engine, Preview};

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

/// The materialized instrument of a track added with `preset` — the
/// same `Instrument` `Core::audition_target` hands the host.
fn preset_instrument(preset: &str) -> Instrument {
    let mut core = Core::new();
    let ok = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some(preset.to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let tid = ok.value["track_id"].as_str().expect("track_id");
    let project = core.project();
    let track = project
        .tracks
        .iter()
        .find(|t| t.id == tid)
        .expect("track materializes");
    let TrackKind::Instrument { instrument } = &track.kind else {
        panic!("preset {preset} must build an instrument track");
    };
    instrument.clone()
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

    // Buffer × the pad's resolved gain (`audition` folds pad gain_db ×
    // velocity into `p.gain`) on both channels.
    let p = audition(&pad, DEFAULT_VELOCITY, SR, None).expect("audition resolves");
    let gain = p.gain;
    let onset: Vec<f32> = p.buffer[..1024].to_vec();
    engine.preview(p);
    engine.process(&mut buf);
    for (i, s) in onset.iter().enumerate() {
        let want = s * gain;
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
    let p = audition(&pad, 0.5, SR, None).expect("kit pad resolves");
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
    assert!(audition(&bad, 1.0, SR, None).is_none());
    // An imported-audio pad plays the buffer the host decoded for it.
    let buf: std::sync::Arc<[f32]> = vec![0.5; 64].into();
    let p = audition(&bad, 1.0, SR, Some(buf)).expect("audio pad resolves");
    assert_eq!(p.buffer.len(), 64);
    let bad = Pad {
        sample: "kit:triangle".to_string(),
        ..Pad::default()
    };
    assert!(audition(&bad, 1.0, SR, None).is_none());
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
    let held: Vec<Arc<[f32]>> = (0..17)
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
            cuts: true,
        };
        if let Some(old) = engine.preview(p) {
            retired.push(old);
        }
        assert!(
            retired.len() <= 1,
            "at most one slot is replaced per preview"
        );
    }
    // No renders: every voice stays active, so the 17th preview steals
    // and returns the oldest slot's buffer.
    assert_eq!(retired.len(), 1, "the steal returned a buffer");
    assert_eq!(retired[0].as_ref(), held[0].as_ref());
}

/// C-100: `audition_note` on a synth track renders the note through
/// the playback voice — non-silent, pitched by the key.
#[test]
fn audition_synth_track_renders_sound() {
    let inst = preset_instrument("synth_basic");
    let p48 = audition_instrument(&inst, 48, 0.8, SR, None).expect("key 48 renders");
    let p60 = audition_instrument(&inst, 60, 0.8, SR, None).expect("key 60 renders");
    assert!(
        p48.buffer.iter().any(|s| s.abs() > 1e-3),
        "key 48 renders a non-silent note"
    );
    assert!(
        p60.buffer.iter().any(|s| s.abs() > 1e-3),
        "key 60 renders a non-silent note"
    );

    // Pitch: strict sign changes inside the sustained window scale
    // with frequency — an octave up doubles them.
    let crossings = |buf: &[f32]| -> usize {
        let a = SR as usize / 10;
        let b = SR as usize / 5;
        buf[a..b].windows(2).filter(|w| w[0] * w[1] < 0.0).count()
    };
    let (c48, c60) = (crossings(&p48.buffer), crossings(&p60.buffer));
    assert!(c48 > 0 && c60 > 0, "both notes oscillate: {c48}, {c60}");
    let ratio = c60 as f64 / c48 as f64;
    assert!(
        (ratio - 2.0).abs() < 0.3,
        "key 60 is an octave above key 48: crossings {c48} → {c60} (ratio {ratio})"
    );

    // …and the rendered preview sounds through the engine's voice.
    let mut engine = Engine::new(SR);
    let mut buf = vec![0.0f32; 8192 * 2];
    engine.preview(p60);
    engine.process(&mut buf);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "the synth audition produced audio"
    );
}

/// C-100: a melodic sampler audition plays its sample pitched to the
/// key — `rate = 2^((key − root)/12)` — gated ~0.5 s like a scheduled
/// note, through the same buffer resolution playback uses.
#[test]
fn audition_melodic_sampler_track_renders_sound() {
    let inst = Instrument::Sampler {
        mode: SamplerMode::Melodic {
            sample: "kit:kick_808".to_string(),
            root: 35,
        },
    };
    let p = audition_instrument(&inst, 47, 0.8, SR, None).expect("resolves");
    // key − root = +12 → rate 2.0; velocity folds into the gain.
    assert!((p.rate - 2.0).abs() < 1e-6, "rate {}", p.rate);
    assert!((p.gain - 0.8).abs() < 1e-6, "gain {}", p.gain);
    // The gate: 0.5 s + the 64-frame release, walked at rate 2 —
    // capped at the buffer length.
    let held = (0.5 * f64::from(SR) + 64.0) * 2.0;
    let expect = (held.round() as u32).clamp(1, p.buffer.len() as u32);
    assert_eq!(p.end, expect, "the gated end");
    assert!(
        p.buffer[..p.end as usize].iter().any(|s| s.abs() > 1e-3),
        "the auditioned span is not silent"
    );

    // …and it sounds through the engine's preview voice.
    let mut engine = Engine::new(SR);
    let mut buf = vec![0.0f32; 8192 * 2];
    engine.preview(p);
    engine.process(&mut buf);
    assert!(
        buf.iter().any(|s| s.abs() > 1e-3),
        "the melodic audition produced audio"
    );

    // A different key pitches differently; a ref compile can't
    // resolve stays silent — like the scheduled note would.
    let down = audition_instrument(&inst, 35, 0.8, SR, None).expect("root key");
    assert!((down.rate - 1.0).abs() < 1e-6, "root plays unpitched");
    let bad = Instrument::Sampler {
        mode: SamplerMode::Melodic {
            sample: "audio:unloaded".to_string(),
            root: 60,
        },
    };
    assert!(audition_instrument(&bad, 60, 1.0, SR, None).is_none());
}

/// PC-keyboard chord: key auditions layer instead of cutting each
/// other, so three keys pressed together all sound — the mix tracks
/// the three notes rendered alone and summed (within a few percent:
/// the master stage isn't perfectly linear). A choke would leave only
/// the last note after 5 ms, far outside that.
#[test]
fn audition_chord_layers_notes() {
    let inst = preset_instrument("synth_basic");
    let keys = [48u8, 52, 55];
    let render = |ks: &[u8]| {
        let mut engine = Engine::new(SR);
        for &k in ks {
            engine.preview(audition_instrument(&inst, k, 0.8, SR, None).expect("renders"));
        }
        let mut buf = vec![0.0f32; 8192 * 2];
        engine.process(&mut buf);
        buf
    };
    let chord = render(&keys);
    let alone: Vec<Vec<f32>> = keys.iter().map(|k| render(&[*k])).collect();
    let sum: Vec<f32> = (0..chord.len())
        .map(|i| alone.iter().map(|b| b[i]).sum())
        .collect();
    let peak = sum.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    for (i, (c, s)) in chord.iter().zip(&sum).enumerate() {
        assert!(
            (c - s).abs() < 0.05 * peak,
            "frame {i}: chord {c} vs summed notes {s} (peak {peak})"
        );
    }
    assert!(chord.iter().any(|s| s.abs() > 1e-3), "the chord sounds");
}

/// A Mono synth plays one note at a time in playback, so its PC-key
/// auditions cut each other; the same preset in Poly layers chords.
#[test]
fn audition_mono_synth_cuts_poly_layers() {
    let poly = preset_instrument("synth_basic");
    let Instrument::Synth { params } = &poly else {
        panic!("synth_basic is a synth");
    };
    let mut params = params.clone();
    params.insert("mono".to_string(), 1.0);
    let mono = Instrument::Synth { params };
    let cuts = |inst: &Instrument| {
        audition_instrument(inst, 48, 0.8, SR, None)
            .expect("renders")
            .cuts
    };
    assert!(!cuts(&poly), "a poly synth audition layers");
    assert!(cuts(&mono), "a mono synth audition cuts the sounding one");
}
