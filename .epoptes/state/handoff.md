# Handoff (end of cycle 9)
M2 "Beat in 60 seconds" DONE (milestone event + Telegram sent). milestones-check M2 PASS, check.sh green at the c9 state commit.
Critic M2 scores: coverage 9, honesty 7, parity 8, architecture 8, ux 7. No high fixes. Filed: C-64 (med, per-step pitch/detune ignored by engine compile.rs:378), C-65 (med, pad strip UI for add/remove pad, choke, gated), C-66 (med, fake.ts vs headless contract test), C-67..C-69 (low).
Board header still says M1: only med/low M1 cards (C-45..C-49, C-29) remain there.
Current milestone: M3 "Agent v1". It only has its plan card C-13.
Next:
1. C-13 M3-plan: read docs/milestones.md "## M3" (line ~71) + only the product/architecture sections it names; add 5-12 cards, last one M3-check.
2. Take one med card per round beside M3 work: C-64 first (small cargo task, real audible bug).
3. C-46 (med, metronome wrap test) when a cargo slot is free.
Gotchas:
- Devin workers' sandbox refuses cargo fmt / clippy --workspace / cargo test --workspace / dump-schema / bash scripts/*.sh / /tmp redirects. Give them per-crate `cargo test -p <crate> --test <t>` to run, then the orchestrator runs: cargo fmt --all; bash scripts/gen-schema.sh; bash scripts/check.sh.
- Hard-coded command lists in headless tests (schema.rs ~line 190, dispatch.rs ~line 640) must list every new command; tell workers.
- Playwright specs share one headless server: specs must reset with new_project (beat.spec.ts does, before + after).
- Core::new() now seeds the default project; unit tests use Core::new_empty(). FakeTransport still starts empty.
- Browser lists the kit with 5 vowel probes of search_samples (no list-kit query): shortcut, replace if M3 adds list_instruments_and_presets.
