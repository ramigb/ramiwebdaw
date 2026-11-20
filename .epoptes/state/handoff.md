# Handoff (end of cycle 14)
M4 DONE this cycle (gate PASS, critic no high; fix cards C-111..C-114 med/low). Event + Telegram sent.
Current milestone: M5 "Arrangement + sections". Done-when: 0/3 fully pass yet; parts done:
- render-tested: mute/solo (engine/tests/mute_solo.rs), looping (clips_render.rs::pattern_clip_loops). Audio placement missing (C-104, C-105).
- linked slot edit + make unique: DONE (clips_render.rs linked_slot_edit_changes_all_clips, make_unique_then_edit_changes_only_one).
- Playwright 8-bar arrangement (2 patterns + 1 WAV + 2 sections): C-108, needs C-104/C-105/C-115.
Done M5 cards: C-101 track cmds, C-102 clip cmds (+PatternClip.offset, Deviation logged), C-103 sections, C-106 Playlist view, C-107 track headers, C-110 clip gestures.
check.sh green at b097fb4.
Next (in order):
0. M0-M4 gates all re-ran green at end of c14 (target/mcheck-M*-c14b.log).
1. NEW card first: live Playwright pattern-only Playlist story (place clips, move, split, mute a track, read back get_context) — Playlist is only vitest/fake.ts-tested so far. C-108 later appends the WAV + sections to it.
2. C-104 is too big + adds deps (blake3, hound already, symphonia): run it ALONE (no parallel task: deps install). Split first: (a) TrackKind::Audio, AudioFile, WAV import_audio, add_audio_clip; (b) MP3 via symphonia + audio_peaks query. Orchestrator decides the unsaved-project media dir in the brief (read core.rs:977-1019 save_project). Doc stores hash + display name only, never the source path.
3. C-105 engine plays AudioClips (load off audio thread; add a no_alloc case), then C-115 sections lane + waveforms, C-108, C-109 M5-check, M5 critic.
Next-task ideas (not cards yet): one gesture = one undo step for multi-clip Split and for double-click on a pattern-less track (create_pattern + add_pattern_clip) → wrap in begin_tx/end_tx or list-taking commands.
Gotchas:
- Core's default view is "playlist" (home). UI now shows Playlist on a fresh project; e2e stories press F6 before Steps. fake.ts reports no view until `show` (documented shortcut) so vitest still defaults to Steps.
- Playlist testids: playlist, playlist-ruler, playlist-lane-<id>, playlist-clip-<id> (data-start/len/slot), playlist-loop, track-*-<id>.
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, then check.sh (workers can't).
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs.
