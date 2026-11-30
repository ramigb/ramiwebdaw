# Handoff: `gemini/hearing-step2` — Machine Hearing Step 2 (ERB / ISO 532-2 Masking, Mud, Pumping)

Branched from `gemini/hearing-step1` (includes Step 1's single-pass stem tap, Gammatone P-center timing, `hear` tool, and blind ABX kit).

## What changed and why

Implements **Step 2 (Auditory Frontend, Partial-Loudness Masking, Tonal Balance / Mud / Harshness, and Dynamics / Pumping)** in pure deterministic Rust (zero new crate dependencies, zero ML):

1. **Shared ERB & ISO 532-2 / Moore–Glasberg Auditory Frontend (`crates/analysis/src/auditory.rs`):**
   - Outer + middle ear transfer function (Moore, Glasberg & Baer 1997 Table 1, 0 dB @ 1 kHz, +10.5 dB ear-canal peak @ 3.15 kHz, ISO 226 low-frequency roll-off).
   - Dual-resolution STFT (4096-pt below 500 Hz @ 20 ms hop; 1024-pt ≥ 500 Hz @ 10 ms hop) using exact complex-packed stereo FFT (`L + j*R`, preserving phase-independent per-ear power `0.5*(|X_L|^2 + |X_R|^2)` in a single FFT) with silent-frame early exit.
   - 38 ERB-spaced (1.0 Cam, ~49 Hz–14.7 kHz) level-dependent `roex(p_l(L), p_u)` excitation patterns capturing asymmetric **upward spread of masking**.
   - Specific loudness `N'(z, t)` calibrated to exact 1.00 sone (40 phons) for a 1 kHz 40 dB SPL tone at nominal studio level (0 dBFS RMS = 94.0 dB SPL), with Glasberg & Moore (2002) asymmetric temporal integration (22 ms attack / 50 ms release) and sones → phons conversion.

2. **Exact Ground-Truth Partial-Loudness Masking, Tonal Balance & Pumping (`crates/analysis/src/masking.rs`, `crates/analysis/src/lufs.rs`):**
   - **Partial-loudness masking (`analyze_masking`):** evaluates each non-return track's excitation against the sum of all other tracks AND active wet return buses (with 45 ms forward temporal masking decay). Reports `survival_pct`, `masked_pct`, `effective_attenuation_db`, `top_masked_region`, top masking `culprits` (including `Return:Reverb` / `Return:Delay`), and JND-calibrated `audibility_ratio` / `d_prime` / `tier` (`MASKING_JND_DB = 2.0` dB).
   - **Tonal balance, mud & harshness (`analyze_tonal_balance`):** compares active mix ERB excitation against an analytically self-calibrated pink-noise ERB reference across 5 regions (`sub`, `low_mid`, `mid`, `presence`, `air`). Reports low-mid mud (`150–500 Hz` excess dB, stem crowding count within 10 dB, and culprits) and presence harshness (`2–6 kHz` excess dB and culprits) against `TONAL_EXCESS_JND_DB = 2.0` dB (Toole & Olive 1988).
   - **Master-limiter pumping (`analyze_pumping`) & EBU LRA (`lra_stereo`):** extracts the 10 ms `pre_master_fx` vs. `master` gain-reduction curve and measures periodic modulation depth in the 1.5–12 Hz Viemeister (1979) TMTF band (`PUMPING_JND_DB = 1.5` dB), plus EBU Tech 3342 Loudness Range (`lra_stereo`).

3. **Wired into `hear` (`crates/headless/src/hear.rs`, `crates/core/src/command.rs`, `ui/`):**
   - Extended `hear` output with `masking[]`, `tonal_balance` (`regions_vs_pink_db`, `mud`, `harshness`), `loudness.mix_lra_lu`, `loudness.mix_sones`/`mix_phons`, `loudness.pumping`, and per-track `sones`/`phons`/`loudness_share_pct`.
   - Added **masking-aware timing scaling** on every `timing[]` entry (`mix_survival_pct`, `masked_in_mix`, `mix_audibility_ratio`, `mix_tier`) so a timing deviation on a heavily buried track is explicitly flagged as masked in the mix.
   - Updated `Query::Hear` doc comment (keeping MCP `tools/list` under the 112 KiB budget), `ui/src/agent/system.md`, `ui/src/transport/fake.ts`, `docs/architecture.md`, and regenerated `ui/src/gen/`.

4. **Validation Tests (`crates/analysis/tests/hearing_masking.rs`, `crates/headless/tests/hear.rs`):**
   - ISO 532-2 loudness growth (40/60/80 dB SPL → ~1/~4/~16 sones) and ISO 226 equal-loudness contour (100 Hz vs 1 kHz vs 3.15 kHz).
   - Asymmetric upward spread of masking (200 Hz → 450 Hz > 450 Hz → 200 Hz).
   - Monotonic partial-loudness burial and culprit attribution (`Chords` pad burying `Lead`).
   - 280 Hz EQ mud boost (`EffectKind::Eq`) tracking & culprit attribution + wet `Return:Reverb` masking attribution.
   - Buried-snare `masked_in_mix` scaling + master-limiter gain-reduction / pumping detection (`L1`) + 4 Hz synthetic pumping validation.

## How it was tested

- Ran `bash scripts/check.sh --fast` on branch `gemini/hearing-step2`:
  - `fmt`: ok
  - `clippy --workspace --all-targets -- -D warnings`: ok
  - `rust timing-sensitive tests`: 1/1 passed
  - `rust small tests`: 85/85 test binaries passed (including `rdaw-analysis/hearing_masking` 5/5 in 0.33s, `rdaw-analysis/hearing_timing` 6/6, `rdaw-engine/no_alloc` 6/6, `rdaw-engine/offline_stems` 1/1)
  - `rust headless integration tests`: 19/19 test binaries passed (including `rdaw-headless/hear` 8/8)
  - `rust model-heavy tests`: 2/2 passed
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
- **Monaural masking conservatism (BMLD):** `analyze_masking` sums per-ear power (`0.5*(|X_L|^2 + |X_R|^2)`) without binaural masking level difference (BMLD), so hard-panned opposing tracks may read slightly more masked than they sound on headphones (conservative upper bound).
- **Listening SPL assumption:** ISO 532-2 loudness is calibrated to 0 dBFS RMS = 94 dB SPL (studio headphone range); very quiet playback or laptop speakers without sub-bass will perceive bass balance differently.
- **Steps 3–5** (pitch/tuning vs. MIDI, stereo/phase/artifacts, before/after edit diff `compare_moment`/`compare_branch`, and optional raw `listen`) remain for subsequent branches.
