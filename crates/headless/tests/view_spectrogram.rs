//! `view_spectrogram` — the dispatcher intercepts track/mix sources
//! before core (which has no engine), renders the project offline
//! through the shared `render_mono_range` path and returns the PNG as
//! `{mime, png_base64, x_axis: "bars", ...}`; over MCP the image
//! arrives as image content.

use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use rdaw_headless::mcp::image_tool_result;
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

/// One instrument track, one two-bar clip: kicks (key 36) on every
/// beat — same fixture as the render_and_analyze tests.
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

/// Tiny base64 decode for checking the PNG payload.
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

/// Decode `png_base64` and check it is a real PNG of the reported size.
fn check_png(v: &Value) {
    let png = base64_decode(v["png_base64"].as_str().expect("png_base64"));
    assert!(png.len() >= 33, "PNG too short");
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "bad PNG signature"
    );
    assert_eq!(&png[12..16], b"IHDR", "first chunk is not IHDR");
    assert_eq!(
        u32::from_be_bytes(png[16..20].try_into().unwrap()),
        v["width"].as_u64().unwrap() as u32
    );
    assert_eq!(
        u32::from_be_bytes(png[20..24].try_into().unwrap()),
        v["height"].as_u64().unwrap() as u32
    );
    assert_eq!(v["mime"], json!("image/png"));
    assert!(v["caption"].as_str().unwrap().contains("bars"));
}

#[test]
fn view_spectrogram_mix_render_bars_axis() {
    let mut d = beat_dispatcher();
    // No source → the whole mix, rendered offline.
    let v = d.call("view_spectrogram", json!({})).expect("query").value;
    assert_eq!(v["x_axis"], json!("bars"), "{v:?}");
    assert_eq!(v["source"], json!("mix"));
    check_png(&v);

    // "mix" is the explicit spelling of the same thing.
    let v2 = d
        .call(
            "view_spectrogram",
            json!({"source": "mix", "width": 200, "height": 120}),
        )
        .expect("query")
        .value;
    assert_eq!(v2["x_axis"], json!("bars"));
    assert_eq!(
        (v2["width"].clone(), v2["height"].clone()),
        (json!(200), json!(120))
    );
    check_png(&v2);
}

#[test]
fn view_spectrogram_track_render() {
    let mut d = beat_dispatcher();
    let drums = d.project_for_engine().tracks[0].id.clone();
    let v = d
        .call("view_spectrogram", json!({"source": drums}))
        .expect("query")
        .value;
    assert_eq!(v["x_axis"], json!("bars"), "{v:?}");
    assert_eq!(v["source"], json!(drums));
    check_png(&v);

    // A range selects the rendered span — still a valid PNG.
    let v = d
        .call(
            "view_spectrogram",
            json!({"range": {"start": 0, "end": 3840}}),
        )
        .expect("query")
        .value;
    check_png(&v);

    // sec_range is an audio-id arg and errors pointing at range.
    let e = d
        .call(
            "view_spectrogram",
            json!({"sec_range": {"start_sec": 0.0, "end_sec": 1.0}}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("range"), "{}", e.message);
}

#[test]
fn mcp_view_spectrogram_returns_image_content() {
    let mut d = beat_dispatcher();
    let v = d.call("view_spectrogram", json!({})).expect("query").value;
    let result = image_tool_result("view_spectrogram", &v).expect("image result");

    // Two content blocks: the image itself, then the JSON minus the payload.
    assert_eq!(result.content.len(), 2, "{:?}", result.content);
    let img = result.content[0].as_image().expect("first block is image");
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(img.data, v["png_base64"].as_str().unwrap());
    // The image payload really is the PNG.
    let png = base64_decode(&img.data);
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "image content is not the PNG"
    );

    let text = result.content[1].as_text().expect("second block is text");
    let rest: Value = serde_json::from_str(&text.text).expect("text block is JSON");
    assert!(
        rest.get("png_base64").is_none(),
        "payload stays out of text"
    );
    assert_eq!(rest["x_axis"], json!("bars"));
    assert_eq!(rest["mime"], json!("image/png"));

    // Other tools and results without an image are untouched.
    assert!(image_tool_result("get_context", &v).is_none());
    assert!(image_tool_result("view_spectrogram", &json!({"ok": true})).is_none());
}
