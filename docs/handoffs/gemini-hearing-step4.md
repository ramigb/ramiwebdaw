# Handoff: `gemini/hearing-step4` — Machine Hearing Step 4 (Before/After Perceptual Edit Diff)

Branched from `gemini/hearing-step3` (includes Step 1's single-pass stem tap, Gammatone P-center timing, `hear` tool, blind ABX kit; Step 2's ERB / ISO 532-2 auditory frontend, partial-loudness masking, tonal balance/mud/harshness, and pumping; and Step 3's MIDI/audio tuning, cross-track unison beating, stereo/phase compatibility, and artifact detection).

## What changed and why

Implements **Step 4 (Before/After Perceptual Edit Diff — `compare_moment` / `compare_branch` on `hear`)** in pure deterministic Rust (zero new crate dependencies, zero ML, strictly read-only):

1. **Perceptual Audio Diff Engine (`crates/analysis/src/diff.rs`):**
   - **`analyze_audio_diff`:** compares a baseline (`before`) and edited (`after`) stereo render across three orthogonal perceptual axes:
     - **Raw integrated loudness delta (`LEVEL_DIFF_JND_DB = 1.0` dB):** ITU-R BS.1770-4 stereo LUFS delta (Jesteadt, Wier & Green 1977), separating overall level moves from timbral/arrangement changes.
     - **Loudness-matched ERB excitation diff (`SPECTRAL_DIFF_JND_DB = 1.5` dB):** scales `after` to match `before`'s integrated LUFS (neutralizing the "louder wins" bias), then computes specific-loudness-weighted ERB RMS difference and signed 5-region (`sub`, `low_mid`, `mid`, `presence`, `air`) deltas over active frames (Toole & Olive 1988; Bücklein 1981). Specific-loudness weighting ensures near-silent skirt/sidelobe ERB bands cannot drown out real audible shifts.
     - **Time-localized specific-loudness residual (`DIFF_MEAN_LOUDNESS_JND_PCT = 5.0%`, `DIFF_P95_LOUDNESS_JND_PCT = 12.0%`):** measures `Σ_z |N'_after_matched(z,t) - N'_before(z,t)|` (mean and 95th-percentile frame percentage of baseline loudness) so transient/timing edits (e.g. a late snare) are caught cleanly while remaining immune to inaudible global 180° polarity flips or sub-JND phase drift.

2. **Wired into `hear` (`crates/core/src/command.rs`, `crates/headless/src/hear.rs`, `crates/headless/src/dispatch.rs`):**
   - Added optional mutually exclusive `compare_moment` and `compare_branch` parameters to `Query::Hear` (rejecting both set with an `invalid_args` error).
   - Refactored `hear_project` into `hear_snapshot` + `hear_project_diff` so single-render `hear` stays 100% backwards-compatible and zero-overhead, while diff mode attaches `"diff"` with:
     - `baseline` (`moment`/`branch`, resolved `range`, `tempo_bpm`, `tempo_delta_bpm`),
     - `verdict` (`audible`, `audibility_ratio`, `d_prime`, `tier`),
     - `loudness` (`before_lufs`, `after_lufs`, `level_delta_db`, `mix_sones_delta`, `mix_lra_delta_lu`, `pumping_delta_db`),
     - `spectral` (`loudness_match_gain_db`, `erb_rms_diff_db`, `max_region_delta_db`, `top_changed_region`, `regions_delta_db`),
     - `residual` (`mean_sones`, `mean_pct`, `p95_pct`),
     - `per_track[]` (`kept`/`added`/`removed`, `level_delta_db`, `sones_delta`, `survival_delta_pct`, `masking_attenuation_delta_db`, `timing_delta_ms`, `tuning_delta_cents`),
     - `collateral[]` (explicit regression flags: collateral masking on tracks that were *not* themselves turned down by > 1 dB, increased master-limiter pumping, new/worsened clipping, DC offset, clicks, mono phase cancellation, and low-end < 150 Hz mono loss),
     - concise plain-English `summary` (also prepended to the top-level `summary`).

3. **Schema, UI chips, FakeTransport, and Docs:**
   - Updated `Query::Hear` doc comment (keeping MCP `tools/list` strictly under the 112 KiB budget with no budget bump), regenerated `ui/src/gen/` (`schema.json`, `tools.json`, `types.ts`).
   - Updated `ui/src/agent/chips.ts` + `chips.test.ts` (in-flight `"Comparing mix vs <target>"` chip), `ui/src/agent/system.md` (guidance on using `compare_moment`/`compare_branch` to verify edits and check collateral damage), `ui/src/transport/fake.ts`, and `docs/architecture.md`.

4. **Validation Tests (`crates/analysis/tests/hearing_diff.rs`, `crates/headless/tests/hear.rs`):**
   - Pure-DSP `hearing_diff` (5/5): identical & global-polarity-inverted renders → `imperceptible`; pure +0.2 dB vs. +3.0 dB gain shift separating level from loudness-matched timbre; +0.25 dB vs. +5.0 dB low-mid spectral change tracking `LowMid`; 0.5 ms vs. 20 ms localized snare timing shift; empty/silence safety.
   - End-to-end Suite E1 in `crates/headless/tests/hear.rs` (3 new tests, 15/15 total): sub-JND placebo (−0.15 dB) → `imperceptible`, helpful unmasking edit (−12 dB Chords → Lead survival improves > +5% with zero false collateral on Chords), collateral masking (+18 dB Chords burying Lead) + collateral hard-clipping via Pandora, and `compare_branch` EQ diff + mutual-exclusion validation error.

## How it was tested

- Ran `bash scripts/check.sh --fast` on branch `gemini/hearing-step4`:
  - `fmt`: ok
  - `clippy --workspace --all-targets -- -D warnings`: ok
  - `rust timing-sensitive tests`: 1/1 passed
  - `rust small tests`: 87/87 test binaries passed (including `rdaw-analysis/hearing_diff` 5/5 in 0.9s, `rdaw-analysis/hearing_tuning_stereo` 5/5, `rdaw-analysis/hearing_masking` 5/5, `rdaw-analysis/hearing_timing` 6/6, `rdaw-engine/no_alloc` 6/6)
  - `rust headless integration tests`: 19/19 test binaries passed (including `rdaw-headless/hear` 15/15)
  - `rust model-heavy tests`: 2/2 passed (`rdaw-headless/rdaw_headless` 102/102 including `mcp_tool_list_is_small_and_self_contained`, `rdaw-ml/demucs` 2/2)
  - `schema freshness`: ok
  - `ui typecheck`: ok
  - `vitest`: 78/78 files, 876/876 tests passed
  - `agent vs headless`: 13/13 passed
  - Exact result line:
    `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`

## What was NOT done or checked, and known risks

- **Playwright e2e** was skipped (no UI layout/interaction changes; `scripts/check.sh --fast` was run per `AGENTS.md` Rule 3).
- **Windows / `src-tauri` build** was not checked (WSL cannot build `src-tauri`).
- **Real-LLM evals (`evals/`)** were NOT run (per `AGENTS.md` Rule 6).
- **Optional CLAP semantic delta** was intentionally omitted from `hear` diff to keep `hear` fast, deterministic, and independent of downloaded ONNX models (CLAP remains available via `render_and_analyze` / `compare_to`).
- **Tempo changes between baseline and target:** `diff.baseline.tempo_delta_bpm` is reported, and `analyze_audio_diff` safely truncates to the shorter render length, but frame-aligned `residual` compares wall-clock frames rather than beat-warped frames when tempo differs.
- **Step 5** (optional raw `listen` tool for audio-input models + blind LLM comparison eval upon Rami's OK) remains for the final branch.
