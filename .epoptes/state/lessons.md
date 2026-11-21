# Lessons
Rules learned the hard way (≤ 30 lines). Add one only when a mistake cost more than one fix round and could recur. Replace stale ones.
- Devin workers cannot run `bash scripts/check.sh` (gate refuses it): briefs give the 3 steps as a fallback; the orchestrator runs check.sh itself to verify.
- Devin's sandbox refuses workspace-wide cargo (fmt, clippy --workspace, test --workspace) and gen-schema: briefs list per-crate test commands; the orchestrator runs fmt + gen-schema + check.sh. Headless tests hold hard-coded command-name lists: every new-command brief must say to update them.
- Every Playwright spec must leave the shared headless as found (end_tx + new_project at the end); put that line in every e2e brief.
