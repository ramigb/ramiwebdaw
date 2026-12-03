# The player: performance as a layer over the notes

**Status:** phases 1, 2 and 2b merged; hand editing in the piano roll merged; the blind listening page is live (`site/thin-air/`). Phase 3 slurs and playing styles built on branch `claude/player-3`; live input not started (the app has no MIDI input yet). Outside the `docs/milestones.md` order.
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
  - `slur`: no new attack; joined into the note before at compile time (one sounding note whose bend steps to each
    pitch). One-note lines only, rest ≤ a 16th; kits and samplers ignore it. Playback started mid-line is silent
    until the next attack (pattern events don't chase). `hear` skips timing when most notes have no clear onset.
- Stored as `perf_on` + a `perf` map (note id → JSON string) inside the pattern's map: last writer wins per note.

## Commands (parity: UI, agent and MCP get the same thing)
- `set_performance {pattern, notes?: [{id, gestures | null}], on?: bool}`: write or clear gestures, and the A/B
  switch. Errors list valid note ids and ranges.
- Reads: `get_pattern` returns `performance` beside `notes`; tool docs tell the agent which engine follows what.

- Playing styles: `set_performance` `phrase.style` (`singer`, `balkan_clarinet`, `jazz_horn`, `strings`, `guitar`)
  expands into preset phrase gestures; the piano roll's "Play like…" picker sends it.

## Engines (what follows what)
| Engine | timing/gate | bend + vibrato | expr | Phase |
|---|---|---|---|---|
| GM + SoundFont | yes | pitch bend in the per-note render (RPN range ±24) | CC11 | 1 |
| Sampler / Slicer / kits | yes | no | no | 1 (timing only) |
| Synth / Osmium | yes | oscillator pitch (mono legato swaps to the new note's gestures) | amp, linear | 2 |
| Resynth | yes | partial pitch (formants stay put; partials bent past Nyquist go quiet) | amp, linear | 2 |
| VST3 plugins | yes | per-note Tuning, or channel pitch bend for a single sounding note (±2 semitones) | per-note Volume/Expression, or CC11 for a single sounding note | 2b |

Live voices read the curves every 64 frames and ramp linearly in between. Expr is linear gain on Synth/Resynth
but GM's CC11 response is not linear, so the same `expr` sounds a little different there.
VST3 gets updates every 64 frames from each note's onset. The plugin decides how to smooth them.
Channel fallback depends on the plugin mapping pitch bend and CC11, and is neutral during chords.

GM notes are pre-rendered per note and cached; the exact gestures join the cache key. `hear` judges timing against
the written grid, so a performed shift reads as early/late there (the tool docs say so).
Each note renders alone, so bends never leak into other notes.

## UI (phase 1, minimum)
- Piano roll header: **Performed / Flat** toggle (only when the pattern has a performance).
- Notes with gestures get a small violet mark (AI colour). Editing gestures by hand comes later; the agent edits them.

## Phases
1. Data + commands + GM/SoundFont rendering + timing for every engine + toggle + tests (offline render shows bend,
   vibrato, timing; determinism; bypass = byte-identical to no performance).
2. Synth/Osmium, Resynth; engine capability info in tool docs. (2b: plugins.)
3. Slurs (phrase rendering), agent style rules ("play this like a Balkan clarinet"), live input (no future notes),
   hand editing in the piano roll.
4. Public listening test with the round-1–3 clips (push needs Rami's OK).
