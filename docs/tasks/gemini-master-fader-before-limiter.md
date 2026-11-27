# Task: master fader before the master inserts (no clipping past the limiter)

- **Agent:** Gemini · **Branch:** `gemini/master-fader-before-limiter` from `main` · **Folder:** `../ramiwebdaw-gemini-master-fader-before-limiter`
- **Status:** review
- **Size:** small (a reorder in one function, plus tests and docs)

## Why
Issue #3 (gap 6): raising the master by 4 dB exported with a peak of +3.7 dBFS, even with a limiter on master.
The master fader runs AFTER the master inserts, so it pushes the signal past the limiter.
An agent that mixes by numbers (and a first-time user) expects a master limiter to be the last word.

## What to build
- `crates/engine/src/engine.rs`, the master section near the end of the graph run (comment
  "Master inserts on the summed signal, then the master fader/pan into `out`"):
  on the master bus only, apply the master fader/pan to the summed signal first, then run the master
  inserts (`run_fx_slots`), then write into `out`. Track and return buses keep their order
  (inserts → sends → fader).
- Keep: master `mute`, the master peak meter (it must still read the signal that reaches `out`, so it now
  measures AFTER the inserts), and fader ramps (`fader_at`). No allocation on the audio thread.
- Check that offline render / `export_mix` / `render_and_analyze` use the same path. Verify; don't assume.
- Update the order text everywhere it is written: the doc comment above that function (`engine.rs`, "docs/architecture.md §4 order"),
  `docs/architecture.md` §4 "Graph order", and the `set_track_volume` doc comment in `crates/core/src/command.rs`
  if it describes master. Log the change under "Deviations" in `docs/architecture.md`.
- If a command doc comment changes, regenerate `ui/src/gen/` (`rdaw-headless --dump-schema`). Never hand-edit it.

## Done when
- A new engine test (next to `crates/engine/tests/mixer_graph.rs`): the default project's stock master limiter
  (`MASTER_LIMITER_CEILING_DB`, −0.3 dBFS, `crates/core/src/model.rs`), master volume +12 dB, a loud test signal →
  the output peak stays at or below the ceiling. This bug hits every default project, so test that one.
- A test that master at −120 dB with a limiter on master is still silent.
- Existing mixer, meter and export tests pass (update any that encoded the old order, and say which in the handoff).
- `scripts/check.sh` passes.

## Out of scope
- Track and return bus order, sends, or a pre/post-fader option.
- UI changes (the mixer looks the same).
- `evals/`. Never run real-LLM evals.
