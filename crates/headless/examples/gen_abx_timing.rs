//! Generates loudness-matched (±0.1 LUFS) 2-bar stereo WAV stimuli and an
//! opaque manifest for the local blind 2AFC listening test (`site/listening-test/`).
//!
//! Run from the repo root:
//!   cargo run -p rdaw-headless --example gen_abx_timing -- site/listening-test/stimuli

use std::fs;
use std::path::PathBuf;

use rdaw_analysis::lufs_integrated_stereo;
use rdaw_core::Core;
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

const SR: u32 = 48_000;
const TARGET_LUFS: f64 = -22.0;
const BPM: f64 = 90.0;
const BARS: u64 = 2;

fn call(d: &mut Dispatcher, name: &str, args: Value) -> Value {
    d.call(name, args)
        .unwrap_or_else(|e| panic!("{name} failed: {e:?}"))
        .value
}

fn build_condition(full_groove: bool, snare_shift_ms: f64) -> (Dispatcher, f64) {
    let core = Core::new();
    let project = core.project();
    let drums_id = project.tracks[0].id.clone();
    let snare_pad_id = match &project.tracks[0].kind {
        rdaw_core::TrackKind::Instrument {
            instrument:
                rdaw_core::Instrument::Sampler {
                    mode: rdaw_core::SamplerMode::Kit { pads },
                    ..
                },
        } => pads.iter().find(|p| p.key == 38).map(|p| p.id.clone()),
        _ => None,
    };
    let pat_id = project.patterns.keys().next().unwrap().clone();
    let clip_id = match &project.tracks[0].clips[0] {
        rdaw_core::Clip::PatternClip { id, .. } | rdaw_core::Clip::AudioClip { id, .. } => {
            id.clone()
        }
    };
    let reverb_ret_id = project.returns.first().map(|r| r.id.clone());

    let mut d = Dispatcher::new(core, None, OriginKind::User);
    call(&mut d, "set_tempo", json!({ "bpm": BPM }));
    call(
        &mut d,
        "trim_clip",
        json!({ "clip": clip_id, "len": 3840 * BARS }),
    );

    let ticks_per_ms = BPM * 960.0 / 60_000.0;
    let shift_ticks = (snare_shift_ms * ticks_per_ms).round() as i64;
    let actual_ms = shift_ticks as f64 / ticks_per_ms;

    let mut notes = Vec::new();
    // 8th-note closed hats for Friberg & Sundberg pulse reference (333 ms IOI -> 8.3 ms)
    // plus subtle 16th ghost hats in the full groove.
    for step in 0..16u64 {
        if step % 2 == 0 {
            notes.push(json!({ "key": 42, "start": step * 240, "len": 120, "vel": 0.65 }));
        } else if full_groove {
            notes.push(json!({ "key": 42, "start": step * 240, "len": 120, "vel": 0.35 }));
        }
    }
    if full_groove {
        // Put the snare front-and-center like a real boom-bap mix: boost snare
        // pad +6 dB, keep kick & hats supportive, and tuck the 808 under the drums.
        if let Some(pad_id) = snare_pad_id {
            call(
                &mut d,
                "update_pad",
                json!({ "track": drums_id, "pad": pad_id, "gain_db": 6.0 }),
            );
        }
        for &k in &[0u64, 720, 1920, 2400] {
            notes.push(json!({ "key": 36, "start": k, "len": 240, "vel": 0.45 }));
        }
    }
    for beat_tick in [960i64, 2880i64] {
        let start = (beat_tick + shift_ticks).max(0) as u64;
        notes.push(json!({ "key": 38, "start": start, "len": 240, "vel": 1.0 }));
    }
    call(
        &mut d,
        "add_notes",
        json!({ "pattern": pat_id, "notes": notes }),
    );

    if full_groove {
        // Subtle 808 bass + light reverb send on drums for a realistic boom-bap mix.
        if let Some(ret_id) = reverb_ret_id {
            call(
                &mut d,
                "set_send",
                json!({ "track": drums_id, "return_id": ret_id, "level_db": -14.0 }),
            );
        }
        let bass = call(
            &mut d,
            "add_track",
            json!({ "kind": "instrument", "instrument_preset": "808", "name": "Bass" }),
        );
        let bass_id = bass["track_id"].as_str().unwrap().to_owned();
        let bpat = call(
            &mut d,
            "create_pattern",
            json!({ "track": bass_id, "name": "Bass", "length_ticks": 3840 }),
        );
        let bpat_id = bpat["pattern_id"].as_str().unwrap().to_owned();
        let bslot_id = bpat["slot_id"].as_str().unwrap().to_owned();
        call(
            &mut d,
            "add_notes",
            json!({
                "pattern": bpat_id,
                "notes": [
                    { "key": 36, "start": 0, "len": 960, "vel": 0.72 },
                    { "key": 39, "start": 1920, "len": 960, "vel": 0.68 },
                    { "key": 41, "start": 2880, "len": 720, "vel": 0.66 }
                ]
            }),
        );
        call(
            &mut d,
            "add_pattern_clip",
            json!({ "track": bass_id, "slot": bslot_id, "start": 0, "len": 3840 * BARS }),
        );
        // Balance the sustained 808 under the starter kit so the drums stay loud
        // and crisp on top of the groove instead of being buried under the sub.
        call(
            &mut d,
            "set_track_volume",
            json!({ "track": bass_id, "volume_db": -22.0 }),
        );
    }

    (d, actual_ms)
}

fn render_matched_wav(d: &mut Dispatcher, path: &std::path::Path) -> (f64, Value) {
    let heard = call(d, "hear", json!({}));
    let raw_path = path.with_extension("raw.wav");
    call(
        d,
        "export_mix",
        json!({
            "path": raw_path.to_str().unwrap(),
            "range": { "start": 0, "end": 3840 * BARS },
            "sample_rate": SR,
            "bit_depth": 24,
        }),
    );

    let mut reader = hound::WavReader::open(&raw_path).unwrap();
    let mut stereo: Vec<f32> = reader
        .samples::<i32>()
        .map(|s| s.unwrap() as f32 / 8_388_607.0)
        .collect();
    let _ = fs::remove_file(&raw_path);

    // Match integrated stereo LUFS to TARGET_LUFS (±0.05 LU) so loudness cues
    // cannot bias the blind test.
    let cur_lufs = f64::from(lufs_integrated_stereo(&stereo, SR));
    let gain = 10f64.powf((TARGET_LUFS - cur_lufs) / 20.0) as f32;
    let mut peak = 0.0f32;
    for s in &mut stereo {
        *s *= gain;
        peak = peak.max(s.abs());
    }
    if peak > 0.98 {
        let trim = 0.98 / peak;
        for s in &mut stereo {
            *s *= trim;
        }
    }
    let final_lufs = f64::from(lufs_integrated_stereo(&stereo, SR));
    assert!(
        (final_lufs - TARGET_LUFS).abs() < 0.1,
        "loudness match failed for {}: got {final_lufs:.2} LUFS (target {TARGET_LUFS:.2}, peak={peak:.3})",
        path.display()
    );

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for &s in &stereo {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    (final_lufs, heard)
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("site/listening-test/stimuli"));
    fs::create_dir_all(&out_dir).expect("create stimuli dir");
    let out_dir = fs::canonicalize(&out_dir).expect("canonicalize stimuli dir");

    let specs: &[(&str, &str, bool, &[f64])] = &[
        (
            "hats_snare_90",
            "Condition 1: Hats + Snare (90 BPM, Friberg-Sundberg anchor)",
            false,
            &[4.0, 8.0, 12.0, 18.0, 28.0],
        ),
        (
            "groove_90",
            "Condition 2: Full Boom-Bap Groove (90 BPM, Astra's late-snare test)",
            true,
            &[4.0, 10.0, 18.0, 28.0, 40.0],
        ),
    ];

    let mut conditions_json = Vec::new();
    let mut clip_counter = 1u32;

    for &(cid, title, full_groove, shifts) in specs {
        let (mut d_ref, _) = build_condition(full_groove, 0.0);
        let ref_file = format!("c{clip_counter:02}.wav");
        let ref_hear_file = format!("c{clip_counter:02}.hear.json");
        clip_counter += 1;
        let (ref_lufs, ref_heard) = render_matched_wav(&mut d_ref, &out_dir.join(&ref_file));
        fs::write(
            out_dir.join(&ref_hear_file),
            serde_json::to_string_pretty(&ref_heard).unwrap(),
        )
        .expect("write ref hear.json");
        let ref_snare = ref_heard["timing"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["pad_key"].as_u64() == Some(38))
            .cloned()
            .unwrap();

        let mut levels_json = Vec::new();
        for &nom_ms in shifts {
            let (mut d, actual_ms) = build_condition(full_groove, nom_ms);
            let fname = format!("c{clip_counter:02}.wav");
            let hear_fname = format!("c{clip_counter:02}.hear.json");
            clip_counter += 1;
            let (lufs, heard) = render_matched_wav(&mut d, &out_dir.join(&fname));
            fs::write(
                out_dir.join(&hear_fname),
                serde_json::to_string_pretty(&heard).unwrap(),
            )
            .expect("write level hear.json");
            let snare = heard["timing"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["pad_key"].as_u64() == Some(38))
                .cloned()
                .unwrap();
            levels_json.push(json!({
                "nominal_ms": nom_ms,
                "actual_ms": (actual_ms * 100.0).round() / 100.0,
                "file": format!("stimuli/{fname}"),
                "hear_file": format!("stimuli/{hear_fname}"),
                "lufs": (lufs * 100.0).round() / 100.0,
                "machine": {
                    "mean_offset_ms": snare["mean_offset_ms"],
                    "audibility_ratio": snare["audibility_ratio"],
                    "d_prime": snare["d_prime"],
                    "tier": snare["tier"],
                    "jnd_ms": snare["jnd_ms"],
                }
            }));
        }

        conditions_json.push(json!({
            "id": cid,
            "title": title,
            "bpm": BPM,
            "ref_file": format!("stimuli/{ref_file}"),
            "ref_hear_file": format!("stimuli/{ref_hear_file}"),
            "ref_lufs": (ref_lufs * 100.0).round() / 100.0,
            "ref_machine": {
                "mean_offset_ms": ref_snare["mean_offset_ms"],
                "audibility_ratio": ref_snare["audibility_ratio"],
                "tier": ref_snare["tier"],
            },
            "levels": levels_json,
        }));
    }

    let manifest = json!({
        "version": 1,
        "target_lufs": TARGET_LUFS,
        "sample_rate": SR,
        "conditions": conditions_json,
    });
    fs::write(
        out_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .expect("write manifest.json");
    println!(
        "Wrote {} WAVs + manifest.json to {}",
        clip_counter - 1,
        out_dir.display()
    );
}
