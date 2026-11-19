# Lessons
Rules learned the hard way (≤ 30 lines). Add one only when a mistake cost more than one fix round and could recur. Replace stale ones.
- Devin workers cannot run `bash scripts/check.sh` (gate refuses it): briefs give the 3 steps as a fallback; the orchestrator runs check.sh itself to verify.
