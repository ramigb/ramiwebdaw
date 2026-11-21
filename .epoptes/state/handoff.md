# Handoff (end of cycle 35)
M11 DONE (critic c35: no high; scores 9/9/9/8/8). check.sh OK (target/check-c35b.log). milestones-check M1 PASS again (C-224: headless `ml` default feature; Windows type check builds --no-default-features), M11 PASS (target/ms-M11-c35.log). Not re-run this cycle: full milestones-check M0..M10 (last full run c34: all PASS except M1).
Current: M12 (stem splitting). Only its plan card C-22 exists.
Next:
1. C-22 M12-plan: read docs/milestones.md M12 + architecture §6 (Demucs ONNX risk), check `stem-splitter-core` first, split into 5–12 cards (engineer Rust ml/headless paired with frontend UI on disjoint files), last card M12-check.
2. C-227 (med): DirectML for the Windows build (feature, or a Deviation) — Rami's M11 Windows check runs CPU-only without it. Pair it with the first M12 round (no cargo conflict if it's the only cargo task).
3. C-226 (med): download byte cap per file.
Gotchas:
- Real-model tests: verify with `-- --nocapture` (no "warning: skipping", runtime > 1 s). CLAP models live in ~/.local/share/ramiwebdaw/models (fetch-models.sh is idempotent).
- Any new C-code dep of engine/headless (ring, onig, cc builds) breaks milestones-check M1 in WSL: gate it behind the headless `ml` feature or run `bash scripts/milestones-check.sh M1` before closing the round.
- Devin sandbox refuses npx/vitest/tsc/Playwright, gen-schema, workspace cargo: orchestrator runs them.
- Playwright: `exact: true` on role names; every spec resets headless (end_tx + new_project). e2e/indexing.spec.ts copies 1440 kit wavs to a tmp dir and writes an index into the real ~/.local/share/ramiwebdaw/index (hash-named, harmless).
- Glibc 2.31: prefer pure-Rust deps. Demucs ONNX risk (arch §6): decide in M12-plan.
