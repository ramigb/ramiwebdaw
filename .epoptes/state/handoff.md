# Handoff (end of cycle 25)
Current milestone: M8 "Slicer" (docs/milestones.md:136). Done-when: hero 1 scripted plan passes (markers ±5 ms, every slice triggers) + an eval exists for hero 1. 0/2 pass end-to-end yet; the core/engine pieces are proven by unit tests.
Done this cycle (all committed, check.sh green at e2d1755): C-165 engine slice playback, C-168 slicer step rows + fake.ts set_instrument slicer/set_slice_markers, C-166 auto_slice, C-167 slicer_to_kit (+ kit pads now play imported AudioIds).
ui/src/gen already regenerated with auto_slice + slicer_to_kit.
Next 3 (in order):
1. C-169 Slicer view (frontend): waveform (audio_peaks) + markers add/move/delete (commit set_slice_markers on release) + auto-slice controls + Convert to kit; fake.ts must ALSO mirror auto_slice (grid exact; transients can use a canned onsets list per fake audio) and slicer_to_kit. Playwright story 'slicer auto-slice plays from steps'. Heavy (Playwright): run alone or with a non-heavy task.
2. C-170 hero 1 plan + evals/hero1 + turns.mjs 'PASS hero1' (fixture with known drum hits; check markers ±5 ms + every slice triggers via render_and_analyze).
3. C-171 M8-check section, then critic review of M8.
Slicer facts: auto_slice transients = onsets only (no forced 0.0); grid = i·dur/count; cap 128-root_key; slicer_to_kit pads: sample = AudioId, start/end = marker/duration, attack/release = SLICER_EDGE_MS, one_shot.
Gotchas:
- A command doc's "Example:" must be its last doc line (parity test parses everything after it).
- Devin sometimes can't run cargo at all (C-167: refused 3×) — orchestrator runs the acceptance commands itself.
- Windows clippy gate needs CARGO_FEATURE_PURE=1 (blake3 MASM; M1 section of milestones-check).
- Devin can't run gen-schema/check.sh/fmt: orchestrator does cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
Open M7 follow-ups (med/low, not blocking): C-159, C-160, C-161, C-162.
