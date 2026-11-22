# Lessons
Rules learned the hard way (≤ 30 lines). Add one only when a mistake cost more than one fix round and could recur. Replace stale ones.
- Devin workers cannot run `bash scripts/check.sh` (gate refuses it): briefs give the 3 steps as a fallback; the orchestrator runs check.sh itself to verify.
- Devin's sandbox refuses workspace-wide cargo (fmt, clippy --workspace, test --workspace) and gen-schema: briefs list per-crate test commands; the orchestrator runs fmt + gen-schema + check.sh. Headless tests hold hard-coded command-name lists: every new-command brief must say to update them.
- Every Playwright spec must leave the shared headless as found (end_tx + new_project at the end); put that line in every e2e brief.
- DSP briefs that could add latency (look-ahead, FIR, oversampling) must say: never shift existing timing expectations in tests; avoid the latency or compensate it engine-wide. (C-179: a 5 ms look-ahead limiter shifted every onset and broke recording alignment.)
- Critic briefs must cap exploration ("≤ 20 tool calls, then deliver the report"): the M9 critic hit its turn limit with no report and needed a resume.
- Luna helper sessions may have only shell + apply_patch, and shell reads get refused: helper briefs for edits must paste the exact text to replace plus the helper functions/pattern to follow (C-205 cost 2 fix rounds).
- check.sh does not cover the M1 Windows (msvc) type check: any new dependency of rdaw-engine/rdaw-headless with C code (ring, onig, cc builds) breaks milestones-check M1 in WSL. After such a card, run milestones-check (or its M1 section) before closing the round. (C-211 → C-224.)
- Before closing a change to a shared DSP function (onsets, analysis), grep its callers and run each caller crate's tests, not just the case you fixed (c37: an onset fix passed hero4 but broke headless render_analyze, found only by check.sh).
- Run the orchestrator's check.sh with Bash run_in_background and timeout ≥ 2700000 ms: the 600000 default kills it mid-run (c40 lost a start).
- check.sh in the background: the task notification always says "exit code 0" (the wrapper's echo); read the `exit=` line before committing. Regenerate ui/src/gen with `bash scripts/gen-schema.sh`, never bare `--dump-schema` (skips types.ts). c41 committed a stale types.ts that way.
