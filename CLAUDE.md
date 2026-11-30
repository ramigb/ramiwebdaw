# RamiWebDAW: rules for build sessions

> **Not Claude? These rules apply to you too.** Read `AGENTS.md` first: your own branch and folder, `scripts/check.sh --fast` before every commit, never merge or push, leave a handoff note.

Read before working: `docs/product.md` (what), `docs/architecture.md` (how), `docs/milestones.md` (order + done-when). `docs/idea.md` is the original brain-dump. `product.md` wins over it.

## Non-negotiables
- **Parity:** every user action is a `Command` in `crates/core`. The UI never changes project state any other way. A new feature = a new command (with an LLM-friendly doc comment) → it automatically becomes an agent and MCP tool. No UI-only features.
- **State lives in the Loro doc in Rust core.** The UI holds a read-only mirror + gesture previews only. Commit continuous gestures once, on release.
- **Explore, don't edit:** rewrites add an alternative to the stack. History is append-only (restore = new ops).
- **Remote ops and blobs are untrusted:** validate at materialize, never panic.
- Exported taste profiles must never contain paths, file names, or peer IDs.
- **Audio thread:** no allocation, locks, I/O, or logging.
- **Non-destructive audio:** never modify source audio files.
- **No floating windows**, with one exception (Rami, 2026-11-25): a VST plugin's own window. Docked panels only. Dark, calm, compact obsidian look: cyan accent, violet for AI, soft glows only where they mark state (Rami, 2026-11-26) (4 px grid, `theme.css` tokens, Inter, `lucide-solid` icons).
- **A first-time user must be able to use it** (product.md §4.11): every feature reachable through visible controls from the default project, a visible next step, never a tool/JSON error on screen. Menus and popovers must not be clipped by a panel (portal + `position: fixed`; hit-test them in Playwright).
- Tool errors must tell an LLM how to fix the call (list valid IDs/ranges).

## Workflow
- Work on the current milestone in `docs/milestones.md`, in order.
- `scripts/check.sh --fast` must pass before every commit; also run any Playwright spec you added or touched on its own. The full `scripts/check.sh` (with Playwright, ~10 min) runs once a day and before every merge (Rami, 2026-11-29). (Don't run `scripts/check.sh` when the changes don't involve source code and only touch assets or markdown/HTML repo files). Add tests with every feature (offline render for sound, Playwright for UI stories written as first-time-user stories).
- Regenerate `ui/src/gen/` after changing commands (`rdaw-headless --dump-schema`). Never hand-edit it.
- Changing the architecture? Log it under "Deviations" in `docs/architecture.md`.
- **Real-LLM evals (`evals/`) cost quota/money: never run them without Rami's explicit OK** (state calls × model first).
- **Before every release** (Rami, 2026-11-30): bump the version (`src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, its line in `src-tauri/Cargo.lock`), then check `README.md` and `site/` for the old version number and features that changed (`rg -n "<old version>" README.md site/ docs/`), and add a plain "What's new" to the draft release notes. Same checklist sits at the top of `.github/workflows/release.yml`.
- Machine facts (which OS builds what, other checkouts, test devices) are in `AGENTS.local.md` (gitignored; see `AGENTS.md` "This machine"). Rami checks the desktop app on Windows per milestone.

## Several agents, one reviewer
- Other agents (Gemini, Devin, Codex, ...) follow `AGENTS.md`: each works on `<agent>/<topic>` in its own worktree and leaves `docs/handoffs/<agent>-<topic>.md`.
- Claude is the reviewer. When Rami says "review `<branch>`": read the handoff and the whole diff against these rules, run the full `scripts/check.sh` yourself, fix small things, list bigger ones for Rami to pass back, and merge only when clean (with Rami's OK). Then remove the worktree.
- Push to GitHub only on Rami's OK. How other checkouts get commits (and whether a local commit is enough for a test) is in `AGENTS.local.md`.
