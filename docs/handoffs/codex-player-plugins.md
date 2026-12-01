# Handoff — VST3 performance gestures

Implementation `412af74` on `codex/player-plugins`, based on `claude/player-2` at `bd1dd7a`.

Sequenced VST3 notes now follow bends, vibrato and expression. The engine copies gestures into its preallocated queue so notes keep the correct curves across a project swap. The host samples those curves every 64 frames from each onset. It uses advertised continuous Note Expression with matching VST3 note IDs, or channel 1 pitch bend and CC11 while just one note sounds. Flat playback preserves the original MIDI events. The tool schema and Player engine table describe these capabilities.

## Verification

- `bash scripts/gen-schema.sh` regenerated the command schema.
- `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- `scripts/check.sh` reached Playwright on all three attempts. All 64 browser tests passed across the attempts. The three-shard run reported six failures, including timeouts and the Piano Roll zoom assertion. The single-shard run passed 63 tests and failed at SoundFont undo. The two-shard run passed 62 tests and failed at Piano Roll zoom and SoundFont undo. Both specs passed individually. The full gate is still intermittent.
- The engine allocation guard and VST3 event recorder covered a performed note, overlapping notes, panic resets, and flat playback. Native Note Expression used a recording fake.
- The Windows headless test `vst3_real::real_instrument_follows_a_performed_bend` measured Serum at 440.1 Hz before the bend and 494.1 Hz after it. Set `RDAW_TEST_VST3_INSTRUMENT` to an installed instrument with a sustained default patch to repeat that check.

## Limits

- MIDI fallback assumes ±2 semitones. Its sound depends on the plugin's pitch bend range and MIDI mappings.
- Gesture buffers are preallocated. The pinned `vst3-host` event queue uses an internal mutex.
- The task brief was added separately on `main`. Keep its `review` status if the task file reports an add/add conflict.
