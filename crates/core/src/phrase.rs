//! Phrase gestures (`set_performance`'s `phrase` arg): many notes at
//! once, expanded into ordinary per-note gestures the agent or the
//! performance lane can still edit one by one.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::command::{PhraseGesture, PhraseGestures, PhraseStyle, PhraseTarget};
use crate::model::{
    Note, NotePerformance, Pattern, Vibrato, PERF_BEND_CENTS_MAX, PERF_CURVE_MAX_POINTS,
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
    let gestures: Vec<PhraseGesture> = phrase
        .style
        .map(style)
        .unwrap_or_default()
        .into_iter()
        .chain(phrase.gestures.iter().cloned())
        .collect();
    if gestures.is_empty() {
        return Err(
            "phrase needs gestures and/or a style. Example: {\"gestures\":[{\"type\":\"scoop\"},{\"type\":\"fall\"}]} or {\"style\":\"balkan_clarinet\"} (styles: singer, balkan_clarinet, jazz_horn, strings, guitar)"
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
    let mut order: Vec<&PhraseGesture> = gestures.iter().collect();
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
            PhraseGesture::Slur { target, .. } => ("slur", target.unwrap_or(PhraseTarget::All)),
        };
        let mut ids = Vec::new();
        for i in pick(target) {
            let n = notes[i];
            // A slur needs a note before it in the phrase.
            if matches!(g, PhraseGesture::Slur { .. })
                && phrases.iter().any(|p| notes[p[0]].start == n.start)
            {
                continue;
            }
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
                PhraseGesture::Slur { on, .. } => p.slur = on.unwrap_or(true),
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

/// A style's preset gestures (default targets, so scoops land on phrase
/// starts and falls on phrase ends).
fn style(s: PhraseStyle) -> Vec<PhraseGesture> {
    use PhraseGesture::*;
    let scoop = |cents, ms| Scoop {
        cents: Some(cents),
        ms: Some(ms),
        target: None,
    };
    let fall = |cents, ms| Fall {
        cents: Some(cents),
        ms: Some(ms),
        target: None,
    };
    let vib = |rate, depth, delay| Vibrato {
        rate_hz: Some(rate),
        depth_cents: Some(depth),
        delay_ms: Some(delay),
        target: None,
    };
    let slur = Slur {
        on: None,
        target: None,
    };
    match s {
        PhraseStyle::Singer => vec![
            scoop(-80.0, 100.0),
            vib(5.5, 25.0, 250.0),
            fall(-300.0, 250.0),
        ],
        PhraseStyle::BalkanClarinet => {
            vec![
                slur,
                scoop(-150.0, 60.0),
                vib(6.5, 30.0, 120.0),
                fall(-200.0, 120.0),
            ]
        }
        PhraseStyle::JazzHorn => vec![
            Shift {
                ms: 25.0,
                target: None,
            },
            scoop(-100.0, 80.0),
            vib(5.0, 20.0, 400.0),
            fall(-700.0, 250.0),
        ],
        PhraseStyle::Strings => vec![slur, vib(5.5, 15.0, 200.0)],
        PhraseStyle::Guitar => vec![
            Gate {
                value: 1.3,
                target: None,
            },
            scoop(-100.0, 120.0),
            vib(5.0, 15.0, 300.0),
            fall(-1200.0, 150.0),
        ],
    }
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
        PhraseGesture::Slur { .. } => true,
    };
    if fine {
        Ok(())
    } else {
        Err("out of range: scoop/fall cents ±2400, ms 1–12000; shift ms ±2000; vibrato rate_hz 0.5–12, depth_cents 0–200, delay_ms 0–12000; gate 0.05–16".into())
    }
}

/// Longest rest (ticks, a 16th) a slur still bridges.
pub const SLUR_GAP_MAX: u64 = 240;
/// The pitch step into a slurred note takes this long (no click).
const SLUR_RAMP_MS: f32 = 30.0;

/// How a note sounds once slurs are joined (performance on).
#[derive(Debug, Clone, PartialEq)]
pub enum Slurred {
    /// Played inside an earlier note's sound: no event of its own.
    Absorbed,
    /// Starts a slurred line: sounds for `len` ticks with `perf`, whose
    /// bend steps to each absorbed note's pitch.
    Head { len: u64, perf: NotePerformance },
}

/// Joins slurred notes into the note before them, so every engine that
/// follows `bend` plays one attack per legato line. Notes not in the map
/// play as usual. A slur that cannot join (chord, rest over a 16th, past
/// the curve limits) plays with its own attack.
/// shortcut: offsets use the written grid (no swing, followers' shift and
/// vibrato ignored); upgrade if slurred swing lines sound off.
pub fn slurs(pattern: &Pattern, ms_per_tick: f64) -> BTreeMap<String, Slurred> {
    let mut out = BTreeMap::new();
    let perf = &pattern.performance;
    if !perf.on || !perf.notes.values().any(|p| p.slur) {
        return out;
    }
    let mut notes: Vec<&Note> = pattern
        .notes
        .iter()
        .filter(|n| n.start < pattern.length_ticks)
        .collect();
    notes.sort_by_key(|n| (n.start, n.key));
    let alone = |i: usize| {
        (i == 0 || notes[i - 1].start != notes[i].start)
            && notes.get(i + 1).is_none_or(|m| m.start != notes[i].start)
    };
    // (head index, merged gestures, sounding end tick, joined any)
    let mut line: Option<(usize, NotePerformance, u64, bool)> = None;
    let finish = |line: Option<(usize, NotePerformance, u64, bool)>,
                  out: &mut BTreeMap<String, Slurred>| {
        if let Some((h, perf, end, true)) = line {
            let len = end.saturating_sub(notes[h].start).max(1);
            out.insert(notes[h].id.clone(), Slurred::Head { len, perf });
        }
    };
    for (i, n) in notes.iter().enumerate() {
        let own = perf.notes.get(&n.id);
        let end = |p: Option<&NotePerformance>| {
            n.start + (n.len as f64 * f64::from(p.and_then(|p| p.gate).unwrap_or(1.0))) as u64
        };
        let joined = match (&mut line, own) {
            (Some((h, merged, prev_end, _)), Some(p)) if p.slur && alone(i) && i > 0 => {
                let prev = notes[i - 1];
                let gap_ok = n.start <= (prev.start + prev.len).saturating_add(SLUR_GAP_MAX);
                let head = notes[*h];
                gap_ok
                    && join(merged, head, n, p, ms_per_tick).is_some_and(|m| {
                        *merged = m;
                        *prev_end = end(own);
                        true
                    })
            }
            _ => false,
        };
        if joined {
            if let Some(l) = &mut line {
                l.3 = true;
            }
            out.insert(n.id.clone(), Slurred::Absorbed);
        } else {
            finish(line.take(), &mut out);
            if alone(i) {
                let mut p = own.cloned().unwrap_or_default();
                let e = end(own);
                p.gate = None;
                line = Some((i, p, e, false));
            }
        }
    }
    finish(line, &mut out);
    out
}

/// `merged` (the line so far, timed from `head`) with `n` joined, or
/// `None` when it would leave the gesture limits.
fn join(
    merged: &NotePerformance,
    head: &Note,
    n: &Note,
    p: &NotePerformance,
    ms_per_tick: f64,
) -> Option<NotePerformance> {
    let t = ((n.start - head.start) as f64 * ms_per_tick) as f32;
    let step = (f32::from(n.key) - f32::from(head.key) + n.detune - head.detune) * 100.0;
    let mut m = merged.clone();
    let from = (t - SLUR_RAMP_MS).max(0.0);
    let hold = lerp(&m.bend, from, 0.0);
    m.bend.retain(|[ms, _]| *ms < from);
    m.bend.push([from, hold]);
    m.bend.push([t, step + lerp(&p.bend, 0.0, 0.0)]);
    m.bend.extend(
        p.bend
            .iter()
            .filter(|[ms, _]| *ms > 0.0)
            .map(|[ms, c]| [t + ms, step + c]),
    );
    if !p.expr.is_empty() {
        m.expr.retain(|[ms, _]| *ms < t);
        m.expr.push([t, lerp(&p.expr, 0.0, 1.0)]);
        m.expr.extend(
            p.expr
                .iter()
                .filter(|[ms, _]| *ms > 0.0)
                .map(|[ms, v]| [t + ms, *v]),
        );
    }
    let fits = |pts: &[[f32; 2]], lim: f32| {
        pts.len() <= PERF_CURVE_MAX_POINTS
            && pts
                .iter()
                .all(|[ms, v]| ms.is_finite() && *ms <= PERF_CURVE_MS_MAX && v.abs() <= lim)
    };
    (fits(&m.bend, PERF_BEND_CENTS_MAX) && fits(&m.expr, 1.0)).then_some(m)
}

/// Piecewise-linear value of `pts` at `ms`, holding the ends.
fn lerp(pts: &[[f32; 2]], ms: f32, default: f32) -> f32 {
    let (Some(first), Some(last)) = (pts.first(), pts.last()) else {
        return default;
    };
    if ms <= first[0] {
        return first[1];
    }
    pts.windows(2).find(|w| ms <= w[1][0]).map_or(last[1], |w| {
        let span = w[1][0] - w[0][0];
        if span <= 0.0 {
            w[1][1]
        } else {
            w[0][1] + (w[1][1] - w[0][1]) * (ms - w[0][0]) / span
        }
    })
}
