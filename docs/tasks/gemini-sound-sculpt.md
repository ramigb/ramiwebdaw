# Task: Sound sculpting, the whole idea

- **Agent:** Gemini · **Branch:** `gemini/sound-sculpt` from `main` · **Folder:** `../ramiwebdaw-gemini-sound-sculpt`
- **Status:** review
- Read `docs/ideas/sound-sculpt.md` first: it is the why and the vision.

## Why
A user drops in one real note (a piano C) and gets it back rebuilt from our own sines + shaped noise. Then they play it
on any key, sculpt it, and fit our Osmium synth to it. Pure DSP, no ML, deterministic, every step an agent tool.

## How to work
Build the four phases in order. Commit each phase on its own with its tests (`scripts/check.sh --fast` + the Playwright
specs you touched) and update your handoff note after each phase, so a review can start from any point. If a phase gets
stuck, write down why in the handoff and go on to the next phase that does not depend on it (4 needs only 1).
Every user action is a `Command` with an LLM doc comment whose **"Example:" line is the last doc line** (the parity test
checks). Regenerate `ui/src/gen/` with `rdaw-headless --dump-schema`. Errors teach the fix (list valid ids/ranges).
New architecture (a new instrument variant, a model in the doc) goes under "Deviations" in `docs/architecture.md`.

## Phase 1: analyse, rebuild, score
- `crates/analysis/src/resynth.rs` (export from `lib.rs`, use `rustfft`):
  - `analyze_note(x, rate) -> Result<NoteModel, String>`: f0 from the existing `pitch()`. Window length from f0 (at least
    ~4 periods, so C2 partials resolve; a fixed 1024 window fails low notes). Hop ~5 ms. Up to 64 partials below
    min(16 kHz, Nyquist). Track each partial near **its own last measured frequency** (parabolic peak interpolation), not
    exact k·f0: real partials are stretched. Per partial: frequency + amplitude envelope.
  - Noise: subtract the partials, keep a **per-band energy envelope only** (e.g. `BAND_CENTERS`). Never store residual
    samples: that copies the source and makes the score meaningless.
  - `render_note(model, rate) -> Vec<f32>`: sines + seeded band noise, bit-for-bit deterministic.
  - `ruler(target, candidate, rate) -> Ruler`: loudness-match, mean log-magnitude STFT distance at 512/1024/2048, guards
    (clipping, NaN/inf, DC). A tripped guard means failed.
- Command `resynthesize_note` (`audio` id or audio clip id, optional `range` `{start_sec,end_sec}`), host-served like
  `split_stems` in `crates/headless/src/dispatch.rs`. Never modify the source. Land a new audio track "Resynth: <name>" in
  **one undo step** the way stems land (`Core::add_stem_tracks`; check it fits one track, else add a small sibling).
  Return `{audio_id, track_id, f0_hz, partials, ruler, summary}`.
- UI: "Resynthesize note" next to "Split stems" / "Transcribe to notes" (toolbar + clip menu in `ui/src/Playlist.tsx`).

## Phase 2: play it on any key
- A playable instrument whose note model lives in the Loro doc (compact: cap partials and envelope points; validate at
  materialize, never panic on a bad model). Make one from a clip with a command (e.g. `resynth_instrument`).
- Other pitches keep the source's **spectral envelope** (body resonance) fixed while partials move, so no chipmunk sound.
- Attack splice: the real first ~30 ms (a new derived audio blob, never the source edited), crossfaded into the rebuilt body.
- Engine voice with **no allocation, locks, I/O or logging** on the audio thread (`crates/engine/tests/no_alloc.rs` style).

## Phase 3: sculpt it
- Edits as commands on the instrument's model: per-partial gain, brightness tilt, decay stretch, freeze at a time, morph
  toward a second note model by an amount. Continuous gestures commit once, on release.
- A docked panel (Instrument tab, no floating window): a picture of the partials you can draw on, plus those controls.
  `theme.css` tokens, violet only for AI.

## Phase 4: teach Osmium
- Command `match_synth` (`track` with the Osmium voice, `target` audio/clip): first guess from the measurements
  (brightness → cutoff, decay → envelope, stretch → FM), then a seeded evolution-style search scored by the ruler, with a
  hard render cap. Lands the params in one undo step; returns ruler distance before/after. Button in the instrument panel.

## Done when
- `resynth.rs` tests on synthetic notes with known truth: 8 harmonic partials with different decays + a noise burst; a
  stretched (piano-like) note; a C2. Partial freqs within 0.5 %, decay times within 10 %, ruler distance ≥ 3× lower than a
  loudness-matched same-pitch saw. Render deterministic.
- Phase 2: offline-render test that a note played 7 semitones up has the right f0 and keeps the formant shape; no-alloc test.
- Phase 3: each edit has a test that it changes what it says (e.g. decay stretch ×2 doubles measured decay) and undoes in one step.
- Phase 4: on a target made by Osmium itself with known params, `match_synth` gets the ruler distance at least 2× lower than its first guess.
- Headless tests: every command lands in one undo step, leaves source files unchanged, and its errors list the fix.
- First-time-user Playwright stories: resynthesize a one-note sample; play it as an instrument; sculpt it; match Osmium.
  Hit-test every menu and popover.
- `scripts/check.sh --fast` passes on every commit.

## Out of scope
- ML, Pandora, `src-tauri`. Don't rewrite transcribe or `compare_to` (reuse them if they fit).
- Never run real-LLM evals.
