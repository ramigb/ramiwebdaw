//! MVP experiment (docs/ideas/instrument-from-thin-air.md): render a performance
//! score JSON through the bundled GM font with per-note gestures. Generic on
//! purpose: all musical knowledge lives in the score the agent writes.
//!
//!   cargo run -p rdaw-engine --example perform -- <score.json> <out.wav> [--flat]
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
    bend: Vec<(f64, f64)>,
    vib: Option<(f64, f64, f64, f64, f64)>,
    expr: Vec<(f64, f64)>,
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

fn curve(pts: &[(f64, f64)], ms: f64, default: f64) -> f64 {
    match pts {
        [] => default,
        [first, ..] if ms <= first.0 => first.1,
        _ => {
            for w in pts.windows(2) {
                let ((t0, v0), (t1, v1)) = (w[0], w[1]);
                if ms <= t1 {
                    let k = if t1 > t0 { (ms - t0) / (t1 - t0) } else { 1.0 };
                    return v0 + (v1 - v0) * k;
                }
            }
            pts[pts.len() - 1].1
        }
    }
}

fn pairs(v: &Value) -> Vec<(f64, f64)> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// Vibrato in cents at `ms` from onset; phase integrates a linearly gliding rate.
fn vibrato(v: (f64, f64, f64, f64, f64), ms: f64, len_ms: f64) -> f64 {
    let (delay, ramp, rate, depth, rate_end) = v;
    if ms <= delay {
        return 0.0;
    }
    let t = (ms - delay) / 1000.0;
    let span = ((len_ms - delay) / 1000.0).max(1e-3);
    let slope = (rate_end - rate) / span;
    let phase = 2.0 * std::f64::consts::PI * (rate * t + 0.5 * slope * t * t);
    let amp = if ramp > 0.0 {
        ((ms - delay) / ramp).min(1.0)
    } else {
        1.0
    };
    depth * amp * phase.sin()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flat = args.iter().any(|a| a == "--flat");
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let [score_path, out_path] = pos[..] else {
        panic!("usage: perform <score.json> <out.wav> [--flat]");
    };
    let score: Value = serde_json::from_str(&std::fs::read_to_string(score_path).unwrap()).unwrap();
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
            let vib = (!flat && n["vib"].is_object()).then(|| {
                let v = &n["vib"];
                let rate = v["rate_hz"].as_f64().unwrap_or(5.5);
                (
                    v["delay_ms"].as_f64().unwrap_or(0.0),
                    v["ramp_ms"].as_f64().unwrap_or(0.0),
                    rate,
                    v["depth_cents"].as_f64().unwrap_or(0.0),
                    v["rate_end_hz"].as_f64().unwrap_or(rate),
                )
            });
            Note {
                start: start.round() as usize,
                off: off.round() as usize,
                key: n["key"].as_i64().expect("key") as i32,
                vel: if flat {
                    flat_vel
                } else {
                    n["vel"].as_i64().unwrap_or(100) as i32
                },
                bend: if flat { vec![] } else { pairs(&n["bend"]) },
                vib,
                expr: if flat { vec![] } else { pairs(&n["expr"]) },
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
            let cents =
                n.base + curve(&n.bend, ms, 0.0) + n.vib.map_or(0.0, |v| vibrato(v, ms, len_ms));
            let b = (8192.0 + cents / (range * 100.0) * 8192.0)
                .round()
                .clamp(0.0, 16383.0) as i32;
            if b != last_bend[ch] {
                synth.process_midi_message(ch as i32, 0xE0, b & 0x7F, b >> 7);
                last_bend[ch] = b;
            }
            let e = (curve(&n.expr, ms, 1.0).clamp(0.0, 1.0) * 127.0).round() as i32;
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

    let lr: Vec<f32> = l.iter().zip(&r).flat_map(|(a, b)| [*a, *b]).collect();
    let gain = 10f32.powf((TARGET_LUFS - lufs_integrated_stereo(&lr, SR)) / 20.0);
    let peak = lr.iter().fold(0f32, |m, s| m.max(s.abs())) * gain;
    eprintln!(
        "gain {gain:.3}, peak after {peak:.3}, {:.2} s",
        total as f64 / f64::from(SR)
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
