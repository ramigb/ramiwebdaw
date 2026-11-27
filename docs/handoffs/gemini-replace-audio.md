# Handoff: `gemini/replace-audio`

## What changed and why
- **Added `Command::ReplaceAudio` (`replace_audio`) in [crates/core/src/command.rs](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/crates/core/src/command.rs):** Takes `{ audio, path }` with an LLM-friendly doc comment and example (documenting that clips keep start, length, takes, and fades, and a shorter replacement ends early). Registered in `crates/headless/src/schema.rs`, `crates/headless/src/dispatch.rs`, and `ui/src/transport/fake.ts`, and regenerated `ui/src/gen/` via `scripts/gen-schema.sh`.
- **Implemented `replace_audio` in [crates/core/src/core.rs](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/crates/core/src/core.rs):**
  - Reuses `prepare_audio` (same probing, BLAKE3 hashing, and read-only copy into the project media dir as `import_audio`).
  - Updates the existing `project.audio[<audio>]` LoroMap in place (`hash`, `name`, `sample_rate`, `channels`, `frames`), preserving `id`, `order`, and `derived_from` so every clip take pointing at `audio` follows automatically and one undo restores the previous metadata/hash.
  - Same bytes as the current hash → `changed:false` (no undo step). Bytes matching a *different* audio entry still replace this entry (no dedup).
  - Unknown `audio` errors via `unknown_audio_err` (lists valid audio ids with names); missing/invalid paths give the same actionable errors as `import_audio`.
- **Cache & remote-op audit:**
  - `crates/core/src/core.rs` (`peaks_cache`): already keyed by `AudioFile::hash` → automatically recomputes on hash change.
  - `crates/headless/src/dispatch.rs` (`audio_buffers`, `audio_decode_failed`): already keyed by `(file.hash, sample_rate)` / `file.hash`, and `evict_unused_audio_buffers` evicts unreferenced hashes.
  - `crates/core/src/doc.rs` (materialize) & `crates/net`: materializes `hash` freshly from Loro (validating canonical 64-char BLAKE3 hex) and syncs missing blobs by `file.hash`.
  - **Fixed stale UI caches:** `peaksCache` in both [ui/src/Playlist.tsx](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/ui/src/Playlist.tsx) and [ui/src/SlicerView.tsx](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/ui/src/SlicerView.tsx) was previously keyed only by `audio` id, and `ClipWave` fetched peaks only in `onMount`. Keyed both caches by `${audio}:${hash}` and switched `ClipWave` and `SlicerView` to reactive `createEffect` tracking `(audio, hash)` so waveforms immediately refetch and redraw on `replace_audio` and on `Undo`.
- **UI control in [ui/src/Playlist.tsx](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/ui/src/Playlist.tsx):** Added a visible "Replace file…" button (`data-testid="clip-replace-audio"`) in the selected audio clip toolbar (plus a shortcut in the audio clip context menu `ClipMenu`), using `pickPaths("audio")` with the same docked inline path input fallback as Browser import when no native file dialog is available.
- **Tests:**
  - Core tests in [crates/core/tests/audio.rs](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/crates/core/tests/audio.rs): `replace_audio_updates_entry_keeps_clips_and_undoes` covers in-place update preserving `id`/`order`/clips, same-bytes no-op, replacing with bytes matching another entry, undo restoration, unknown id error listing valid ids+names, and missing-path error.
  - Offline render test in [crates/engine/tests/audio_clips.rs](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/crates/engine/tests/audio_clips.rs): `replace_audio_renders_new_audio_on_existing_clip` verifies the existing clip renders the new audio and ends early in silence when replaced by a shorter file.
  - First-time-user Playwright story in [ui/e2e/replace-audio.spec.ts](file:///home/ramigb/code/ramiwebdaw-gemini-replace-audio/ui/e2e/replace-audio.spec.ts): imports a WAV via the Browser, selects the clip, uses "Replace file…", and verifies the clip keeps its id/position while updating its name, hash, frames, and waveform.

## How it was tested
Ran `RDAW_E2E_SHARDS=1 scripts/check.sh` in the worktree (full suite: fmt, clippy, all Rust tests, schema freshness, UI typecheck, 779 vitest tests, 13 scripted agent-vs-headless turns, and all 41 Playwright e2e tests):
```
41 passed (5.5m)
check.sh: OK
```

## Not done / known risks
- Did not build or run `src-tauri` on Windows (WSL cannot build `src-tauri`).
- Did not run real-LLM `evals/`.
- Slicer markers on a track referencing a replaced file are left as user-authored timestamps (if the new file is shorter, playback naturally ignores markers past EOF).
- Stems previously split from a replaced audio file keep their `derived_from` metadata pointing at the original audio id; re-running `split_stems` creates fresh stems if desired.
