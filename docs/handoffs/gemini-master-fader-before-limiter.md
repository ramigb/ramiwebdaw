# Handoff: `gemini/master-fader-before-limiter`

## What changed and why
- **Reordered master bus in `run_mixer` ([crates/engine/src/engine.rs](file:///home/ramigb/code/ramiwebdaw-gemini-master-fader-before-limiter/crates/engine/src/engine.rs)):** On the master bus only, the master fader/pan (`fader_at`) now scales the summed master scratch buffer *before* `run_fx_slots` runs the master insert chain, and the post-insert signal is then summed into `out` and measured by `meters.report` (respecting `strip.mute`, with zero allocations on the audio thread). This makes the stock master limiter (`-0.3 dBFS`) the last word so boosting master volume cannot clip past it. Track and return buses keep their existing order (inserts → post-fader sends → fader/pan).
- **Verified shared offline path:** Confirmed `render_offline`, `render_range`, `export_mix`, `render_and_analyze`, and `view_spectrogram` all drive `Engine::process` → `run_mixer`.
- **Updated docs ([docs/architecture.md](file:///home/ramigb/code/ramiwebdaw-gemini-master-fader-before-limiter/docs/architecture.md)):** Updated §4 "Graph order" and `run_mixer`'s doc comment, and logged the change under "Deviations". (`set_track_volume` in `crates/core/src/command.rs` does not describe master insert order, so no command schema change was needed.)
- **Tests ([crates/engine/tests/mixer_graph.rs](file:///home/ramigb/code/ramiwebdaw-gemini-master-fader-before-limiter/crates/engine/tests/mixer_graph.rs)):**
  - Added `master_boost_is_clamped_by_stock_master_limiter` (default seeded project with stock master limiter at `MASTER_LIMITER_CEILING_DB = -0.3 dBFS`, loud signal + master `+12 dB`, verifying un-limited peak exceeds the ceiling while limited peak stays at or below it).
  - Added `master_minus_120db_with_limiter_is_silent`.
  - **Updated existing test:** `master_volume_scales_everything` previously used `send_project(0.0, Some(-6.0))`, which relied on the old order (limiter clamping the hot sum *before* the `-6 dB` master fader). Updated it to `send_project(-6.0, Some(-6.0))` (matching `send_to_return_reaches_master` right above it) so the unity-master sum stays below the limiter ceiling and the `-6 dB` fader delta measures cleanly.

## How it was tested
Ran `RDAW_E2E_SHARDS=1 scripts/check.sh` in the worktree (full suite: fmt, clippy, all Rust tests, schema freshness, UI typecheck, 779 vitest tests, 13 scripted agent-vs-headless turns, and all 40 Playwright e2e tests):
```
40 passed (5.1m)
check.sh: OK
```

## Not done / known risks
- Did not build or run `src-tauri` on Windows (WSL cannot build `src-tauri`).
- Did not run real-LLM `evals/`.
- If any user project previously relied on boosting the master fader *after* a master limiter to intentionally clip past `-0.3 dBFS`, it will now stay clamped by the limiter (the intended fix for issue #3 gap 6).
