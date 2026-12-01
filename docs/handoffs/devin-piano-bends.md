# Handoff: piano-roll performance editing (`devin/piano-bends`)

## What changed and why

The agent could already write note performances, but the piano roll only showed a violet mark and the Performed/Flat switch. This branch makes those gestures visible and hand-editable without adding any engine or command surface.

- `ui/src/openPattern.ts` now keeps validated per-note `NotePerformance` gestures from `get_pattern`, not just note ids. Curve points, vibrato, shift and gate are checked against the core ranges; malformed entries/fields are skipped and cannot throw while materializing untrusted project state.
- `ui/src/PianoRoll.tsx` draws each performed note's pitch path over the note when performance playback is on: bend plus the same phase-integrated vibrato math as the engine, in cents at 100 cents per key row, starting at the shifted onset and spanning the gated length.
- Added a docked 108 px Performance lane above the velocity lane. For one selected note it shows the bend curve/points (AI violet) and expression curve/points (cyan), scroll-synced with the grid. Users can drag points with live preview, double-click empty lane space to add a point, and right-click a point to remove it. Drags commit exactly one `set_performance` on release; add/remove/clear are individual undoable commands.
- Added small vibrato number fields (rate, depth, delay) and a Clear button for the selected note. Clear sends `gestures: null` as required.
- UI-side writes are normalized to the core caps before dispatch: at most 32 curve points, curve times 0–12000 ms, bend ±2400 cents, expression 0–1, vibrato rate 0.5–12 Hz, depth 0–200 cents, delay 0–12000 ms. Curve-time edits also preserve point ordering.
- `ui/src/app.css` lays out the extra lane in the existing docked piano grid; no floating UI.
- No engine/audio changes and no new commands. `ui/src/transport/fake.ts` needed no change; the fake/headless drift harness passes as-is.

## How it was tested

Targeted tests:

- `cd ui && npm run typecheck` — passed.
- `cd ui && npx vitest run src/openPattern.test.ts` — 12/12 passed (good, missing and malformed performance replies).
- `cd ui && npx vitest run src/PianoRoll.test.tsx` — 39/39 passed, including bend drag preview/commit, double-click add, right-click remove, vibrato depth, and Clear sending `gestures: null`.
- Isolated Playwright run (custom ports because another agent's run owns the defaults):
  `RDAW_E2E_WS_URL=ws://127.0.0.1:18766 RDAW_E2E_WS_PORT=18766 RDAW_E2E_WS_B_PORT=18767 RDAW_E2E_VITE_PORT=15174 RDAW_E2E_SCRATCH_SUFFIX=-perf RDAW_E2E_HEADLESS_BIN=/home/ramigb/code/ramiwebdaw/target/debug/rdaw-headless npx playwright test e2e/performance.spec.ts`
  — `2 passed (24.8s)`.
  The new story verifies a visible violet pitch path on the grid, drags a bend point in the lane, reads the changed bend back through `get_pattern`, presses Ctrl+Z, and verifies the original curve is restored. It saves `ui/test-results/screens/M14.5/performance-lane.png` plus a full-page screenshot.

Commit gate run:

```text
check.sh: OK (fast mode; Playwright skipped, not a commit gate)
```

That fast run included all Rust test lanes, schema freshness, UI typecheck, `78 passed` vitest files / `904 passed` tests, and all agent-vs-headless harness rows (`PASS fake_matches_headless` included).

## What was NOT done / known risks

- Full `scripts/check.sh` (all Playwright specs) was not run: a separate active Codex Playwright run currently owns the fixed default e2e ports 8766/8767/5174, and I did not disrupt another agent's server. The touched spec was run by itself on isolated ports and passed.
- Windows/Tauri was not built or tested (per `AGENTS.local.md`, src-tauri does not build in WSL).
- The Performance lane is always present in Piano view, so it takes vertical space even before a note is selected; it shows a short instruction in that state.
- The bend lane chooses its visible cents range from the selected note's curve/vibrato depth (minimum ±120 cents), so very small gestures are easy to grab but the scale changes as larger gestures are created.
- Real-LLM evals were not run.
- The brief did not exist in the `claude/player-2` base tree; `docs/tasks/devin-piano-bends.md` was copied from `c2e9ec3` and only its Status line was changed to `review`.

## Review fix (Claude, 2026-12-01)

The 720p blocker is fixed: the Performance lane no longer adds a row. One docked lane sits under the grid; its vertical label is a switch (**Velocity** ⇄ **Performance**). Velocity is the default, so a plain pattern's grid is the same height as on `main`. The vibrato fields moved out of the toolbar into the Performance lane, so selecting a note never wraps the toolbar. Tests click the switch first; `performance.spec.ts` also checks the grid keeps its height. `piano.spec.ts` (incl. :323) and `performance.spec.ts` pass.
