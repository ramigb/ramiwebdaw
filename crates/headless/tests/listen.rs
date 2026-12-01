//! `listen` — offline stereo 16-bit PCM WAV snippet (max 30 s, default 24 kHz)
//! for audio-capable models; over MCP the WAV arrives as `ContentBlock::audio`.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use rdaw_headless::mcp::audio_tool_result;
use serde_json::{json, Value};

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, Origin::User("test-user".to_string()))
        .expect("command")
        .value
}

fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

fn beat_dispatcher() -> Dispatcher {
    let mut core = Core::new_empty();
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern,
            notes: vec![note(36, 0), note(36, 960), note(36, 1920), note(36, 2880)],
        },
    );
    dispatch(
        &mut core,
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(7680),
        },
    );
    Dispatcher::new(core, None, OriginKind::Agent)
}

fn decode_and_check_wav(v: &Value, expected_rate: u32) -> Vec<i16> {
    assert_eq!(v["mime"], json!("audio/wav"));
    assert_eq!(v["sample_rate"], json!(expected_rate));
    assert_eq!(v["channels"], json!(2));
    assert_eq!(v["bits_per_sample"], json!(16));
    let b64 = v["wav_base64"].as_str().expect("wav_base64");
    let raw = STANDARD.decode(b64).expect("valid base64");
    assert_eq!(v["bytes"].as_u64().unwrap() as usize, raw.len());
    assert_eq!(&raw[..4], b"RIFF", "bad RIFF header");
    assert_eq!(&raw[8..12], b"WAVE", "bad WAVE header");

    let mut reader = hound::WavReader::new(std::io::Cursor::new(raw)).expect("valid WAV");
    let spec = reader.spec();
    assert_eq!(spec.channels, 2);
    assert_eq!(spec.sample_rate, expected_rate);
    assert_eq!(spec.bits_per_sample, 16);
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
    reader
        .samples::<i16>()
        .map(|s| s.expect("sample"))
        .collect()
}

#[test]
fn listen_renders_valid_non_silent_stereo_wav_and_is_read_only() {
    let mut d = beat_dispatcher();
    let before = d.call("get_context", json!({})).unwrap().value;

    let res = d.call("listen", json!({})).expect("listen");
    assert!(!res.changed, "listen must be read-only");
    let samples = decode_and_check_wav(&res.value, 24_000);
    let bpm = res.value["tempo_bpm"].as_f64().expect("tempo_bpm");
    // 2 bars (8 beats) at `bpm` @ 24 kHz stereo.
    let expected_frames = (8.0 * 60.0 / bpm * 24_000.0).round() as usize;
    assert_eq!(samples.len(), expected_frames * 2);
    let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(
        peak > 500,
        "rendered kick should be non-silent (peak={peak})"
    );
    assert!(
        res.value["caption"].as_str().unwrap().contains("24000 Hz"),
        "caption should mention sample rate: {}",
        res.value["caption"]
    );

    // Explicitly requesting 16 kHz and a 1-bar range works cleanly.
    let res16 = d
        .call(
            "listen",
            json!({"range": {"start": 0, "end": 3840}, "sample_rate": 16000}),
        )
        .expect("listen 16k");
    let samples16 = decode_and_check_wav(&res16.value, 16_000);
    let expected_frames16 = (4.0 * 60.0 / bpm * 16_000.0).round() as usize;
    assert_eq!(samples16.len(), expected_frames16 * 2);

    let after = d.call("get_context", json!({})).unwrap().value;
    assert_eq!(before, after, "listen must not mutate project state");
}

#[test]
fn listen_validates_duration_cap_and_sample_rate() {
    let mut d = beat_dispatcher();

    // > 30 s range (at 120 BPM, 16 bars = 32 s) must fail fast with a helpful message.
    let err = d
        .call("listen", json!({"range": {"start": 0, "end": 3840 * 16}}))
        .unwrap_err();
    assert_eq!(err.code, "invalid_args");
    assert!(err.message.contains("30 s"), "{}", err.message);

    // Unsupported sample_rate must list valid rates.
    let err = d.call("listen", json!({"sample_rate": 44100})).unwrap_err();
    assert_eq!(err.code, "invalid_args");
    assert!(err.message.contains("24000"), "{}", err.message);
}

#[test]
fn mcp_listen_returns_audio_content_block() {
    let mut d = beat_dispatcher();
    let v = d
        .call("listen", json!({"range": {"start": 0, "end": 3840}}))
        .expect("listen")
        .value;

    let result = audio_tool_result("listen", &v).expect("audio result");
    assert_eq!(result.content.len(), 2, "{:?}", result.content);

    let audio = result.content[0].as_audio().expect("first block is audio");
    assert_eq!(audio.mime_type, "audio/wav");
    assert_eq!(audio.data, v["wav_base64"].as_str().unwrap());
    let decoded = STANDARD.decode(&audio.data).expect("valid base64");
    assert_eq!(&decoded[..4], b"RIFF");

    let text = result.content[1].as_text().expect("second block is text");
    let rest: Value = serde_json::from_str(&text.text).expect("text block is JSON");
    assert!(
        rest.get("wav_base64").is_none(),
        "wav_base64 payload must stay out of text block"
    );
    assert_eq!(rest["mime"], json!("audio/wav"));
    assert_eq!(rest["sample_rate"], json!(24_000));

    // Other tools and results without wav_base64 are untouched.
    assert!(audio_tool_result("get_context", &v).is_none());
    assert!(audio_tool_result("listen", &json!({"ok": true})).is_none());
}
