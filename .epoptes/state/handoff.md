# Handoff (end of cycle 14)
M4 DONE this cycle (gate PASS, critic no high; fix cards C-111..C-114 med/low). Event + Telegram sent.
Current milestone: M5 "Arrangement + sections". Done-when: 0/3 fully pass yet; parts done:
- render-tested: mute/solo (engine/tests/mute_solo.rs), looping (clips_render.rs::pattern_clip_loops). Audio placement missing (C-104, C-105).
- linked slot edit + make unique: DONE (clips_render.rs linked_slot_edit_changes_all_clips, make_unique_then_edit_changes_only_one).
- Playwright 8-bar arrangement (2 patterns + 1 WAV + 2 sections): C-108, needs C-104/C-105/C-115.
Done M5 cards: C-101 track cmds, C-102 clip cmds (+PatternClip.offset, Deviation logged), C-103 sections, C-106 Playlist view, C-107 track headers, C-110 clip gestures.
check.sh green at b097fb4.
Next (in order):
1. C-104 audio tracks + import_audio (engineer; BLAKE3 + hound WAV + symphonia MP3 — licences OK, decisions.md). Unsaved project has no project_dir: worker must choose a media dir (e.g. app temp/unsaved dir, copied into <project>/media on save) — log the choice. Include audio_peaks query. Brief not written yet.
   Parallel: C-115 sections lane UI (frontend; sections part can start now, waveforms after C-104) — or split.
2. C-105 engine plays AudioClips (load off audio thread; no_alloc case).
3. C-108 e2e arrangement story, then C-109 M5-check, then M5 critic.
Gotchas:
- Core's default view is "playlist" (home). UI now shows Playlist on a fresh project; e2e stories press F6 before Steps. fake.ts reports no view until `show` (documented shortcut) so vitest still defaults to Steps.
- Playlist testids: playlist, playlist-ruler, playlist-lane-<id>, playlist-clip-<id> (data-start/len/slot), playlist-loop, track-*-<id>.
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, then check.sh (workers can't).
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs.
