//! `split_stems` groundwork (C-232): `validate_split_stems`, the
//! host's `add_stem_tracks` one-commit landing, and the host-served
//! tool surface on a bare core. Stem fixtures are short sine WAVs
//! written with hound — no model needed.

use rdaw_core::{Clip, Command, Core, CoreError, Origin, Query, StemTrack, TrackKind, PPQ};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-stems-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

/// A `frames`-long, 48kHz stereo i16 sine WAV at `dir/<name>.wav`;
/// `freq` distinguishes the bytes so each stem hashes differently.
fn write_wav(dir: &Path, name: &str, frames: u32, freq: f32) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        let s = (f32::sin(i as f32 * freq) * 12_000.0) as i16;
        w.write_sample(s).unwrap();
        w.write_sample(-s).unwrap();
    }
    w.finalize().unwrap();
    path
}

fn dispatch(core: &mut Core, c: Command) -> Result<Value, CoreError> {
    core.dispatch(c, origin()).map(|r| r.value)
}

/// A bare project whose imported `song.wav` sits on one audio track
/// as a clip at `clip_start`. Returns `(core, audio_id)`.
fn core_with_source(dir: &Path, clip_start: u64) -> (Core, String) {
    let mut core = Core::new_empty();
    let audio_id = dispatch(
        &mut core,
        Command::ImportAudio {
            path: write_wav(dir, "song", 48_000, 0.01)
                .to_string_lossy()
                .into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let track_id = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    dispatch(
        &mut core,
        Command::AddAudioClip {
            track: track_id,
            audio: audio_id.clone(),
            start: clip_start,
            len: None,
        },
    )
    .unwrap();
    (core, audio_id)
}

/// Four fake stem WAVs in `dir`, `[(stem, path)]` in model order.
fn write_stems(dir: &Path) -> Vec<(String, PathBuf)> {
    ["drums", "bass", "other", "vocals"]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            (
                s.to_string(),
                write_wav(dir, s, 24_000, 0.02 + i as f32 * 0.01),
            )
        })
        .collect()
}

/// File length in ticks at the project tempo — the same formula
/// `add_audio_clip` uses for its default len.
fn len_ticks(core: &Core, audio_id: &str) -> u64 {
    let f = &core.project().audio[audio_id];
    ((f.frames as f64 / f64::from(f.sample_rate)) * core.project().tempo_bpm * f64::from(PPQ)
        / 60.0)
        .round() as u64
}

#[test]
fn add_stem_tracks_lands_four_tracks_in_one_commit() {
    let dir = temp_dir("land");
    let (mut core, source) = core_with_source(&dir, 3840);
    let stems = write_stems(&dir);
    let before = core.project();

    let landed: Vec<StemTrack> = core
        .add_stem_tracks(&source, &stems, None, &origin())
        .expect("add_stem_tracks");

    assert_eq!(landed.len(), 4);
    let project = core.project();
    assert_eq!(project.tracks.len(), before.tracks.len() + 4);
    assert_eq!(project.audio.len(), before.audio.len() + 4);
    for (i, st) in landed.iter().enumerate() {
        let stem = &stems[i].0;
        assert_eq!(&st.stem, stem);
        // Track named "<source stem> <stem>", audio kind, one clip.
        let track = project
            .tracks
            .iter()
            .find(|t| t.id == st.track_id)
            .expect("stem track exists");
        assert_eq!(track.name, format!("song {stem}"));
        assert!(matches!(track.kind, TrackKind::Audio { .. }));
        assert_eq!(track.clips.len(), 1);
        // The clip starts at the source's first clip start and covers
        // the stem file's full length; its take is the stem audio.
        let Clip::AudioClip {
            id,
            start,
            len,
            takes,
            active,
            ..
        } = &track.clips[0]
        else {
            panic!("stem track clip must be an audio clip");
        };
        assert_eq!(id, &st.clip_id);
        assert_eq!(*start, 3840, "clip starts at the source clip's start");
        assert_eq!(*len, len_ticks(&core, &st.audio_id));
        assert_eq!(takes[*active].audio, st.audio_id);
        // The audio entry is derived from the source with the stem kind.
        let af = &project.audio[&st.audio_id];
        let d = af.derived_from.as_ref().expect("stem has derived_from");
        assert_eq!(d.audio, source);
        assert_eq!(d.kind, format!("stem:{stem}"));
        // … and its blob is content-addressed on this machine.
        assert!(core.audio_path(&st.audio_id).is_some());
    }

    // ONE undo removes all of it and the project is exactly as before.
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_stem_tracks_without_source_clip_lands_at_tick_zero() {
    let dir = temp_dir("tick0");
    let mut core = Core::new_empty();
    let source = dispatch(
        &mut core,
        Command::ImportAudio {
            path: write_wav(&dir, "song", 48_000, 0.01)
                .to_string_lossy()
                .into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let stems = vec![("drums".to_string(), write_wav(&dir, "drums", 24_000, 0.02))];

    let landed = core
        .add_stem_tracks(&source, &stems, None, &origin())
        .expect("add_stem_tracks");
    let project = core.project();
    let track = project
        .tracks
        .iter()
        .find(|t| t.id == landed[0].track_id)
        .unwrap();
    let Clip::AudioClip { start, .. } = &track.clips[0] else {
        panic!("audio clip")
    };
    assert_eq!(*start, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_split_stems_normalizes_and_teaches_fixes() {
    let dir = temp_dir("validate");
    let (core, source) = core_with_source(&dir, 0);

    // None → all four in model order; a subset is sorted to model order.
    let split = core.validate_split_stems(&source, None, None).unwrap();
    assert_eq!(split.stems, vec!["drums", "bass", "other", "vocals"]);
    assert_eq!(split.path, core.audio_path(&source).unwrap());
    assert_eq!((split.file_range, split.at), (None, None));
    let split = core
        .validate_split_stems(&source, Some(&["vocals".into(), "drums".into()]), None)
        .unwrap();
    assert_eq!(split.stems, vec!["drums", "vocals"]);

    // Unknown audio id → lists the valid one.
    let e = core.validate_split_stems("nope", None, None).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&source), "{}", e.message);
    assert!(e.message.contains("project.audio"), "{}", e.message);

    // Bad stem name → lists the valid names.
    let e = core
        .validate_split_stems(&source, Some(&["guitar".into()]), None)
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for s in ["drums", "bass", "other", "vocals"] {
        assert!(e.message.contains(s), "{}", e.message);
    }

    // Duplicates and empty lists error.
    let e = core
        .validate_split_stems(&source, Some(&["drums".into(), "drums".into()]), None)
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("duplicate"), "{}", e.message);
    let e = core
        .validate_split_stems(&source, Some(&[]), None)
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");

    // A doc entry whose blob is gone → audio_not_synced.
    let missing = temp_dir("validate-missing");
    let mut core2 = Core::new_empty();
    let aid = dispatch(
        &mut core2,
        Command::ImportAudio {
            path: write_wav(&missing, "gone", 100, 0.01)
                .to_string_lossy()
                .into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let blob = core2.audio_path(&aid).unwrap();
    std::fs::remove_file(&blob).unwrap();
    let e = core2.validate_split_stems(&aid, None, None).unwrap_err();
    assert_eq!(e.code, "audio_not_synced", "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&missing);
}

#[test]
fn bare_core_answers_engine_required_for_stem_tools() {
    let mut core = Core::new();
    for cmd in [
        Command::SplitStems {
            audio: "a1".to_string(),
            stems: None,
            range: None,
        },
        Command::CancelJob {
            job_id: "j1".to_string(),
        },
    ] {
        let e = core.dispatch(cmd, origin()).unwrap_err();
        assert_eq!(e.code, "engine_required", "{}", e.message);
        assert!(e.message.contains("headless"), "{}", e.message);
    }
    let e = core
        .query(Query::JobStatus {
            job_id: "j1".to_string(),
        })
        .unwrap_err();
    assert_eq!(e.code, "engine_required", "{}", e.message);
}

#[test]
fn add_stem_tracks_bad_input_leaves_doc_untouched() {
    let dir = temp_dir("atomic");
    let (mut core, source) = core_with_source(&dir, 0);
    let before = core.project();

    // A missing file errors and nothing was written.
    let e = core
        .add_stem_tracks(
            &source,
            &[
                ("drums".to_string(), write_wav(&dir, "drums", 24_000, 0.02)),
                ("bass".to_string(), dir.join("nope.wav")),
            ],
            None,
            &origin(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args", "{}", e.message);
    assert_eq!(core.project(), before);

    // A non-audio file errors at probe — still nothing written.
    let fake = dir.join("fake.wav");
    std::fs::write(&fake, b"not audio").unwrap();
    let e = core
        .add_stem_tracks(&source, &[("vocals".to_string(), fake)], None, &origin())
        .unwrap_err();
    assert_eq!(e.code, "unsupported_audio", "{}", e.message);
    assert_eq!(core.project(), before);

    // Unknown source, bad stem name and duplicate stems error too —
    // the doc never moves.
    for stems in [
        vec![("guitar".to_string(), write_wav(&dir, "g", 10, 0.01))],
        vec![
            ("drums".to_string(), write_wav(&dir, "d1", 10, 0.01)),
            ("drums".to_string(), write_wav(&dir, "d2", 10, 0.02)),
        ],
        vec![],
    ] {
        assert!(core
            .add_stem_tracks(&source, &stems, None, &origin())
            .is_err());
        assert_eq!(core.project(), before);
    }
    let e = core
        .add_stem_tracks("nope", &write_stems(&dir), None, &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&source), "{}", e.message);
    assert_eq!(core.project(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A clip id splits only the region it plays; `range` slices that
/// region, and the stems land where that audio plays.
#[test]
fn validate_split_stems_clip_and_range_make_a_partial_split() {
    let dir = temp_dir("partial");
    let (core, source) = core_with_source(&dir, 3840);
    let project = core.project();
    let tps = project.tempo_bpm * f64::from(PPQ) / 60.0;
    let clip_id = project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .find_map(|c| match c {
            Clip::AudioClip { id, .. } => Some(id.clone()),
            _ => None,
        })
        .unwrap();
    let r = rdaw_core::SecRange {
        start_sec: 0.25,
        end_sec: 0.5,
    };

    let s = core.validate_split_stems(&clip_id, None, Some(r)).unwrap();
    assert_eq!(s.audio, source);
    assert_eq!(s.file_range, Some((0.25, 0.5)));
    assert_eq!(s.at, Some(3840 + (0.25 * tps).round() as u64));

    // The whole clip: its played region, landing at its start.
    let s = core.validate_split_stems(&clip_id, None, None).unwrap();
    assert_eq!(s.at, Some(3840));
    assert_eq!(s.file_range.unwrap().0, 0.0);

    // An audio id + range: seconds into the file, placed via the clip.
    let s = core.validate_split_stems(&source, None, Some(r)).unwrap();
    assert_eq!(s.file_range, Some((0.25, 0.5)));
    assert_eq!(s.at, Some(3840 + (0.25 * tps).round() as u64));

    // A range past the 1 s file names the duration.
    let bad = rdaw_core::SecRange {
        start_sec: 5.0,
        end_sec: 6.0,
    };
    let e = core
        .validate_split_stems(&source, None, Some(bad))
        .unwrap_err();
    assert!(e.message.contains("duration"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `transcribe_audio` refuses a source longer than one pattern holds
/// BEFORE the model runs (64 bars = 51.2 s at 300 BPM), naming the
/// max seconds so the caller can pass a `range`; a range that fits
/// passes validation and lands at the clip start + range start.
#[test]
fn validate_transcribe_audio_caps_length_and_places_the_range() {
    let dir = temp_dir("transcribe-cap");
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 300.0 }).unwrap();
    let audio = dispatch(
        &mut core,
        Command::ImportAudio {
            path: write_wav(&dir, "long", 48_000 * 55, 0.01)
                .to_string_lossy()
                .into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("synth_basic".to_string()),
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let e = core
        .validate_transcribe_audio(&track, &audio, None, None, None, None, None)
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("51.2"), "{}", e.message);
    assert!(e.message.contains("range"), "{}", e.message);

    let r = rdaw_core::SecRange {
        start_sec: 10.0,
        end_sec: 20.0,
    };
    let (mono, rate, opts) = core
        .validate_transcribe_audio(
            &track,
            &audio,
            Some(r),
            Some("off"),
            Some(28),
            Some(55),
            None,
        )
        .unwrap();
    assert_eq!(mono.len(), 10 * rate as usize);
    assert_eq!(
        (opts.grid, opts.min_key, opts.max_key, opts.key_snap),
        (0, 28, 55, false)
    );
    // No clip plays the audio: second 10 at 300 BPM (4800 ticks/s).
    assert_eq!(opts.at, 48_000);
    let _ = std::fs::remove_dir_all(&dir);
}
