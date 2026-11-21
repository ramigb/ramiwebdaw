//! `import_audio` accepts MP3, `audio_peaks` returns a waveform, and
//! `save_project` keeps blobs an undo/redo can bring back.
//!
//! `fixtures/tone.mp3` is a self-generated 1 s 440 Hz mono sine at
//! 44.1 kHz / 64 kbps: lamejs audio frames (kept in
//! `fixtures/tone_mp3_body.bin`) behind a Xing/Info+LAME tag frame
//! recording the encoder delay and padding, assembled by
//! `fixtures/make_tone_mp3.py` — run it to regenerate, no encoder is
//! needed. A `text file renamed .mp3` covers the rejection path; WAVs
//! are generated with hound like the rest of the suite.

use rdaw_core::{Command, Core, CoreError, Origin, Query};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-media-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The committed 1 s 440 Hz MP3 fixture.
fn fixture_mp3() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.mp3")
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

fn cmd(core: &mut Core, c: Command) -> Result<Value, CoreError> {
    core.dispatch(c, origin()).map(|r| r.value)
}

fn cmd_err(core: &mut Core, c: Command) -> CoreError {
    core.dispatch(c, origin()).unwrap_err()
}

fn import(core: &mut Core, path: &Path) -> String {
    cmd(
        core,
        Command::ImportAudio {
            path: path.to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn import_mp3_reads_header_and_copies() {
    let src = fixture_mp3();
    let before = std::fs::read(&src).unwrap();

    let mut core = Core::new();
    let audio_id = import(&mut core, &src);

    // Content-addressed blob in the media dir, named by BLAKE3 hex.
    let expected = blake3::hash(&before).to_hex().to_string();
    let blob = core.audio_path(&audio_id).expect("blob exists");
    assert_eq!(blob.file_name().unwrap().to_str().unwrap(), expected);
    assert_eq!(std::fs::read(&blob).unwrap(), before);
    assert_eq!(std::fs::read(&src).unwrap(), before, "source untouched");

    // Header: 44.1 kHz mono, ≈ 1 s. MP3 frame count is decoded, not
    // trusted from headers; encoder delay/padding makes it slightly
    // longer than exactly 44 100.
    let a = &core.project().audio[&audio_id];
    assert_eq!(a.hash, expected);
    assert_eq!(a.name, "tone.mp3");
    assert_eq!(a.sample_rate, 44_100);
    assert_eq!(a.channels, 1);
    assert!(
        (40_000..=53_000).contains(&a.frames),
        "≈1 s of frames at 44.1 kHz, got {}",
        a.frames
    );
}

#[test]
fn import_rejects_non_audio_with_formats_listed() {
    let dir = temp_dir("nonaudio");
    let fake = dir.join("notes.mp3");
    std::fs::write(&fake, b"this is just a text file renamed .mp3\n").unwrap();

    let mut core = Core::new();
    let e = cmd_err(
        &mut core,
        Command::ImportAudio {
            path: fake.to_string_lossy().into_owned(),
        },
    );
    assert_eq!(e.code, "unsupported_audio", "{}", e.message);
    assert!(e.message.contains("WAV"), "names WAV: {}", e.message);
    assert!(e.message.contains("MP3"), "names MP3: {}", e.message);
    assert!(core.project().audio.is_empty());

    // A file with an ID3 header but no decodable frames is rejected
    // the same way — header sniffing is not enough.
    let mut f = std::fs::File::create(dir.join("tagged.mp3")).unwrap();
    f.write_all(b"ID3\x04\x00not really an mp3 but enough")
        .unwrap();
    drop(f);
    let e = cmd_err(
        &mut core,
        Command::ImportAudio {
            path: dir.join("tagged.mp3").to_string_lossy().into_owned(),
        },
    );
    assert_eq!(e.code, "unsupported_audio", "{}", e.message);
    assert!(core.project().audio.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// C-120: MP3 gapless decode — the encoder delay and end padding a
/// Xing/LAME tag records are trimmed, so the decoded buffer starts on
/// the audio's first real frame and `probe` counts exactly the frames
/// `decode` yields.
#[test]
fn mp3_gapless_trims_encoder_delay() {
    let src = fixture_mp3();

    let info = rdaw_core::media::probe(&src).unwrap();
    let (rate, channels, samples) = rdaw_core::media::decode(&src).unwrap();

    assert_eq!(rate, 44_100);
    assert_eq!(channels, 1);
    assert_eq!(
        info.frames as usize,
        samples.len() / channels as usize,
        "probe and decode must count the same trimmed frames"
    );

    // The fixture's sine rises from the first frame; an untrimmed
    // encoder delay would push the onset ~1.1k frames late. The 0.1
    // threshold matches the fixture's ±0.5 amplitude — the rising
    // edge crosses it a few frames in.
    let onset = samples
        .iter()
        .position(|&s| s.abs() > 0.1)
        .expect("fixture has non-silent samples");
    assert!(onset <= 64, "encoder delay not trimmed: onset at {onset}");
}

#[test]
fn audio_peaks_shape_and_range() {
    let mut core = Core::new();
    let audio_id = import(&mut core, &fixture_mp3());

    let v = core
        .query(Query::AudioPeaks {
            audio: audio_id.clone(),
            buckets: 64,
        })
        .unwrap();
    assert_eq!(v["audio"], serde_json::json!(audio_id));
    assert_eq!(v["buckets"], serde_json::json!(64));
    let peaks = v["peaks"].as_array().unwrap();
    assert_eq!(peaks.len(), 64);
    for p in peaks {
        let pair = p.as_array().unwrap();
        let (min, max) = (pair[0].as_f64().unwrap(), pair[1].as_f64().unwrap());
        assert!(min <= max, "min <= max: {p}");
        assert!(
            (-1.0..=1.0).contains(&min) && (-1.0..=1.0).contains(&max),
            "in −1..=1: {p}"
        );
    }
    // The 440 Hz tone peaks around ±0.5 somewhere in the table.
    let top = peaks
        .iter()
        .map(|p| p[1].as_f64().unwrap())
        .fold(0.0f64, f64::max);
    assert!(top > 0.3, "a sine peaks well above 0: {top}");

    // A different bucket count is derived from the same decode.
    let v = core
        .query(Query::AudioPeaks {
            audio: audio_id.clone(),
            buckets: 7,
        })
        .unwrap();
    assert_eq!(v["peaks"].as_array().unwrap().len(), 7);

    // Out-of-range buckets names the valid range.
    for bad in [0u32, 4097] {
        let e = core
            .query(Query::AudioPeaks {
                audio: audio_id.clone(),
                buckets: bad,
            })
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("1"), "{}", e.message);
        assert!(e.message.contains("4096"), "{}", e.message);
    }

    // An unknown audio id lists the valid ones.
    let e = core
        .query(Query::AudioPeaks {
            audio: "ghost".to_string(),
            buckets: 64,
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains(&audio_id),
        "lists valid audio ids: {}",
        e.message
    );
}

#[test]
fn audio_peaks_unsynced_blob_says_so() {
    let dir = temp_dir("unsynced");
    let proj_dir = dir.join("proj");

    let mut core = Core::new();
    let audio_id = import(&mut core, &fixture_mp3());
    let hash = core.project().audio[&audio_id].hash.clone();
    cmd(
        &mut core,
        Command::SaveProject {
            path: Some(proj_dir.to_string_lossy().into_owned()),
        },
    )
    .unwrap();
    // The doc knows the file but its blob is gone — the synced-peer case.
    std::fs::remove_file(proj_dir.join("audio").join(&hash)).unwrap();

    let mut core2 = Core::new_empty();
    cmd(
        &mut core2,
        Command::OpenProject {
            path: proj_dir.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let e = core2
        .query(Query::AudioPeaks {
            audio: audio_id,
            buckets: 64,
        })
        .unwrap_err();
    assert_eq!(e.code, "audio_not_synced", "{}", e.message);
    assert!(e.message.contains("synced"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_keeps_blob_of_undone_import() {
    let dir = temp_dir("undosave");
    let src_dir = dir.join("srcs");
    std::fs::create_dir_all(&src_dir).unwrap();
    let wav = src_dir.join("take.wav");
    {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        for i in 0..4_800u32 {
            w.write_sample((i % 500) as i16).unwrap();
        }
        w.finalize().unwrap();
    }
    let proj_dir = dir.join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();

    let mut core = Core::new();
    let audio_id = import(&mut core, &wav);
    let hash = core.project().audio[&audio_id].hash.clone();

    // Undo removes the doc entry; the blob is no longer referenced.
    cmd(&mut core, Command::Undo {}).unwrap();
    assert!(core.project().audio.is_empty());

    cmd(
        &mut core,
        Command::SaveProject {
            path: Some(proj_dir.to_string_lossy().into_owned()),
        },
    )
    .unwrap();
    // The unreferenced blob travelled with the project anyway.
    let saved = proj_dir.join("audio").join(&hash);
    assert!(saved.is_file(), "undone import's blob is saved: {saved:?}");

    // Redo brings the entry back and it resolves inside <dir>/audio.
    cmd(&mut core, Command::Redo {}).unwrap();
    assert!(core.project().audio.contains_key(&audio_id));
    assert_eq!(core.audio_path(&audio_id).unwrap(), saved);
    let _ = std::fs::remove_dir_all(&dir);
}
