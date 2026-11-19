# Handoff (end of cycle 1)
Milestone M0: C-1, C-2, C-3 done. Done-when items passing: 0/3 (property tests = C-4, Playwright = C-9, MCP smoke = C-6).
Built: crates/core has ProjectDoc (doc.rs), Command/Query (command.rs, wire `{"cmd":..,"args":{}}` / `{"query":..,"args":{}}`), Core dispatch (core.rs) with Loro UndoManager, begin_tx/end_tx, dir-based save/open (`<dir>/project.loro`).
Next cards, in order:
1. C-4 property tests (proptest). Test through Core/ProjectDoc, not raw_doc(): add a real sync surface (export_updates(from vv), import_updates, fork) to ProjectDoc/Core for the two-peer + fork/merge tests (M15 reuses it). Also assert N commands → N list_history entries, incl. the same command twice in a row (Loro may merge back-to-back changes).
2. C-7 (a) UI scaffold: SolidJS + Vite + TS, theme tokens, docked placeholders, Transport interface + fake, vitest. NOT WsTransport/tempo/undo (moved to C-27). Must come before C-5 (types.ts needs ui/ + npm json-schema-to-typescript).
3. C-5 schema export (schemars on Command/Query, rdaw-headless --dump-schema → ui/src/gen/tools.json + types.ts, staleness check, parity test).
Then C-6 (ws + mcp-stdio), C-27, C-8, C-9, C-10.
Gotchas:
- Devin's gate refuses `bash scripts/check.sh`; workers run its 3 steps instead. I verify by running check.sh myself (≈2-3 min now): cheaper than a qa dispatch.
- Rule followed: parallel tasks may not install deps, so cargo-dep cards and npm-install cards run in sequence.
- Core::dispatch returns DispatchOk{value, changed}; WS layer should push a project-changed event when changed=true.
- Undo is session/peer-scoped: after open_project, older edits are not undoable (expected).
- For the M0 review note to Rami: Devin's gate refuses `bash scripts/check.sh` (all of scripts/), which will hurt as check.sh and milestones-check.sh grow. Only he can change .epoptes/devin.json.
