# Task: `duplicate_range` copies a section of the song in one call

- **Agent:** Gemini · **Branch:** `gemini/duplicate-range` from `main` · **Folder:** `../ramiwebdaw-gemini-duplicate-range`
- **Status:** merged
- **Size:** medium (one command, one UI control, tests)

## Why
Issue #3 (gap 8): arranging a song took 30+ `add_audio_clip` / `add_pattern_clip` calls.
`duplicate_clips` and `move_clips` already exist, but they need every clip id gathered first.
"Copy bars 5–12 to bar 25" should be one call for an agent and one action for a user.

## What to build
- A new `Command::DuplicateRange { start: u64, end: u64, to: u64, tracks: Option<Vec<String>> }` in
  `crates/core/src/command.rs`, with an LLM-friendly doc comment (ticks, PPQ 960, 4/4: 1 bar = 3840) and an example.
  Name: `duplicate_range`.
- In `crates/core/src/core.rs`, copy every clip that overlaps `[start, end)` on the given tracks (default: all tracks)
  so the copy keeps its offset from `start`, landing at `to`. A clip that crosses a range edge is copied
  trimmed to the range, keeping its content at the same absolute position (do what `trim_clip` / `split_clip` do with
  pattern offsets and audio take `src_offset_sec`). Reuse that code; don't copy it.
- Copies stay linked to the same slots, like `duplicate_clips`. Pattern and audio clips both work.
- Clips already at the target are left alone (copies are added on top; say so in the doc comment).
- One call = one undo step. Returns `{"clip_ids":[...]}`. An empty range copies nothing: `changed:false`.
- Errors that teach the fix: `end <= start`, unknown track ids (list valid ones), or a copy past the maximum tick (give the allowed `to`).
- UI: after a ruler drag sets the loop range (`set_loop` in `ui/src/Playlist.tsx`), a visible "Duplicate loop range"
  control that copies it right after itself (`to = end`). Menus must use a portal + `position: fixed`.
- Regenerate `ui/src/gen/` (`rdaw-headless --dump-schema`).

## Done when
- Core tests: a multi-track range copy, a clip crossing each edge (content stays at the same absolute position:
  an offline render of the copy matches the original section), the `tracks` filter, undo as one step, and the errors.
- A first-time-user Playwright story: drag a loop over bars 1–2 on the default project, click "Duplicate loop range",
  and the clips appear again at bars 3–4.
- `scripts/check.sh` passes.

## Out of scope
- Moving or deleting a range (a later task, if this one lands well).
- Inserting time (pushing later clips right).
- Tempo/marker copying.
- `evals/`. Never run real-LLM evals.
