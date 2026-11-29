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
