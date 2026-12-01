# Machine Hearing: Calibrated Ears for Every Agent

**Machine Hearing** (`hear` and `listen`) gives every AI agent in RamiWebDAW — Claude, Codex, OpenAI, Gemini, local models, and external MCP clients — ears scaled to published human thresholds. Instead of guessing from raw MIDI numbers or calling generic audio meters in chunks, an agent renders the project offline in a single stem-tapped pass and receives exact physical measurements paired with **human just-noticeable difference (JND)** verdicts.

> **Dual-audience document:** Sections 1–2 and 5 are written for humans using, testing, or extending RamiWebDAW. Sections 3–4 and 6–7 provide the exact psychoacoustic specification, JND calibration table, tool schemas, and agent/MCP playbook designed to be ingested directly by LLMs.

## Contents

1. [Overview & Philosophy](#1-overview--philosophy)
2. [Human Guide: Using Machine Hearing in RamiWebDAW](#2-human-guide-using-machine-hearing-in-ramiwebdaw)
3. [Psychoacoustic Models & JND Reference](#3-psychoacoustic-models--jnd-reference)
4. [Architecture: Single-Pass Stem Tap, MCP & UI Gating](#4-architecture-single-pass-stem-tap-mcp--ui-gating)
5. [Validation, Human ABX Calibration & Blind LLM Evals](#5-validation-human-abx-calibration--blind-llm-evals)
6. [LLM & Agent Playbook (`hear` & `listen`)](#6-llm--agent-playbook-hear--listen)
7. [Compact LLM Reference Card](#7-compact-llm-reference-card)

---

## 1. Overview & Philosophy

Most AI music tools are either **deaf** (editing MIDI and mixer knobs blind) or rely on **raw audio-input LLMs** (vendor-locked, uncalibrated, and unable to separate which track caused a problem in a dense mix). RamiWebDAW splits machine hearing into two clean layers:

1. **Measure (exact, ground-truth):** Because the DAW owns the engine, MIDI notes, swing, stems, return buses, and master chain, it measures exact physical values — e.g. *"snare is 14.2 ms behind its intended groove point"* or *"Lead loses 58% of its loudness to Chords in 250–800 Hz"*.
2. **Judge (scaled to human thresholds):** Every measurement is divided by a published human threshold (JND) for that phenomenon. These come from studies, not yet from listening tests on our own sounds; the timing threshold is marked `provisional` until enough people have taken the listening test.

   > **Help us test! 🎧** Take the [late-snare listening test](https://ramigb.github.io/ramiwebdaw/listening-test/) in your browser: headphones, about 2 minutes, nothing to install. Then send us your results file (the page shows how). Every result makes the agents' ears more accurate.
   $$\text{audibility\_ratio} = \frac{|\text{deviation}|}{\text{JND}}$$
   Each finding is tagged with `audibility_ratio`, signal-detection $d'$, and one of four plain tiers:
   - **`imperceptible`** (`ratio < 0.5`): nobody hears this — leave it alone.
   - **`borderline`** (`0.5 ≤ ratio < 1.0`): subtle; careful listeners may notice on A/B.
   - **`clear`** (`1.0 ≤ ratio < 2.5`): at or above the published threshold: a careful listener should notice.
   - **`obvious`** (`ratio ≥ 2.5`): unmistakable to any listener.

### Hearing is not taste

`hear` reports **what is audible**, never what is "wrong". A snare 18 ms behind the beat is audible — whether it is a soulful Dilla pocket or a sloppy lag is a musical taste decision for the musician and agent. Similarly, a wide stereo synth, warm low-mid weight, or heavy sidechain pumping can be audible and completely intentional.

### Why DAW ground truth beats mix-only analysis

- **Clean stem attribution:** A single offline render taps every track post-fader, every return bus (reverb/delay), pre-master, and post-master simultaneously — no source-separation artifacts and exact culprit attribution.
- **Intent vs. accident:** Known MIDI note times + `swing_warp` + sample/plugin zero-calibration separate intentional swing and slow acoustic attacks from accidental latency or mistimed hits.
- **Exact partial-loudness masking:** Comparing each stem's 38-ERB excitation against the exact *mix-minus-stem* masker reveals precisely how much of a track survives in the mix and which track or reverb return buries it.
- **Loudness-matched before/after diff:** Comparing against any history `moment` or `branch` neutralizes the "louder wins" bias and flags collateral regressions (e.g., turning up a pad accidentally buried the lead or pushed the master into clipping).
- **Universal + optional raw audio:** Every text-only or multimodal model gets the full `hear` report. Audio-capable models (such as Gemini) can additionally call `listen` for a short raw stereo WAV snippet.

---

## 2. Human Guide: Using Machine Hearing in RamiWebDAW

### Talking to the agent

Machine Hearing works automatically in the docked **Agent** panel (`Ctrl+K`) and over MCP (Claude Code, Codex, or any MCP client). Try prompts like:

- **Audit a mix or audio track:**
  > *"What do you hear in bars 1–8? Tell me if anything is muddy, buried, clipping, or out of phase."*
- **Closed-loop mix fix with before/after verification:**
  > *"Clean up the low-mid mud on the chords so the lead comes through, then run `hear` with `compare_moment` against before your edit to verify it helped without causing clipping or pumping."*
- **Check drum pocket and flams:**
  > *"Audit the drums with `hear` — is the snare lagging or flamming against the bass?"*
- **Raw listening (Gemini / audio-capable models only):**
  > *"Use `listen` on bars 1–2 and describe the timbre of the synth."*
  *(On non-audio models like Claude, `listen` skips rendering the WAV and points the model straight to `hear`.)*

### Which tool does what?

| Tool | Best for | Works on |
|---|---|---|
| **`hear`** *(primary)* | Perceptual mix/stem audit (timing, flams, masking, mud, harshness, loudness, pumping, tuning, unison beating, stereo/phase, clipping/DC/clicks) and loudness-matched before/after diffs (`compare_moment` / `compare_branch`). | **Every model** (all providers & MCP). |
| **`listen`** *(optional)* | Hearing raw timbre, vocals, or instrument character directly via a short (≤ 30 s) 16-bit stereo WAV snippet. | **Audio-input models only** (e.g. Gemini; MCP `ContentBlock::audio`). |
| **`render_and_analyze`** | Raw low-level DSP stats (10-band spectrum, onset list, silences, CLAP vibe comparison via `compare_to`). | Every model. |
| **`view_spectrogram`** | Visual mel spectrogram PNG (`image/png`). | Vision-capable models. |

> **Imported audio clips vs. multi-track projects:** On a single imported audio file, `hear` gives you loudness/LRA/pumping, tonal balance (mud/harshness), 12-TET pitch/tuning, stereo width & low-end mono phase, and artifacts — it does not caption instruments or vocals. On a multi-track DAW project, it additionally unlocks per-stem P-center microtiming, flams, exact partial-loudness masking with culprits, and cross-track unison beating.

---

## 3. Psychoacoustic Models & JND Reference

All DSP lives in pure, deterministic Rust (`crates/analysis`, zero ML dependencies, zero external C libraries). Every function is total (silence, empty spans, and non-finite samples never panic).

### 3.1 Audibility Tiers & Calibration Constants

| Audibility Tier | `audibility_ratio` | Signal-detection $d'$ | Perceptual meaning |
|---|---|---|---|
| `imperceptible` | `< 0.5` | `< 0.48` | Below human notice — do not chase |
| `borderline` | `0.5 – 1.0` | `0.48 – 0.95` | Subtle; careful listeners may notice on A/B |
| `clear` | `1.0 – 2.5` | `0.95 – 2.38` | At or above the published threshold |
| `obvious` | `≥ 2.5` | `≥ 2.38` | Unmistakable to any listener |

#### Complete JND Table (verified against `crates/analysis/src/*.rs`)

| Domain | Constant | Value | Basis / Reference |
|---|---|---|---|
| Microtiming (provisional) | `PROVISIONAL_TIMING_JND_FLOOR_MS` | `max(6.0 ms, 2.5% × IOI)` | Friberg & Sundberg (1995), *JASA* 98(5) |
| Cross-voice flam | `FLAM_JND_MS` / `FLAM_FUSION_MS` | `15.0 ms` (suppress `< 5.0 ms`) | Hirsh (1959); Rasch (1979) |
| Partial-loudness masking (buried) | `BURIED_DB` | `10.0 dB` (the mix halves the track's loudness) | Moore, Glasberg & Baer (1997), *JAES* 45(4); sone scale |
| Masking change in a diff | `MASKING_JND_DB` | `2.0 dB` | Level-change JND range |
| Tonal balance (mud / harshness) | — | not judged (pink-noise reference only; diffs use `SPECTRAL_DIFF_JND_DB`) | Toole & Olive (1988); Bücklein (1981) |
| Master-limiter pumping | `PUMPING_JND_DB` | `1.5 dB` (1.5–12 Hz) | Viemeister (1979) modulation sensitivity |
| Melodic tuning | `TUNING_JND_CENTS` | `10.0 cents` | Wier, Jesteadt & Green (1977); Vurma & Ross (2006) |
| Cross-track unison/octave beating | `UNISON_BEATING_JND_CENTS` | `5.0 cents` | Sustained beating audibility |
| Stereo phase cancellation | `PHASE_CANCEL_JND_DB` | `2.0 dB` | Mono-sum cancellation vs. stereo RMS |
| Low-end mono loss (`< 150 Hz`) | `LOW_END_MONO_JND_DB` | `2.0 dB` (`LOW_END_CUTOFF_HZ = 150.0`) | Sub/bass mono compatibility |
| L/R stereo balance | `STEREO_BALANCE_JND_DB` | `1.5 dB` | Interaural level shift |
| Hard clipping | `CLIP_RUN_JND_SAMPLES` / `TRUE_PEAK_OVERSHOOT_JND_DB` | `3 samples` / `1.0 dBTP` | Consecutive full-scale run & 4× oversampled true peak |
| DC offset | `DC_OFFSET_JND` | `0.01` (−40 dBFS) | Audible thump / headroom loss |
| Clicks / discontinuities | `CLICK_JND_AMP` | `0.05` | High-passed transient residual spike |
| Edit diff: raw level | `LEVEL_DIFF_JND_DB` | `1.0 dB` | Jesteadt, Wier & Green (1977), *JASA* 61 |
| Edit diff: matched ERB timbre | `SPECTRAL_DIFF_JND_DB` | `1.5 dB` | Loudness-matched specific-loudness-weighted ERB RMS |
| Edit diff: localized residual | `DIFF_MEAN_LOUDNESS_JND_PCT` / `DIFF_P95_LOUDNESS_JND_PCT` | `5.0%` mean / `12.0%` p95 | Time-localized `|N'_after_matched - N'_before|` |

### 3.2 Domain Breakdown

1. **Microtiming, Perceptual Attack Time (P-center) & Flams (`crates/analysis/src/timing.rs`):**
   - 16-channel ERB-spaced 4th-order Gammatone filterbank (`80 Hz – 12 kHz`) with compressive loudness envelopes (`exp = 0.6`).
   - Measures both physical onset (5% rise) and **Perceptual Attack Time / P-center** (50% loudness rise; Vos & Rasch 1981; Danielsen et al. 2019). Each channel is averaged over one period of its center frequency and read ahead by its own group delay, so low notes (808s, bass) time as accurately as drums.
   - A note is timed only when its loudness at least doubles and reaches half-loudness within 20 ms. Pads, swells and legato lines usually fail that; a voice with under half its notes timed reports `judged: false` and is never called early or late. Flams are 5–50 ms; wider gaps are separate events.
   - Decomposes every hit into MIDI grid + intentional `swing_warp` + physical lag (sample leading silence / plugin latency) + acoustic attack rise.
   - Pairs simultaneous intended hits across tracks/pads to detect **flams** (`5–85 ms`; sub-5 ms fuses perceptually and is suppressed).
   - Flags `masked_in_mix` when a stem's timing deviation is buried under louder tracks.

2. **38-ERB Auditory Front End & Loudness (`crates/analysis/src/auditory.rs`, `lufs.rs`):**
   - Dual-resolution STFT (4096-pt below `500 Hz`, 1024-pt above `500 Hz`) at `10 ms` hop (`AUDITORY_HOP_SEC = 0.010`), outer/middle-ear weighting, `38` ERB-rate `roex` channels (`Cam 1.8 ≈ 49 Hz` to `16 kHz`), calibrated to `NOMINAL_SPL_AT_0DBFS = 94.0 dB SPL` (so a `1 kHz` tone at `40 dB SPL` = `1.00 sone`, matching ISO 532-2 / Moore–Glasberg 1997).
   - Glasberg & Moore (2002) asymmetric short-term loudness integration (`sones`, `phons`), alongside stereo ITU-R BS.1770-4 integrated LUFS, EBU R128 LRA, 4× oversampled true peak (`dBTP`), and master-limiter gain-reduction pumping (`1.5–12 Hz` modulation depth).

3. **Partial-Loudness Masking & Tonal Balance (`crates/analysis/src/masking.rs`):**
   - Computes each stem's partial specific loudness $N'_p(z, t)$ in the presence of the exact *mix-minus-stem* masker excitation $E_{\text{mask}}(z, t)$.
   - Reports **`survival_pct`** (% of solo loudness that survives in the mix), `masking_attenuation_db`, worst masked ERB regions, and ranked **`culprits`** (including return buses such as heavy reverb washing out a vocal or snare).
   - **Tonal balance:** 5 perceptual regions (`sub`, `low_mid` 150–500 Hz, `mid`, `presence` 2–6 kHz, `air`) compared against a pink-noise studio reference curve, reporting **mud** (`excess_db`, `crowding_stems`, `culprits`) and **harshness** (`excess_db`, `culprits`). Pink noise is not a genre target (hip-hop sits far above it in the lows), so these carry no tier and stay out of the summary; use a `compare_moment` diff to judge a change.

4. **Pitch, Tuning & Unison Beating (`crates/analysis/src/tuning.rs`):**
   - Per-note median f0 vs. intended MIDI pitch + detune in cents (on pitched synth/sampler tracks) and 12-TET pitch-track tuning on imported audio clips.
   - Detects sustained cross-track **unison and octave beating** (`5–50 cents` detuning between overlapping notes on different tracks). An Osmium patch that detunes its own oscillators (a chorused pad) only reports beating wider than that detune plus the 5-cent JND.
   - A note read more than 50 cents from its intended pitch is counted as unpitched (the tracker locked onto another chord tone), never as out of tune.

5. **Stereo Image, Mono Phase & Technical Artifacts (`crates/analysis/src/stereo.rs`):**
   - L/R correlation, stereo width, L/R balance (`dB`), full-band mono-sum loss & phase cancellation, plus dedicated **`< 150 Hz` low-end mono check** (catches out-of-phase sub/bass that disappears on club PA or phone speakers).
   - Artifact detectors with per-track culprit attribution: hard clipping (consecutive full-scale sample runs + true-peak overshoot), DC offset, and sudden clicks/discontinuities.

6. **Loudness-Matched Before/After Edit Diff (`crates/analysis/src/diff.rs`):**
   - Triggered by passing `compare_moment` or `compare_branch` to `hear`.
   - Separates raw level delta (`LEVEL_DIFF_JND_DB = 1.0 dB`) from **loudness-matched** timbral change (`SPECTRAL_DIFF_JND_DB = 1.5 dB` across 5 regions) and **time-localized specific-loudness residual** (catches transient/timing moves while ignoring inaudible global 180° polarity flips).
   - Emits `diff.per_track[]` (level, sones, survival %, masking attenuation, timing, tuning deltas) and explicit **`diff.collateral[]`** regression flags (newly buried tracks that weren't turned down, increased limiter pumping, new clipping/DC/clicks, degraded mono phase).

---

## 4. Architecture: Single-Pass Stem Tap, MCP & UI Gating

- **Single-pass stem tap (`crates/engine::render_offline_stems`):** Runs an offline clone of the project at `48 kHz` (`HEAR_RATE`) without ever touching the live audio thread, transport, or Loro document. Captures post-fader stereo stems for every track, every return bus, pre-master, post-master, and per-frame master-limiter gain reduction in one pass. Multi-voice drum kits additionally isolate individual pads so kick/snare/hat onsets never smear each other.
- **Read-only parity (`crates/core`, `crates/headless`):** Both `hear` and `listen` are `Query` variants in `crates/core/src/command.rs`. They return `engine_required` on a document-only core and are intercepted by `Dispatcher` in `crates/headless/src/dispatch.rs`.
- **MCP rich audio content (`crates/headless/src/mcp.rs`):** `audio_tool_result` converts `listen` output into `[ContentBlock::audio(wav_base64, "audio/wav"), ContentBlock::text(metadata_json)]`, keeping base64 out of text blocks.
- **UI agent capability gating & history hygiene (`ui/src/agent/`):**
  - `ProviderInfo.audioInput(model)` (`realProviders.ts`): `true` for Google Gemini, `false` for Anthropic Claude, model-hint matched for OpenAI / OpenRouter / OpenAI-compatible / scripted.
  - `tools.ts`: when `audioInput: false`, `listen` skips the render entirely and returns a note pointing to `hear`; when `audioInput: true`, it emits a `{ type: "file", mediaType: "audio/wav", data }` content part.
  - `loop.ts`: `stripMediaToolOutputs` replaces past-turn `listen` WAVs with `"[audio clip omitted from history]"` so megabytes of base64 never accumulate across turns.
  - `chips.ts`: `hear` and `listen` chips never stringify raw payloads.

---

## 5. Validation, Human ABX Calibration & Blind LLM Evals

### Automated DSP & Integration Tests (`cargo test`)
Every layer is validated against planted ground-truth edits through real commands:
- `crates/analysis/tests/hearing_timing.rs` — Gammatone P-center accuracy, swing immunity, flams.
- `crates/analysis/tests/hearing_masking.rs` — ISO 532-2 reference sone/phon calibration, partial-loudness masking, mud/harshness, pumping.
- `crates/analysis/tests/hearing_tuning_stereo.rs` — cents accuracy, unison beating, stereo/low-end mono phase, clipping/DC/click detection.
- `crates/analysis/tests/hearing_diff.rs` — identical/polarity-flipped immunity, level vs. loudness-matched timbre separation, localized timing diff.
- `crates/headless/tests/hear.rs` — full end-to-end suites (70/90/120/174 BPM dry/reverb/limiter p95 ≤ 1.0 ms, leading-silence lag, 50% swing, masking culprits, Pandora artifact attribution, `compare_moment`/`compare_branch` helpful vs. collateral edits).
- `crates/headless/tests/listen.rs` — valid 16-bit stereo WAV at 24 kHz & 16 kHz, 30 s cap, sample-rate validation, MCP `ContentBlock::audio`.

### Human 2AFC Timing Calibration (`site/listening-test/`)
Measure your own empirical timing JND on headphones and compare it directly against `hear`'s `1.0x JND` line.

**Anyone can help:** take it at https://ramigb.github.io/ramiwebdaw/listening-test/ and attach the downloaded JSON to a [GitHub issue](https://github.com/ramigb/ramiwebdaw/issues/new?title=Timing%20test%20results) named "Timing test results" (use a nickname; issues are public). The clips are pre-rendered and committed. To regenerate them locally:
```bash
cargo run -p rdaw-headless --example gen_abx_timing -- site/listening-test/stimuli
python3 -m http.server 8099 --directory site
# Open http://127.0.0.1:8099/listening-test/
```
Includes **Condition 1** (Hats + Snare at 90 BPM — Friberg & Sundberg anchor) and **Condition 2** (Full Boom-Bap Groove at 90 BPM — Astra's late-snare test) with a 20-trial adaptive staircase mode and JSON export.

### Blind LLM Comparison Eval (`evals/hearing-abx.mjs`)
Compares **text ears** (anonymized `hear` JSON reports only) vs. **raw ears** (loudness-matched stereo WAVs only) on the exact same blind 2AFC stimulus pairs:
```bash
# Free offline harness verification (zero LLM calls):
node evals/hearing-abx.mjs --mode text-ears --provider scripted --condition all --trials 10

# Real-LLM runs (refused with exit 2 unless RDAW_EVAL_OK=1; use --dry-run first):
RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… node evals/hearing-abx.mjs \
  --mode text-ears --provider anthropic --model claude-sonnet-5-5 --condition groove_90 --trials 10

RDAW_EVAL_OK=1 GOOGLE_GENERATIVE_AI_API_KEY=… node evals/hearing-abx.mjs \
  --mode raw-ears --provider google --model gemini-2.5-pro --condition groove_90 --trials 10
```

---

## 6. LLM & Agent Playbook (`hear` & `listen`)

### Tool Arguments

| Query | Arguments | Defaults & Limits |
|---|---|---|
| `hear` | `range?: {start, end}`, `tracks?: string[]`, `moment?: string`, `branch?: string`, `compare_moment?: string`, `compare_branch?: string`, `include_hits?: bool` | `range`: `0..last clip` (refused above ~1 GB of stem buffers; the error names the longest range that fits); default output is compact (no `worst_hits`/`worst_notes`/`d_prime`, top 5 flams and beating pairs); `moment` and `branch` are mutually exclusive; `compare_moment` and `compare_branch` are mutually exclusive; `include_hits`: `false` (cap 200/voice). |
| `listen` | `range?: {start, end}`, `tracks?: string[]`, `moment?: string`, `branch?: string`, `sample_rate?: 16000 \| 24000 \| 48000` | `range`: `0..last clip` (**max 30 s** — pass a 2–4 bar range on long songs); `sample_rate`: `24000` Hz; 16-bit stereo PCM WAV. |

### Recommended Closed-Loop Mixing Workflow

1. **Snapshot before editing:** note the current head moment from `list_history` (or work on a branch).
2. **Audit first:** call `hear {"range":{"start":0,"end":30720}}` for the bars you care about (bars 1–8 here; a whole 3-minute song takes ~20 s and ~1 GB). Focus only on `clear` (`≥ 1.0x`) and `obvious` (`≥ 2.5x`) findings that conflict with the user's musical intent. Ignore `imperceptible` (`< 0.5x`) findings.
3. **Make targeted edits:** e.g. cut a masking culprit's competing frequency band, adjust pad/track level, fix a lagging sample, or narrow sub-150 Hz stereo width.
4. **Verify with diff:** call `hear {"compare_moment":"<pre_edit_moment>","range":...}`. Check:
   - `diff.verdict.audible` — did the edit actually cross human JND after loudness matching?
   - `diff.per_track` — did the target track's `survival_pct` / timing / tuning improve?
   - `diff.collateral` — did the edit accidentally bury another track, increase limiter pumping, or introduce clipping/clicks?

### Common Pitfalls

- **Don't chunk `analyze_audio` bar-by-bar when `hear` answers in one call.** One `hear` call over `range` returns loudness, tonal balance, masking, timing, tuning, stereo, and artifacts together.
- **Don't chase `imperceptible` numbers.** A 2 ms timing offset or 0.3 dB level difference is below human JND — leave it alone.
- **Respect musical intent.** Swing, laid-back snares, warm low-end, or creative pumping can be audible *and* desirable. Always check `<taste>` and the user's request before "fixing" an audible trait.
- **Keep `listen` short.** `listen` is capped at 30 s and only helps audio-input models; prefer 2–4 bars (`7680`–`15360` ticks).

---

## 7. Compact LLM Reference Card

```text
MACHINE HEARING QUICK REFERENCE (RamiWebDAW)
────────────────────────────────────────────
PRIMARY TOOL (every model):
  hear { range?, tracks?, moment?, branch?, compare_moment?, compare_branch?, include_hits? }
  - Read-only single-pass stem-tapped audit at 48 kHz.
  - Top-level keys: summary, calibration, loudness (LUFS/LRA/dBTP/sones/phons/pumping),
    masking[] (survival_pct, culprits[]), tonal_balance (mud 150-500Hz, harshness 2-6kHz),
    timing[] (P-center vs grid+swing, masked_in_mix), flams[], tuning[], unison_beating[],
    stereo (correlation, width, low_end <150Hz mono loss), artifacts (clipping, dc, clicks),
    diff? (when compare_moment or compare_branch is passed: verdict, loudness, spectral,
    residual, per_track[], collateral[]).

AUDIBILITY TIERS (deviation / human JND):
  < 0.5  imperceptible  → clean; do not touch
  0.5–1  borderline     → subtle on A/B
  1–2.5  clear          → at/above the published threshold
  ≥ 2.5  obvious        → unmistakable

OPTIONAL RAW AUDIO (audio-input models only; skipped on Claude):
  listen { range?, tracks?, moment?, branch?, sample_rate?: 16000|24000|48000 }
  - Max 30 s stereo 16-bit WAV (default 24 kHz); MCP returns ContentBlock::audio.

CLOSED-LOOP MIX PATTERN:
  1. hear { range } → inspect clear/obvious findings
  2. Apply targeted EQ / level / timing / stereo fix
  3. hear { range, compare_moment: "<before>" } → confirm diff.verdict.audible && empty diff.collateral
```
