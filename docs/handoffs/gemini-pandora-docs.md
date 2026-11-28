# Handoff: Pandora Documentation & Docs-Only `check.sh` Rule (`gemini/pandora-docs`)

## What changed and why

1. **Added comprehensive Pandora documentation ([`docs/pandora.md`](../pandora.md)):**
   - Written for both **humans** (musicians, DSP authors, contributors) and **LLMs / AI agents** (in-app agent, Claude Code, Codex, MCP clients).
   - Covers:
     - Overview & philosophy (`EffectKind::Pandora`, pure-Rust `rdaw-pandora` crate, Loro persistence, parity).
     - Human guide to the Mixer FX dock, Pandora Workstation UI (auto-generated rotary `Knob` rack, live telemetry pill, Library Load/Save bar, side-by-side code editor, chain pills), Playlist automation, and local library storage (`$RDAW_PANDORA_DIR` / `<app data>/ramiwebdaw/pandora/`).
     - Complete Pandora DSP language specification verified directly against `crates/pandora/src/{lexer,ast,parser,compiler,vm,examples}.rs`: execution model (`fn init()` / `fn process(in_l, in_r)`), lexical rules, top-level declarations, control flow, operator precedence & edge cases (`%` vs Euclidean `mod`), built-in constants/globals, and every math/audio/delay/STFT (`fft`/`ifft`) built-in with exact domain clamps.
     - Annotated tour of the 4 built-in starter programs plus practical DSP cookbook recipes.
     - Runtime architecture, zero-allocation guarantees, ~15 ms raised-cosine hot-swap crossfade, hard compile/VM caps, safety guardrails (`FuelExceeded`, `StackOverflow`, `UnstableOutput`, soft-clipping knee/ceiling), and `TelemetrySnapshot` schema.
     - Full LLM/Agent/MCP playbook: exact Command & Query table, recommended agent iteration loop, common authoring pitfalls, and a compact copy-pasteable LLM Reference Card.
2. **Linked Pandora docs from [`README.md`](../../README.md):**
   - Added Pandora programmable DSP effects with a link to `docs/pandora.md` in the Mixer features bullet.
3. **Updated [`AGENTS.md`](../../AGENTS.md) and [`CLAUDE.md`](../../CLAUDE.md) (per Rami's explicit request):**
   - Added the exception to Rule 3 / Workflow: don't run `scripts/check.sh` when changes don't involve source code and only touch assets or markdown/HTML repo files.

## How it was tested

- Cross-checked every syntax rule, built-in function, domain clamp, constant, cap, fault condition, crossfade parameter, and JSON tool schema directly against the implementation in `crates/pandora`, `crates/core`, `crates/engine`, `crates/headless`, and `ui/src/PandoraControls.tsx`.
- `scripts/check.sh`: intentionally skipped per the new docs-only rule requested by Rami (markdown-only changes; no source code touched).

## What was NOT done / known risks

- No automated tests or builds were run (markdown-only diff).
- Keep `docs/pandora.md` updated if future Pandora work adds new built-ins, raises VM/FFT limits, or introduces a JIT backend.
