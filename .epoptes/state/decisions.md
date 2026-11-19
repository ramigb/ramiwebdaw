# Decisions
Append-only. Each entry: date · decision · why. To change one, add an entry that supersedes it.

## 2026-11-19 · Kickoff (from the interview with Rami)
- Open-ended run (goal.json timebox.total_min null, a new Epoptes mode): no time box; progress = milestones done + done-when tests passing · Rami wants focus on progress and parity, not time
- One job covers all of Phase 0, M0→M16 · Rami's choice
- Pause for Rami's review after M0 only; other milestones continue straight on, each sends a Telegram "Windows check ready" · the Loro foundation is the riskiest decision
- Team: orchestrator Claude Opus/high; engineer + frontend Devin SWE-2 High; helper Devin GPT-6 Luna medium; qa Devin GPT-6 Luna low; critic Claude Opus/high at milestones · Rami's choice
- Devin out of usage → block + wait, no fallback engine · Rami's choice
- No per-cycle budget cap; soft cap 60 min, timeout 120 min · Rami's choice; Rust builds are slow
- Repo lives in WSL at ~/code/ramiwebdaw (git checkpoints, never pushed); Rami's Windows side clones it for checks · /mnt/d was slow and flaky in past runs
- One heavy process (cargo or Playwright) at a time · 7 GB RAM in WSL; past runs flaked with parallel builds
- cpal (audio device I/O) behind a cargo feature enabled only by src-tauri; Linux tests use the offline/null device · WSL has no ALSA dev headers and tests must not need audio hardware
- Approval list: money/paid APIs/real-LLM evals, non-AGPL-compatible deps, docs/product.md changes, sending anything out (Telegram + package/model downloads pre-approved) · Rami's choice
- Milestone ids M0..M16 match docs/milestones.md; scripts/milestones-check.sh takes an optional milestone id and is the progress gate (D2)
