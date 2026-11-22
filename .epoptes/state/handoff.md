# Handoff (end of cycle 36)
Current: M12 (stem splitting). Planned into C-230..C-238. Done this cycle: C-230 (Demucs in rdaw-ml), C-235 (evals/hero4), C-232 (core tools + add_stem_tracks), C-233 (headless job), C-234 (Playlist UI).
M12 done-when: drums corr ≥ 0.8 PASS (0.996, crates/ml/tests/demucs.rs) · cancel leaves nothing PASS (headless cancel_split_leaves_no_tracks_or_media) · eval exists (evals/hero4, runs once the plan exists) · ONNX vs reference ≥ 0.99: TODO C-231 · hero 4 scripted plan: TODO C-236.
check.sh OK at end of c36 (target/check-c36.log); milestones-check M1 PASS (target/ms-M1-c36.log). All c36 work committed.
Next:
1. C-231: brief ready at .epoptes/run/briefs/C-231.md (+ C-231-probe.py). Engineer, cargo.
2. C-236: hero4 scripted plan (ui/src/agent/plans/hero4.ts + scripted.ts + turns.mjs PASS hero4), mirror hero1's plan; split_stems → poll job_status (the agent loop needs a wait between polls: check how loop/scripted handle polling) → drums stem audio id → slicer instrument on that audio → auto_slice transients → slicer_to_kit / steps like hero1. Can run in parallel with C-231 (no cargo; orchestrator runs turns.mjs after). CHECK FIRST: (a) begin_tx → split_stems → poll → end_tx gives ONE "Agent:" undo step (stems land via add_stem_tracks' own commit; if it doesn't fold into the open same-origin tx, that's a core fix); (b) hero4/check.ts marker→seconds math uses the stem's sample_rate (44.1 kHz) from project.audio, not hero1's 48000.
3. C-237 Playwright story, then C-238 M12-check (copy M11's skip-warning grep so real-model tests can't silently skip), then critic. Then C-227 DirectML (med), C-226.
Facts:
- Model: smank/htdemucs-onnx (MIT) at ~/.local/share/ramiwebdaw/models/htdemucs; 8 s split ≈ 3 s alone, ~15 s under parallel tests; peak RSS 1.1 GB.
- API contract (decisions.md 2026-11-22): split_stems {audio, stems?} → {job_id}; job_status; cancel_job. Stems land on the next dispatch or job_status poll, one undo "Split stems: <name>".
- Settings "Download AI models" now fetches every missing model (clap + htdemucs).
- vitest: import.meta.url is file:///@fs/<abs> under vitest (evals/hero4/fixture.ts strips it).
Gotchas: Devin sandbox refuses vitest/tsc/Playwright/fetch-models/gen-schema → orchestrator runs them. Run `bash scripts/milestones-check.sh M1` after any new headless dep (C-233's optional hound: M1 re-checked, PASS).
