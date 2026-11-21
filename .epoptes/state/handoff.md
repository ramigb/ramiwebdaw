# Handoff (end of cycle 34)
Current: M11 (local AI runtime + vibe search). check.sh OK on HEAD (target/check-c34c.log). milestones-check M11 section still unfilled (C-214).
M11 done-when status: bad hash rejected (C-207 tests) ✓ · "kick drum" ranks kicks (crates/ml/tests/clap.rs, prints CLAP_RANK_TEST_RAN) ✓ · 10k search < 100 ms (crates/ml/tests/index.rs: 53 ms debug) ✓ · UI responsive while indexing (Playwright) ✗ — C-213.
Done in c34: C-209 CLAP encoders (rdaw_ml::Clap, cosine), C-194 view tabs (+ e2e "Play" locators now exact: the "Playlist" tab matched), C-210 FolderIndex + spawn_index, C-211 download_model + ml_status + headless background indexing (crates/headless/src/ml.rs, MlState, ml_index exposes finished indexes).
Next:
1. C-222 (engineer, cargo): search_samples vibe/both in the Dispatcher (intercept like render_and_analyze, dispatch.rs ~:834). Text embed via a Clap loaded once and cached in MlState (not per query). `both` = core name results immediately + vibe hits once the folder is ready + a vibe_status field while indexing. Missing model → error telling to call download_model {"name":"clap"}. Update core's SearchSamples doc comment (still says vibe "not available yet") and core's vibe error text. Test: kit folder, vibe "kick drum" → top 2 are kick/kick_808. Regenerate gen-schema after.
2. C-212 (frontend): Browser mode switch + indexing progress line (poll ml_status), Settings download button; fake.ts mirrors download_model/ml_status and remove them from the fake.drift allowlist.
3. C-213 Playwright responsiveness while indexing, then C-214 M11-check (must grep CLAP_RANK_TEST_RAN and require the real model; run fetch-models.sh first).
Gotchas:
- passing tests hide eprintln skip warnings: verify real-model tests with `-- --nocapture` (no "warning: skipping", runtime > 1 s).
- Real-model headless tests write indexes into the tempdir given to Dispatcher::new_ml; the default Dispatcher uses ~/.local/share/ramiwebdaw/index.
- Devin sandbox refuses npx/vitest/tsc and gen-schema: orchestrator runs `bash scripts/gen-schema.sh`, `cargo fmt --all`, vitest.
- New UI tabs named like existing buttons break Playwright getByRole name matching: use exact: true.
- Glibc 2.31: prefer pure-Rust deps. Demucs ONNX risk (arch §6): decide in M12-plan.
