//! Compile a materialized core `Project` into an `EngineProject`: a flat,
//! sample-accurate event list plus decoded sample buffers. All decoding and
//! allocation happens here — never inside `Engine::process`.

use std::collections::HashMap;
use std::sync::Arc;

use rdaw_core::{Clip, Instrument, Project, SamplerMode, TrackKind, PPQ};

use crate::{click, kit};

/// One scheduled note-on: start `samples[sample]` at absolute `frame`.
#[derive(Debug, Clone)]
pub struct Event {
    /// Absolute position in ticks (PPQ 960) the event was scheduled at —
    /// swing-warped (see [`swing_warp`]) when its pattern swings; kept
    /// for debugging/tooling.
    pub tick: u64,
    /// Absolute output frame at which the voice starts, computed as
    /// `round(tick * samples_per_tick)` from the absolute (possibly
    /// swing-warped) tick — never from a running float sum, so block
    /// boundaries cannot drift.
    pub frame: u64,
    /// Index into [`EngineProject::samples`].
    pub sample: u32,
    /// Linear voice gain: pad `gain_db` (dB → lin) × note velocity.
    pub gain: f32,
}

/// A loop region converted to output frames: `start` inclusive, `end`
/// exclusive. The playhead reaching `end` jumps back to `start` —
/// exactly, since both ends derive from absolute ticks via
/// `round(tick * samples_per_tick)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopFrames {
    /// First frame of the loop (inclusive).
    pub start: u64,
    /// Wrap point (exclusive): the frame at which the playhead returns
    /// to `start`. Events and metronome beats at or past it never play.
    pub end: u64,
}

/// A project frozen for playback: sorted events + shared sample buffers.
/// Cheap to `Clone` into an `Arc` (events copy, buffers refcount-bump).
#[derive(Debug, Clone)]
pub struct EngineProject {
    /// Project tempo at compile time (BPM).
    pub tempo_bpm: f64,
    /// Output sample rate the event frames were computed for.
    pub sample_rate: u32,
    /// `sample_rate * 60 / (tempo_bpm * PPQ)` — 25.0 at 120 BPM / 48 kHz.
    pub samples_per_tick: f64,
    /// Note-on events sorted by `frame` (stable within equal frames).
    pub events: Vec<Event>,
    /// Mono sample buffers referenced by `Event::sample`. Kit buffers are
    /// `Arc`s into a process-wide `OnceLock`, so cloning is a refcount bump.
    pub samples: Vec<Arc<[f32]>>,
    /// Loop region in output frames. `None` when the project has no loop
    /// or the loop is invalid (`end <= start`) — ignored, never panicked.
    pub loop_region: Option<LoopFrames>,
    /// Whether the metronome clicks on the beats while playing.
    pub metronome_enabled: bool,
    /// Index into `samples` of the normal-beat click buffer.
    pub metronome_click: u32,
    /// Index into `samples` of the accented downbeat click buffer
    /// (beat ticks that are multiples of `BAR_TICKS`).
    pub metronome_accent_click: u32,
}

impl EngineProject {
    /// Absolute tick → output frame, rounded. The basis of sample-accurate
    /// scheduling: positions derive from absolute ticks, so the 960th tick
    /// is always `round(960 * spt)` regardless of block boundaries.
    pub fn tick_to_frame(&self, tick: u64) -> u64 {
        (tick as f64 * self.samples_per_tick).round() as u64
    }

    /// Output frame → absolute tick, rounded (inverse of [`Self::tick_to_frame`]).
    pub fn frame_to_tick(&self, frame: u64) -> u64 {
        (frame as f64 / self.samples_per_tick).round() as u64
    }
}

/// dB → linear amplitude.
fn db_to_lin(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// Warp a pattern-relative start `t` (ticks) by a pattern's swing:
/// inside each 8th-note cell of 480 ticks (measured from the pattern
/// start) the map is piecewise-linear — `[0,240]→[0,240+d]` and
/// `[240,480]→[240+d,480]` with `d = swing × 80` ticks — so every 2nd
/// 16th is delayed while even 16ths and the cell end never move (swing
/// 1.0 = triplet feel: a 16th at 240 lands at 320; 0.5 lands at 280).
/// Monotonic with fixed cell ends, so a warped start stays inside its
/// cell and can never cross the clip or pattern end. Note lengths are
/// unchanged; the document notes are never touched.
fn swing_warp(t: u64, d: f64) -> f64 {
    let tp = (t % 480) as f64;
    let warped = if tp <= 240.0 {
        tp * (240.0 + d) / 240.0
    } else {
        240.0 + d + (tp - 240.0) * (240.0 - d) / 240.0
    };
    (t - t % 480) as f64 + warped
}

/// Compile `project` into an `EngineProject` for `sample_rate`.
///
/// Never panics: anything unresolved is skipped rather than reported —
/// unknown `kit:<name>` or non-`kit:` pad sample refs, notes whose key has
/// no pad, `Slot::active` out of range, missing slot/pattern ids, a slot
/// owned by another track, muted clips, muted tracks, and (when any track
/// is solo) every non-solo track.
///
/// Pattern repeats are unrolled inside each clip: a clip `len` longer than
/// its pattern's `length_ticks` loops the pattern; notes landing at or
/// past the clip end are cut.
///
/// A pattern's `swing` (0–1) is applied at schedule time via
/// [`swing_warp`]: every 2nd 16th within each 8th-note cell is delayed
/// by up to `swing × 80` ticks before ticks→frames conversion (f64
/// ticks, the same rounding every event uses). It is per-pattern and
/// never baked into the document.
pub fn compile(project: &Project, sample_rate: u32) -> EngineProject {
    let samples_per_tick =
        sample_rate as f64 * 60.0 / (project.tempo_bpm.max(1.0) * f64::from(PPQ));
    let mut ep = EngineProject {
        tempo_bpm: project.tempo_bpm,
        sample_rate,
        samples_per_tick,
        events: Vec::new(),
        samples: Vec::new(),
        loop_region: None,
        metronome_enabled: project.metronome.enabled,
        metronome_click: 0,
        metronome_accent_click: 0,
    };
    // Ticks → frames with the same rounding every event uses, so the
    // wrap lands on exactly `round(end * spt)`. A loop with `end <=
    // start` is invalid: ignore it rather than panic.
    ep.loop_region = project
        .loop_region
        .filter(|l| l.end > l.start)
        .map(|l| LoopFrames {
            start: ep.tick_to_frame(l.start),
            end: ep.tick_to_frame(l.end),
        });
    let any_solo = project.tracks.iter().any(|t| t.solo);
    // kit sample name → index in ep.samples, so all pads share one buffer.
    let mut kit_indices: HashMap<&str, u32> = HashMap::new();

    for track in &project.tracks {
        if track.mute || (any_solo && !track.solo) {
            continue;
        }
        // Single-variant enums today; plain `let` keeps this refutable-free
        // and extends to a `match` when more kinds arrive.
        let TrackKind::Instrument { instrument } = &track.kind;
        let Instrument::Sampler { mode } = instrument;
        let SamplerMode::Kit { pads } = mode;

        // MIDI key → (sample index, linear pad gain). Pads referencing
        // unknown kit names or non-kit refs are skipped; first pad wins
        // when two pads share a key.
        let mut pads_by_key: HashMap<u8, (u32, f32)> = HashMap::new();
        for pad in pads {
            let Some(name) = pad.sample.strip_prefix("kit:") else {
                continue;
            };
            let Some(buf) = kit::buffer(name) else {
                continue;
            };
            let index = *kit_indices.entry(name).or_insert_with(|| {
                ep.samples.push(buf);
                (ep.samples.len() - 1) as u32
            });
            pads_by_key
                .entry(pad.key)
                .or_insert((index, db_to_lin(pad.gain_db)));
        }
        if pads_by_key.is_empty() {
            continue;
        }

        for clip in &track.clips {
            let Clip::PatternClip {
                slot,
                start,
                len,
                muted,
                ..
            } = clip;
            if *muted || *len == 0 {
                continue;
            }
            let Some(slot) = project.slots.get(slot) else {
                continue;
            };
            if slot.track != track.id {
                continue;
            }
            let Some(pattern_id) = slot.variants.get(slot.active) else {
                continue;
            };
            let Some(pattern) = project.patterns.get(pattern_id) else {
                continue;
            };
            if pattern.length_ticks == 0 {
                continue;
            }
            // Swing delay in ticks; a hand-built Project may carry a
            // non-finite or out-of-range swing — clamp, never panic.
            let swing_d = if pattern.swing.is_finite() {
                pattern.swing.clamp(0.0, 1.0) * 80.0
            } else {
                0.0
            };
            let clip_end = start.saturating_add(*len);
            // Saturating arithmetic: a hand-built Project may carry values
            // materialize would never emit — skip rather than overflow.
            for rep in 0..len.div_ceil(pattern.length_ticks) {
                let base = start.saturating_add(rep.saturating_mul(pattern.length_ticks));
                if base >= clip_end {
                    break;
                }
                for note in &pattern.notes {
                    if note.start >= pattern.length_ticks {
                        continue;
                    }
                    // Swing only ever delays (warp ≥ t), so a start at or
                    // past the clip end stays cut; checking the warped
                    // tick also covers a warp that lands past the end.
                    let tick_f = base as f64 + swing_warp(note.start, swing_d);
                    if tick_f >= clip_end as f64 {
                        continue;
                    }
                    let Some(&(sample, pad_gain)) = pads_by_key.get(&note.key) else {
                        continue;
                    };
                    ep.events.push(Event {
                        tick: tick_f.round() as u64,
                        frame: (tick_f * ep.samples_per_tick).round() as u64,
                        sample,
                        gain: pad_gain * note.vel as f32,
                    });
                }
            }
        }
    }

    // Metronome clicks live in the same buffer table so they trigger
    // through the voice pool like any one-shot (synthesized once
    // process-wide in `crate::click` — not kit samples).
    ep.metronome_click = ep.samples.len() as u32;
    ep.samples.push(click::buffer(false));
    ep.metronome_accent_click = ep.samples.len() as u32;
    ep.samples.push(click::buffer(true));

    ep.events.sort_by_key(|e| e.frame);
    ep
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rdaw_core::{
        Clip, Instrument, Note, Pad, Pattern, PatternOrigin, Project, SamplerMode, Slot, Track,
        TrackKind, TrackRole, BAR_TICKS, STEP_TICKS,
    };

    use super::*;

    /// One Drums track with a kick pad on key 36, one clip playing the
    /// given pattern for `clip_len` ticks.
    fn project_with(pattern: Pattern, clip_len: u64) -> Project {
        let mut project = Project {
            tempo_bpm: 120.0,
            ..Project::default()
        };
        project.tracks.push(Track {
            id: "t1".to_string(),
            name: "Drums".to_string(),
            color: 0,
            role: TrackRole::Drums,
            kind: TrackKind::Instrument {
                instrument: Instrument::Sampler {
                    mode: SamplerMode::Kit {
                        pads: vec![Pad {
                            id: "pad1".to_string(),
                            key: 36,
                            sample: "kit:kick".to_string(),
                            ..Pad::default()
                        }],
                    },
                },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: clip_len,
                muted: false,
            }],
            mute: false,
            solo: false,
        });
        project.slots.insert(
            "s1".to_string(),
            Slot {
                id: "s1".to_string(),
                track: "t1".to_string(),
                variants: vec![pattern.id.clone()],
                active: 0,
                keeper: None,
            },
        );
        project.patterns.insert(pattern.id.clone(), pattern);
        project
    }

    fn note(id: &str, key: u8, start: u64) -> Note {
        Note {
            id: id.to_string(),
            key,
            start,
            len: STEP_TICKS,
            vel: 1.0,
            detune: 0.0,
        }
    }

    /// `set_pattern_length` is non-destructive: notes with
    /// `start >= length_ticks` stay in the document but must never be
    /// scheduled — including on pattern repetitions inside a longer clip.
    #[test]
    fn notes_at_or_past_pattern_length_do_not_play() {
        let pattern = Pattern {
            id: "p1".to_string(),
            name: "P".to_string(),
            length_ticks: BAR_TICKS, // 16 steps, 3840 ticks
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes: vec![
                note("n0", 36, 0),
                note("n1", 36, 15 * STEP_TICKS),
                note("n2", 36, BAR_TICKS),
                note("n3", 36, BAR_TICKS + STEP_TICKS),
            ],
            origin: PatternOrigin::Manual,
        };
        // Clip is two pattern lengths: even unrolled, the out-of-range
        // notes must not appear (the repetition base is a multiple of
        // length_ticks, so start ≥ length_ticks can never land inside).
        let ep = compile(&project_with(pattern, 2 * BAR_TICKS), 48_000);
        let ticks: Vec<u64> = ep.events.iter().map(|e| e.tick).collect();
        assert_eq!(
            ticks,
            [0, 15 * STEP_TICKS, BAR_TICKS, BAR_TICKS + 15 * STEP_TICKS]
        );
    }

    /// A hand-built (or synced) Project may carry a `swing` outside
    /// 0–1 or non-finite: it is clamped — never a panic — and the warp
    /// stays inside its 8th-note cell.
    #[test]
    fn out_of_range_swing_is_clamped() {
        let pattern = |swing: f64| Pattern {
            id: "p1".to_string(),
            name: "P".to_string(),
            length_ticks: BAR_TICKS,
            swing,
            row_lengths: BTreeMap::new(),
            notes: vec![note("n0", 36, 0), note("n1", 36, STEP_TICKS)],
            origin: PatternOrigin::Manual,
        };
        // Non-finite and negative swing behave as straight.
        for swing in [f64::NAN, f64::INFINITY, -1.0] {
            let ep = compile(&project_with(pattern(swing), BAR_TICKS), 48_000);
            let ticks: Vec<u64> = ep.events.iter().map(|e| e.tick).collect();
            assert_eq!(ticks, [0, STEP_TICKS], "swing {swing}");
        }
        // swing > 1 clamps to 1.0: the 2nd 16th (t' = 240) lands at
        // 240 + 80 = 320 ticks — never past the cell end at 480.
        let ep = compile(&project_with(pattern(2.0), BAR_TICKS), 48_000);
        assert_eq!(ep.events[1].tick, 320);
    }
}
