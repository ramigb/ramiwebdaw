# Handoff: `gemini/pattern-length`

## What changed and why
- **Piano Roll pattern length control (`ui/src/PianoRoll.tsx`)**:
  - Added a `Steps` numeric input (`data-testid="piano-pattern-length-input"`, 1–1024 steps) and a live bar count readout (`data-testid="piano-pattern-bars"`, e.g. `1 bar`, `2 bars`) to `.piano-toolbar`, matching Step Sequencer's pattern length control.
  - Dispatches `set_pattern_length` with `resize_clips: true` so growing/shrinking the pattern updates its playlist clips in the same undo step, and reverts the field on error or in read-only history preview mode.
  - Guarded `PianoRoll`'s `onKeyDown` with `if (typing) return;` so pressing `Backspace`, `Delete`, `Ctrl+A`, or `Ctrl+D` while focused in the Steps input (or any other toolbar/performance input) does not delete/duplicate/select notes.
- **Playlist upper-right vs lower-right corner handles (`ui/src/Playlist.tsx`, `ui/src/app.css`)**:
  - Split the right edge of pattern clips into two 8 px corner grab zones:
    - **Upper-right corner** (`data-testid="playlist-clip-${id}-edge-r"`, `.edge-r-upper`): loops/trims the clip (`trim_clip`) while keeping the pattern length unchanged.
    - **Lower-right corner** (`data-testid="playlist-clip-${id}-edge-r-pattern"`, `.edge-r-pattern`): expands/shrinks the pattern length itself (`set_pattern_length` with `resize_clips: true`), aligned to 16th-note step multiples (`240` ticks) within `[240, 245760]`.
  - When dragging a pattern clip that was previously trimmed/looped to a custom length (`clip.len !== pattern.length_ticks`), wraps `set_pattern_length` + `trim_clip` in a single `begin_tx`/`end_tx` transaction (`label: "Resize pattern"`) so both pattern and clip land at the dragged length in one undo step.
  - Added a local `patternLenPreview` signal wired into `loopMarks` and `ClipNotes` so dragging the lower-right corner previews the expanded pattern cleanly without showing spurious loop marks or repeated notes before release.
  - Added subtle hover corner brackets in `ui/src/app.css` (cyan top-right for loop/trim, bright bottom-right for resize pattern) and shifted `.pl-clip-stack` and `.pl-clip-link` from `right: 3px` to `right: 10px` so the corner handles are never blocked by clip badges.
  - Audio clips keep their single full-height right trim edge unchanged.
- **Tests (`ui/src/PianoRoll.test.tsx`, `ui/src/Playlist.test.tsx`, `ui/e2e/playlist.spec.ts`)**:
  - Added unit tests for Piano Roll `set_pattern_length`, bar readout, invalid input revert, and `Backspace` safety inside the input.
  - Added unit tests for Playlist lower-right corner pattern resizing (both matching-length clips and previously trimmed/looped clips) and preview loop-mark suppression.
  - Added a live-engine Playwright test in `ui/e2e/playlist.spec.ts` covering setting pattern length in Piano Roll, expanding pattern length via the Playlist lower-right corner, and looping via the Playlist upper-right corner.

## How it was tested
- `./scripts/check.sh --fast`:
  - `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
  - Vitest: `78 passed (78)` test files, `924 passed (924)` tests
- `cd ui && npx playwright test e2e/playlist.spec.ts`:
  - `3 passed (25.7s)`

## What was NOT checked / known risks
- Did not run the full Playwright suite (`scripts/check.sh` without `--fast`) or the Windows Tauri desktop build (not available on WSL).
- Hover visual polish of the corner brackets on very narrow clips (e.g. 1-step clips when zoomed far out) was not visually inspected in a desktop window; at narrow widths, `.pl-clip-stack` (`right: 10px`) may sit close to the clip's left edge, though the right-edge corner handles remain unobstructed.
