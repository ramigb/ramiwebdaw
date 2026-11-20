# Handoff (end of cycle 10)
Current milestone: M3 "Agent v1" (board header still says M1: only med/low M1 cards remain there). M3 cards C-70..C-81; done: C-70, C-71, C-73, C-74, C-75, C-79. check.sh green at f884098.
M3 done-when status:
- scripted plan hero 3 part 1: PASSES via `cd ui; npm run eval -- --eval hero3-part1 --provider scripted --model hero3` (spawns target/debug/rdaw-headless) but is not yet in check.sh / milestones-check → C-78.
- 5-call turn = 1 undo step: proven in Rust (ws_agent_turn_is_one_undo_step) + TS mock (loop.test.ts); not yet agent-loop vs real headless; Stop mid-turn vs real headless missing → C-78.
- parity test: passes. Eval for hero 3 part 1: exists (evals/hero3/part1.ts).
Next:
1. C-72 (engineer, cargo): list_instruments_and_presets, list_param_descriptors (pads only), show/select runtime view state in get_context. Pair with C-77 (frontend panel, vitest only; chat via get_chat/add_chat_message, scripted provider only in DEV).
2. C-76 (engineer, src-tauri blind: keyring get/set/delete_api_key exact names from ui/src/keys.ts, tauri-plugin-http, capability). Can't compile in WSL: keep it tiny, check keyring license (MIT/Apache).
3. C-78 (tools test vs real headless: reuse evals/run.mjs scripted path + a Stop-mid-turn test; wire into check.sh), C-80 Playwright story (Ctrl+K → scripted hero3 → beat → one Ctrl+Z), C-81 M3-check.
Med cards waiting: C-64 (per-step detune ignored, engine), C-46.
Gotchas:
- c10 found: get_context returns the full Project incl. chat → fix in C-72 (card comment has details). milestones-check M0/M1/M2 still PASS after c10.
- M3 Windows-check notice must name the blind src-tauri edits: origin param (C-73) + keychain/plugin-http (C-76). Add `npx vite build` to C-77/C-80 acceptance.
- Devin workers can't run fmt/clippy --workspace/check.sh; some did run --dump-schema this time. Orchestrator always runs: cargo fmt --all; bash scripts/gen-schema.sh; bash scripts/check.sh.
- Same-value set_tempo/set_key/rename_project are now no-ops (changed:false). Specs that "set 90" on the default project change nothing.
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs tests. Every new-command brief must say so.
- Agent wire origin: top-level "origin":"agent" on WS frames / Tauri request objects. Hidden-from-model tools list lives in ui/src/agent/tools.ts.
- e2e/agent specs: reset = end_tx (ignore error) then new_project; new_project refuses while a tx is open.
- The evals runner loads TS through Vite ssrLoadModule (evals/run.mjs); never run it with a real provider (needs RDAW_EVAL_OK + Rami's OK).
