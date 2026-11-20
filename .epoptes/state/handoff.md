# Handoff (end of cycle 6)
M1 "Sound out": all 4 done-when items pass AND `bash scripts/milestones-check.sh M1` exits 0 (engine tests, headless ws_play_moves_playhead + dispatcher_is_send, Playwright "transport play", Windows-target clippy incl. rdaw-headless/audio-out). check.sh green at dbe078e.
Done in c6: C-41 Dispatcher drives the engine (attach_engine, recompile on changed, play/stop from sent intent, get_transport = engine playhead via Core::set_transport); C-42 headless::audio::start_audio (cpal under feature audio-out, else NullOutput) used by main + src-tauri; set_audio_device reopens on a fresh channel, failure → default → Null + audio_device_unavailable; C-39 ui/e2e/transport.spec.ts; C-40 check_M1; C-30 src-tauri/Cargo.lock seeded.
Next 3:
1. C-43 (frontend, Node + cargo run) scripts/kick-loop.mjs: a ws client that sends add_track/create_pattern/add_notes/add_pattern_clip/set_loop/play (read crates/core/src/command.rs for exact args + ui/src/gen) + a test. This is Rami's Windows-check path: `cargo run -p rdaw-headless --features audio-out -- --ws 127.0.0.1:8765` then `node scripts/kick-loop.mjs`. Put both lines in docs/milestones.md? NO (that is docs, fine) — put them in the M1 notify message and a short `docs/windows-check.md`.
2. Critic review of M1 (all M1 cards done except C-29 low). Give: M1, docs/milestones.md, `git diff --stat 8fd2156^..HEAD`, a fresh milestones-check log, last line of state/scores.jsonl. File fixes; append one scores line.
3. If no high fixes: M1 milestone event + notify (Windows check ready, with the kick-loop commands), then expand M2 (C-12).
Gotchas:
- cargo test with a filter that matches nothing exits 0: milestones-check uses expect_ok <log> <names> — reuse it for every later milestone.
- Without audio-out, set_audio_device with a named id errors (no devices in that build); list is empty → UI shows audio-devices-empty.
- Devin workers' `> target/...` redirects are sometimes refused; they fall back to unredirected runs. The orchestrator re-runs checks anyway.
- null_output_moves_playhead / ws_play_moves_playhead are timing-based: widen bounds if flaky.
- src-tauri never built here; Windows build is the first real compile of tauri + start_audio.
