# Devin handoff: live gestures

## What changed

- Fixed the piano-roll "rubbery" bounce-back: move/resize/velocity gesture overlays now stay applied after pointer-up until `get_pattern` proves the committed `update_notes` values are mirrored, instead of clearing immediately and flashing the stale pre-drag position for one round-trip.
- Added the runtime-only, non-undoable `preview_param` command. Core validates it through the same setter logic as `set_track_volume`, `set_track_pan`, `set_send`, `set_effect_param`, and `set_instrument_param`, but stops before the document write.
- Added an engine fast path: the dispatcher resolves preview targets to compiled bus/send/effect-slot/synth-patch indices and sends fixed-size `LiveParam` messages over the existing control ring. The audio thread writes only the allocation-free `LiveGraph` (the same mutable copy automation uses); strip gain/pan/send moves use the existing per-sample ramps.
- Wired throttled live previews into mixer volume/pan/send sliders, instrument numeric knobs, and built-in effect knobs. Release still commits exactly one normal setter command to the document/history.
- Fixed the matching visual bounce-back in continuous controls with `ui/src/commitHold.ts`: mixer faders/pan/sends, instrument numeric knobs, kit pad knobs, built-in effect knobs, Pandora knobs, and Resynth sculpt sliders now hold the release value until the mirrored value catches up. The helper also handles fast back-to-back gestures by treating the newest in-flight commit as the baseline, and reset gestures hold their target value too.
- Regenerated `ui/src/gen/` and logged the architecture note in `docs/architecture.md`.

## Verification run

- `cargo test -p rdaw-core --test mixer preview_param_validates_without_writing_the_doc -- --nocapture` — passed.
- `cargo test -p rdaw-core --test instruments preview_instrument_param_validates_without_writing -- --nocapture` — passed.
- `cargo test -p rdaw-core command:: --lib` — passed (2 tests).
- `cargo test -p rdaw-engine --test live_params` — passed (2 tests).
- `cargo test -p rdaw-headless preview_param_is_doc_free_and_reaches_the_engine_ring --lib -- --nocapture` — passed.
- `cargo test -p rdaw-headless tool_list_matches_every_variant --lib` — passed.
- `bash scripts/check-schema.sh` — passed.
- `cd ui && npm run typecheck` — passed.
- `cd ui && npx vitest run src/Mixer.test.tsx src/InstrumentPanel.test.tsx src/FxPanel.test.tsx src/PianoRoll.test.tsx --reporter=dot` — passed (78 tests).
- Follow-up control bounce fix: `cd ui && npm run typecheck` — passed; `cd ui && npx vitest run src/Mixer.test.tsx src/InstrumentPanel.test.tsx src/FxPanel.test.tsx --reporter=dot` — passed (48 tests), including immediate no-bounce assertions and a fast back-to-back fader gesture regression test.
- `cargo fmt --all` — applied.
- `cargo clippy -p rdaw-core -p rdaw-engine -p rdaw-headless --all-targets -- -D warnings` — passed.

## Not run / risks

- Per Rami's fast-iteration override, I did **not** run the full `scripts/check.sh` or `scripts/check.sh --fast`; targeted tests above were run instead.
- No Playwright specs were added or run; these are DOM/unit-level gesture tests plus Rust engine/host tests.
- Pandora effect params, plugin-owned params, pad params, melodic sampler root/sample selection, and sends that do not already exist in the compiled graph validate but do not yet have a targeted live-engine preview; they still commit normally on release. Built-in mixer strips, built-in static effects, and synth numeric params are live.
- The piano-roll and continuous-control overlays have a 1.2 s fallback timeout for unusual failure/remote-edit interleavings; normal commit refreshes clear them by exact value match.
- Resynth's per-partial canvas paint gesture still uses its older commit path; the knob/fader-style Resynth sliders are covered by the no-bounce fix.
