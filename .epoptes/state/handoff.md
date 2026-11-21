# Handoff (end of cycle 21)
Current milestone: M7 "Recording + audio editing + analysis" (split into C-142..C-153 this cycle).
M7 done-when: 0/4 fully pass yet. Progress: LUFS truth (C-143) + onsets ±5 ms / BPM ±1 truth (C-144) tests exist and pass; YIN ±10 cents (C-145) not built; hero 2, recording tick, 2 takes not built.
Done this cycle: C-142 (set_clip_gain -60..+24, set_clip_fades, engine renders gain + fades), C-143 (analysis levels/LUFS/silences/bands), C-144 (onsets + bpm, rustfft), plus C-65 (Steps pad strip), C-114 (piano toolbar buttons), C-122 (Tauri drop vitest).
Next 3:
- C-145 M7-4 analysis pitch (YIN) + key (engineer; crates/analysis only, follow C-143/C-144 module style; rustfft already in).
- C-146 M7-5 core normalize_clips + strip_silence + delete_range: core gains dep on rdaw-analysis (log in docs/architecture.md Deviations + crate graph). strip_silence = split clips with src_offset_sec, no new audio; fades ms→ticks rounded UP (PPQ 960) so ≥ 5 ms at any tempo; gain range is now -60..+24.
- C-147 M7-6 headless analyze_audio + render_and_analyze (touches dispatch.rs: don't pair with C-121).
Parallel frontend idea while engineer cards run: C-150 (M7-9 UI) can start with set_clip_gain/set_clip_fades now (they're in ui/src/gen), but normalize/strip/take need C-146/C-148 first: maybe wait.
Gotchas:
- C-146 must fix: split_clip copies fade_in AND fade_out to both halves (core.rs ~3591-3678); left keeps fade_in, right keeps fade_out; trim_clip must clamp fades to the new len. Core test for each.
- M8 (C-18): onsets fire on hard note-offs (C-144 test uses a 25 ms release); auto_slice on chopped breaks will hit it.
- fake.ts has a hard-coded command list (line ~27); new commands are not yet mirrored there (set_clip_gain/fades) → C-150 does it. check.sh still passes without it.
- Devin can't redirect to target/: briefs say "run without it"; orchestrator re-verifies (vitest is light enough to run alongside a cargo worker).
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
- Decisions this cycle (decisions.md): take-stack rule = overlap → new take; spectrogram stays in M10.
Open non-M7 cards (not blocking): C-121 (med), C-123/C-141 (low), C-140 (med), plus older M1–M5 med/low.
