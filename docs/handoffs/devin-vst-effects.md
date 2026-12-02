# Handoff: VST effect management (`devin/vst-effects`)

## What changed and why

Mixer effect management now follows the selected mixer track instead of the pattern-editor focus, and effect chains can be rearranged directly.

- Mixer track strips are selectable. The strip name is a real pressed/unpressed control and empty strip background clicks select the track too; clicking the selected strip again clears the selection. Selection goes through the existing core `select` command and is read back from `get_context → view.selection`, so this is not UI-only state and other surfaces see the same selection.
- Browser effect clicks now add the effect to the first selected entity that is a real mixer track. With no selected track they keep the safe fallback of adding to Master.
- `move_effect` now has optional `to_track` and `copy` arguments in `crates/core`, so the same gesture is available to users, agents and MCP callers:
  - omitted `to_track` keeps the old same-strip reorder behavior;
  - a different `to_track` moves the effect between track, return and master strips;
  - `copy:true` leaves the source in place and inserts a duplicate with a fresh effect id.
- Moves and copies preserve params, bypass state, Pandora data and hosted-plugin state. A copy also copies the hosted plugin state onto the new effect id. Cross-strip moves deliberately drop automation lanes that targeted the moved effect, because lanes live on their source track; one undo step restores the move and those lanes.
- Moving or copying a sidechained compressor is validated against the post-gesture sidechain graph and rejected if it would close a dependency cycle.
- Mixer FX rows use pointer drag/drop (`ui/src/fxDrag.ts`, mirroring the sample-drag approach because HTML5 drag/drop is unreliable in the Windows webview). Dropping on another strip moves the effect; holding Shift copies it; dropping within the same strip reorders it. The drop dispatches exactly one `move_effect` command on release.
- The fake transport mirrors the new command semantics so UI/agent tests do not drift from headless behavior.
- Generated schema/types were regenerated with `scripts/gen-schema.sh`; they were not hand-edited.

## How it was tested

Targeted runs during development:

- `cargo test -p rdaw-core --test mixer` — 25/25 passed, including cross-strip plugin move state/undo, copy cloning state, sidechain-cycle rejection, and automation-lane drop/undo coverage.
- `cd ui && npx vitest run src/Mixer.test.tsx src/Browser.test.tsx` — 54/54 passed, including strip selection, cross-strip drag move, Shift-copy, same-strip reorder, and Browser targeting selected track/Master.
- `cd ui && npm run typecheck` — passed.
- `cd ui && npx playwright test e2e/mixer.spec.ts --workers=1` — 3/3 passed, including the first-time-user story that selects a mixer strip, drags an effect across strips, Shift-copies it and reorders it.

Commit gate run:

```text
check.sh: OK (fast mode; Playwright skipped, not a commit gate)
```

That fast run included fmt, clippy, all Rust test lanes, schema freshness, UI typecheck, `78 passed` vitest files / `911 passed` tests, and all agent-vs-headless harness rows (`PASS fake_matches_headless` included).

## What was NOT done / known risks

- The full `scripts/check.sh` Playwright suite was not run; the touched `e2e/mixer.spec.ts` was run by itself and passed.
- Windows/Tauri was not built or tested here (`src-tauri` does not build in this WSL checkout). Rami should pull/build on Windows for the real desktop check.
- I did not manually exercise a real third-party VST window while dragging. The document/plugin-state behavior is covered in core tests, and the host keys live plugin instances by effect id: moves keep the id/instance, copies load a fresh instance for the new id with the copied state.
- As before, stock-effect live DSP state is only carried within the same bus by the engine. Moving a stock effect to another strip can reset runtime tails/envelopes even though all document state travels; hosted plugin instances are keyed by effect id.
- Cross-strip moves intentionally drop automation lanes targeting the moved effect. This is documented in the command text and covered by tests, but it is a product decision worth confirming.
- Real-LLM evals were not run.
