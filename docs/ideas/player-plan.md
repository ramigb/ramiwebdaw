# The player: performance as a layer over the notes

**Status:** phase 1 built (branch `claude/player`). Outside the `docs/milestones.md` order, at Rami's request. Rami + Claude, 2026-12-01.
Why: `docs/ideas/instrument-from-thin-air.md` (3/3 blind wins for agent-played vs flat GM).

## Idea in one line
The written notes stay as written. A **performance** sits on top: per-note gestures (pitch bend curve, vibrato,
expression curve, timing push/pull, length) that any instrument engine follows as best it can. Turn it off and you
hear the plain notes again (the A/B switch).

## Data (crates/core)
- `Pattern.performance: Performance { on: bool, notes: BTreeMap<note id, NotePerformance> }` (travels with the
  pattern; `Note` stays untouched). Ids of deleted notes are dropped at materialize.
- `NotePerformance` (all optional, validated and clamped at materialize, never panic):
  - `shift_ms` −250..250: plays early/late, the written start is untouched.
  - `gate` 0.05..4: sounding length × written length (articulation, let-ring).
  - `bend`: up to 32 `[ms, cents]` points, ms 0..12000, cents −2400..2400, piecewise linear, holds the last value.
  - `vibrato`: `{delay_ms, ramp_ms, rate_hz 0.5–12, depth_cents 0–200, rate_end_hz?}`.
  - `expr`: up to 32 `[ms, 0–1]` points (loudness inside the note, like CC11 / bow pressure / breath).
  - later: `slur` (no new attack; needs phrase rendering, phase 3).
- Stored as `perf_on` + a `perf` map (note id → JSON string) inside the pattern's map: last writer wins per note.

## Commands (parity: UI, agent and MCP get the same thing)
- `set_performance {pattern, notes?: [{id, gestures | null}], on?: bool}`: write or clear gestures, and the A/B
  switch. Errors list valid note ids and ranges.
- Reads: `get_pattern` returns `performance` beside `notes`; tool docs tell the agent which engine follows what.

## Engines (what follows what)
| Engine | timing/gate | bend + vibrato | expr | Phase |
|---|---|---|---|---|
| GM + SoundFont | yes | pitch bend in the per-note render (RPN range ±24) | CC11 | 1 |
| Sampler / Slicer / kits | yes | no | no | 1 (timing only) |
| Synth / Osmium | yes | oscillator pitch | amp | 2 |
| Resynth | yes | partial pitch | amp (+ brightness later) | 2 |
| VST3 plugins | yes | MIDI pitch bend (if the plugin listens) | CC11 | 2 |

GM notes are pre-rendered per note and cached; the exact gestures join the cache key. `hear` judges timing against
the written grid, so a performed shift reads as early/late there (the tool docs say so).
Each note renders alone, so bends never leak into other notes.

## UI (phase 1, minimum)
- Piano roll header: **Performed / Flat** toggle (only when the pattern has a performance).
- Notes with gestures get a small violet mark (AI colour). Editing gestures by hand comes later; the agent edits them.

## Phases
1. Data + commands + GM/SoundFont rendering + timing for every engine + toggle + tests (offline render shows bend,
   vibrato, timing; determinism; bypass = byte-identical to no performance).
2. Synth/Osmium, Resynth, plugins; engine capability info in tool docs.
3. Slurs (phrase rendering), agent style rules ("play this like a Balkan clarinet"), live input (no future notes),
   hand editing in the piano roll.
4. Public listening test with the round-1–3 clips (push needs Rami's OK).
