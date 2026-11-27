# Dice V2 milestone 1

Playlist Shift+D and the stack Dice button pass the selected clip ID. Rust uses a seeded choice among short melodic answers or drum fills. Melodic answers keep the opening hook and use the project scale and audible MIDI pitch classes. The drum fill adds up to three quieter hits at the end of the phrase and keeps the original hits and swing. Both add one active alternative to the linked slot in one undo step. The command accepts the optional clip ID and validates its slot. Slot-only and explicit focus calls retain the original pipeline.

## Local audition

- **Melody** — Set C major, place a one-bar synth melody with C4, D4 and E4 on beats 1–3, and leave beat 4 open. Put a sustained G3 or a G chord on a separate synth track under that bar. Select the lead clip in Playlist and press Shift+D. Open Piano to see the answer on beat 4. Compare against the source with the clip's stack badge.
- **Drums** — Make a one-bar starter-kit beat with kick, snare and hats. Open its Playlist stack badge and click Dice at a low and high strength, returning to the original between rolls. Listen for the added hits near the end. Ctrl+Z undoes a roll in one step.

## Verification

Passed the 8 Rust Dice tests, the headless offline render test, UI typecheck, 63 Playlist and Stack Popover tests, and the Chromium Dice explore story. Regenerated the command schema and TypeScript.

The eight Dice tests and the offline render test also passed on top of main at `3444994`. Rami authorized merging with the full `scripts/check.sh` skipped. Windows playback and musical audition are pending.

For the first milestone, harmonic context comes from the first visible pass of the selected placement and pitched pattern notes. A linked copy under different chords can sound different in context. Where no candidate fits, the stack can contain a musically identical alternative.
