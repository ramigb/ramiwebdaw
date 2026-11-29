# Handoff: Sound sculpting (`gemini/sound-sculpt`)

## Phase 1: Analyse, rebuild, score (committed)
### What changed and why
- **`crates/analysis/src/resynth.rs`** (exported from `crates/analysis/src/lib.rs`):
  - `analyze_note(x, rate) -> Result<NoteModel, String>`: detects `f0` with existing `pitch()`, sizes the Hann window from `f0` (≥ ~4.5 periods so low notes like C2 resolve partials), hops ~5 ms, tracks up to 64 partials below `min(16 kHz, 0.48 * rate)` near each partial's own last measured frequency using log-magnitude parabolic peak interpolation (capturing stretched piano partials), subtracts partials spectrally with the continuous Hann kernel, and stores only per-band residual noise RMS envelopes across `BAND_CENTERS` (no raw residual samples).
  - `render_note(model, rate) -> Vec<f32>`: deterministic additive sine synthesis + seeded splitmix64 band-pass noise.
  - `ruler(target, candidate, rate) -> Ruler`: RMS loudness-matched multi-resolution log-magnitude STFT distance at 512/1024/2048 plus guards for clipping, NaN/±∞, and DC offset.
- **`crates/core`**:
  - Added `Command::ResynthesizeNote { audio, range }` (undoable, host-served).
  - Added `Core::validate_audio_region` (resolves audio id or audio clip id + optional `range` with LLM-helpful errors) and `Core::add_derived_audio_track` (sibling of `add_stem_tracks`, lands one derived `AudioFile`, audio track `"Resynth: <name>"`, and clip in one undo step).
- **`crates/headless/src/dispatch.rs`**:
  - Host handler `run_resynthesize_note` returning `{audio_id, track_id, f0_hz, partials, ruler, summary}` without modifying the source file.
  - Added headless test `resynthesize_note_lands_in_one_undo_and_errors_teach_fix`.
- **`ui/src/Playlist.tsx` & `ui/src/transport/fake.ts`**:
  - Added "Resynthesize note" button next to "Split stems" / "Transcribe to notes" in both the audio-clip toolbar and the portal clip context menu.
  - Regenerated `ui/src/gen/`.
  - Added Playwright spec `ui/e2e/sound-sculpt.spec.ts` (hit-testing the clip menu + verifying track landing and single-step undo).

### How it was tested
- `scripts/check.sh --fast`: `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- `npx playwright test e2e/sound-sculpt.spec.ts`: `1 passed (13.0s)`

### Risks / not checked
- Full `scripts/check.sh` (all Playwright specs) not yet run; will run per-spec during phases and full/fast checks per `AGENTS.md`.
- Windows `src-tauri` build not run (WSL).

## Phase 2: Play it on any key (committed)
### What changed and why
- **`crates/core`**:
  - Added `Instrument::Resynth { model: ResynthModel }` with compact Loro storage (capped at 48 partials × 16 envelope points + 10 noise bands) and defensive `read_resynth` materialization (`materialize_survives_bad_resynth_model` test: clamps NaN/out-of-range fields, caps oversized lists, drops dangling `attack_audio` with warning).
  - Added `Command::ResynthInstrument { audio, range, track, name }` (undoable, host-served) and `Core::land_resynth_instrument` (lands derived 30 ms attack splice WAV blob + new instrument track/pattern/clip or updates existing track in ONE undo step).
  - Logged `Instrument::Resynth` under "Deviations" in `docs/architecture.md`.
- **`crates/engine`**:
  - Added `crates/engine/src/resynth.rs` (`ResynthPatch`, `ResynthPool`): fixed-size zero-allocation voice pool with spectral-envelope (formant) preservation across pitches and ~30 ms attack splice crossfaded into the rebuilt body.
  - Wired into `compile_with_audio`, `Engine::process`, and `audition_instrument` (`preview.rs`).
  - Added `crates/engine/tests/resynth.rs` (verifies +7 semitone transposition keeps G4 f0 and 1 kHz formant shape; verifies attack splice crossfade) and `resynth_process_never_allocates` in `crates/engine/tests/no_alloc.rs`.
- **`crates/headless` & `ui/`**:
  - Host handler `run_resynth_instrument` + `instrument_audio` support for auditioning + headless test `resynth_instrument_lands_in_one_undo_and_auditions`.
  - Added "Play as instrument" to Playlist clip toolbar + clip menu, `resynth` kind in `trackActions.ts` + `InstrumentPanel.tsx`, regenerated `ui/src/gen/`, and extended `ui/e2e/sound-sculpt.spec.ts`.

### How it was tested
- `scripts/check.sh --fast`: `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- `npx playwright test e2e/sound-sculpt.spec.ts`: `2 passed (18.1s)`

## Phase 3: Sculpt it (committed)
### What changed and why
- **`crates/core`**:
  - Added `Command::SculptResynth` (per-partial gains, brightness tilt `-12..=12` dB/oct, decay stretch `0.25..=4.0`, freeze time / unfreeze, attack ms, morph amount — all validated with range-teaching errors and committed in ONE undo step).
  - Added `Command::SetResynthMorphTarget` + `Core::land_resynth_morph_target` (host-served: analyzes a second note and attaches its compact model as the morph target in ONE undo step without modifying the source audio).
- **`crates/engine/tests/resynth.rs`**:
  - Added 5 offline-render tests proving each edit changes what it says: `sculpt_per_partial_gain_changes_partial_energy`, `sculpt_brightness_tilt_boosts_high_partials`, `sculpt_decay_stretch_doubles_measured_decay`, `sculpt_freeze_holds_spectrum_constant`, `sculpt_morph_blends_toward_second_model`.
- **`crates/headless/src/dispatch.rs`**:
  - Added `run_set_resynth_morph_target` and `sculpt_resynth_and_morph_undo_in_one_step_and_errors_teach_fix`.
- **`ui/src/ResynthView.tsx` & `ui/src/InstrumentPanel.tsx`**:
  - Docked Resynth sculpting panel inside the Instrument tab: interactive 2D partial bar canvas (drag to paint per-partial gains, commits once on pointerup), Brightness, Decay stretch, Freeze toggle + time slider, and Morph target picker + amount slider. Uses `theme.css` tokens (cyan `--accent`, no violet).
  - Extended `ui/src/transport/fake.ts`, regenerated `ui/src/gen/`, and added Phase 3's Playwright story to `ui/e2e/sound-sculpt.spec.ts`.

### How it was tested
- `scripts/check.sh --fast`: `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- `npx playwright test e2e/sound-sculpt.spec.ts`: `3 passed (22.7s)`

## Phase 4: Teach Osmium (committed)
### What changed and why
- **`crates/core`**:
  - Added `Command::MatchSynth { track, target, range, max_renders, seed }` (undoable, host-served).
  - Added `Core::validate_osmium_track` (verifies `synth_model >= 0.5` and lists valid Osmium tracks or how to load `"osmium"` on error) and `Core::set_synth_params_batch` (lands all fitted synth params in ONE undo step).
- **`crates/headless/src/match_synth.rs` & `dispatch.rs`**:
  - Implemented `fit_osmium`: estimates an initial Osmium patch from `analyze_note` measurements (spectral centroid → `cutoff_hz`, RMS decay → `amp_decay_ms`/`amp_sustain`/`filt_decay_ms`, partial stretch → `os_osc2_detune`/`os_osc2_level`/`drive`, residual noise → `os_noise_level`), evaluates all 4 base waveforms, runs a 7-knob coordinate probe, and refines with a deterministic seeded sparse `(1+1)` evolutionary search scored by `rdaw_analysis::ruler` within the hard `max_renders` cap.
  - Added headless test `match_synth_beats_first_guess_by_2x_and_undoes_in_one_step` verifying ≥ 2× ruler distance improvement over the first guess on an Osmium-generated target, one-step undo, untouched target WAV, and helpful errors.
- **`ui/src/InstrumentPanel.tsx`, `ui/src/transport/fake.ts`, `ui/e2e/sound-sculpt.spec.ts`**:
  - Added docked "Match" target selector + "Match sound" button + before/after ruler status readout for Osmium tracks in `InstrumentPanel.tsx`.
  - Regenerated `ui/src/gen/` (kept `MCP tools/list` under the 110 KiB cap).
  - Extended `ui/e2e/sound-sculpt.spec.ts` with Phase 4's Playwright story.

### How it was tested
- `scripts/check.sh --fast`: `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`
- `npx playwright test e2e/sound-sculpt.spec.ts`: `4 passed (31.3s)`

## What was NOT done / known risks
- Full `scripts/check.sh` (all Playwright specs across the repo) was not run; per `AGENTS.md`, `scripts/check.sh --fast` passed before every commit and `e2e/sound-sculpt.spec.ts` (all 4 stories) passed on its own.
- Windows `src-tauri` build was not checked (WSL environment).
- Real-LLM evals (`evals/`) were not run.
- `match_synth` caps its evaluation window to 0.6 s of the target note so 48–64 offline renders complete quickly (~5–7 s in debug, < 1 s in release); very slow evolving pads (> 0.6 s) are matched primarily on their first 0.6 s.
