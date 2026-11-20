# Handoff (end of cycle 11)
Current milestone: M3 "Agent v1" (board header still says M1: only med/low M1 cards remain). M3 cards done: C-70..C-80 (all but C-81). check.sh green at 4c0aa5b (incl. new "agent vs headless" step); Playwright 4/4 at f180430.
M3 done-when status (all have passing tests, not yet in milestones-check):
- hero 3 part 1 scripted plan: evals/turns.mjs hero3_part1 + `npm run eval -- --eval hero3-part1 --provider scripted --model hero3`.
- 5-call turn = 1 undo step / Stop mid-turn = 1 step: evals/turns.mjs (real headless), in check.sh.
- parity test passes; eval evals/hero3/part1.ts exists. Playwright e2e/agent.spec.ts "agent boom-bap".
Next:
1. C-81 (helper): brief READY at .epoptes/run/briefs/C-81.md → dispatch, then run `bash scripts/milestones-check.sh M3` yourself, then critic review of M3 (first M3 commit: 553656e^ … check `git log --oneline | grep C-7`), scores line, milestone event + notify. M3 notify text must name the blind src-tauri edits: origin param (C-73), keyring get/set/delete_api_key + tauri-plugin-http + http capability scope (C-76); notes at top of src-tauri/src/lib.rs.
2. Then M4-plan (C-14): expand into 5-12 cards.
3. Med cards waiting: C-64 (engine detune ignored), C-46, C-65, C-66.
Gotchas:
- get_context now takes `full?: bool`: default is capped (~8000 chars, notes → note_count + hint) for agent injection; the UI mirror (store.ts) passes full:true. Specs comparing projects must use full:true.
- show/select are runtime Core state (get_context.view), not undoable, changed:true.
- Agent panel: scripted provider is DEV-only (dynamic import); ui/src/agent/realProviders.ts is the prod-safe provider list. vite build must not contain MockLanguageModel.
- Devin workers' shell redirects to target/ are often refused: they write logs manually. Treat their logs as claims; rerun key checks yourself.
- Don't wait on check.sh with `pgrep -f "scripts/check.sh"` (matches itself); use run_in_background and the notification.
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs. Every new-command brief must say so.
- e2e/agent specs: reset = end_tx (ignore error) then new_project.
