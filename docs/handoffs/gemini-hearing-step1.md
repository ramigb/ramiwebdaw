# Handoff: `gemini/hearing-step1` — Machine Hearing Step 1 (`hear` tool + Blind ABX Kit)

## What changed and why

Implements **Step 1 (the vertical proof slice)** of the perceptually calibrated machine "hearing" pipeline so **every** LLM (Claude, OpenAI, Gemini, local models, and MCP clients) gets human-scaled perceptual feedback without requiring raw audio input:

1. **Single-pass offline stem tap (`crates/engine`):**
   - Added `StemTap`, `OfflineStems`, `Engine::process_with_tap`, and `render_offline_stems` in `crates/engine/src/engine.rs` (re-exported in `crates/engine/src/lib.rs`).
   - Captures post-fader stereo buffers for every track bus, every return bus, the pre-master-FX master sum, and the bit-identical final stereo master in **one** offline render pass (preserving true sidechain keying and automation). The live `Engine::process` path passes `None` and remains strictly allocation-free (`rdaw-engine/no_alloc` passes).
   - Added unit test `crates/engine/tests/offline_stems.rs`.

2. **Gammatone P-center microtiming & stereo loudness (`crates/analysis`):**
   - Added `crates/analysis/src/timing.rs`: 16-channel ERB-spaced 4th-order Gammatone filterbank (Slaney 1993 / Glasberg & Moore 1990) with compressive loudness envelopes, exact impulse-response zero calibration, `t = 0` pre-roll zero-padding, physical onset (5% rise) + Perceptual Attack Time / P-center (50% rise, Vos & Rasch 1981; Gordon 1987; Danielsen et al. 2019), Friberg & Sundberg (1995) JND normalization (`max(6 ms, 2.5% IOI)`), 2AFC $d'$ mapping, 4-tier audibility (`imperceptible`, `borderline`, `clear`, `obvious`), and cross-voice flam detection (≥ 5 ms fusion floor, Hirsh 1959 / Rasch 1979).
   - Added stereo `lufs_integrated_stereo` (ITU-R BS.1770-4 §2) and 4× Catmull-Rom `true_peak_db_stereo` to `crates/analysis/src/lufs.rs`.
   - Added unit tests in `crates/analysis/tests/hearing_timing.rs`.

3. **Top-level read-only `hear` query (`crates/core`, `crates/headless`, `ui/`):**
   - Added `Query::Hear { range, tracks, moment, branch, include_hits }` in `crates/core/src/command.rs` and `crates/core/src/core.rs` (`engine_required` guard on bare core, plus `crates/core/tests/analyze.rs`).
   - Implemented `crates/headless/src/hear.rs` and wired it into `Dispatcher` (`crates/headless/src/dispatch.rs`), schema/parity tests (`crates/headless/src/schema.rs`, `crates/headless/src/dispatch.rs`), MCP size budget (`crates/headless/src/mcp.rs`, bumped 111 → 112 KiB for the new tool; actual 111.7 KiB), UI chips (`ui/src/agent/chips.ts` + `chips.test.ts`), `FakeTransport` (`ui/src/transport/fake.ts`), and regenerated `ui/src/gen/`.
   - Documented `hear` as a recommended check for all models in `ui/src/agent/system.md` and logged the architectural addition under `## Deviations` in `docs/architecture.md`.
   - Added end-to-end integration tests `crates/headless/tests/hear.rs` covering read-only safety, **T1a** (planted MIDI delays across 70/90/120/174 BPM dry/reverb/limiter with p95 error ≤ 1.0 ms), **T1b** (18 ms leading silence on snare sample with MIDI strictly on grid), **T1c** (50% intentional swing not flagged as error), cross-track flams, and history `moment` queries.

4. **Local Blind 2AFC Listening Test Kit (`tools/abx-timing/` + `crates/headless/examples/gen_abx_timing.rs`):**
   - Generates 12 loudness-matched (−22.00 ± 0.01 LUFS, verified by assertion) 2-bar stereo WAVs from RamiWebDAW's own offline renderer across Condition 1 (`hats_snare_90`, Friberg–Sundberg anchor) and Condition 2 (`groove_90`, Astra's late-snare test, with snare boosted +6 dB and 808 tucked at −22 dB so beats 2 & 4 hit −9.0 dBFS peak alongside the kick), plus `tools/abx-timing/index.html` (default 20-trial Levitt 2-down/1-up adaptive staircase + Warm-up preview + Finish Early button) and `tools/abx-timing/README.md` (with `stimuli/` gitignored).

## How it was tested

- Ran `bash scripts/check.sh --fast` on branch `gemini/hearing-step1`:
  - `fmt`: ok
  - `clippy --workspace --all-targets -- -D warnings`: ok
  - `rust timing-sensitive tests`: 1/1 passed
  - `rust small tests`: 84/84 test binaries passed (including `rdaw-engine/no_alloc`, `rdaw-engine/offline_stems`, `rdaw-analysis/hearing_timing`)
  - `rust headless integration tests`: 19/19 test binaries passed (including `rdaw-headless/hear` 5/5)
  - `rust model-heavy tests`: 2/2 passed (`rdaw-headless/rdaw_headless` 102/102, `rdaw-ml/demucs` 2/2)
  - `schema freshness`: ok
  - `ui typecheck`: ok
  - `vitest`: 78/78 files, 876/876 tests passed
  - `agent vs headless`: 13/13 passed
  - Exact result line:
    `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- Verified `cargo run -q -p rdaw-headless --example gen_abx_timing -- tools/abx-timing/stimuli` writes all 12 WAVs + `manifest.json`, every clip loudness-matched to `-22.00 LUFS`.

## What was NOT done or checked, and known risks

- **Playwright e2e** was skipped (no UI layout/interaction changes; `scripts/check.sh --fast` was run per `AGENTS.md` Rule 3).
- **Windows / `src-tauri` build** was not checked (WSL cannot build `src-tauri`).
- **Real-LLM evals (`evals/`)** were NOT run (per `AGENTS.md` Rule 6).
- **Provisional timing JND:** `timing_jnd_ms` currently uses Friberg & Sundberg's strict 6 ms floor / 2.5% IOI marked `provisional: true` until Rami's blind 2AFC listening results from `tools/abx-timing/` calibrate the real groove multiplier.
- **Masking, mud, pitch/tuning, and A/B diff** are Steps 2–4 of the plan and are not yet part of `hear` (Step 1 covers timing, flams, and stereo loudness/limiter telemetry).
- **Audio-clip fallback** (tracks with audio clips and no MIDI notes) compares detected onsets to the nearest 16th-step grid without stem separation and tags `ground_truth: "audio_only"`.
