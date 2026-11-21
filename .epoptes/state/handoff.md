# Handoff (end of cycle 29)
Current milestone: M9 "Mixer + effects + automation" (docs/milestones.md:142). Done-when: 5/8 pass (sidechain cycle error: core tests/mixer.rs; EQ low-cut + limiter: engine tests/fx_eq_limiter.rs; delay synced time + reverb decays: engine tests/fx_delay_reverb.rs). Left: sidechain ducks (C-181), volume ramp lowers RMS (C-182), Playwright reverb send + meter moves (C-185). M9-check (C-186) not filled.
Done in c29: C-189 get_meters (engine meters.rs, peak since last read, floor -96); C-190 Mixer meter bars (data-testid strip-meter-<id>, data-peak-db; App passes playing); C-180 Delay + FDN Reverb (process_fx takes tempo_bpm); C-177 automation lanes core (Track.automation, 3 commands, gen regenerated); C-161 hero2 eval hashes the stored blob.
check.sh c29 (after all 5 cards): OK (target/check-c29.log).
Next (one cargo task per round; pair with a vitest-only frontend card):
1. C-181 Compressor + sidechain (engineer) ∥ C-184 automation lanes UI in Playlist (frontend, vitest only; gen already has the 3 commands; fake.ts must mirror them + get_context tracks[].automation).
2. C-182 automation playback (engineer) ∥ —; then C-185 Playwright mixer.spec (reverb send → Reverb return meter data-peak-db rises above -96).
3. C-186 M9-check, then critic review M9.
Gotchas:
- Track struct literals live in engine tests/src: model changes need `cargo check -p rdaw-engine --all-targets`.
- Devin's shell refuses `> target/...` redirects; always rerun acceptance yourself.
- Devin can't run gen-schema/check.sh/fmt: orchestrator runs cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~20 min, background it).
- Playwright specs share one headless: end every spec with end_tx + new_project.
- Board says MILESTONE=M1 because old M1-M7 med/low follow-ups are open; current work is M9.
