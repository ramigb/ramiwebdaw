# Handoff: `gemini/duplicate-range`

## What changed and why
- **Added `Command::DuplicateRange` (`duplicate_range`) in [crates/core/src/command.rs](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/crates/core/src/command.rs):** Takes `{ start, end, to, tracks? }` (ticks, PPQ 960, 4/4: 1 bar = 3840) with an LLM-friendly doc comment and example. Registered in `crates/headless/src/schema.rs`, `crates/headless/src/dispatch.rs`, and `ui/src/transport/fake.ts`, and regenerated `ui/src/gen/` via `scripts/gen-schema.sh`.
- **Implemented `duplicate_range` with shared helpers in [crates/core/src/core.rs](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/crates/core/src/core.rs):**
  - Extracted shared helpers `shifted_pattern_offset`, `shifted_audio_takes`, and `push_clip_to_list` reused across `trim_clip`, `split_clip`, `duplicate_clips`, and `duplicate_range`.
  - Copies every pattern or audio clip overlapping `[start, end)` on the selected tracks (default: all tracks), preserving relative offset from `start` so content lands at `to + (sub_start - start)`.
  - Clips crossing `start` or `end` are copied trimmed to the range, advancing pattern offsets (modulo pattern length) and audio take `src_offset_sec` (at current tempo) and clearing fades on freshly cut edges.
  - Pattern copies stay linked to the same slot; existing clips at `to` are left untouched; empty ranges return `{"clip_ids":[]}` with `changed:false`; one call = one undo step.
  - Actionable errors for `end <= start`, unknown track ids (lists valid ones), and target overflow past `i64::MAX` (reports maximum allowed `to`).
- **UI control in [ui/src/Playlist.tsx](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/ui/src/Playlist.tsx):** When a loop region is set (e.g. via ruler drag), a visible "Duplicate loop range" button (`data-testid="duplicate-loop-range"`) appears in the Playlist toolbar and copies the loop range right after itself (`to = end`).
- **Tests:**
  - Core tests in [crates/core/tests/clip_ops.rs](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/crates/core/tests/clip_ops.rs): multi-track copy with pattern + audio clips crossing left/right/both edges, linked slots, target clips untouched, single-step undo, `tracks` filter, empty-range no-op, and all error cases.
  - Offline render test in [crates/engine/tests/clips_render.rs](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/crates/engine/tests/clips_render.rs): `duplicate_range_edge_crossing_renders_identically` verifies a clip crossing both range edges renders identically in the copy to the original section.
  - First-time-user Playwright story in [ui/e2e/duplicate-range.spec.ts](file:///home/ramigb/code/ramiwebdaw-gemini-duplicate-range/ui/e2e/duplicate-range.spec.ts): drags a loop over bars 1–2 on the default project, clicks "Duplicate loop range", and asserts the linked clip appears at bars 3–4 with no errors.

## How it was tested
Ran `RDAW_E2E_SHARDS=1 scripts/check.sh` in the worktree (full suite: fmt, clippy, all Rust tests, schema freshness, UI typecheck, 779 vitest tests, 13 scripted agent-vs-headless turns, and all 41 Playwright e2e tests):
```
41 passed (5.4m)
check.sh: OK
```

## Not done / known risks
- Did not build or run `src-tauri` on Windows (WSL cannot build `src-tauri`).
- Did not run real-LLM `evals/`.
- Out of scope per brief: moving/deleting ranges, inserting time (ripple), tempo/marker copying.
