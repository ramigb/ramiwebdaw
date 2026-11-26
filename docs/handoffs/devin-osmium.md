# Handoff: DVN-1 Osmium (`devin/osmium`)

## What changed and why
Built DVN-1 “Osmium” (Devin Voltage Network 1), a native Moog-inspired advanced synth for RamiWebDAW, on the existing `Instrument::Synth` schema rather than as an external plugin:

- `crates/engine/src/osmium.rs`: fixed-state real-time voice DSP with two PolyBLEP oscillators (octave/detune/pulse width/hard sync), sub oscillator, colored noise, nonlinear mixer drive, a zero-delay-feedback four-pole ladder, two key-synced LFOs, a three-slot modulation matrix, deterministic per-voice variation, stereo spread, and denormal flushing.
- `crates/engine/src/synth.rs` + `compile.rs`: Osmium is synth model 1 inside the existing voice pool and automation/compiler path. Voice allocation, stealing, mono legato/glide, note lengths, patch automation, offline render and previews use the normal engine machinery; no parallel voice manager.
- `crates/core/src/params.rs`: added the Osmium parameter registry (`os_*` plus `synth_model`; `wave` now includes triangle). `list_param_descriptors` shows the compact Basic panel for model 0 and the full Osmium panel for model 1, while automation/validation remain registry-driven.
- `crates/core/src/core.rs`: added three presets: `osmium`, `osmium_bass`, and `osmium_pad`, gain-staged conservatively for the hotter oscillator mix.
- UI: Browser loads the new presets through the existing instrument list; the Instrument panel gets compact labels, collapsible Voice/Oscillators/Filter/Envelopes/Modulation sections, and symbolic readouts for enum-like integer values. Fake transport mirrors the new presets/params. Added a small browser flex fix (`flex: none` on sections) because the taller instrument list exposed section shrink/overlap instead of normal scrolling.
- Docs/licensing: architecture/product docs describe the design and the Faust decision; `THIRD_PARTY.md` attributes Eric Tarr's MIT-style STK `moogLadder` topology.

## Faust decision
I spike-tested the available Faust Rust backend. It could be made to compile only after patching trait-object signatures, and its generated UI controls are frozen for a whole compute block. That fights Osmium's per-sample modulation and RamiWebDAW's real-time architecture. I therefore did not embed generated Faust code. The ladder is hand-written real-time Rust using Faust `vaeffects.lib`'s published MIT-licensed `moogLadder` topology as the DSP oracle; the rest of the voice is native Rust.

## How it was tested
`scripts/check.sh` was run in `/home/ramigb/code/ramiwebdaw-devin-osmium`.

Final result: `check.sh: OK` (37 Playwright tests passed; UI vitest 64 files / 768 tests; full workspace tests, schema freshness, clippy and fmt all green).

Relevant targeted evidence while developing:

- `cargo test -p rdaw-engine --test synth`: 15/15 passed, including Osmium A4 pitch accuracy, deterministic state/render behavior, ladder extreme stability, mono legato/glide inheritance, note-off release, stereo spread, compile-time automation resolution, and automation moving an already-sounding voice.
- `cargo test -p rdaw-engine --test no_alloc`: 5/5 passed with dense Osmium stealing/glide included in the allocation-guard project.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- UI vitest during the full run: 64 files / 768 tests passed.
- Agent-vs-headless scripted turns all passed.
- First full Playwright run exposed the browser section shrink bug (36/37, the slicer first-time story hit an overlapped row). The CSS fix was applied and the final full check result is above.
- Informal gain probe: Osmium presets peak roughly −11 to −19 dBFS versus the Basic reference at −7 dBFS. Informal debug-build full-poly render probe was about 1.9× realtime; this is not a release-mode benchmark.

## What was not done / known risks
- No Windows/Tauri build or visual inspection; WSL cannot build `src-tauri`. Rami should pull the branch on Windows and listen/inspect, especially WebView2 layout of the collapsible Osmium sections.
- No unison stack and no separate modulation envelope yet. The filter envelope is available as a modulation source; expanding the matrix/envelopes is a deliberate next iteration.
- No SIMD/vectorized refactor and no formal release-mode CPU benchmark. The DSP is fixed-state and allocation-free, but the ladder is intentionally not the cheapest filter.
- The implementation uses the published ladder topology, not a circuit-level Minimoog clone; nonlinear color comes mainly from mixer drive and voice interaction.
- `synth_model` remains an automation-capable registry param (for schema uniformity), although it is hidden from the descriptor-driven panel because switching models is structural rather than a performance control.
