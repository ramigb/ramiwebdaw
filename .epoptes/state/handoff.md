# Handoff (end of cycle 15)
Current milestone: M5 "Arrangement + sections" (board header still says M1: M1-M4 only have open med/low cards). check.sh green at end of c15.
Done-when status (docs/milestones.md:98):
- render-tested: mute/solo + looping PASS (engine/tests/mute_solo.rs, clips_render.rs). Audio placement: core done (C-104, C-118); engine render = C-105.
- linked slot edit + make unique: PASS (clips_render.rs).
- Playwright 8-bar arrangement: pattern half PASS (ui/e2e/playlist.spec.ts, C-116). WAV + sections half = C-108 (needs C-105, C-115).
Done this cycle: C-116 live Playlist e2e; C-104 audio files + audio tracks + import_audio (WAV); C-118 AudioClip + add_audio_clip + gestures.
Media scheme (decisions.md c15): files at <media_dir>/<blake3hex> (no ext). Unsaved → temp rdaw-media-<id>/, save copies to <dir>/audio/. Core::audio_path(audio_id) gives the file for the engine.
Next (in order):
1. C-105 engine plays AudioClips: decode via hound off the audio thread (Core::audio_path), Arc<[f32]> into EngineProject, start/len/src_offset_sec, clip+track mute; render test 'audio clip lands on its start tick'; no_alloc case. compile.rs has `// C-105` skip arms. Brief must pick the set_tempo rule: clip len stays in ticks (audio plays at 1x, cut at clip end / silence after file end); no time-stretch in Phase 0.
2. C-117 MP3 via symphonia + audio_peaks (adds dep: run alone). Also check save_project: if it copies only files in the live project.audio, import → undo → save → redo leaves an AudioFile with no file. Fix = copy the whole media dir on save + a test.
3. C-115 ui: sections lane + audio clips with waveforms (audio_peaks). Hard acceptance: a vitest where Playlist, store, Steps and instrument panel render a project with 1 audio track + 1 audio clip without throwing (UI has never seen one; tsc green proves only types). Then C-108, C-109 M5-check, M5 critic.
Next-task ideas (not cards): one gesture = one undo step for multi-clip Split and pattern-less-lane double-click (create_pattern + add_pattern_clip = 2 history entries today, asserted as +2 in playlist.spec.ts).
Gotchas:
- qa (Luna) sandbox rejects `cd ui ; cmd ; echo` chains: run ui checks yourself or give qa root-level single commands.
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, cd ui; npx tsc --noEmit, then check.sh (workers can't).
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs.
- Playlist testids: playlist (data-ticks-per-px), playlist-lane-<id>, playlist-clip-<id> (data-start/len/slot), track-mute-<id>.
