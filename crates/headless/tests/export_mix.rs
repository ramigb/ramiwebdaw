//! `export_mix` — the dispatcher intercepts the command before core
//! (which has no engine), renders the span through the same
//! [`render_range`] path `render_and_analyze` uses, quantizes to
//! 16/24-bit PCM and writes a stereo WAV. The done-when for M16: the
//! WAV is bit-identical to an independent `render_offline` run.

use std::path::{Path, PathBuf};

use rdaw_core::Core;
use rdaw_engine::{compile, render_offline};
use rdaw_headless::dispatch::{quantize_pcm, Dispatcher, OriginKind};
use serde_json::{json, Value};

/// The default project (Drums kit + empty 1-bar pattern + clip at
/// tick 0) plus kicks on every beat and a second, melodic instrument
/// track playing one bar — "drums + one instrument", song span
/// 0..3840 ticks.
fn mix_dispatcher() -> Dispatcher {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    let ctx = d.call("get_context", json!({"full": true})).unwrap().value;
    let pattern = ctx["project"]["patterns"]
        .as_object()
        .expect("patterns map")
        .keys()
        .next()
        .expect("seeded pattern")
        .clone();
    let beats: Vec<Value> = [0u64, 960, 1920, 2880]
        .iter()
        .map(|&s| json!({"key": 36, "start": s, "len": 240}))
        .collect();
    d.call("add_notes", json!({"pattern": pattern, "notes": beats}))
        .expect("add kick notes");

    let track = d
        .call("add_track", json!({"kind": "instrument"}))
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = d
        .call("create_pattern", json!({"track": track}))
        .expect("create_pattern")
        .value;
    let melodic: Vec<Value> = [0u64, 1920]
        .iter()
        .map(|&s| json!({"key": 60, "start": s, "len": 480}))
        .collect();
    d.call(
        "add_notes",
        json!({"pattern": r["pattern_id"], "notes": melodic}),
    )
    .expect("add melodic notes");
    d.call(
        "add_pattern_clip",
        json!({"track": track, "slot": r["slot_id"], "start": 0, "len": 3840}),
    )
    .expect("add_pattern_clip");
    d
}

/// What the WAV must equal: an INDEPENDENT render — a fresh
/// `render_offline` over the same compiled project, never the export
/// code path — pushed through the shared [`quantize_pcm`].
fn expected_pcm(d: &Dispatcher, rate: u32, frames: usize, bits: u16) -> Vec<i32> {
    let mut project = d.project_for_engine();
    // The export clears the loop region for a linear pass; match it.
    project.loop_region = None;
    let ep = compile(&project, rate);
    let stereo = render_offline(&ep, rate, frames, 512);
    quantize_pcm(&stereo, bits)
}

/// Read a written WAV back into i32 samples (i16 values widened) for
/// the bit-for-bit compare.
fn wav_samples(path: &Path, bits: u16) -> Vec<i32> {
    let mut r = hound::WavReader::open(path).expect("open exported wav");
    assert_eq!(r.spec().channels, 2, "export is stereo");
    if bits == 16 {
        r.samples::<i16>()
            .map(|s| i32::from(s.expect("sample")))
            .collect()
    } else {
        r.samples::<i32>().map(|s| s.expect("sample")).collect()
    }
}

#[test]
fn export_wav_is_sample_identical_to_offline_render() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();

    for bits in [24u16, 16] {
        let wav = tmp.path().join(format!("mix{bits}.wav"));
        let ok = d
            .call(
                "export_mix",
                json!({
                    "path": wav.to_string_lossy(),
                    "sample_rate": 48000,
                    "bit_depth": bits,
                }),
            )
            .expect("export_mix");
        assert!(!ok.changed, "export must not touch the document");
        let v = ok.value;
        assert_eq!(v["path"], json!(wav.to_string_lossy()));
        assert_eq!(v["sample_rate"], json!(48000));
        assert_eq!(v["bit_depth"], json!(bits));
        assert!(v["peak_db"].is_number(), "non-silent mix: {v}");
        let frames = v["frames"].as_u64().expect("frames") as usize;
        assert_eq!(v["seconds"].as_f64().unwrap(), frames as f64 / 48_000.0);

        let actual = wav_samples(&wav, bits);
        assert_eq!(actual.len(), frames * 2, "exact length, no tail");
        assert_eq!(
            actual,
            expected_pcm(&d, 48_000, frames, bits),
            "{bits}-bit export diverges from the offline render"
        );
    }
}

#[test]
fn export_wav_44k1_matches_offline_render() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();
    let wav = tmp.path().join("mix44.wav");
    let v = d
        .call(
            "export_mix",
            json!({"path": wav.to_string_lossy(), "sample_rate": 44100}),
        )
        .expect("export_mix")
        .value;
    assert_eq!(v["sample_rate"], json!(44100));
    let frames = v["frames"].as_u64().unwrap() as usize;
    let actual = wav_samples(&wav, 24);
    assert_eq!(actual.len(), frames * 2);
    assert_eq!(
        actual,
        expected_pcm(&d, 44_100, frames, 24),
        "44.1 kHz export diverges from the offline render"
    );
}

#[test]
fn export_wav_loop_span_has_exact_length() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();
    d.call("set_loop", json!({"start": 1920, "end": 5760}))
        .expect("set_loop");
    let wav = tmp.path().join("loop.wav");
    let v = d
        .call(
            "export_mix",
            json!({"path": wav.to_string_lossy(), "span": "loop"}),
        )
        .expect("export_mix")
        .value;
    let mut project = d.project_for_engine();
    project.loop_region = None;
    let ep = compile(&project, 48_000);
    let want = ep.tick_to_frame(5760) - ep.tick_to_frame(1920);
    assert_eq!(v["frames"].as_u64().unwrap(), want);
    assert_eq!(wav_samples(&wav, 24).len() as u64, want * 2);

    // `range` overrides `span` — a half-bar slice.
    let wav = tmp.path().join("range.wav");
    let v = d
        .call(
            "export_mix",
            json!({
                "path": wav.to_string_lossy(),
                "span": "loop",
                "range": {"start": 0, "end": 1920},
            }),
        )
        .expect("export_mix with range")
        .value;
    assert_eq!(
        v["frames"].as_u64().unwrap(),
        ep.tick_to_frame(1920) - ep.tick_to_frame(0)
    );

    // No loop region: span "loop" errors and names set_loop.
    let mut fresh = mix_dispatcher();
    let e = fresh
        .call(
            "export_mix",
            json!({"path": tmp.path().join("nope.wav").to_string_lossy(), "span": "loop"}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("set_loop"), "{}", e.message);
}

/// Write a tiny WAV `import_audio` can ingest, return its path.
fn tiny_wav(dir: &Path) -> PathBuf {
    let path = dir.join("source.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..4800 {
        let s = ((i as f32 * 0.05).sin() * 20000.0) as i16;
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
    path
}

#[test]
fn export_rejects_source_audio_path_and_non_wav() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();

    let audio_id = d
        .call(
            "import_audio",
            json!({"path": tiny_wav(tmp.path()).to_string_lossy()}),
        )
        .expect("import_audio")
        .value["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let ctx = d.call("get_context", json!({"full": true})).unwrap().value;
    let hash = ctx["project"]["audio"][audio_id.as_str()]["hash"]
        .as_str()
        .expect("audio hash")
        .to_string();
    let pool = d.media_dir().join(&hash);
    let before = std::fs::read(&pool).expect("pool blob exists");

    // The pool blob itself is never a valid export target.
    let e = d
        .call("export_mix", json!({"path": pool.to_string_lossy()}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&audio_id), "{}", e.message);
    assert_eq!(
        std::fs::read(&pool).unwrap(),
        before,
        "source audio must be unchanged"
    );

    // .mp3 is a real export when the `mp3` feature is built; without
    // it the pointed "no MP3 encoder" error survives. Any other
    // extension gets the generic rejection either way.
    #[cfg(feature = "mp3")]
    {
        let v = d
            .call(
                "export_mix",
                json!({"path": tmp.path().join("x.mp3").to_string_lossy()}),
            )
            .expect("export_mix to .mp3")
            .value;
        assert_eq!(v["format"], json!("mp3"));
    }
    #[cfg(not(feature = "mp3"))]
    {
        let e = d
            .call(
                "export_mix",
                json!({"path": tmp.path().join("x.mp3").to_string_lossy()}),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains(".wav"), "{}", e.message);
    }
    let e = d
        .call(
            "export_mix",
            json!({"path": tmp.path().join("x.txt").to_string_lossy()}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");

    // Invalid enum-ish args list the valid values.
    let e = d.call("export_mix", json!({"bit_depth": 8})).unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("16") && e.message.contains("24"),
        "{}",
        e.message
    );
    let e = d
        .call("export_mix", json!({"sample_rate": 96000}))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("44100") && e.message.contains("48000"),
        "{}",
        e.message
    );
    let e = d
        .call(
            "export_mix",
            json!({"path": tmp.path().join("x.wav").to_string_lossy(), "span": "bar"}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("song") && e.message.contains("loop"),
        "{}",
        e.message
    );
}

#[test]
fn export_relative_path_needs_saved_project() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();

    // Unsaved project: a relative path (and no path) is an error
    // naming the fix.
    for args in [json!({"path": "out.wav"}), json!({})] {
        let e = d.call("export_mix", args).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains("absolute") && e.message.contains("save_project"),
            "{}",
            e.message
        );
    }

    // Saved: relative lands in <project_dir>/exports/, omitted uses
    // the project name's slug.
    let proj = tmp.path().join("song");
    d.call("save_project", json!({"path": proj.to_string_lossy()}))
        .expect("save_project");
    let v = d
        .call("export_mix", json!({"path": "out.wav"}))
        .expect("export_mix relative")
        .value;
    let landed = proj.join("exports").join("out.wav");
    assert_eq!(v["path"].as_str().unwrap(), landed.to_string_lossy());
    assert!(landed.is_file(), "export landed in exports/: {v}");
    d.call("export_mix", json!({}))
        .expect("export_mix default path");
    assert!(
        proj.join("exports").join("untitled.wav").is_file(),
        "default name is the project-name slug"
    );
}

#[test]
fn export_records_taste_signal_once() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();
    let ctx = d.call("get_context", json!({"full": true})).unwrap().value;
    let ids: Vec<String> = ctx["project"]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    d.call("set_track_role", json!({"track": ids[0], "role": "drums"}))
        .unwrap();
    d.call("set_track_role", json!({"track": ids[1], "role": "bass"}))
        .unwrap();

    d.call(
        "export_mix",
        json!({"path": tmp.path().join("m.wav").to_string_lossy()}),
    )
    .expect("export_mix");

    let t = d.call("get_taste", json!({})).unwrap().value;
    let offsets = &t["active"]["stats"]["mix_offsets_db"];
    assert_eq!(offsets["drums"]["n"], json!(1), "one export = one record");
    assert_eq!(offsets["bass"]["n"], json!(1), "one export = one record");
}

/// Decode an MP3 to interleaved f32 with symphonia's gapless mode —
/// the same trim a real player applies to the Xing/Info tag's
/// delay/padding. Returns `(sample_rate, frames_per_channel,
/// samples)`.
#[cfg(feature = "mp3")]
fn mp3_decode(path: &Path) -> (u32, usize, Vec<f32>) {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = std::fs::File::open(path).expect("open exported mp3");
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .expect("probe exported mp3");
    let mut format = probed.format;
    let track_id;
    let mut decoder = {
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .expect("audio track");
        track_id = track.id;
        symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .expect("mp3 decoder")
    };
    let mut rate = 0;
    let mut samples = Vec::new();
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        let mut buf = SampleBuffer::<f32>::new(decoded.frames() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buf.samples());
    }
    (rate, samples.len() / 2, samples)
}

#[cfg(feature = "mp3")]
fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// M16-2 done-when: a whole-song `.mp3` export decodes to within one
/// MP3 frame (1152 samples/channel) of the offline render it encodes,
/// at both 48 kHz/320 kbps and 44.1 kHz/128 kbps. The Xing/Info tag
/// is what makes this exact — symphonia trims LAME's encoder delay
/// and end padding only because the tag was written.
#[cfg(feature = "mp3")]
#[test]
fn export_mp3_duration_within_one_frame() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();

    for (rate, kbps) in [(48_000u32, 320u16), (44_100, 128)] {
        let mp3 = tmp.path().join(format!("mix-{rate}-{kbps}.mp3"));
        let v = d
            .call(
                "export_mix",
                json!({
                    "path": mp3.to_string_lossy(),
                    "sample_rate": rate,
                    "bitrate_kbps": kbps,
                }),
            )
            .expect("export_mix mp3")
            .value;
        assert_eq!(v["format"], json!("mp3"));
        assert_eq!(v["sample_rate"], json!(rate));
        assert_eq!(v["bitrate_kbps"], json!(kbps));
        assert!(v["bit_depth"].is_null(), "no WAV field on MP3: {v}");
        assert!(v["peak_db"].is_number(), "non-silent mix: {v}");
        let rendered = v["frames"].as_u64().expect("frames") as usize;
        assert_eq!(
            v["seconds"].as_f64().unwrap(),
            rendered as f64 / f64::from(rate)
        );

        // The same render, independently — the MP3 decodes to within
        // one MP3 frame of it and carries its energy.
        let mut project = d.project_for_engine();
        project.loop_region = None;
        let ep = compile(&project, rate);
        let stereo = render_offline(&ep, rate, rendered, 512);
        let render_rms = rms(&stereo);
        assert!(render_rms > 0.01, "the mix must not be silent");

        let (decoded_rate, decoded_frames, decoded) = mp3_decode(&mp3);
        assert_eq!(decoded_rate, rate, "MP3 keeps the export rate");
        let diff = (decoded_frames as i64 - rendered as i64).abs();
        assert!(
            diff <= 1152,
            "decoded {decoded_frames} frames vs rendered {rendered} ({diff} off)"
        );
        let decoded_rms = rms(&decoded);
        assert!(
            decoded_rms > render_rms * 0.5,
            "decoded RMS {decoded_rms} vs render RMS {render_rms}"
        );
    }
}

/// MP3 arg hygiene: a bad bitrate lists the valid set, and the
/// format-pinned args error when they land on the wrong extension —
/// each without writing a file.
#[cfg(feature = "mp3")]
#[test]
fn export_mp3_rejects_bad_args() {
    let mut d = mix_dispatcher();
    let tmp = tempfile::tempdir().unwrap();

    let bad_rate = tmp.path().join("b.mp3");
    let e = d
        .call(
            "export_mix",
            json!({"path": bad_rate.to_string_lossy(), "bitrate_kbps": 100}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for valid in ["128", "160", "192", "224", "256", "320"] {
        assert!(e.message.contains(valid), "{}: {e}", e.message);
    }
    assert!(!bad_rate.exists(), "no file written on bad args");

    let wrong_arg = tmp.path().join("b.wav");
    let e = d
        .call(
            "export_mix",
            json!({"path": wrong_arg.to_string_lossy(), "bitrate_kbps": 320}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(".mp3"), "{}", e.message);
    assert!(!wrong_arg.exists(), "no file written on bad args");

    let wrong_arg = tmp.path().join("b2.mp3");
    let e = d
        .call(
            "export_mix",
            json!({"path": wrong_arg.to_string_lossy(), "bit_depth": 24}),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(".wav"), "{}", e.message);
    assert!(!wrong_arg.exists(), "no file written on bad args");
}
