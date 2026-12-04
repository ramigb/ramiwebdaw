# Handoff: `gemini/transport-mixer-fixes`

Branch: `gemini/transport-mixer-fixes` (based on `main` at `0a3ad35`)

## What changed and why

1. **Music-player-style timeline scrubber (`ui/src/App.tsx`, `ui/src/Playlist.tsx`, `ui/src/app.css`)**
   - Upgraded the transport bar's `.playhead-lane` into an interactive full-song scrubber spanning all clips/loop/playhead (with a 4-bar floor on empty projects), showing a progress fill, optional loop-range highlight, song length, and draggable thumb.
   - Dragging updates the position readout live as a local preview and commits one `set_playhead` on release (matching the project gesture rule). Supports keyboard seeking (`ArrowLeft`/`ArrowRight` by beat, `Shift+Arrow` by bar, `Home`/`End`).
   - Added a draggable playhead handle (`pl-playhead-handle`) at the top of the Playlist playhead line so users can scrub directly on the Playlist ruler without triggering loop creation.

2. **Bar / Time toggle on the top position readout (`ui/src/position.ts`, `ui/src/App.tsx`, `ui/src/app.css`)**
   - Added `formatTime(ticks, bpm)` (`m:ss.d`) alongside `formatPosition(ticks)` (`bars.beats.sixteenths`).
   - Clicking the position readout / unit badge (`BAR` / `TIME`) in the transport LCD toggles between bars and time for both the current position and total timeline length, persisted in `localStorage` (`rdaw.position.mode`, UI preference only).

3. **Tempo detection octave error fix (`crates/analysis/src/bpm.rs`, `crates/analysis/tests/truth.rs`)**
   - Root cause: `bpm()` used unnormalized autocorrelation (`sum` instead of `sum / (n - lag)`), which systematically penalized slower tempos (longer lags have fewer overlapping frames), combined with a 120 BPM log-normal prior that gave 150 BPM a ~25% advantage over 75 BPM when eighth-note subdivisions (e.g. hi-hats) were present.
   - Fix: switched to unbiased normalized autocorrelation (`sum / (n - lag) as f64`), adjusted the prior center to 125 BPM so uniform click trains (93, 120, 150, 174 BPM) stay accurate, and added a half-tempo octave disambiguation check: when `2 * best <= lag_max` and the raw autocorrelation at `2 * best` (±1 frame) is >12% stronger than `ac[best]`, pick the true half-tempo period (e.g. 75 BPM instead of 150 BPM).
   - Added regression tests for 75 BPM clicks, 75 BPM drum groove with eighth-note hi-hats, and 150 BPM clicks.

4. **Playlist track solo silencing all other channels (`crates/engine/src/compile.rs`, `crates/engine/src/engine.rs`, `crates/engine/tests/mute_solo.rs`)**
   - Root cause: `compile()` filtered newly compiled events by `track.mute || (any_solo && !track.solo)`, but left `bus.mute` set only to `t.strip.mute` (`false` on non-soloed tracks). Any voice already sounding when Solo was pressed (especially long audio clips, synth/resynth tails, VST3 plugins, or insert FX tails) kept routing through `run_bus` to master and sends.
   - Fix: set `bus.mute = t.mute || (any_solo && !t.solo)` on compiled track strips so non-soloed channels fall silent immediately on `set_project`. Also added allocation-free re-chasing in `Engine::set_project_with_scratch` for audio clips on track buses that transition from muted to unmuted mid-playback without an active voice.
   - Added `solo_silences_already_sounding_audio_track_mid_playback` in `crates/engine/tests/mute_solo.rs`.

5. **Pad mute & solo (`crates/core`, `crates/engine`, `ui/src/gen`, `ui/src/StepSequencer.tsx`, `ui/src/InstrumentPanel.tsx`, `ui/src/transport/fake.ts`, `ui/src/steps.css`)**
   - Added `mute: bool` and `solo: bool` (`#[serde(default)]`) to `Pad`, Loro doc materialization/conflict resolution, `AddPad`, `UpdatePad`, and `list_param_descriptors`.
   - Kept `AddPad`/`UpdatePad` field doc comments concise so `mcp_tool_list_is_small_and_self_contained` stays under its 119 KiB budget. Regenerated `ui/src/gen/` via `scripts/gen-schema.sh`.
   - Engine `compile()` skips pads where `pad.mute || (any_pad_solo && !pad.solo)`.
   - Added compact `M` / `S` buttons per kit row in `StepSequencer` and in `InstrumentPanel`'s pad strip, with dimming for silenced rows/pads, dispatching `update_pad`.
   - Added offline render test `pad_mute_and_solo_gate_kit_playback` and Vitest tests in `StepSequencer.test.tsx` and `InstrumentPanel.test.tsx`.

## How it was tested

Ran `bash scripts/check.sh --fast` (fmt, clippy, all Rust unit/integration/headless/model-heavy tests, schema freshness, UI typecheck, Vitest 78 files / 924 tests, agent-vs-headless 13/13):

```
check.sh: OK (fast mode; Playwright skipped, not a commit gate)
```

## What was NOT checked / known risks

- Full Playwright e2e suite was not run (`--fast` mode per `AGENTS.md` Rule 3; no Playwright spec files were added or modified).
- `src-tauri` desktop build was not run (WSL lacks webkit2gtk; per `AGENTS.local.md`).
- Tempo detection threshold (`1.12` ratio in half-tempo disambiguation) was verified against synthetic click trains (75, 93, 120, 150, 174 BPM) and a 75 BPM groove with eighth-note hi-hats, not against a large corpus of real multi-track drum stems.
- In `StepSequencer`, `<Show when={row.pad} keyed>` recreates the row header DOM when pad fields change; existing behavior is preserved and tested.
