# Handoff (end of cycle 24)
M7 DONE (c24): milestones-check M7 PASS, critic no high (scores line c24). Rami notified, Windows check ready.
Current milestone: M8 "Slicer". Done-when (docs/milestones.md:136): hero 1 scripted plan passes (markers ±5 ms, every slice triggers) + an eval exists for hero 1. 0/2 pass yet.
Done this cycle: C-153 check_M7, C-156 live cpal mic + input monitoring, C-158 take-alignment race (StartRecording now rolls the transport in the same control drain), C-163 docs, C-164 Slicer model.
M8 cards (in order): C-165 engine slice playback (reuse Kit pad voice: start/end fractions keyed root+i) · C-166 auto_slice (transients|grid, analysis onsets, ±5 ms test) · C-167 slicer_to_kit · C-168 ui step rows + fake.ts mirrors · C-169 Slicer view + Playwright · C-170 hero 1 plan + evals/hero1 + `PASS hero1` · C-171 M8-check.
Pairing: C-165 (engineer, cargo) can run with C-168 (frontend, vitest only — schema already regenerated in c24).
Next 3: C-165 + C-168 in one round, then C-166.
Slicer facts (C-164): markers_sec = slice START times, sorted strictly, < audio duration; new slicer = [0.0]; root default 36; max 128 slices; add_track can't make a slicer (needs audio) — use set_instrument preset "slicer" with `audio`. Engine currently skips Slicer silently (let-else in compile.rs).
Gotchas:
- Windows clippy gate needs CARGO_FEATURE_PURE=1 (blake3 MASM; in M1 section of milestones-check).
- Live mic: no resampling; device must run at engine rate (Deviations). Verified only by Rami on Windows.
- Devin can't redirect to target/ or run gen-schema/check.sh reliably; orchestrator: cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
Open M7 follow-ups (med/low, not blocking): C-159 no_alloc recording cycle, C-160 RecShared retire, C-161 hero2 source-untouched check, C-162 abort sends stop.
