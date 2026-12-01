# Task: VST3 plugins follow the performance (bends, vibrato, expression)

- **Agent:** Codex · **Branch:** `codex/player-plugins` from `claude/player-2` · **Folder:** `../ramiwebdaw-codex-player-plugins`
- **Status:** review

## Why
An agent can "perform" notes (`set_performance`): bends, vibrato and swells over the written notes. GM, Synth, Osmium and
Resynth already follow them. Plugin instruments only follow timing, so a performed part on a VST3 synth sounds flat.
Read `docs/ideas/player-plan.md` first (the engine table is the spec).

## What to build
- `crates/engine/src/plugin.rs`: `PluginNote` carries the note's gestures. The compiled
  `SynthEvent.gestures` (`crates/engine/src/compile.rs`) already holds them for plugin events; `schedule_plugin_events`
  in `crates/engine/src/engine.rs` drops them today. `perform::Gestures` is ~540 B and `Copy`: `crates/headless/src/vst3.rs`
  builds a `[PluginNote; 144]` on the audio thread's stack, so don't put it there inline (use an index into a fixed
  array, or similar). No allocation, locks or logging on the audio thread.
- `crates/headless/src/vst3.rs` `Vst3Plugin::process`: per sounding performed note, every 64 frames (same control rate
  as `perform::Follower`, reuse its math), send:
  1. **Preferred:** VST3 note expression (`Tuning` for bend + vibrato, `Volume` or `Expression` for expr) when the plugin
     advertises it (`note_expressions()` in `vst3-host` 0.11, read once at load, off the audio thread). Per-note, so
     chords bend per note. Verify how note ids pair NoteOn with expression events in `vst3-host`.
  2. **Fallback:** `MidiEvent::PitchBend` + CC11 on channel 1, only while a single note sounds on that plugin (one
     channel bend would move a whole chord). Bend range: assume ±2 semitones unless the plugin says otherwise; clamp.
     Reset bend to centre at every note-on and at panic.
- Tool docs: `set_performance`'s doc in `crates/core/src/command.rs` names which engines follow what. Update it in a few
  words: the MCP tool-list budget test (`crates/headless/src/mcp.rs`, 119 KiB) has only a few hundred bytes left.
- Update the engine table in `docs/ideas/player-plan.md`.

## Done when
- Unit tests with a recording fake `PluginProcessor` (see `crates/headless/src/plugins_tests.rs`): a performed note sends
  the right bend values at the right offsets; a chord on a plugin without note expression sends no channel bend; flat
  (`on: false`) sends exactly today's events.
- `crates/engine/tests/no_alloc.rs` covers a performed plugin note.
- If a real plugin is on the machine, `vst3_real` shows a bend audibly moving pitch (otherwise say so in the handoff).
- `bash scripts/gen-schema.sh` re-run, `scripts/check.sh` passes.

## Out of scope
- Synth/GM/Resynth paths (done). New gesture types. CLAP/AU.
- `evals/`. Never run real-LLM evals.
