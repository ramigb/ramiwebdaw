# AGENTS.local.md (template)

Copy this to `AGENTS.local.md` (gitignored) and fill it in. Agents read it for facts about this machine.
Keep secrets out of it anyway: API keys belong in the app's settings or a `.env`.

## Main clone
- Path: `<where agents work, e.g. ~/code/ramiwebdaw>`. Worktrees go next to it: `../ramiwebdaw-<agent>-<topic>`.
- OS: `<Linux / WSL / macOS / Windows>`

## What builds here
- `scripts/check.sh`: `<yes/no>`
- `src-tauri` (the desktop app): `<yes/no, and where it is built instead>`

## Other checkouts
- `<e.g. a Windows checkout at D:\...; it fetches from the main clone, so a local commit is enough for a test>`

## Reaching the human
- `<optional: how to notify them when blocked, e.g. .epoptes/bin/notify.local.sh>`
