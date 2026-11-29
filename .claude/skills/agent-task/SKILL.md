---
name: agent-task
description: Hand a RamiWebDAW task to another agent (Devin, Gemini, Codex, ...) and take it back. Use when Rami wants a feature or fix built by another agent ("give this to Devin", "write a task for Gemini"), asks what agents are working on, or says "review <agent>/<topic>".
---

# Agent tasks: brief → build → review → close

Claude plans and reviews; other agents build. Everything passes through git files, so any agent and any future session can pick up where the last one left off.

| Step | Who | File |
|------|-----|------|
| 1. Brief | Claude | `docs/tasks/<agent>-<topic>.md` (Status: open), committed on `main` |
| 2. Build | agent | own worktree + branch per `AGENTS.md`, sets Status: review in its handoff |
| 3. Review | Claude | `docs/handoffs/<agent>-<topic>.md` + whole diff |
| 4. Close | Claude | merge (Rami's OK), set brief Status: merged, remove worktree |

## 1. Write the brief
Read the code it touches first, so the brief names real files and functions.
Before marking anything out of scope, `grep -rn` the ids and names you change across the whole repo, `src-tauri/` too: WSL can't build it, so nothing catches drift there (the OpenRouter brief missed the Tauri key allowlist). Sections, in this order:
- Header: agent, branch `<agent>/<topic>` and its base, folder `../ramiwebdaw-<agent>-<topic>`, `Status: open`. No size or time estimate: agents work much faster than human wall-clock habits suggest (Rami, 2026-11-29).
- **Why** (one or two lines, the user-facing reason).
- **What to build**: exact files, functions, values. Say what to verify rather than assume.
- **Done when**: the tests that prove it (unit + a first-time-user Playwright story for UI) and `scripts/check.sh` passes.
- **Out of scope**: what not to touch (always: real-LLM evals).

Keep it one screen. One task per brief. A big task is fine: split it into ordered phases, each committed with its tests and noted in the handoff.
Commit it on `main` (run `scripts/check.sh` first, as always). Then give Rami the one line to paste to the agent:

> Read `AGENTS.md`, then do the task in `docs/tasks/<agent>-<topic>.md`.

## 2. Status check ("what are the agents doing?")
`git worktree list`, `grep -H Status docs/tasks/*.md`, and `git log --oneline main..<branch>` per open branch. Report as a short table.

## 3. Review
Follow "Several agents, one reviewer" in `CLAUDE.md`. Also check the diff against the brief's **Done when** and **Out of scope**.
Small fixes: make them on the branch. Bigger ones: list them for Rami to pass back, as a numbered fix list the agent can act on.

## 4. Close
After Rami's OK: merge into `main`, set the brief's `Status: merged`, `git worktree remove ../ramiwebdaw-<agent>-<topic>`
(check `git status` there first; only ignored files like `node_modules` may be lost), and delete its `target/` if it survives.
Push to GitHub only on Rami's OK.
