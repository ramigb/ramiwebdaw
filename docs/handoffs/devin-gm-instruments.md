# Devin handoff: built-in General MIDI instruments

Status: review

## What changed

- Added a portable `Instrument::Gm { program, percussion }` document identity. Projects store GM semantics (0-based program 0–127, or standard percussion), not SoundFont/bank implementation details.
- Added canonical GM tables in `crates/core/src/gm.rs`: all 128 official melodic program names plus the standard percussion key names for MIDI keys 35–81.
- Added preset discovery and loading:
  - melodic presets `gm_000` … `gm_127`
  - percussion preset `gm_percussion_standard`
  - `list_instruments_and_presets` now exposes the full GM names/program numbers and the percussion key map for agents and MCP clients.
  - `add_track` and `set_instrument` accept those ids; save/load and hostile remote materialization clamp bad program numbers without dropping tracks.
- Added a built-in sound backend:
  - bundled unmodified `assets/gm/Jnsgm2.sf2` (JNS-GM 2.0 by Jordi Navarro Subirana), documented as public domain/CC0 in `assets/gm/README.md`
  - MIT `rustysynth` 1.3.8 vendored in `third_party/rustysynth` with upstream license.
  - small local rustysynth robustness patch: malformed/out-of-range loop metadata disables looping instead of rejecting the whole SoundFont. This was necessary because upstream rustysynth rejects JNS-GM 2.0 with `sanity check failed`.
- Playback/audition: GM notes are rendered through the SoundFont backend during compile/control-side preview, then played by the existing allocation-free sample voice path. Repeated identical notes share one compiled buffer.
- Browser/Instrument panel expose the presets; GM instruments sit in their own collapsible "General MIDI" Browser group, and GM tracks show a short explanatory panel and hum/beatbox capture chooses melodic/percussion appropriately.
- Regenerated `ui/src/gen/` after command-doc updates.
- Updated `docs/product.md`, `docs/architecture.md` Deviations, and `THIRD_PARTY.md`.

## Verified

Targeted verification only, per Rami's fast-iteration rule. Full `scripts/check.sh` was **not** run.

Passed:

- `cargo test -p rdaw-core gm::tests --quiet` — GM table/id tests
- `cargo test -p rdaw-core --test instruments gm_ --quiet` — 3 passed: discovery/materialization, set/save/load round trip, hostile doc clamping
- `cargo test -p rdaw-engine --lib gm::tests --quiet` — 2 passed, including every GM program 0–127 and percussion keys 35–81 rendering non-silent audio
- `cargo test -p rdaw-engine --test gm --quiet` — 4 passed: melodic playback, percussion playback, repeated-note buffer reuse, audition preview
- `bash scripts/gen-schema.sh` — regenerated schema/types
- `ui/node_modules/.bin/tsc --noEmit` — passed (using the main checkout's node_modules through a temporary symlink; symlink removed afterwards)
- `ui/node_modules/.bin/vitest run src/Browser.test.tsx --reporter=dot` — 20 passed, including the GM Browser grouping test
- `cargo fmt --check` — passed after formatting

## Not done / known risks

- Full `scripts/check.sh` was intentionally not run.
- Windows/Tauri build was not run in WSL.
- The first backend pre-renders GM notes at compile time rather than keeping live SoundFont voices streaming on the audio thread. This preserves the audio-thread no-allocation rule and keeps the implementation small, but very long melodic notes are capped at 12 seconds per trigger and many distinct note/velocity/program combinations can cost compile time and memory. The cache is capped; compiled projects still own the buffers they use. A streaming realtime backend can replace this later without changing project files.
- GM percussion playback uses the correct standard keys, but the Steps view does not yet show the 35–81 drum names as dedicated rows; use Piano roll or agent/MCP discovery for the names in this iteration.
- GM instruments currently have no automatable instrument params; program changes are done with `set_instrument`.
- `Jnsgm2.sf2` adds about 32 MiB to the repository/binary input. It is included with `include_bytes!`, so no runtime resource path is needed.
- The worktree build target is large (~12 GB after targeted tests). Remove this worktree/target after merge per the repo's disk-space warning.

## Notes for reviewer

- Inspect the local patch in `third_party/rustysynth/src/soundfont.rs` and `oscillator.rs` carefully. It is intentionally small: out-of-range loops become no-loop playback rather than a whole-font parse failure.
- The license/provenance chain is documented in `assets/gm/README.md`: Polyphone lists JNS-GM 2.0 as public domain, and the mirror table labels it CC0 1.0.
