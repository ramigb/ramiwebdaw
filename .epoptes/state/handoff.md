# Handoff (end of cycle 37)
Current: M12 (stem splitting). M12 done-when: ONNX vs reference ≥ 0.99 PASS (1.00000, C-231) · drums corr ≥ 0.8 PASS · cancel leaves nothing PASS (headless + Playwright C-237) · eval exists PASS · hero 4 scripted plan: FAIL (2 of 16 kick markers ~25 ms early) → C-239.
C-236 IS IN THE STASH: `stash@{0}` "c37 C-236 hero4 plan: pop before verifying C-239" (ui/src/agent/scripted.ts +repeat/delayMs, scripted.test.ts, plans/hero4.ts +test, evals/turns.mjs hero4 case + exact skip warning). vitest 104/104 + tsc + prettier were green. `git stash pop` it after C-239's worker, NEVER drop it. Commit C-236 + C-239 together once turns + check.sh are green.
Next:
0. check.sh on clean HEAD 7a52fc7: OK (target/check-c37b.log, 14 Playwright incl. stems.spec).
1. C-239 (engineer, cargo): brief REWRITTEN (short energy window; real stem fixture at ~/.local/share/ramiwebdaw/fixtures/hero4-drums-stem.wav) at .epoptes/run/briefs/C-239.md — energy-based merge of in-gap onset candidates in onsets() (bpm path untouched). Tried and failed in c37: "stronger flux wins" (breaks headless render_analyze: kick body replaces attack) and "2× flux" (log flux, ratio too small). Old diff: .epoptes/run/briefs/C-239.prev.diff. After the worker: git stash pop, build headless, run turns.mjs (PASS hero1 + hero4), then check.sh, then commit C-236 + C-239.
2. Then `bash scripts/milestones-check.sh M12` → expect PASS (C-238 filled it; see target/ms-M12-c37.log), then the M12 critic (≤ 20 tool calls), then milestone event + notify.
3. Then C-227 DirectML (med), C-226, then C-23 M13-plan.
Facts:
- hero4 plan uses auto_slice sensitivity 0.1 (stem bleed at 0.5 = many extra slices). With an in-gap fix + 0.1, hero4 passed in c37 (target/c239-exp-turns.log).
- Demucs reference: scripts/demucs-reference.sh (idempotent, venv + fixture in ~/.local/share/ramiwebdaw). Deterministic bytes.
- stems.spec.ts takes ~2.7 min (one split ~15 s + cancel).
Gotchas: Devin sandbox refuses turns.mjs/Playwright/bash scripts → orchestrator runs them. One check.sh ≈ 25 min.
