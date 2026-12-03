//! MVP experiment (docs/ideas/instrument-from-thin-air.md): render a performance
//! score JSON through the bundled GM font with per-note gestures. Generic on
//! purpose: all musical knowledge lives in the score the agent writes.
//!
//!   cargo run -p rdaw-engine --example perform -- <score.json> <out.wav> [--flat] [--app]
//!
//! `--app` renders through the app path (commands + set_performance) instead.
//! `--body=<model.json>` (with `--app`) swaps the GM instrument for a Resynth body the agent wrote
//! (a `rdaw_core::ResynthModel`, e.g. docs/ideas/thin-air/body_clarinet.json); same score, same gestures.
//!
//! Score: { "bpm", "program", "bend_range" (semitones, default 12), "flat_vel" (default 100),
//!   "notes": [{ "t", "len" (beats), "key", "vel",
//!     "orn": bool       ornament note, dropped by --flat,
//!     "slur": bool      no new attack: the previous melody note's voice bends to this pitch
//!                       (within bend_range), like a fingered slur on a wind or string,
//!     "shift_ms"        timing offset,
//!     "gate"            sounding fraction of len (articulation, default 1),
//!     "bend": [[ms, cents], ...]  piecewise linear from onset, holds the last value,
//!     "vib": { "delay_ms", "ramp_ms", "rate_hz", "depth_cents", "rate_end_hz"? },
//!     "expr": [[ms, 0..1], ...]   CC11 curve from onset }] }
//! --flat keeps only key, t, len, with velocity = flat_vel: the fair "typed into a piano roll" baseline.
//! Each note gets its own MIDI channel (MPE-style), so bends never touch other notes.

use std::io::Cursor;

use rdaw_analysis::lufs_integrated_stereo;
use rdaw_core::NotePerformance;
use rdaw_engine::perform;
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use serde_json::Value;

const SF2: &[u8] = include_bytes!("../../../assets/gm/Jnsgm2.sf2");
const SR: u32 = 48_000;
const BLOCK: usize = 64;
const TAIL_S: f64 = 1.5;
const TARGET_LUFS: f32 = -20.0;

struct Note {
    start: usize,
    off: usize,
    key: i32,
    vel: i32,
    /// Gestures in the app's own format (`rdaw_core::NotePerformance`).
    perf: NotePerformance,
    ch: i32,
    slur: bool,
    orn: bool,
    /// True when `slur` took effect: no note-on, the previous voice bends here.
    tied: bool,
    /// Key of the sounding voice (differs from `key` for slurred notes) and the
    /// cents this note sits above it.
    voice_key: i32,
    base: f64,
    /// False when the next note slurs on: the voice keeps sounding.
    release: bool,
}

/// `--app`: the same score through the app's own path (Core commands ->
/// `set_performance` -> compile -> offline render), proving the in-app player
/// can express it. Slurs are ignored (phase 1 has none).
fn render_app(score: &Value, out_path: &str, flat: bool, body: Option<rdaw_core::ResynthModel>) {
    use rdaw_core::{Command, Core, NewNote, NoteGestures, Origin, BAR_TICKS, PPQ};
    let user = || Origin::User("perform".into());
    let call = |core: &mut Core, c: Command| {
        core.dispatch(c, user())
            .unwrap_or_else(|e| panic!("{e}"))
            .value
    };
    let bpm = score["bpm"].as_f64().expect("bpm");
    let program = score["program"].as_i64().expect("program");
    let mut core = Core::new_empty();
    call(&mut core, Command::SetTempo { bpm });
    let track = call(
        &mut core,
        Command::AddTrack {
            kind: "instrument".into(),
            instrument_preset: Some(format!("gm_{program:03}")),
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let track_id = track.clone();
    let notes: Vec<&Value> = score["notes"].as_array().expect("notes").iter().collect();
    let tick = |b: f64| (b * f64::from(PPQ)).round() as u64;
    let end = notes
        .iter()
        .map(|n| tick(n["t"].as_f64().unwrap() + n["len"].as_f64().unwrap()))
        .max()
        .unwrap_or(1);
    let len = end.div_ceil(BAR_TICKS) * BAR_TICKS;
    let r = call(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: Some(len),
        },
    );
    let pattern = r["pattern_id"].as_str().unwrap().to_string();
    let slot = r["slot_id"].as_str().unwrap().to_string();
    let new_notes = notes
        .iter()
        .map(|n| NewNote {
            key: n["key"].as_u64().unwrap(),
            start: tick(n["t"].as_f64().unwrap()),
            len: tick(n["len"].as_f64().unwrap()).max(1),
            vel: Some(
                if flat {
                    score["flat_vel"].as_f64().unwrap_or(100.0)
                } else {
                    n["vel"].as_f64().unwrap_or(100.0)
                } / 127.0,
            ),
            detune: None,
        })
        .collect();
    let ids = call(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: new_notes,
        },
    );
    let gestures = notes
        .iter()
        .zip(ids["note_ids"].as_array().unwrap())
        .map(|(n, id)| {
            let g: NotePerformance = serde_json::from_value(serde_json::json!({
                "shift_ms": n["shift_ms"].as_f64().unwrap_or(0.0),
                "gate": n["gate"].as_f64(),
                "bend": n["bend"].as_array().cloned().unwrap_or_default(),
                "vibrato": n["vib"].is_object().then(|| n["vib"].clone()),
                "expr": n["expr"].as_array().cloned().unwrap_or_default(),
            }))
            .expect("gestures parse");
            NoteGestures {
                id: id.as_str().unwrap().to_string(),
                gestures: Some(g),
            }
        })
        .collect();
    call(
        &mut core,
        Command::SetPerformance {
            pattern,
            notes: gestures,
            on: Some(!flat),
            phrase: None,
        },
    );
    call(
        &mut core,
        Command::AddPatternClip {
            track: track_id.clone(),
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(len),
        },
    );
    let mut project = core.project();
    if let Some(model) = body {
        let t = project
            .tracks
            .iter_mut()
            .find(|t| t.id == track_id)
            .expect("track");
        t.kind = rdaw_core::TrackKind::Instrument {
            instrument: rdaw_core::Instrument::Resynth { model },
        };
    }
    let ep = rdaw_engine::compile(&project, SR);
    let secs = len as f64 / f64::from(PPQ) * 60.0 / bpm + TAIL_S + 1.0;
    write_wav(
        rdaw_engine::render_offline(&ep, SR, (secs * f64::from(SR)) as usize, 256),
        out_path,
    );
}

fn write_wav(lr: Vec<f32>, out_path: &str) {
    let gain = 10f32.powf((TARGET_LUFS - lufs_integrated_stereo(&lr, SR)) / 20.0);
    let peak = lr.iter().fold(0f32, |m, s| m.max(s.abs())) * gain;
    eprintln!(
        "gain {gain:.3}, peak after {peak:.3}, {:.2} s",
        lr.len() as f64 / 2.0 / f64::from(SR)
    );
    assert!(
        peak < 1.0,
        "would clip at {TARGET_LUFS} LUFS: lower TARGET_LUFS"
    );
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(out_path, spec).unwrap();
    for s in lr {
        w.write_sample((s * gain * 32767.0).round() as i16).unwrap();
    }
    w.finalize().unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flat = args.iter().any(|a| a == "--flat");
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let [score_path, out_path] = pos[..] else {
        panic!("usage: perform <score.json> <out.wav> [--flat] [--app]");
    };
    let score: Value = serde_json::from_str(&std::fs::read_to_string(score_path).unwrap()).unwrap();
    if args.iter().any(|a| a == "--app") {
        let body = args
            .iter()
            .find_map(|a| a.strip_prefix("--body="))
            .map(|p| {
                serde_json::from_str(&std::fs::read_to_string(p).unwrap())
                    .expect("body: a ResynthModel JSON")
            });
        return render_app(&score, out_path, flat, body);
    }
    let bpm = score["bpm"].as_f64().expect("bpm");
    let program = score["program"].as_i64().expect("program") as i32;
    let range = score["bend_range"].as_f64().unwrap_or(12.0);
    let flat_vel = score["flat_vel"].as_i64().unwrap_or(100) as i32;
    let frames_per_beat = 60.0 / bpm * f64::from(SR);
    let ms_to_frames = f64::from(SR) / 1000.0;

    let mut notes: Vec<Note> = score["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .filter(|n| !(flat && n["orn"].as_bool().unwrap_or(false)))
        .map(|n| {
            let t = n["t"].as_f64().expect("t");
            let len = n["len"].as_f64().expect("len");
            let g = |k: &str, d: f64| if flat { d } else { n[k].as_f64().unwrap_or(d) };
            let start = (t * frames_per_beat + g("shift_ms", 0.0) * ms_to_frames).max(0.0);
            let off = start + len * g("gate", 1.0) * frames_per_beat;
            // The score's "vib" is the app's `vibrato`; same [ms, value] curves.
            let perf: NotePerformance = if flat {
                NotePerformance::default()
            } else {
                serde_json::from_value(serde_json::json!({
                    "bend": n["bend"].as_array().cloned().unwrap_or_default(),
                    "vibrato": n["vib"].is_object().then(|| n["vib"].clone()),
                    "expr": n["expr"].as_array().cloned().unwrap_or_default(),
                }))
                .expect("bend/vib/expr in range")
            };
            Note {
                start: start.round() as usize,
                off: off.round() as usize,
                key: n["key"].as_i64().expect("key") as i32,
                vel: if flat {
                    flat_vel
                } else {
                    n["vel"].as_i64().unwrap_or(100) as i32
                },
                perf,
                ch: 0,
                slur: !flat && n["slur"].as_bool().unwrap_or(false),
                orn: n["orn"].as_bool().unwrap_or(false),
                tied: false,
                voice_key: 0,
                base: 0.0,
                release: true,
            }
        })
        .collect();
    notes.sort_by_key(|n| n.start);

    // Least-recently-busy channel per note (skip 9, the drum channel).
    let mut busy = [0usize; 16];
    busy[9] = usize::MAX;
    let tail = (TAIL_S * f64::from(SR)) as usize;
    let mut prev: Option<usize> = None; // last melody (non-slur-target) voice holder
    for i in 0..notes.len() {
        let slur_from = prev.filter(|&p| {
            notes[i].slur && (notes[i].key - notes[p].voice_key).abs() as f64 <= range
        });
        if let Some(p) = slur_from {
            notes[p].release = false;
            notes[p].off = notes[p].off.max(notes[i].start);
            let (ch, vk) = (notes[p].ch, notes[p].voice_key);
            let n = &mut notes[i];
            n.ch = ch;
            n.voice_key = vk;
            n.base = f64::from(n.key - vk) * 100.0;
            n.tied = true;
            busy[ch as usize] = n.off + tail;
        } else {
            let ch = (0..16).min_by_key(|&c| busy[c]).unwrap();
            let n = &mut notes[i];
            busy[ch] = n.off + tail;
            n.ch = ch as i32;
            n.voice_key = n.key;
        }
        // Ornament notes never carry a slur chain.
        if !notes[i].orn {
            prev = Some(i);
        }
    }
    // owner[ch] = index of the note whose gestures drive that channel now.
    let mut owner: [Option<usize>; 16] = [None; 16];

    let sf = SoundFont::new(&mut Cursor::new(SF2)).unwrap();
    let preset = sf
        .get_presets()
        .iter()
        .find(|p| p.get_bank_number() == 0 && p.get_patch_number() == program)
        .map(|p| p.get_name().to_string());
    eprintln!("program {program}: {preset:?}");
    let mut settings = SynthesizerSettings::new(SR as i32);
    settings.block_size = BLOCK;
    settings.enable_reverb_and_chorus = false;
    let mut synth = Synthesizer::new(&std::sync::Arc::new(sf), &settings).unwrap();
    let semis = range.clamp(1.0, 24.0) as i32;
    for ch in 0..16 {
        synth.process_midi_message(ch, 0xC0, program, 0);
        synth.process_midi_message(ch, 0xB0, 0x65, 0);
        synth.process_midi_message(ch, 0xB0, 0x64, 0);
        synth.process_midi_message(ch, 0xB0, 0x06, semis);
        synth.process_midi_message(ch, 0xB0, 0x26, 0);
        synth.process_midi_message(ch, 0xB0, 0x65, 127);
        synth.process_midi_message(ch, 0xB0, 0x64, 127);
    }

    let total = notes.iter().map(|n| n.off).max().unwrap_or(0) + tail;
    let (mut l, mut r) = (vec![0f32; total + BLOCK], vec![0f32; total + BLOCK]);
    let mut last_bend = [-1i32; 16];
    let mut last_expr = [-1i32; 16];
    let (mut next_on, mut offs): (usize, Vec<(usize, i32, i32)>) = (0, vec![]);
    let mut f = 0;
    while f < total {
        let end = f + BLOCK;
        while next_on < notes.len() && notes[next_on].start < end {
            let n = &notes[next_on];
            owner[n.ch as usize] = Some(next_on);
            last_bend[n.ch as usize] = -1;
            last_expr[n.ch as usize] = -1;
            if n.release {
                offs.push((n.off.max(n.start + 1), n.ch, n.voice_key));
            }
            next_on += 1;
        }
        // Controllers first, so a new note starts at its own initial bend/expression.
        for ch in 0..16 {
            let Some(i) = owner[ch] else { continue };
            let n = &notes[i];
            let ms = (f as f64 - n.start as f64) / ms_to_frames;
            let len_ms = (n.off - n.start) as f64 / ms_to_frames;
            let cents = n.base + perform::pitch_cents(&n.perf, ms, len_ms);
            let b = (8192.0 + cents / (range * 100.0) * 8192.0)
                .round()
                .clamp(0.0, 16383.0) as i32;
            if b != last_bend[ch] {
                synth.process_midi_message(ch as i32, 0xE0, b & 0x7F, b >> 7);
                last_bend[ch] = b;
            }
            let e = (perform::expr_level(&n.perf, ms) * 127.0).round() as i32;
            if e != last_expr[ch] {
                synth.process_midi_message(ch as i32, 0xB0, 0x0B, e);
                last_expr[ch] = e;
            }
        }
        for n in &notes[..next_on] {
            if n.start >= f && n.start < end && !n.tied {
                synth.note_on(n.ch, n.key, n.vel.clamp(1, 127));
            }
        }
        offs.retain(|&(off, ch, key)| {
            if off < end {
                synth.note_off(ch, key);
                false
            } else {
                true
            }
        });
        synth.render(&mut l[f..end], &mut r[f..end]);
        f = end;
    }
    l.truncate(total);
    r.truncate(total);

    write_wav(
        l.iter().zip(&r).flat_map(|(a, b)| [*a, *b]).collect(),
        out_path,
    );
}
