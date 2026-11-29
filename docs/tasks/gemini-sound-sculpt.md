# Task: Sound sculpt step 1: rebuild one note from partials + noise

- **Agent:** Gemini · **Branch:** `gemini/sound-sculpt` from `main` · **Folder:** `../ramiwebdaw-gemini-sound-sculpt`
- **Status:** open
- **Size:** about a day. Read `docs/ideas/sound-sculpt.md` first (the why and later steps).

## Why
A user drops in one note (a piano C) and gets it back rebuilt from our own sines + shaped noise, with a score that says how
close it is. This is the base for playing real-sounding instruments later. Pure DSP, no ML, deterministic.

## What to build
1. **`crates/analysis/src/resynth.rs`** (export from `lib.rs`), using `rustfft` (already a dependency):
   - `analyze_note(x: &[f32], rate: u32) -> Result<NoteModel, String>`. f0 from the existing `pitch()`. Window length from f0
     (at least ~4 periods, so C2 partials resolve too; a fixed 1024 window fails low notes). Hop ~5 ms. Up to 64 partials
     below min(16 kHz, Nyquist). Track each partial frame to frame near **its own last measured frequency** (parabolic peak
     interpolation), not at exact k·f0: real partials are stretched. Store per partial: frequency and an amplitude envelope.
   - Noise: subtract the partials, then store a **per-band energy envelope only** (e.g. the existing `BAND_CENTERS` bands).
     Never store residual samples: that would just copy the source and make the score meaningless.
   - `render_note(model: &NoteModel, rate: u32) -> Vec<f32>`: sines + band-filtered seeded noise. Same input, same output, bit for bit.
   - `ruler(target: &[f32], candidate: &[f32], rate: u32) -> Ruler`: loudness-match, then mean log-magnitude STFT distance
     over 3 window sizes (512/1024/2048), plus guards (clipping, NaN/inf, DC). Fields: `distance`, per-size distances, `guards`.
2. **Command `resynthesize_note`** in `crates/core/src/command.rs`: args `audio` (audio id) and optional `range` `{start_sec,end_sec}`.
   Host-served like `split_stems` (core answers `engine_required`; `crates/headless/src/dispatch.rs` does the work).
   Decode the source (never modify it), analyse, render, write a WAV, land it as a new audio track "Resynth: <name>" in
   **one commit / one undo step**, the way stems land (`Core::add_stem_tracks` in `core.rs`; check if it fits one track,
   else add a small sibling). Return `{audio_id, track_id, f0_hz, partials, ruler:{distance,...}, summary}`.
   LLM doc comment; the **"Example:" line must be the last doc line** (the parity test checks). Errors teach the fix, e.g.
   no stable pitch → "pass a `range` holding one sustained note" and list valid audio ids.
   Regenerate `ui/src/gen/` with `rdaw-headless --dump-schema`.
3. **UI:** "Resynthesize note" next to "Split stems" on an audio clip (toolbar + clip menu, `ui/src/Playlist.tsx`).
   Menu portaled + `position: fixed`. Show the summary in plain words, never raw JSON.

## Done when
- `resynth.rs` unit tests on synthetic notes with known truth: (a) 8 harmonic partials with different decay rates + a noise
  burst; (b) a stretched (piano-like, inharmonic) note; (c) a C2. Partial frequencies within 0.5 %, decay times within 10 %,
  and ruler distance at least 3× lower than a loudness-matched same-pitch saw. Render is deterministic.
- `crates/headless` test: `resynthesize_note` lands one track in one undo step, leaves the source file unchanged, and its errors list the fix.
- A first-time-user Playwright story: import a one-note sample, select the clip, press Resynthesize note, see a new track
  and a closeness summary. Hit-test the menu item.
- `scripts/check.sh` passes.

## Out of scope
- Playing other pitches, the attack splice, a sculpting/editing UI, fitting synth knobs (later steps in the idea doc).
- `compare_to` / `render_and_analyze` and transcribe code (on an unmerged branch; don't touch).
- Pandora, ML, `src-tauri`. Never run real-LLM evals.
