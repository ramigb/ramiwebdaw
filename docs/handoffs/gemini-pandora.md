# Handoff: Pandora Programmable DSP Effect (`gemini/pandora`)

## What changed and why

Implemented **Pandora**, a native programmable, REPL-like DSP audio effect plugin (`EffectKind::Pandora`) that lets agents and users invent, hot-swap, automate, and reuse arbitrary audio effects on demand.

### 1. Pure-Rust DSP compiler, sandboxed VM & safety guardrails (`crates/pandora`)
- Chose a pure-Rust, zero-external-dependency DSP language & bytecode VM over embedding `libfaust` or Cmajor (logged in `docs/architecture.md` Deviations): avoids C++/LLVM build dependencies on WSL and Windows MSVC, compiles off-thread in <1 ms with exact `line:col` diagnostics, and guarantees zero heap allocations on the audio thread.
- **Language capabilities**: `name`, `param <id> ["Label"] = <default> [<min>..<max>] ["unit"]`, `const`, persistent scalar `state` and array `state buf[N]`, user helper functions, `if`/`else`/`while`/`for`/`break`/`continue`, optional `fn init()`, required `fn process(in_l, in_r)` writing `out_l`/`out_r`, full math/DSP built-ins (`sin`, `cos`, `tanh`, `pow`, `exp`, `log`, `clamp`, `lerp`, `mod`, `db2lin`, `lin2db`, `mtof`, `ftom`, `noise`, `delay_read`, `buf_read_lerp`), and in-place zero-alloc radix-2 `fft`/`ifft` intrinsics for true STFT spectral processing.
- **Isolation & safety**:
  - Hard compile-time caps: 64 KiB source, 32 params, 256 scalar states, 64 arrays, 524,288 floats (~4 MiB) per instance, 16,384 bytecode ops.
  - Per-block VM instruction fuel budget (`MAX_OPS_PER_SAMPLE = 2000`, floor `32,768`) — runaway loops fail safe to dry passthrough and set `RuntimeFault::FuelExceeded`.
  - Output guardrails: NaN/Inf replacement, denormal flush-to-zero, soft-clipping above ±2.0 (asymptotic ceiling ±4.0), and auto-failover to dry passthrough if runaway/non-finite output persists for ~50 ms (`RuntimeFault::UnstableOutput`).
  - Per-sample 1-pole parameter smoothing (~5 ms) and lock-free atomic telemetry (`PandoraTelemetry`).
- **Built-in starter DSP programs** (`crates/pandora/src/examples.rs`):
  1. `builtin_tape_grit` — Asymmetric tape saturation + DC blocker + tone low-pass
  2. `builtin_shimmer_pitch_delay` — Stereo feedback delay + dual-tap Hann-windowed pitch shifter
  3. `builtin_spectral_gate` — 256-point STFT overlap-add spectral noise gate & frequency tilt (`fft`/`ifft`)
  4. `builtin_stereo_auto_filter` — LFO-modulated resonant SVF with stereo phase spread

### 2. Core Loro schema, dynamic params, automation & commands (`crates/core`)
- Added `EffectKind::Pandora`, `PandoraEffect`, `PandoraParamDesc`, and `Effect::pandora`.
- Persisted `pandora_source`, `pandora_name`, `pandora_preset_id`, and `params` in the Loro doc so Pandora instances participate in undo/redo, save/load, time travel, branches, and multiplayer sync. Untrusted remote ops are compiled/validated at materialize without panicking.
- Updated `set_effect_param`, `automation_target_range`, and `doc.rs` automation materialization so every declared Pandora `param` is automatically adjustable and automatable.
- Added commands & queries (auto-exported to `ui/src/gen/tools.json`, `ui/src/gen/types.ts`, Agent, and MCP):
  - `set_pandora_code` (compiles off-thread; on error keeps the last working DSP program active and returns `line:col` + hint)
  - `save_pandora_program`, `load_pandora_program`, `delete_pandora_program`
  - `compile_pandora`, `get_pandora_status`, `list_pandora_programs`

### 3. Audio engine integration (`crates/engine`)
- Compiled `FxSlot::pandora` (`CompiledProgram` + `Arc<PandoraTelemetry>`) off the audio thread in `compile.rs`, pre-seeding declared param keys so audio-thread automation writes never allocate.
- Added `FxState::Pandora(Box<PandoraState>)` in `fx.rs` with zero-allocation `carry_from`:
  - Same program hash preserves persistent DSP state unbroken across param edits.
  - Different program hash moves the old VM into `fading_out` via `mem::swap` (zero alloc/drop on audio thread) and crossfades smoothly over ~15 ms with a raised-cosine curve.

### 4. Headless library, telemetry & agent prompt (`crates/headless`, `ui/src/agent/system.md`)
- Added `crates/headless/src/pandora_lib.rs` storing user-saved programs in `<app data>/ramiwebdaw/pandora/` (`$RDAW_PANDORA_DIR`, isolated in `scripts/check.sh`).
- Enriched `get_pandora_status` with live `TelemetrySnapshot` from `EngineLink::last_compiled`.
- Added Pandora DSP authoring reference to `ui/src/agent/system.md`.

### 5. Tabbed Bottom Detail Strip FX Inspector, Pandora Workstation & Playlist Automation (`ui/`)
- Made the bottom `.detail-strip` tabbable (`Instrument` / `FX` tabs in a compact left rail so the `Instrument` tab keeps its exact 68 px height with 0 px vertical overhead).
- Added `ui/src/FxPanel.tsx` as the docked FX Inspector for all Mixer inserts (built-in EQ/Reverb/Delay/Compressor/Limiter with rotary `Knob` controls + Compressor sidechain card, VST3 `PluginControls` in a multi-column grid, and Pandora DSP). Clicking an insert's name or sliders button in `ui/src/Mixer.tsx` highlights the slot and opens it in the full-width bottom `FX` tab; chain pills let users hop between effects on the same strip directly from the dock, and opening the `FX` tab with no selection shows quick-pick pills across strips.
- Upgraded `ui/src/PandoraControls.tsx` + `ui/src/pandora.css` into a full-width studio workstation: live status/CPU pill, library Load/Save bar, rotary studio `Knob` rack for declared `param`s (`set_effect_param`), and a side-by-side monospace DSP code editor (`compile_pandora` → `set_pandora_code`) with structured `line:col` feedback.
- Updated `ui/src/Knob.tsx` to support double-click reset and `pointercancel` on the underlying range input.
- Updated `ui/src/Playlist.tsx` so Pandora's declared parameters appear in the automation lane picker and range resolver.
- Updated `ui/src/transport/fake.ts` for drift parity and regenerated `ui/src/gen/`.

## How it was tested

- `crates/pandora`: 7 unit tests + `tests/no_alloc.rs` (`assert_no_alloc` proving 0 heap allocations during `process_block`, including 256-pt STFT `fft`/`ifft` + telemetry).
- `crates/headless/tests/pandora.rs`: 5 end-to-end integration tests demonstrating 4 distinct agent-authored DSP programs (Tape Grit & Tilt, Shimmer Pitch Delay, Spectral Gate & Tilt, and inline Ring Modulator), multiple independent instances, failed-compile fallback, dynamic parameter automation, branching + save/reopen persistence, live telemetry, smooth crossfade on hot-swap, and library save/list/load/delete.
- `ui/src/FxPanel.test.tsx`, `ui/src/Mixer.test.tsx`, `ui/src/a11y.iconButtons.test.tsx`: unit + a11y coverage for the tabbed bottom detail strip, FX inspector rotary knobs, chain pills, quick-pick empty state, and sidechain errors.
- `ui/e2e/pandora.spec.ts`: first-time-user Playwright story adding Pandora in Mixer, verifying it opens full-width inside the bottom `FX` tab, loading a preset, editing & compiling custom DSP code, and switching between `Instrument` and `FX` tabs.
- Full commit gate result:
  ```
  check.sh: OK
  ```

## What was NOT done / known risks

- **Windows `src-tauri` build & live WASAPI playback**: not built or tested in WSL (needs Rami's Windows check).
- **Real-LLM evals (`evals/`)**: not run (per `AGENTS.md` Rule 6).
- **Known prototype limits**:
  - Bytecode VM is interpreted (pure Rust, ~2,000 ops/sample budget); very heavy per-sample nested loops in debug builds will hit the fuel limit sooner than in release builds. Upgrading the backend to Cranelift or WASM JIT later can keep the exact same Pandora language & `CompiledProgram` seam.
  - `fft`/`ifft` supports power-of-two sizes `16..=2048`; larger spectral windows require raising that cap.
  - `PandoraControls` keeps UI-only editor open state / compile note in a module-level map keyed by `effectId` to survive `Mixer.tsx`'s `<For>` remounts on `get_context` updates.
