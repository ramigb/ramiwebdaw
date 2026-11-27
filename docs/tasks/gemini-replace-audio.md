# Task: `replace_audio` swaps a file and keeps every clip

- **Agent:** Gemini · **Branch:** `gemini/replace-audio` from `main` · **Folder:** `../ramiwebdaw-gemini-replace-audio`
- **Status:** merged
- **Size:** medium (one command, one UI control, tests)

## Why
Issue #3 (gap 7): an agent rendered a stem outside the DAW, then rendered it again to the same path.
To hear the new version it had to call `import_audio` again, then delete and re-add every clip that used the file.
"Render outside, bring back" should be one call, and a user should be able to swap a file without losing the arrangement.

## What to build
- A new `Command::ReplaceAudio { audio: String, path: String }` in `crates/core/src/command.rs`, with an
  LLM-friendly doc comment and an example like the other commands. Name: `replace_audio`.
- In `crates/core/src/core.rs`, reuse `prepare_audio` (the same probing, hashing and media-dir copy as `import_audio`;
  the source file is only read). Then, in one `commit`, update the existing `project.audio[<audio>]` entry
  in place: `hash`, `name`, `sample_rate`, `channels`, `frames`. Keep its `id` and `order`, so every clip take that
  points at the id follows automatically.
- Errors that teach the fix: an unknown `audio` lists the valid audio ids with names; a bad path or a
  non-audio file gives the same errors as `import_audio`. The same bytes as the current hash → `changed:false`, no undo step.
  Bytes that match ANOTHER entry are fine (still replace; dedup is for import only).
- Clips keep their start, length, takes and fades. If the new file is shorter, playback simply ends early. Say so in the doc comment.
- Look for anything cached per audio id or per hash that would go stale (waveform peaks, slicer markers, analysis,
  `derived_from` stems) and clear or recompute it. List what you found in the handoff.
- Remote ops are untrusted: materialize must cope with an entry whose hash changed (blob fetched by the new hash).
- UI: a visible "Replace file…" action on an imported audio file (where the project's audio files are listed in
  `ui/src/Browser.tsx`, or the audio clip's context menu in `ui/src/Playlist.tsx`), using the same file picker as import.
  Menus must use a portal + `position: fixed`.
- Regenerate `ui/src/gen/` (`rdaw-headless --dump-schema`).

## Done when
- Core tests: replace keeps clip ids and positions, updates the hash/frames, undo restores the old file, the same
  bytes are a no-op, and an unknown id error lists the valid ids.
- An offline render test: a clip renders the new audio after replace.
- A first-time-user Playwright story: import a file, place it, use "Replace file…", and the clip is still there with the new waveform.
- `scripts/check.sh` passes.

## Out of scope
- Watching files for changes or auto-reloading.
- Changing `import_audio` dedup.
- `evals/`. Never run real-LLM evals.
