# Handoff (end of cycle 34)
Current: M11. check.sh OK on HEAD (target/check-c34c.log). milestones-check: M1 FAILS since C-211 (Windows type check builds ring, needs a Windows C compiler) → high card, do it FIRST. M0, M2–M10 PASS. milestones-check M11 section still unfilled (C-214).
M11 done-when status: bad hash rejected (C-207 tests) ✓ · "kick drum" ranks kicks (crates/ml/tests/clap.rs, prints CLAP_RANK_TEST_RAN) ✓ · 10k search < 100 ms (crates/ml/tests/index.rs: 53 ms debug) ✓ · UI responsive while indexing (Playwright) ✗ — C-213.
Done in c34: C-209 CLAP encoders (rdaw_ml::Clap, cosine), C-194 view tabs (+ e2e "Play" locators now exact: the "Playlist" tab matched), C-210 FolderIndex + spawn_index, C-211 download_model + ml_status + headless background indexing (crates/headless/src/ml.rs, MlState, ml_index exposes finished indexes).
Next:
1. C-222 (engineer, cargo): search_samples vibe/both in the Dispatcher (intercept like render_and_analyze, dispatch.rs ~:834). Text embed via a Clap loaded once and cached in MlState (not per query). `both` = core name results immediately + vibe hits once the folder is ready + a vibe_status field while indexing. Missing model → error telling to call download_model {"name":"clap"}. Make Clap's audio/text sessions lazy (clap.rs in OWN: index jobs now load the unused 126 MB text model per folder). Query text encoder in its own Mutex outside MlState (ml_status must stay instant); preload it off-thread when the model is ready. Fix core's SearchSamples doc + vibe error text ("not available yet"). Test: kit folder, vibe "kick drum" → top 2 are kicks. gen-schema after.
2. C-212 (frontend): Browser mode switch + indexing progress line (poll ml_status), Settings download button; fake.ts mirrors download_model/ml_status and remove them from the fake.drift allowlist.
3. C-213 Playwright responsiveness while indexing, then C-214 M11-check (fetch-models.sh first; grep CLAP_RANK_TEST_RAN; run the 10k test in --release with --nocapture and grep the ms: 53 ms debug alone could flake under parallel check.sh — isolate, never raise the bound; real-model headless test needs --nocapture proof too).
Gotchas:
- passing tests hide eprintln skip warnings: verify real-model tests with `-- --nocapture` (no "warning: skipping", runtime > 1 s).
- Real-model headless tests write indexes into the tempdir given to Dispatcher::new_ml; the default Dispatcher uses ~/.local/share/ramiwebdaw/index.
- Devin sandbox refuses npx/vitest/tsc and gen-schema: orchestrator runs `bash scripts/gen-schema.sh`, `cargo fmt --all`, vitest.
- New UI tabs named like existing buttons break Playwright getByRole name matching: use exact: true.
- Glibc 2.31: prefer pure-Rust deps. Demucs ONNX risk (arch §6): decide in M12-plan.
