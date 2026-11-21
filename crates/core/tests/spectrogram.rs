//! `view_spectrogram` — a document core answers audio-id and
//! audio-clip sources itself (seconds / bars x axes); track and mix
//! sources need the host's engine and answer `engine_required`.

use rdaw_core::{base64_encode, Command, Core, CoreError, Origin, Query, SecRange, TickRange};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-spec-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cmd(core: &mut Core, c: Command) -> Value {
    core.dispatch(c, Origin::Agent("test-bot".to_string()))
        .expect("command")
        .value
}

/// A mono 48 kHz i16 WAV: `segments` of `(seconds, sine Hz or None for
/// silence)` at `amp` full-scale — same fixture as the analyze tests.
fn write_wav(dir: &Path, name: &str, segments: &[(f64, Option<f64>)], amp: f64) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    let mut t = 0f64;
    for &(secs, freq) in segments {
        for _ in 0..(secs * 48_000.0) as usize {
            let s = freq.map_or(0.0, |f| (2.0 * std::f64::consts::PI * f * t).sin() * amp);
            w.write_sample((s * f64::from(i16::MAX)) as i16).unwrap();
            t += 1.0 / 48_000.0;
        }
    }
    w.finalize().unwrap();
    path
}

fn import(core: &mut Core, path: &Path) -> String {
    cmd(
        core,
        Command::ImportAudio {
            path: path.to_string_lossy().into_owned(),
        },
    )["audio_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn view(core: &Core, source: Option<&str>) -> Result<Value, CoreError> {
    core.query(Query::ViewSpectrogram {
        source: source.map(str::to_string),
        range: None,
        sec_range: None,
        width: None,
        height: None,
    })
}

/// 2 s of −20 dBFS 1 kHz sine. `tag` must be unique per test.
fn core_with_tone(tag: &str) -> (Core, String) {
    let dir = temp_dir(tag);
    let src = write_wav(&dir, "tone", &[(2.0, Some(1000.0))], 0.1);
    let mut core = Core::new();
    let audio = import(&mut core, &src);
    (core, audio)
}

/// Tiny base64 decode for checking the PNG payload (mirrors
/// `base64_encode`'s alphabet).
fn base64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 64, // '='
        }
    };
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for c in s.as_bytes().chunks(4) {
        let real = c.iter().take_while(|&&b| b != b'=').count();
        let n = c.iter().fold(0u32, |n, &b| n << 6 | val(b));
        for i in 0..3 {
            if i + 1 < real {
                out.push(((n >> (16 - 8 * i)) & 0xFF) as u8);
            }
        }
    }
    out
}

/// PNG signature + IHDR width/height read back from the bytes.
fn ihdr_size(png: &[u8]) -> (u32, u32) {
    assert!(png.len() >= 33, "PNG too short to contain signature + IHDR");
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "bad PNG signature"
    );
    assert_eq!(&png[12..16], b"IHDR", "first chunk is not IHDR");
    (
        u32::from_be_bytes(png[16..20].try_into().unwrap()),
        u32::from_be_bytes(png[20..24].try_into().unwrap()),
    )
}

/// Decode the result's `png_base64` and check it is a real PNG of the
/// reported size.
fn check_png(v: &Value) {
    let b64 = v["png_base64"].as_str().expect("png_base64");
    let png = base64_decode(b64);
    let (w, h) = ihdr_size(&png);
    assert_eq!(w, v["width"].as_u64().unwrap() as u32);
    assert_eq!(h, v["height"].as_u64().unwrap() as u32);
    assert_eq!(v["mime"], json!("image/png"));
    assert!(v["y_ticks_hz"].as_array().unwrap().contains(&json!(50.0)));
}

#[test]
fn view_spectrogram_audio_id_returns_png() {
    let (core, audio) = core_with_tone("audio-id");
    let v = core
        .query(Query::ViewSpectrogram {
            source: Some(audio.clone()),
            range: None,
            sec_range: None,
            width: Some(320),
            height: Some(200),
        })
        .unwrap();
    assert_eq!(v["width"], json!(320));
    assert_eq!(v["height"], json!(200));
    assert_eq!(v["x_axis"], json!("seconds"));
    assert_eq!(v["source"], json!(audio));
    assert!(v["caption"].as_str().unwrap().contains("seconds"));
    check_png(&v);
}

#[test]
fn view_spectrogram_audio_clip_returns_bars_axis() {
    let (mut core, audio) = core_with_tone("clip");
    let track = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let clip = cmd(
        &mut core,
        Command::AddAudioClip {
            track,
            audio,
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();

    let v = view(&core, Some(&clip)).unwrap();
    assert_eq!(v["x_axis"], json!("bars"));
    assert_eq!(v["source"], json!(clip));
    check_png(&v);
}

#[test]
fn view_spectrogram_unknown_source_lists_ids() {
    let (mut core, audio) = core_with_tone("unknown");
    let track = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let clip = cmd(
        &mut core,
        Command::AddAudioClip {
            track: track.clone(),
            audio: audio.clone(),
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();

    let e = view(&core, Some("nope")).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains(&audio),
        "audio id missing: {}",
        e.message
    );
    assert!(e.message.contains(&clip), "clip id missing: {}", e.message);
    assert!(
        e.message.contains(&track),
        "track id missing: {}",
        e.message
    );
    assert!(e.message.contains("mix"), "mix hint missing: {}", e.message);
}

#[test]
fn view_spectrogram_track_needs_engine_in_core() {
    let core = Core::new();
    let track = core.project().tracks[0].id.clone();
    for source in [Some(track.as_str()), Some("mix"), None] {
        let e = view(&core, source).unwrap_err();
        assert_eq!(e.code, "engine_required", "source {source:?}");
        assert!(e.message.contains("headless"), "{}", e.message);
    }
}

#[test]
fn view_spectrogram_range_args_teach_the_right_one() {
    let (mut core, audio) = core_with_tone("ranges");
    // A tick `range` on a raw audio id points at `sec_range`.
    let e = core
        .query(Query::ViewSpectrogram {
            source: Some(audio.clone()),
            range: Some(TickRange {
                start: 0,
                end: 3840,
            }),
            sec_range: None,
            width: None,
            height: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("sec_range"), "{}", e.message);

    // And a `sec_range` on a clip points at `range`.
    let track = cmd(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let clip = cmd(
        &mut core,
        Command::AddAudioClip {
            track,
            audio,
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    let e = core
        .query(Query::ViewSpectrogram {
            source: Some(clip),
            range: None,
            sec_range: Some(SecRange {
                start_sec: 0.0,
                end_sec: 1.0,
            }),
            width: None,
            height: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("range"), "{}", e.message);
}

#[test]
fn base64_encode_matches_rfc4648() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"M"), "TQ==");
    assert_eq!(base64_encode(b"Ma"), "TWE=");
    assert_eq!(base64_encode(b"Man"), "TWFu");
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    // Round-trips binary bytes (the encoder's real job).
    let bytes: Vec<u8> = (0u8..=255).collect();
    assert_eq!(base64_decode(&base64_encode(&bytes)), bytes);
}
