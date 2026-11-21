# Handoff (end of cycle 28)
Current milestone: M9 "Mixer + effects + automation" (docs/milestones.md:142). Done-when: 1/8 pass ("sidechain cycle rejected with a helpful error": crates/core/tests/mixer.rs sidechain_cycle_rejected_with_helpful_error). No FX DSP yet. M9-check (C-186) not filled.
Done in c28: C-176 effect commands + list_effect_kinds + param table (crates/core/src/effects.rs); C-183 Mixer view (F9, ui/src/Mixer.tsx); C-188 insert chains UI; C-178 engine bus graph (compile.rs Mixer/BusStrip/Send/FxSlot, engine.rs run_mixer + process_fx passthrough hook, MIX_CHUNK_FRAMES=4096 scratch, DIRECT_BUS for metronome/previews/monitor; tests/mixer_graph.rs). Sends are POST-fader.
Next (engineer cards are sequential: one cargo at a time; pair each with a vitest-only frontend card):
1. C-179 EQ + Limiter DSP into process_fx (EQ low-cut 50 Hz ≥ 12 dB; limiter ≤ ceiling). Note: once the master limiter is real, default-project levels may change; existing engine tests use tolerances.
2. C-189 per-strip peak meters + get_meters query (Deviation line), then C-190 meters UI (frontend), then C-185 Playwright reverb send + meter.
3. C-180 Delay + Reverb, C-181 Compressor + sidechain (sidechain sources render first: compile must order buses), C-177 automation core, C-182 automation playback, C-184 automation UI, C-186 M9-check.
Gotchas:
- Struct literals of Track/Project live in engine tests (compile.rs ~1114, tests/engine_m1.rs, tests/mixer_graph.rs): model changes need `cargo check -p rdaw-engine --all-targets`.
- Devin's shell refuses `> target/...` redirects: it runs plainly and reports exit codes. Always rerun acceptance yourself.
- Devin can't run gen-schema/check.sh/fmt: orchestrator does cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~20 min incl. Playwright). Use Monitor/background for check.sh.
- Playwright specs share one headless: end every spec with end_tx + new_project.
- Board says MILESTONE=M1 because old M1-M7 med/low follow-up cards are open; current work is M9.
Open med/low follow-ups M1–M7 (not blocking): C-45..C-49, C-66, C-69, C-93, C-94, C-96, C-97, C-99, C-100, C-111, C-113, C-121, C-123, C-140, C-141, C-155, C-159..C-162.
