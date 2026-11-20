# Handoff (end of cycle 16)
Current milestone: M5 "Arrangement + sections" (board header still says M1: M1-M4 only have open med/low cards). check.sh green at end of c16 (target/check-c16c.log).
`bash scripts/milestones-check.sh M5` (target/ms-c16-M5.log): every Rust done-when test PASSES (mute/solo, linked slot + unique, looping, audio placement incl. MP3). Only failing step: Playwright "arrangement 8 bars 2 patterns 1 wav 2 sections" = card C-108 (not written yet).
Done this cycle: C-105 engine plays AudioClips (chase, reserved voices, headless buffer cache); C-115a sections lane + audio clips in Playlist; C-117 MP3 via symphonia + audio_peaks + save keeps all blobs; C-119 waveforms; C-109 check_M5.
Next (in order):
1. C-108 (frontend, Playwright, run alone): the e2e story titled EXACTLY "arrangement 8 bars 2 patterns 1 wav 2 sections" on real headless. Import the WAV via dispatch import_audio {path} with a WAV written by the test (Tauri file-drop path: wire a drop handler that dispatches import_audio with the dropped file's path when running under Tauri; in the browser the test dispatches directly). Then 2 patterns, 2 sections (click one → loop), assert get_context. Audio trim/split go through real headless (fake.ts refuses them).
2. Also add process_never_allocates (no_alloc) + parity tests by name to check_M5 (same finding as C-112 for M4). After C-108 green: bash scripts/milestones-check.sh M5, then critic review of M5 (first M5 commit: see git log for "c14"/"C-101"), scores line, milestone event + notify (Windows check: drag an MP3 from Explorer, it plays in time).
3. MP3 gapless card (new, med) before the M5 Windows check. Then M6-plan (C-16): expand M6 into 5-12 cards.
Next-task ideas (not cards): one gesture = one undo step for multi-clip Split and pattern-less-lane double-click (+2 history entries today). Re-chase audio on project swap when a sounding clip is moved (shortcut in engine.rs). Stereo audio clips + fades/gain with M7 mixer.
Gotchas:
- Devin sandboxes often refuse redirects (`> ../target/x.log`), ffmpeg, tsc, shellcheck: the orchestrator re-runs checks itself. Budget for that.
- After every command/query change: cargo fmt --all, bash scripts/gen-schema.sh, then check.sh (workers can't). Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs.
- Audio: one decoder in crates/core/src/media.rs (engine's decode_mono calls it). Headless audio cache must never evict (audio-thread Arc drops must stay refcount-only).
- Playlist testids: playlist, playlist-lane-<id>, playlist-clip-<id> (data-kind="audio" for audio), playlist-section-<id>, playlist-add-section, playlist-wave-<clipId>, track-mute-<id>.
