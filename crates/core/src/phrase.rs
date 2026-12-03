//! Phrase gestures (`set_performance`'s `phrase` arg): many notes at
//! once, expanded into ordinary per-note gestures the agent or the
//! performance lane can still edit one by one.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::command::{PhraseGesture, PhraseGestures, PhraseTarget};
use crate::model::{
    NotePerformance, Pattern, Vibrato, PERF_BEND_CENTS_MAX, PERF_CURVE_MAX_POINTS,
    PERF_CURVE_MS_MAX, PERF_GATE_MAX, PERF_GATE_MIN, PERF_SHIFT_MS_MAX,
};

/// Default rest (ticks, an 8th) that starts a new phrase.
pub const PHRASE_GAP_DEFAULT: u64 = 480;

/// Apply `phrase` on top of `perf` (note id → gestures, updated in
/// place). Returns the touched ids per gesture, or an error that says how
/// to fix the call.
pub fn apply(
    pattern: &Pattern,
    perf: &mut BTreeMap<String, NotePerformance>,
    phrase: &PhraseGestures,
    ms_per_tick: f64,
) -> Result<Value, String> {
    if phrase.gestures.is_empty() {
        return Err(
            "phrase.gestures is empty. Example: {\"gestures\":[{\"type\":\"scoop\"},{\"type\":\"fall\"}]}"
                .into(),
        );
    }
    for (i, g) in phrase.gestures.iter().enumerate() {
        check(g).map_err(|e| format!("phrase.gestures[{i}]: {e}"))?;
    }
    if let Some(r) = phrase.range {
        if r.end <= r.start {
            return Err(format!(
                "phrase.range end {} must be > start {}",
                r.end, r.start
            ));
        }
    }
    if let Some(ids) = &phrase.note_ids {
        if let Some(bad) = ids
            .iter()
            .find(|id| !pattern.notes.iter().any(|n| &n.id == *id))
        {
            let valid: Vec<&str> = pattern.notes.iter().map(|n| n.id.as_str()).collect();
            return Err(format!(
                "phrase.note_ids: \"{bad}\" is not a note in this pattern. Valid ids: {}",
                valid.join(", ")
            ));
        }
    }
    let mut notes: Vec<_> = pattern
        .notes
        .iter()
        .filter(|n| {
            phrase
                .note_ids
                .as_ref()
                .is_none_or(|ids| ids.contains(&n.id))
        })
        .filter(|n| {
            phrase
                .range
                .is_none_or(|r| (r.start..r.end).contains(&n.start))
        })
        .collect();
    if notes.is_empty() {
        let starts: Vec<String> = pattern.notes.iter().map(|n| n.start.to_string()).collect();
        return Err(if starts.is_empty() {
            "the pattern has no notes; add some with add_notes first".into()
        } else {
            format!(
                "no notes selected. Notes start at ticks: {} (pattern-relative)",
                starts.join(", ")
            )
        });
    }
    notes.sort_by_key(|n| (n.start, n.key));

    // Phrases: a rest of at least `gap` after everything so far starts one.
    let gap = phrase.gap.unwrap_or(PHRASE_GAP_DEFAULT);
    let mut phrases: Vec<Vec<usize>> = Vec::new();
    let mut end = 0u64;
    for (i, n) in notes.iter().enumerate() {
        if phrases.is_empty() || n.start >= end.saturating_add(gap) {
            phrases.push(Vec::new());
            end = 0;
        }
        if let Some(p) = phrases.last_mut() {
            p.push(i);
        }
        end = end.max(n.start + n.len);
    }
    let pick = |t: PhraseTarget| -> Vec<usize> {
        let mut out = Vec::new();
        for p in &phrases {
            let at = match t {
                PhraseTarget::All => {
                    out.extend(p);
                    continue;
                }
                PhraseTarget::PhraseStarts => notes[p[0]].start,
                PhraseTarget::PhraseEnds => notes[*p.last().unwrap_or(&p[0])].start,
            };
            out.extend(p.iter().filter(|&&i| notes[i].start == at));
        }
        out
    };

    // Gates first, so a fall lands on the new sounding end.
    let mut order: Vec<&PhraseGesture> = phrase.gestures.iter().collect();
    order.sort_by_key(|g| !matches!(g, PhraseGesture::Gate { .. }));
    let mut touched = serde_json::Map::new();
    for g in order {
        let (name, target) = match g {
            PhraseGesture::Scoop { target, .. } => {
                ("scoop", target.unwrap_or(PhraseTarget::PhraseStarts))
            }
            PhraseGesture::Fall { target, .. } => {
                ("fall", target.unwrap_or(PhraseTarget::PhraseEnds))
            }
            PhraseGesture::Shift { target, .. } => ("shift", target.unwrap_or(PhraseTarget::All)),
            PhraseGesture::Vibrato { target, .. } => {
                ("vibrato", target.unwrap_or(PhraseTarget::All))
            }
            PhraseGesture::Gate { target, .. } => ("gate", target.unwrap_or(PhraseTarget::All)),
        };
        let mut ids = Vec::new();
        for i in pick(target) {
            let n = notes[i];
            let p = perf.entry(n.id.clone()).or_default();
            match *g {
                PhraseGesture::Scoop { cents, ms, .. } => {
                    let ms = ms.unwrap_or(90.0);
                    let mut bend = vec![[0.0, cents.unwrap_or(-80.0)], [ms, 0.0]];
                    bend.extend(p.bend.iter().filter(|[t, _]| *t > ms));
                    p.bend = bend;
                }
                PhraseGesture::Fall { cents, ms, .. } => {
                    let len = ((n.len as f64 * ms_per_tick) as f32 * p.gate.unwrap_or(1.0))
                        .min(PERF_CURVE_MS_MAX);
                    let from = (len - ms.unwrap_or(200.0)).max(0.0);
                    p.bend.retain(|[t, _]| *t < from);
                    p.bend.extend([[from, 0.0], [len, cents.unwrap_or(-500.0)]]);
                }
                PhraseGesture::Shift { ms, .. } => p.shift_ms = ms,
                PhraseGesture::Vibrato {
                    rate_hz,
                    depth_cents,
                    delay_ms,
                    ..
                } => {
                    p.vibrato = Some(Vibrato {
                        delay_ms: delay_ms.unwrap_or(150.0),
                        ramp_ms: 0.0,
                        rate_hz: rate_hz.unwrap_or(5.5),
                        depth_cents: depth_cents.unwrap_or(20.0),
                        rate_end_hz: None,
                    })
                }
                PhraseGesture::Gate { value, .. } => p.gate = Some(value),
            }
            if p.bend.len() > PERF_CURVE_MAX_POINTS {
                return Err(format!(
                    "note {} would have {} bend points (max {PERF_CURVE_MAX_POINTS}); clear its bend with set_performance first",
                    n.id,
                    p.bend.len()
                ));
            }
            p.clamp();
            ids.push(n.id.clone());
        }
        touched.insert(name.into(), json!(ids));
    }
    Ok(json!({ "phrases": phrases.len(), "touched": touched }))
}

/// Parameter ranges, as messages naming the valid range.
fn check(g: &PhraseGesture) -> Result<(), String> {
    let ok = |v: Option<f32>, lo: f32, hi: f32| {
        v.is_none_or(|v| v.is_finite() && (lo..=hi).contains(&v))
    };
    let fine = match *g {
        PhraseGesture::Scoop { cents, ms, .. } | PhraseGesture::Fall { cents, ms, .. } => {
            ok(cents, -PERF_BEND_CENTS_MAX, PERF_BEND_CENTS_MAX) && ok(ms, 1.0, PERF_CURVE_MS_MAX)
        }
        PhraseGesture::Shift { ms, .. } => ok(Some(ms), -PERF_SHIFT_MS_MAX, PERF_SHIFT_MS_MAX),
        PhraseGesture::Vibrato {
            rate_hz,
            depth_cents,
            delay_ms,
            ..
        } => {
            ok(rate_hz, 0.5, 12.0)
                && ok(depth_cents, 0.0, 200.0)
                && ok(delay_ms, 0.0, PERF_CURVE_MS_MAX)
        }
        PhraseGesture::Gate { value, .. } => ok(Some(value), PERF_GATE_MIN, PERF_GATE_MAX),
    };
    if fine {
        Ok(())
    } else {
        Err("out of range: scoop/fall cents ±2400, ms 1–12000; shift ms ±2000; vibrato rate_hz 0.5–12, depth_cents 0–200, delay_ms 0–12000; gate 0.05–16".into())
    }
}
