# Handoff (end of cycle 59)
Current: M16 (board header still says M1 because of old low/med cards; ignore).
M16 done-when status:
- exported WAV sample-identical to offline render: PASS (crates/headless/tests/export_mix.rs, C-330)
- MCP-only drums+808+chords beat → WAV, every track audible: PASS (crates/headless/tests/mcp_beat.rs, C-293)
- MP3 duration ±1 frame: not built (C-331)
- installer: config done (C-337), Rami builds on Windows (docs/windows-check.md M16)
- hero evals on Claude + 1 other: wrapup §6.4, needs Rami's OK
- check.sh green: last full run c59 round 1 (target/check-c59.log). Round 2 (C-293 test, C-332 UI) verified per-spec only
  (mcp_beat, vitest all, tsc, Playwright export+first-time+multiplayer). RUN FULL check.sh FIRST next cycle.
New high card C-346: no Save/Open project in the UI at all (save_project was agent-only; ExportPanel has its own save field as a stopgap). Do it in M16.
Next 3: C-331 mp3 (engineer, cargo; optional default feature 'mp3', run milestones-check M1 after) ∥ C-346 Save/Open UI (frontend, vitest only, Playwright later)
  → then C-333 MCP HTTP, C-334/C-335 Settings, C-336 polish, C-338 M16-check.
Open M15 med/low: C-341 display names, C-342 remote edit highlights (likely needs core: who edited what), C-344 net tests.
Gotchas:
- fake.ts export_mix accepts relative paths even when unsaved and has no save_project handler: ExportPanel tests mock the error. C-346 should add a fake save_project/open_project.
- export.spec.ts exports a silent default project ("The mix is silent"): fine for now; C-336 polish could make the story click a few steps first.
- Background check.sh notification always says exit 0: read the exit= line.
- Devin workers use absolute log paths.
