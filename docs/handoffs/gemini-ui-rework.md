# Handoff: Gemini UI Rework (`gemini/ui-rework`)

## What changed and why
Reworked the RamiWebDAW UI (strictly UI-only, zero Rust/core changes) to match Rami's target screenshot (`screen.png`) using existing `Command`/`Query` parity paths while dropping AI-invented features that don't exist in core or Phase 0:

- **Obsidian neon-dark studio theme** (`ui/src/theme.css`, `ui/src/app.css`):
  - Updated palette to deep obsidian surfaces (`#090b10` / `#0f121a` / `#161b28` / `#1e2436`) with luminous cyan (`--accent`), violet AI (`--accent-ai` / `--accent-ai-bright`), emerald (`--accent-emerald`), amber (`--accent-amber`), and crimson (`--danger`) accents plus `--font-mono` for tabular readouts.
  - Styled Step Sequencer, Mixer strips/meters, History Scrubber footer, and elevated popovers/context menus consistently.
- **Top Transport Bar** (`ui/src/App.tsx`, `ui/src/store.ts`):
  - Added waveform brand emblem, recessed LCD position pill (`01.01.000 BAR` + playhead bar), grouped transport controls (cyan Play pill, crimson Rec, Loop, Metronome), grouped Tempo + **Key** root/scale selectors wired to the existing `set_key` command (`project.key` mirrored in `store.ts`), and violet gradient `Agent` toggle.
  - Preserved Undo/Redo, Export, Share, BranchPicker, and Settings in compact bar clusters.
- **View Tabs** (`ui/src/ViewTabs.tsx`):
  - Restyled as an underline-accented tab bar with `aria-hidden` keycap hints (`F5`, `F6`, `F7`, `F9`) so accessible button names remain exact.
- **Left Browser** (`ui/src/Browser.tsx`):
  - Added `Browser` | `Plugins` tabs (all sections remain visible on default `Browser` tab; `Plugins` focuses VST3 plugins), dashed `Import Audio File` dropzone card, `Core Instruments` header with ready-count and active `LOADED` pill on the selected track's instrument, and `VST3 Plugins & FX` with inline `Find my plugins`/`Rescan` action and violet `Inst` / amber `Effect` pills.
- **Playlist & Energy Lane** (`ui/src/Playlist.tsx`, `ui/src/AutomationLane.tsx`):
  - Styled the Energy lane with a glowing violet curve + SVG gradient area fill and purple `+ Fill Branch` button.
  - Track headers and clips inherit `--track-N` color accents (translucent tinted clip fills, bright borders, luminous playhead).
  - Added `ClipNotes`, a lightweight inline SVG mini piano-roll preview rendered inside pattern clips from `project.patterns`.
- **Instrument Panel & Rotary Knobs** (`ui/src/Knob.tsx`, `ui/src/InstrumentPanel.tsx`):
  - Added reusable SVG rotary `Knob` component (drag up/down or left/right to preview locally, commits once on release for Loro history hygiene) with role-based accent rings and an underlying native `<input type="range">` for keyboard/a11y/test compatibility.
  - Replaced `ParamSlider` and `PadSlider` range inputs with `Knob`, and added a `QUICK PADS` switcher bar for Sampler Kit tracks.
- **Context Menu & Settings Polish** (`ui/src/ContextMenu.tsx`, `ui/src/HistoryScrubber.tsx`, `ui/src/app.css`):
  - Deferred `ContextMenu`'s scroll-to-close listener by one animation frame and passed `{ preventScroll: true }` on initial focus so scrolling a right-clicked item into view doesn't immediately dismiss the menu; clamped menu coordinates to the viewport.
  - Added `scroll-margin-bottom` on `.settings-field` so newly revealed Settings rows (`mcp-token`) scroll cleanly inside the viewport.
  - Updated `HistoryScrubber` canvas palette constants to match the obsidian theme.

### Intentionally dropped (AI-invented in `screen.png`, not in core/Phase 0)
- macOS window traffic lights, `PRO v4.8` badge, fake `2.4ms ASIO` / `CPU 14.2%` / `RAM 1.8 / 16 GB` readouts.
- `AI Vault` browser tab and `Elena's Shared Cache` card.
- `AI Garage Texture` audio-generation clip and fake clip property badges (`Transient Sync`, `Velocity Dynamics`).
- Non-existent pad controls (`REV`, `Zero-Cross`, `Velocity Curve`, `Open Advanced Matrix`).

## How it was tested
Ran the full `scripts/check.sh` in the worktree (`/home/ramigb/code/ramiwebdaw-gemini-ui-rework`):
- `cargo fmt --all -- --check`: passed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `cargo test --workspace`: passed
- `scripts/check-schema.sh`: passed
- `npm run typecheck`: passed
- `vitest`: `Test Files  64 passed (64)` / `Tests  761 passed (761)` (including `parity.lint.test.ts`, `rawError.lint.test.ts`, `a11y.iconButtons.test.tsx`)
- `evals/turns.mjs`: all 13 scripted agent-vs-headless turns passed
- Playwright e2e: `37 passed (7.0m)`
- Final line: `check.sh: OK`

## What was NOT done / known risks
- **Windows / Tauri build not run** (WSL cannot build `src-tauri`); Rami should pull `gemini/ui-rework` (once merged) and visually inspect `npm run tauri dev` on Windows, including WebView2 rendering of CSS `color-mix()` and SVG `drop-shadow` filters on clips/knobs.
- **Interactive visual inspection on real audio projects:** automated Playwright e2e stories passed at 1280×720, including hit-testing context menus and viewport checks, though no new standalone visual screenshot diff test was added.
- **Note on `docs/product.md` / `CLAUDE.md` visual rules:** `theme.css` moved from "flat (no gradients, no shadows), one accent color" to the multi-accent obsidian/glow aesthetic requested by Rami for this rework; `CLAUDE.md` was not edited per `AGENTS.md` Rule 5.
