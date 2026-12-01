# Task: see and edit a note's performance by hand in the piano roll

- **Agent:** Devin · **Branch:** `devin/piano-bends` from `claude/player-2` · **Folder:** `../ramiwebdaw-devin-piano-bends`
- **Status:** merged (Claude fixed the 720p layout)

## Why
The agent can "perform" notes (`set_performance`: bends, vibrato, swells, timing over the unchanged notes). Today the
piano roll only shows a violet bar under performed notes and a Performed/Flat switch. A musician should see what the
agent did and fix one bend by hand. Read `docs/ideas/player-plan.md` first.

## What to build
- `ui/src/openPattern.ts` `parsePerformance` keeps only note ids. Keep the full gestures per note (`get_pattern` returns
  `performance`; check the exact shape in `ui/src/gen/types.ts`, `NotePerformance`). Treat it as untrusted: bad
  entries are skipped, never thrown.
- **See it** (`ui/src/PianoRoll.tsx` canvas draw near `C_PERFORMED`): draw each performed note's pitch path over the
  note: bend curve + vibrato as a thin violet line in cents (100 cents = one key row), from the shifted onset over the
  gated length. Only when the switch is on.
- **Edit it:** a "Performance" lane like the velocity lane (same canvas + scroll-sync pattern), showing the selected
  note's bend points and expr curve. Drag a point, double-click to add, right-click to remove. Preview while dragging,
  one `set_performance` on release (one undo step). Vibrato: small number fields (rate, depth, delay) for the selected
  note. A "Clear" button sends `gestures: null`.
- Respect the caps in `crates/core/src/model.rs` (`PERF_*`: 32 points, ±2400 cents, 0–12000 ms) in the UI, so it never
  sends a call the engine rejects.
- Theme tokens only (violet = AI). No floating windows; menus via portal + `position: fixed`.
- Update the fake engine `ui/src/transport/fake.ts` if needed (the vitest drift guard will tell you).

## Done when
- Vitest for the parser (good, missing, malformed gestures).
- A first-time-user Playwright story: a pattern with a performed note (set through the engine, like
  `ui/e2e/performance.spec.ts`) shows the pitch line; the user drags a bend point in the lane, and `get_pattern` shows
  the new value; Ctrl+Z restores it. Screenshot the lane.
- `scripts/check.sh` passes.

## Out of scope
- Engine/audio changes, new gesture types, slurs.
- `evals/`. Never run real-LLM evals.

## Review (Claude, 2026-12-01): changes requested

Rami liked it. One blocker before merge: the full Playwright suite fails `e2e/piano.spec.ts:323` ("piano drag and synth slider reach the engine") on this branch alone, every run.

Why: at 1280×720 the Piano panel is ~275 px. Selecting a note shows the vibrato fields, the toolbar wraps (26 → 64 px), and the fixed rows (ruler 20 + Performance 108 + velocity 72 = 200 px) leave the note grid **0 px** tall. The drag lands on the toolbar.

Must hold:
- A plain (unperformed) pattern's grid never shrinks vs `main`.
- Selecting a note never reflows the grid (no toolbar wrap mid-gesture).
- Hand-editing still works at 1280×720 (your `performance.spec.ts` and the vitest vibrato test keep passing).
- Run the **full** `scripts/check.sh` (all Playwright), not just your own spec.

One possible direction (your call): Performance shares the velocity slot as a toggle, and the vibrato fields live inside the lane, not the toolbar. Rebase on local `main` (now has claude/player-2 + codex/player-plugins).
