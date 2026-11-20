# Handoff (end of cycle 4)
M0 approved by Rami (C-31: Windows check passed; his 2 fixes committed). Now M1 "Sound out": 0/4 done-when pass yet (engine not built).
Done in c4: C-32 model (tracks/slots/patterns/notes/clips/pads/loop/metronome) + add_track(starter_kit 12 GM pads)/create_pattern; C-33 add/remove/update_notes, add_pattern_clip, get_track/get_pattern/get_transport/list_audio_devices, play/stop/set_playhead/set_loop/set_metronome/set_audio_device; C-34 rdaw-kit-gen + assets/kit/*.wav; C-38 UI transport bar + docked Settings (vitest only).
Decisions (decisions.md, c4): engine depends on core and owns `compile`; play/playhead/device = runtime state in Core (not doc); loop/metronome in doc, origin `transport:` excluded from undo; cpal behind rdaw-engine feature `audio-out` (WSL lacks ALSA headers; check.sh never uses --all-features).
Next 3 cards (in order, one cargo task per round):
1. C-35 M1-4 engine: compile Project→EngineProject, scheduler, Kit voice (loads assets/kit/<name>.wav for "kit:<name>"), offline render; onset test built via real Commands, onsets detected from AUDIO (0/0.5/1.0/1.5 s ±1 ms @120 BPM, 48 kHz).
2. C-36 M1-5 loop wrap (test with block size NOT dividing 96000, e.g. 512 or 333), metronome on beats, no-alloc: test calls the same process() the cpal callback calls, and its binary installs assert_no_alloc's allocator.
3. C-37 M1-6 cpal behind `audio-out`, cpal Stream kept on its own thread (not Send); add `fn assert_send<T: Send>()` test on headless Dispatcher; host fills list_audio_devices; src-tauri enables feature. Then C-39 Playwright transport story (frontend), C-40 M1-check, C-30 (src-tauri Cargo.lock seed, after M1 crates land), C-29 low.
Gotchas:
- Devin's gate refuses `bash scripts/*.sh` and `epoptes`; I verify with check.sh myself (~3 min, Playwright 2.3 min of it).
- play/stop return changed:false; UI refreshes its transport mirror after those dispatches (C-38).
- Kit freshness test byte-compares WAVs (libm-dependent; fine on Linux).
- C-35: don't load kit WAVs by cwd-relative path (tests/headless/Tauri cwd differ): embed them (include_bytes!) or resolve explicitly, else Windows plays silence.
- C-37: with `audio-out` off, headless needs a null output that calls the real process() on a timer, so the playhead moves in WSL (C-39 asserts it). Keep host glue in headless; src-tauri only enables the feature.
- C-39: assert real reply shapes of get_transport/list_audio_devices (UI so far only tested vs a fake by the same worker).
- Windows check needs a kick loop but M1 has no note UI: before the M1 notify, decide how (e.g. a headless/MCP script or a starter project) and name it in a card.
- IDs = base36(peer)-counter, counter in memory; safe only because each load gets a random Loro peer. If a later card persists peer IDs, persist/seed the counter too.
