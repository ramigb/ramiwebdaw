# Handoff: right-drag eraser (`devin/right-click-eraser`)

## What changed and why

Holding the right mouse button and dragging over notes now works as an eraser in both pattern editors:

- Piano roll: right-clicking a note still removes it, and dragging the right button across notes collects everything intersecting the pointer path. The erase preview hides those notes during the gesture and commits one `remove_notes` on release.
- Step sequencer: a plain right-click still opens the per-step editor. Once the pointer moves enough to become a drag (or crosses into another cell), on-cells under the pointer path are previewed as off and committed as one `remove_notes` on release. Polymeter cells erase every repetition represented by that cell, matching `toggle_step` semantics.
- Native browser context menus stay suppressed, including the platform difference where Linux fires `contextmenu` on right-button down and Windows fires it after right-button up.
- Tooltips now tell first-time users that right-drag erases.

## How it was tested

Targeted verification only, per Rami's fast-iteration override:

- `npm run typecheck` — passed.
- `npx vitest run src/PianoRoll.test.tsx src/StepSequencer.test.tsx --reporter=dot` — **2 files / 48 tests passed**.
- `RDAW_E2E_HEADLESS_BIN=/home/ramigb/code/ramiwebdaw/target/debug/rdaw-headless npx playwright test e2e/piano.spec.ts -g "right-drag erases"` — **1 passed** against the real Chromium UI and headless engine. This checked both editors, engine truth, and exactly one history entry per erase gesture.
- `git diff --check` — passed.

`scripts/check.sh` was **not** run; the full gate is intentionally skipped during this fast-iteration phase.

## What was not done / known risks

- No Windows/Tauri validation; WSL cannot build `src-tauri`. Rami should pull and test on Windows as usual.
- No real-LLM evals were run.
- The step-sequencer hit path uses `document.elementFromPoint` sampling so fast drags do not skip rows; unit tests use event targets because jsdom has no real layout, while the Playwright test covers the real browser path.
