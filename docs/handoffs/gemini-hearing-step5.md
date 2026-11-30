# Handoff: `gemini/hearing-step5` — Machine Hearing Step 5 (Optional Raw `listen` + MCP Audio Content + Blind LLM Hearing Eval)

Branched from `gemini/hearing-step4` (includes Step 1's single-pass stem tap, Gammatone P-center timing, `hear` tool, blind ABX kit; Step 2's ERB / ISO 532-2 auditory frontend, partial-loudness masking, tonal balance/mud/harshness, and pumping; Step 3's MIDI/audio tuning, cross-track unison beating, stereo/phase compatibility, and artifact detection; and Step 4's before/after perceptual edit diff via `compare_moment`/`compare_branch`).

## What changed and why

Implements **Step 5 (Optional raw audio `listen` tool for audio-input models + blind LLM comparison eval harness)** with zero new crate dependencies and strictly read-only offline rendering:

1. **Top-level read-only `listen` query (`crates/core/src/command.rs`, `crates/core/src/core.rs`, `crates/headless/src/dispatch.rs`):**
   - Added `Query::Listen { range, tracks, moment, branch, sample_rate }` (answers `engine_required` on a document-only core, mirroring `hear` and `render_and_analyze`).
   - Renders `range` offline through `render_range` (default whole song, fast-fail 30 s cap to protect context/memory, 16-bit stereo PCM WAV, valid rates `16000`, `24000` default, or `48000` Hz), encodes in memory via `hound` (`encode_wav16`), and returns `{mime: "audio/wav", wav_base64, sample_rate, channels, bits_per_sample, duration_sec, bytes, range, tempo_bpm, tracks, caption}`.
   - Never mutates the live engine, transport, or project document.

2. **MCP Audio Content (`crates/headless/src/mcp.rs`):**
   - Added `audio_tool_result` mirroring `image_tool_result`: for `listen`, strips `wav_base64` from the JSON metadata block and returns `[ContentBlock::audio(wav_base64, "audio/wav"), ContentBlock::text(metadata_json)]`.
   - Wired into `RdawMcp::call_tool` and bumped the MCP `tools/list` size guard from 112 KiB → 114 KiB (actual: 116,074 bytes ≈ 113.35 KiB).

3. **UI Agent Capability Gating, History Hygiene, Schema, and Docs (`ui/src/agent/`, `ui/src/AgentPanel.tsx`, `ui/src/gen/`, `docs/architecture.md`):**
   - Added `audioInput?: (model: string) => boolean` to `ProviderInfo` (`ui/src/agent/realProviders.ts`, `providers.ts`): `google` → `true`, `anthropic` → `false` (Claude doesn't accept raw audio), `openai` → `/audio/i`, `openrouter`/`openai_compatible`/`scripted` → `AUDIO_INPUT_MODEL_HINT`.
   - Updated `ui/src/agent/tools.ts`: when `audioInput: true`, `listen` sends a `{ type: "file", mediaType: "audio/wav", data }` content part + stripped metadata text; when `audioInput: false`, skips the transport call entirely and points the model to `hear`.
   - Updated `ui/src/agent/loop.ts` (`stripMediaToolOutputs`) so past-turn `listen` WAV payloads are replaced with `"[audio clip omitted from history]"` on subsequent turns (mirroring `view_spectrogram`).
   - Added `listen` chip formatting in `ui/src/agent/chips.ts` (never stringifies `wav_base64`), updated `ui/src/agent/system.md`, `ui/src/transport/fake.drift.test.ts`, `docs/architecture.md`, and regenerated `ui/src/gen/{schema.json,tools.json,types.ts}`.

4. **Blind LLM Hearing Eval Harness (`evals/hearing-abx.mjs`, `crates/headless/examples/gen_abx_timing.rs`, `evals/README.md`):**
   - Extended `gen_abx_timing` to also write each stimulus clip's anonymized `hear` report (`cXX.hear.json`) alongside its loudness-matched WAV (`cXX.wav`) and record `ref_hear_file` / `hear_file` in `manifest.json`.
   - Added `evals/hearing-abx.mjs` implementing §4c (Astra's late-snare blind 2AFC test) with `--mode text-ears` (anonymized `hear` JSON only) and `--mode raw-ears` (loudness-matched stereo WAVs only), randomized X/Y pairing, per-level and above/below-threshold scoring, a free offline `--provider scripted` baseline, and a strict `RDAW_EVAL_OK=1` gate (exit 2) for all real-LLM providers.

5. **Tests:**
   - Rust: `crates/core/tests/analyze.rs` (`listen_in_core_says_engine_required`) and `crates/headless/tests/listen.rs` (3/3: valid non-silent stereo WAV + read-only check at 24 kHz and 16 kHz, 30 s duration cap + sample-rate validation, and MCP `ContentBlock::audio` conversion).
   - UI Vitest: new `listen` / `audioInput` / history-stripping / chip tests in `ui/src/agent/{tools.test.ts,loop.test.ts,providers.test.ts,chips.test.ts}`.
   - Offline eval check: generated 12 stimuli + `.hear.json` files to `/tmp/rdaw-abx-test-stimuli`, verified `node evals/hearing-abx.mjs --mode text-ears --provider scripted --condition all --trials 10` (`hats_snare_90` & `groove_90`: 100% above-threshold accuracy, 100% below-threshold `not_audible`, `pass: true`), and verified real-LLM refusal (`exit=2`) without `RDAW_EVAL_OK=1`.

## How it was tested

- Ran `bash scripts/check.sh --fast` on branch `gemini/hearing-step5`:
  - `fmt`: ok
  - `clippy --workspace --all-targets -- -D warnings`: ok
  - `rust tests`: all passed (including `rdaw-headless/listen` 3/3, `rdaw-core/analyze`, `rdaw-headless/rdaw_headless` 102/102)
  - `schema freshness`: ok
  - `ui typecheck`: ok
  - `vitest`: 78/78 files, 881/881 tests passed
  - `agent vs headless`: 13/13 passed
  - Exact result line:
    `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`

## What was NOT done or checked, and known risks

- **Real-LLM evals (`evals/hearing-abx.mjs` with Anthropic/Google/OpenAI/OpenRouter)** were NOT run (per `AGENTS.md` Rule 6 — requires Rami's explicit OK and `RDAW_EVAL_OK=1`).
- **External MCP client audio forwarding:** `rdaw-headless --mcp-stdio` / HTTP MCP emits standard MCP `ContentBlock::audio` (`type: "audio", mimeType: "audio/wav", data: <base64>`), but whether a given external MCP host forwards audio blocks to its underlying model depends on that client.
- **Playwright e2e** was skipped (no UI layout/interaction changes; `scripts/check.sh --fast` was run per `AGENTS.md` Rule 3).
- **Windows / `src-tauri` build** was not checked (WSL cannot build `src-tauri`).
