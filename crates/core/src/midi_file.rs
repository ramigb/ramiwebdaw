//! `read_midi_file`: a Standard MIDI File (untrusted bytes) → notes in
//! project ticks, grouped per (file track, channel), ready for
//! `create_pattern` + `add_notes`. Read-only: nothing is imported.

use std::collections::{BTreeMap, VecDeque};

use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use serde_json::{json, Value};

use crate::model::PPQ;

/// Largest file `read_midi_file` reads (real MIDI files are KBs).
pub(crate) const MIDI_FILE_MAX_BYTES: u64 = 8 << 20;
/// Most notes one reply carries; past it the reply says `truncated`.
pub(crate) const MIDI_NOTES_MAX: usize = 20_000;
/// One 4/4 bar and the longest pattern, in project ticks.
const BAR: u64 = PPQ as u64 * 4;
const PATTERN_MAX_TICKS: u64 = 245_760;

#[derive(Default)]
struct Chan {
    program: Option<u8>,
    /// key → note-ons still held (start tick, velocity), oldest first.
    open: BTreeMap<u8, VecDeque<(u64, u8)>>,
    /// (key, start, end, velocity) in file ticks.
    notes: Vec<(u8, u64, u64, u8)>,
}

/// Parses `bytes`; `Err` is the reason, for an `invalid_args` message.
pub(crate) fn read_smf(bytes: &[u8]) -> Result<Value, String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("not a readable MIDI file ({e})"))?;
    let src_ppq = match smf.header.timing {
        Timing::Metrical(t) if t.as_int() > 0 => u64::from(t.as_int()),
        Timing::Metrical(_) => return Err("the MIDI header says 0 ticks per beat".into()),
        Timing::Timecode(..) => {
            return Err(
                "SMPTE (frame-timed) MIDI files are not supported, only beat-timed ones".into(),
            )
        }
    };
    let to_ticks = |t: u64| t.saturating_mul(u64::from(PPQ)) / src_ppq;
    let (mut tempo_bpm, mut time_sig) = (None::<f64>, None::<String>);
    let (mut tracks, mut total, mut truncated, mut end) = (Vec::new(), 0usize, false, 0u64);
    for (ti, track) in smf.tracks.iter().enumerate() {
        let (mut name, mut abs) = (None::<String>, 0u64);
        let mut chans: BTreeMap<u8, Chan> = BTreeMap::new();
        for ev in track {
            abs += u64::from(ev.delta.as_int());
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(n)) if name.is_none() => {
                    let n = String::from_utf8_lossy(n).trim().to_string();
                    if !n.is_empty() {
                        name = Some(n);
                    }
                }
                TrackEventKind::Meta(MetaMessage::Tempo(us))
                    if tempo_bpm.is_none() && us.as_int() > 0 =>
                {
                    tempo_bpm =
                        Some((60_000_000.0 / f64::from(us.as_int()) * 100.0).round() / 100.0);
                }
                TrackEventKind::Meta(MetaMessage::TimeSignature(n, d, ..))
                    if time_sig.is_none() && d < 8 =>
                {
                    time_sig = Some(format!("{n}/{}", 1u32 << d));
                }
                TrackEventKind::Midi { channel, message } => {
                    let c = chans.entry(channel.as_int()).or_default();
                    match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            c.open
                                .entry(key.as_int())
                                .or_default()
                                .push_back((abs, vel.as_int()));
                        }
                        // Note-on with velocity 0 is a note-off.
                        MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                            let k = key.as_int();
                            if let Some((s, v)) = c.open.get_mut(&k).and_then(VecDeque::pop_front) {
                                c.notes.push((k, s, abs, v));
                            }
                        }
                        MidiMessage::ProgramChange { program } if c.program.is_none() => {
                            c.program = Some(program.as_int());
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        end = end.max(abs);
        for (ch, mut c) in chans {
            // Notes still held at the track's end close there.
            for (k, held) in std::mem::take(&mut c.open) {
                c.notes
                    .extend(held.into_iter().map(|(s, v)| (k, s, abs, v)));
            }
            if c.notes.is_empty() {
                continue;
            }
            c.notes.sort_by_key(|n| (n.1, n.0));
            let room = MIDI_NOTES_MAX - total;
            if c.notes.len() > room {
                truncated = true;
                c.notes.truncate(room);
            }
            if c.notes.is_empty() {
                continue;
            }
            total += c.notes.len();
            let notes: Vec<Value> = c
                .notes
                .iter()
                .map(|&(k, s, e, v)| {
                    let start = to_ticks(s);
                    let len = to_ticks(e).saturating_sub(start).max(1);
                    let vel = (f64::from(v) / 127.0 * 100.0).round() / 100.0;
                    json!({ "key": k, "start": start, "len": len, "vel": vel })
                })
                .collect();
            tracks.push(json!({
                "track": ti,
                "name": name,
                "channel": ch + 1,
                "drums": ch == 9,
                "program": c.program,
                "notes": notes,
            }));
        }
    }
    let length_ticks = to_ticks(end);
    let mut v = json!({
        "ppq": PPQ,
        "source_ppq": src_ppq,
        "tempo_bpm": tempo_bpm,
        "time_signature": time_sig,
        "length_ticks": length_ticks,
        // Whole 4/4 bars, ready for create_pattern (patterns hold ≤ 64 bars).
        "pattern_length_ticks": length_ticks.div_ceil(BAR).max(1).saturating_mul(BAR).min(PATTERN_MAX_TICKS),
        "note_count": total,
        "tracks": tracks,
    });
    if truncated {
        v["truncated"] = json!(true);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format-0 file at 480 PPQ: 120 BPM, 4/4, one piano C4 (a beat
    /// long, note-on vel 0 as its off) and one channel-10 kick still
    /// held at the end.
    fn smf() -> Vec<u8> {
        let track: &[u8] = &[
            0x00, 0xFF, 0x03, 0x04, b'L', b'e', b'a', b'd', // track name
            0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20, // 500000 µs/beat
            0x00, 0xFF, 0x58, 0x04, 0x04, 0x02, 0x18, 0x08, // 4/4
            0x00, 0xC0, 0x05, // program 5
            0x00, 0x90, 0x3C, 0x64, // C4 on
            0x00, 0x99, 0x24, 0x7F, // kick on, ch 10
            0x83, 0x60, 0x90, 0x3C, 0x00, // +480: C4 off (vel 0)
            0x00, 0xFF, 0x2F, 0x00, // end of track
        ];
        let mut b = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk".to_vec();
        b.extend_from_slice(&(track.len() as u32).to_be_bytes());
        b.extend_from_slice(track);
        b
    }

    #[test]
    fn reads_notes_in_project_ticks() {
        let v = read_smf(&smf()).unwrap();
        assert_eq!(v["tempo_bpm"], 120.0);
        assert_eq!(v["time_signature"], "4/4");
        assert_eq!(v["length_ticks"], 960);
        assert_eq!(v["pattern_length_ticks"], 3840);
        let t = v["tracks"].as_array().unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0]["name"], "Lead");
        assert_eq!(t[0]["program"], 5);
        assert_eq!(t[0]["drums"], false);
        assert_eq!(
            t[0]["notes"],
            json!([{ "key": 60, "start": 0, "len": 960, "vel": 0.79 }])
        );
        assert_eq!(t[1]["drums"], true);
        assert_eq!(
            t[1]["notes"][0]["len"], 960,
            "held note closes at track end"
        );
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(read_smf(b"RIFF....").is_err());
        // midly is lenient with a cut-off track: any answer, never a panic.
        let _ = read_smf(&smf()[..20]);
    }
}
