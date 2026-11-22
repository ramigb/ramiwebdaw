# Handoff (end of cycle 37)
Current: M12 (stem splitting). M12 done-when: ONNX vs reference ≥ 0.99 PASS (1.00000, C-231) · drums corr ≥ 0.8 PASS · cancel leaves nothing PASS (headless + Playwright C-237) · eval exists PASS · hero 4 scripted plan: FAIL (2 of 16 kick markers ~25 ms early) → C-239.
UNCOMMITTED ON PURPOSE (C-236, card in review): ui/src/agent/scripted.ts (+repeat/delayMs, abort-aware), scripted.test.ts, plans/hero4.ts (+test), evals/turns.mjs (hero4 case + exact skip warning). vitest 104/104 + tsc + prettier green. Do NOT stash/restore them: they are needed to test C-239. Commit C-236 together with C-239 once check.sh is green.
Next:
1. C-239 (engineer, cargo): brief REWRITTEN at .epoptes/run/briefs/C-239.md — energy-based merge of in-gap onset candidates in onsets() (bpm path untouched). Tried and failed in c37: "stronger flux wins" (breaks headless render_analyze: kick body replaces attack) and "2× flux" (log flux, ratio too small). Old diff: .epoptes/run/briefs/C-239.prev.diff. After the worker: build headless, run turns.mjs (PASS hero1 + hero4), then check.sh, then commit C-236 + C-239.
2. Then `bash scripts/milestones-check.sh M12` → expect PASS (C-238 filled it; see target/ms-M12-c37.log), then the M12 critic (≤ 20 tool calls), then milestone event + notify.
3. Then C-227 DirectML (med), C-226, then C-23 M13-plan.
Facts:
- hero4 plan uses auto_slice sensitivity 0.1 (stem bleed at 0.5 = many extra slices). With an in-gap fix + 0.1, hero4 passed in c37 (target/c239-exp-turns.log).
- Demucs reference: scripts/demucs-reference.sh (idempotent, venv + fixture in ~/.local/share/ramiwebdaw). Deterministic bytes.
- stems.spec.ts takes ~2.7 min (one split ~15 s + cancel).
Gotchas: Devin sandbox refuses turns.mjs/Playwright/bash scripts → orchestrator runs them. One check.sh ≈ 25 min.
