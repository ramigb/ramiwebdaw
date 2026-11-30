# Agent Studio — Codex handoff

Branch: `codex/agent-studio` (from `main` at `8942ec1`).

## What changed

- An optional chat-first Studio layout of the existing app. The regular DAW remains the default. One mounted AgentPanel retains its composer, model config, running turn, chat history and provider across layout changes.
- Listen to the actual project from chat or the session panel; real playback position, tempo, key, tracks and branch come from the core mirrors. Inspect recent real history moments, listen to them read-only, restore a moment or return to now.
- A small native Solid renderer for a bounded A2UI v0.9.1 Basic catalog subset (Text, Card, Row, Column, Button). The Studio prompt advertises it to API and CLI agents. Assistant JSONL blocks are validated (limits, known catalog, reachable acyclic tree, allowed event) before rendering. The only event fills the user-controlled composer; commands, undo and persistence use the existing path.
- Added deterministic unit/integration tests and a scripted-provider Playwright story. No Rust changes or new runtime dependencies.

## Verification

- `scripts/check.sh --fast`: **check.sh: OK (fast mode; Playwright skipped, not a commit gate)**. All Rust test lanes, schema freshness, UI typecheck, 78 Vitest files / 875 tests, scripted agent vs headless checks passed.
- `cd ui && npx playwright test e2e/agent-studio.spec.ts`: **1 passed (19.8s)** against the real headless core. Also reproduced the complete flow directly in Chromium with a real headless instance.
- Final `npm run typecheck` and `npm run build` passed. Reviewed empty and populated Studio layouts in Chromium.
- This Linux environment needed its pinned Rust, XCB link library, Chromium and pinned ONNX runtime installed. The fast suite reported missing local model assets and skipped the corresponding optional hero4/hero6 model exercises; no paid real-LLM evals were run. The dedicated browser story passed with the ONNX library installed.

## Not done / review risks

- This is a bounded A2UI protocol adapter, not full A2UI SDK conformance. No dynamic data model bindings, custom sliders, remote images, full catalog, or automatic command execution.
- The inline player explicitly refers to the current editable project; historical versions use the real core preview instead of fabricated waveform/audio files. Existing Project menu handles new/open/save; there is no new recents database.
- No Windows/Tauri manual test, paid model quality eval or full Playwright sweep. Claude should run the repository's full merge gate and check the new layout on Windows before merge.
