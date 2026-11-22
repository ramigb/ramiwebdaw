# Handoff (end of cycle 38)
M12 DONE (c38; critic no high). Current: M13 hum + beatbox. Done-when: 0 of 4 pass yet (pieces: Basic Pitch 16/16 on vowel tones C-246; hero6 eval exists C-247 but needs the hum tool live).
Done this cycle: C-239 + C-236 (hero4 PASS), M12 critic → C-242 (done in C-248), C-243/C-245 low, C-244 done. C-246 Basic Pitch, C-247 evals/hero6, C-248 core commands + land_hum/land_beatbox.
Next:
1. C-250 headless (engineer, cargo): serve hum_to_notes/beatbox_to_pattern on the audio arg: decode blob → rdaw_ml::BasicPitch::transcribe → Core::land_hum (crates/core/src/core.rs:3150) / labeler → land_beatbox (:3186); validate first with validate_hum_to_notes/validate_beatbox_to_pattern (:3056/:3072); ml_stub/model-missing errors like split_stems (crates/headless/src/dispatch.rs:885). Synchronous is fine (Basic Pitch ~170 ms on 9 s). Can start before C-249 (beatbox half: return a clear error until the labeler lands, or do C-249 first).
2. C-249 beatbox labeler (engineer, cargo) — spectral fallback tested on its own, never skip silently. Can't run with C-250 in one round (both cargo).
3. Then C-253 hero6 scripted plan (frontend; orchestrator runs turns.mjs), C-252 Hum/Beatbox buttons (frontend: also replace fake.ts's engine_required shortcut for hum/beatbox, ui/src/transport/fake.ts ~6417), C-251 record_bars, C-254 e2e, C-255 check.
Facts: hero6 checker = ≥15/16 notes, same MIDI, start within 240 ticks (PPQ 960, 1/16 at 120 BPM), all notes in C major, +1 variant on a Synth track. key_snap defaults TRUE in hum_to_notes.
Gotchas: Devin sandbox refuses `> log` redirects and gen-schema → briefs say "run plainly"; orchestrator regens ui/src/gen + runs check.sh. New commands also need a case in ui/src/transport/fake.ts (drift test). check.sh ≈ 12–15 min now.
