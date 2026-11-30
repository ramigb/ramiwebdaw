# Handoff: `gemini/hearing-step3` — Machine Hearing Step 3 (Tuning, Unison Beating, Stereo/Phase, Artifacts)

Branched from `gemini/hearing-step2` (includes Step 1's single-pass stem tap, Gammatone P-center timing, `hear` tool, blind ABX kit, and Step 2's ERB / ISO 532-2 auditory frontend, partial-loudness masking, tonal balance/mud/harshness, and pumping).

## What changed and why

Implements **Step 3 (Pitch/Tuning vs. MIDI, Cross-Track Unison Beating, Stereo/Phase Compatibility, and Technical Audio Artifacts)** in pure deterministic Rust (zero new crate dependencies, zero ML, strictly read-only):

1. **Ground-Truth Pitch, Tuning & Unison Beating (`crates/analysis/src/tuning.rs`):**
   - **Per-note tuning (`analyze_stem_tuning`):** measures steady-state fundamental frequency across up to 3 body windows (skipping initial attack / 808 pitch-envelope droop and release tails) via Hann-windowed 4× zero-padded FFT harmonic search with polyphonic chord collision masking and log-parabolic sub-cent refinement (< 1.0 cent accuracy from C1 = 32.7 Hz to C6 = 1046.5 Hz).
   - **Intent decomposition:** splits total deviation vs. 12-TET A4=440 Hz into `midi_detune_cents` (fractional `[-50, +50]` cents from `note.detune`) and `instrument_cents` (instrument/sample/FX drift from exact `key + detune`), while treating integer semitone step-sequencer offsets (e.g. `detune = +7.0` semitones) as exact 12-TET targets rather than false detuning. Caps overlapping notes on monophonic synths (`mono >= 0.5`) so legato tails do not bleed into the next note.
   - **Audio-clip fallback (`analyze_audio_clip_tuning`):** refines voiced YIN frames via Hann FFT log-parabolic interpolation and computes circular mean/SD in `[-50, +50]` cents against 12-TET (`ground_truth: "audio_only"`).
   - **Cross-track sustained unison/octave beating (`detect_unison_beating`):** flags simultaneous notes across different tracks within ±60 cents of unison or octave (`delta_cents >= 2.0`, `beat_rate_hz` in `0.25–25 Hz`, overlap ≥ 150 ms, level spread ≤ 24 dB) against `UNISON_BEATING_JND_CENTS = 5.0` (Wier, Jesteadt & Green 1977). Track tuning uses `TUNING_JND_CENTS = 10.0` (Vurma & Ross 2006).

2. **Stereo Image, Mono Phase Compatibility & Artifacts (`crates/analysis/src/stereo.rs`):**
   - **Stereo & phase (`analyze_stereo`):** broadband L/R correlation `r`, stereo width `S/(M+S)`, L/R balance dB (`STEREO_BALANCE_JND_DB = 1.5`), total mono-sum loss, and **negative-correlation phase cancellation** (`phase_cancel_db`, `PHASE_CANCEL_JND_DB = 2.0` dB — zero false positives on hard-panned tracks or wide uncorrelated stereo), plus a 2nd-order Butterworth **low-end (< 150 Hz)** mono-compatibility check (`LOW_END_MONO_JND_DB = 2.0` dB, gated so high-frequency-only signals stay inactive).
   - **Technical artifacts (`analyze_artifacts`):**
     - **Clipping:** full-scale runs (≥ 2 consecutive samples `|x| >= 0.999` or any float overshoot `> 1.0001`) + inter-sample true-peak overshoot above `0.0 dBTP` (`CLIP_RUN_JND_SAMPLES = 3.0`, `TRUE_PEAK_OVERSHOOT_JND_DB = 1.0`).
     - **DC offset:** Hann-windowed channel means (`DC_OFFSET_JND = 0.01` = −40 dBFS), eliminating non-integer low-frequency cycle leakage (`O(1/N³)` sidelobe decay).
     - **Clicks / discontinuities:** 3rd-order finite-difference peak detector against ±40 ms 3rd-largest 1 ms block-peak background (`CLICK_JND_AMP = 0.05`, crest ≥ 12×), catching un-faded clip splices and sample pops while staying immune to periodic sawtooths and drum/hi-hat noise bursts.

3. **Wired into `hear` (`crates/headless/src/hear.rs`, `crates/core/src/command.rs`, `ui/`):**
   - Extended `hear` output with `tuning[]` (including Step 2 `masked_in_mix` scaling and `notes[]` when `include_hits: true`), `unison_beating[]`, `stereo` (mix + `low_end` + `per_track[]`), `artifacts` (`clipping`, `dc_offset`, `clicks`, each with per-track `culprits[]`), new JND calibration fields, and plain-English summary entries.
   - Updated `Query::Hear` doc comment (MCP `tools/list` remains strictly under the 112 KiB budget with no budget bump), `ui/src/agent/system.md`, `ui/src/transport/fake.ts`, `docs/architecture.md`, and regenerated `ui/src/gen/`.

4. **Validation Tests (`crates/analysis/tests/hearing_tuning_stereo.rs`, `crates/headless/tests/hear.rs`):**
   - Pure DSP tests: 49-cell register × detune grid (`C1`–`C6` × `0/+2/-5/-7/+10/-20/+30` cents, all ≤ 1.0 cent error), 808 pitch-envelope droop, polyphonic triad isolation, step-sequencer whole-semitone offset, audio-clip tuning, unison/octave beating, mono/hard-pan/inverted-polarity/low-end stereo checks, and clean-signal immunity vs. hard clipping / DC offset / un-faded splice & pop detection.
   - End-to-end `rdaw-headless` tests: Osmium `os_osc1_detune` + MIDI `detune` decomposition (`hear_p1`), cross-track unison beating (`hear_p2`), clean starter kit + 808 zero-false-positive check + hard pan + Pandora polarity inversion (`hear_s1`), and Pandora DC offset / hard clipping / mid-note click attribution (`hear_a1`).

## How it was tested

- Ran `bash scripts/check.sh --fast` on branch `gemini/hearing-step3`:
  - `fmt`: ok
  - `clippy --workspace --all-targets -- -D warnings`: ok
  - `rust timing-sensitive tests`: 1/1 passed
  - `rust small tests`: 86/86 test binaries passed (including `rdaw-analysis/hearing_tuning_stereo` 5/5, `rdaw-analysis/hearing_masking` 5/5, `rdaw-analysis/hearing_timing` 6/6, `rdaw-engine/no_alloc` 6/6, `rdaw-engine/offline_stems` 1/1)
  - `rust headless integration tests`: 19/19 test binaries passed (including `rdaw-headless/hear` 12/12)
  - `rust model-heavy tests`: 2/2 passed (`rdaw-headless/rdaw_headless` 102/102 including `mcp_tool_list_is_small_and_self_contained`, `rdaw-ml/demucs` 2/2)
  - `schema freshness`: ok
  - `ui typecheck`: ok
  - `vitest`: 78/78 files, 876/876 tests passed
  - `agent vs headless`: 13/13 passed
  - Exact result line:
    `check.sh: OK (fast mode; Playwright skipped, not a commit gate)`

## What was NOT done or checked, and known risks

- **Playwright e2e** was skipped (no UI layout/interaction changes; `scripts/check.sh --fast` was run per `AGENTS.md` Rule 3).
- **Windows / `src-tauri` build** was not checked (WSL cannot build `src-tauri`).
- **Real-LLM evals (`evals/`)** were NOT run (per `AGENTS.md` Rule 6).
- **Very short staccato notes (< 45 ms)** and **heavy pitch vibrato / glissando** are either skipped as `notes_unpitched` or summarized at their median body pitch; rapid pitch bends are not tracked as continuous curves.
- **Dense microtonal or clustered chords (< 1 semitone apart)** can overlap inside the ±35-cent harmonic collision window; only non-colliding harmonics are used.
- **Steps 4–5** (before/after edit diff `compare_moment`/`compare_branch` with loudness-matched deltas and difference partial loudness, plus optional raw `listen`) remain for subsequent branches.
