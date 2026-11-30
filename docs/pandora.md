# Pandora: Programmable DSP Audio Effects

**Pandora** is RamiWebDAW's native, programmable, real-time DSP audio effect plugin (`EffectKind::Pandora`, crate `rdaw-pandora`). It lets musicians, sound designers, and AI agents invent, live-code, hot-swap, automate, and save arbitrary audio effects on any track, return bus, or the master strip — with sub-millisecond off-thread compilation, zero audio-thread heap allocations, and smooth click-free transitions.

> **Dual-audience document:** Sections 1–2 and 4 are written for humans using or extending RamiWebDAW. Sections 3 and 5–6 provide an exact language specification, runtime contract, and agent/MCP playbook designed to be ingested directly by LLMs.

## Contents

1. [Overview & Philosophy](#1-overview--philosophy)
2. [Human Guide: Using Pandora in RamiWebDAW](#2-human-guide-using-pandora-in-ramiwebdaw)
3. [Pandora DSP Language Reference](#3-pandora-dsp-language-reference)
4. [Built-in Starter Programs & DSP Cookbook](#4-built-in-starter-programs--dsp-cookbook)
5. [Runtime Architecture, Safety Guardrails & Limits](#5-runtime-architecture-safety-guardrails--limits)
6. [LLM & Agent Playbook (Commands, Queries & MCP)](#6-llm--agent-playbook-commands-queries--mcp)
7. [Compact LLM Reference Card](#7-compact-llm-reference-card)

---

## 1. Overview & Philosophy

Traditional DAWs limit you to fixed stock effects or external binary plugins (VST3/AU). Pandora adds a third pillar: **effects as live, versioned, shareable code** inside the project document.

- **Zero external toolchain:** Pure-Rust lexer, recursive-descent parser, bytecode compiler, and sandboxed VM (`crates/pandora`). No C++, LLVM, or external DSP SDK is required on Linux/WSL, Windows MSVC, or macOS.
- **REPL-like live iteration:** Edit code while playback runs. Valid edits hot-swap with a ~15 ms raised-cosine crossfade; syntax or validation errors keep the previous working DSP program active and return exact `line:col` diagnostics with hints.
- **First-class DAW citizen:** Declared `param`s automatically generate rotary studio knobs in the FX inspector, expose themselves to `set_effect_param`, and appear in Playlist automation lanes.
- **Explore, don't edit:** Source code, display name, preset ID, and parameter values live in the Loro document — participating in undo/redo, time travel, project branches, and P2P multiplayer sync.
- **Parity between humans and AI:** Every Pandora action is a `Command` or `Query` in `crates/core`, automatically exposed to the UI, the in-app agent, and the MCP server.

---

## 2. Human Guide: Using Pandora in RamiWebDAW

### Adding and Opening Pandora

1. Open the **Mixer** (`F9`).
2. Click **`+ FX`** on any track strip, return bus, or the master strip and choose **Pandora**.
3. Click the Pandora insert slot's name or sliders icon. It opens full-width inside the docked bottom **FX** detail strip (next to the **Instrument** tab).

A freshly added Pandora slot starts with a clean gain passthrough program:

```pandora
name "Pandora";
param gain "Gain" = 1.0 [0.0..2.0] "x";

fn process(in_l, in_r) {
    out_l = in_l * gain;
    out_r = in_r * gain;
}
```

### The Pandora Workstation UI

Inside the docked **FX** tab (`ui/src/PandoraControls.tsx`), each Pandora slot provides:

- **Rotary Knob Rack:** Every `param` declared in your DSP source automatically becomes a rotary studio knob. Drag vertically to adjust, or **double-click** a knob to reset it to its declared default value.
- **Live Telemetry & Status Pill:** Shows live CPU load (`%`), average block time (`µs`), ops/sample, peak output (`dB`), and any active safety fault (`fuel_exceeded`, `stack_overflow`, `unstable_output`).
- **Library Bar (Load / Save):**
  - Pick from the 4 built-in starter programs or any user-saved program to hot-swap immediately.
  - Click **Save** to store your current DSP program in your local library so it is available across all projects.
- **Side-by-Side Code Editor:** Toggle the monospace DSP editor to inspect or rewrite the algorithm in place. Compile errors report `line:col` and a hint without interrupting audio playback.
- **Chain Pills:** Hop between effects on the same mixer strip directly from the bottom FX dock.

### Automation & Collaboration

- **Playlist Automation:** Open an automation lane on the track containing a Pandora slot — every declared `param` appears in the target picker with its declared `[min..max]` range.
- **Undo / Branches / Sync:** Swapping code (`set_pandora_code`), loading a library program (`load_pandora_program`), and tweaking knobs (`set_effect_param`) are all undoable Loro transactions.
- **Local Program Library:** User-saved programs are stored as pretty-printed JSON files (`user_<slug>.json`) in:
  - `$RDAW_PANDORA_DIR` if set and non-empty, otherwise
  - `<app data>/ramiwebdaw/pandora/`

---

## 3. Pandora DSP Language Reference

Pandora uses a small, deterministic, C/Rust-inspired language where **every runtime value is a 64-bit IEEE 754 float (`f64`)**. Stereo audio is converted from `f32` to `f64` on entry and sanitized back to `f32` on exit.

### 3.1 Execution Model

A Pandora program defines two lifecycle hooks:

- `fn init()` *(optional)*: Runs once **off the audio thread** when a VM instance is constructed (e.g., to precompute Hann windows or wavetables). Runs with a generous initialization budget (`4,000,000` ops).
- `fn process(in_l, in_r)` *(required, exactly 2 parameters)*: Runs once per stereo frame on the audio thread.
  - Before each call, `out_l` is pre-initialized to `in_l` and `out_r` to `in_r`. If you omit assigning `out_l` or `out_r`, that channel passes dry input through.
  - Write your processed stereo output to `out_l` and `out_r`.

### 3.2 Lexical Rules

- **Comments:** Line comments `// ...` and non-nested block comments `/* ... */`.
- **Numbers:** Finite `f64` literals. Supports decimals (`0.5`, `.25`), digit separators (`48_000`, `1_000.5`), and scientific notation (`1e-4`, `2.5E+3`).
- **Booleans:** `true` compiles to `1.0`, `false` compiles to `0.0`.
- **Strings:** Double-quoted `"..."` with escapes `\"`, `\\`, `\n`, `\t` (no raw newlines). Used only in `name` and `param` labels/units.
- **Identifiers:** `[A-Za-z_][A-Za-z0-9_]*`.
- **Keywords:** `name`, `param`, `state`, `const`, `fn`, `let`, `if`, `else`, `while`, `for`, `return`, `break`, `continue`, `true`, `false`.

### 3.3 Top-Level Declarations

Only `name`, `param`, `const`, `state`, and `fn` are valid at top level (stray `;` are ignored).

#### Program Name
```pandora
name "Warm Tape Drive";
```
Optional. Defaults to `"Pandora"` if omitted.

#### Parameters (`param`)
```pandora
param <id> ["Label"] = <default> [<min>..<max>] ["unit"];
```
- `<id>`: Unique identifier exposed to code, UI, automation, and `set_effect_param`.
- `"Label"` *(optional)*: Human-readable knob label (defaults to `<id>`).
- `<default>`, `<min>`, `<max>`: Signed numeric literals. Must be finite, `min < max`, and `min <= default <= max`.
- `"unit"` *(optional)*: Display unit string (e.g. `"Hz"`, `"ms"`, `"dB"`, `"st"`, `"x"`). Empty string `""` is treated as no unit.
- **Read-only in DSP code** (cannot be assigned to). Automatically smoothed per sample (~5 ms 1-pole low-pass) to prevent zipper noise.
- Max **32** parameters per program.

#### Constants (`const`)
```pandora
const N = 256.0;
const INV_TWO_PI = 0.159154943;
```
Signed numeric literal bound at compile time (inlined as `PushConst`). Read-only.

#### Persistent State (`state`)
```pandora
state phase = 0.0;      // scalar state (initial value optional; defaults to 0.0)
state lp_l;             // scalar state initialized to 0.0
state delay_buf[48000]; // zero-initialized persistent f64 array
```
- Persists across samples and blocks for the lifetime of the VM (and across parameter edits when the program hash is unchanged).
- Array sizes must be positive integers in `1..=1_048_576`, subject to the per-instance caps: max **256** scalars, max **64** arrays, max **524,288** total array elements (~4 MiB of `f64`).
- On every store to a scalar or array element, non-finite values become `0.0` and sub-threshold denormals (`|v| < 1e-15`) are flushed to `0.0`.

#### Functions (`fn`)
```pandora
fn soft_clip(x, drive) {
    return tanh(x * drive) / max(tanh(drive), 0.001);
}
```
- All parameters and return values are `f64`.
- Omitting `return` or writing `return;` returns `0.0`.
- Helper functions can read/write top-level `state` scalars and arrays, read `param`s and globals, and call other user functions (recursion is bounded by the call-frame stack limit of 32).
- `state` arrays cannot be passed as arguments to user-defined functions; access them directly by name or pass them to built-in array/FFT intrinsics.

### 3.4 Statements & Control Flow

- **Local binding:** `let x = expr;` (scoped to the function; mutable via assignment).
- **Assignment:** `x = expr;`, `x += expr;`, `x -= expr;`, `x *= expr;`, `x /= expr;` (valid on locals, scalar `state`, `out_l`, `out_r`, and `arr[idx]`).
- **Conditionals:**
  ```pandora
  if cond { ... } else if cond2 { ... } else { ... }
  ```
  Parentheses around `cond` are optional.
- **Loops:**
  ```pandora
  while cond { ... }
  for (let i = 0; i < 256; i += 1) { ... }
  for let i = 0; i < 256; i += 1 { ... }
  ```
  `init`, `cond`, and `step` in `for` are each optional. Supports `break;` and `continue;`.
- **Truthiness:** `0.0` is false; any non-zero value is true.

### 3.5 Operators & Precedence

From lowest to highest precedence:

| Precedence | Operators | Notes |
|---|---|---|
| 1 (lowest) | `\|\|` | Logical OR → `1.0` or `0.0` (both operands evaluated) |
| 2 | `&&` | Logical AND → `1.0` or `0.0` (both operands evaluated) |
| 3 | `==`, `!=` | Float equality with epsilon `abs(a - b) < 1e-12` |
| 4 | `<`, `<=`, `>`, `>=` | Standard numeric comparison → `1.0` or `0.0` |
| 5 | `+`, `-` | Addition, subtraction |
| 6 | `*`, `/`, `%` | Safe: `x / 0.0` and `x % 0.0` return `0.0`. `%` is signed remainder (can be negative); use `mod(a, b)` for wrap-around! |
| 7 (highest) | `-x`, `!x`, `+x` | Unary negation, logical NOT (`0.0 → 1.0`, else `0.0`), unary plus |

### 3.6 Built-in Constants & Runtime Globals

| Identifier | Access | Description |
|---|---|---|
| `pi` | const | `3.141592653589793` ($\pi$) |
| `tau` | const | `6.283185307179586` ($2\pi$) |
| `e` | const | `2.718281828459045` (Euler's number) |
| `sample_rate` | read-only | Engine sample rate in Hz (e.g. `48000.0`) |
| `tempo_bpm` | read-only | Project tempo in BPM, clamped to `[20.0, 400.0]` |
| `block_size` | read-only | Frame count of the current audio block |
| `sample_index` | read-only | Monotonic sample counter since VM creation (`0, 1, 2, ...`) |
| `time_sec` | read-only | `sample_index / sample_rate` in seconds |
| `playing` | read-only | `1.0` while the transport plays, `0.0` when stopped. Effects keep running when stopped (so reverb and delay tails ring out); multiply any sound the program makes on its own (`noise()` hiss, crackle, oscillators) by a smoothed `playing` so it stops with the beat |
| `out_l`, `out_r` | read/write | Current stereo output frame (pre-initialized to `in_l`, `in_r` each sample) |

### 3.7 Built-in Functions & Intrinsics

All scalar built-ins guard domains against NaN/Inf explosions:

#### Noise
| Function | Behavior |
|---|---|
| `noise()` | White noise in `[-1.0, 1.0]` using a fast deterministic `xorshift64*` PRNG seeded per program hash. |

#### Trigonometry & Hyperbolic
| Function | Behavior / Safety Guard |
|---|---|
| `sin(x)`, `cos(x)`, `tan(x)`, `atan(x)` | Standard trig in radians |
| `asin(x)`, `acos(x)` | Input clamped to `[-1.0, 1.0]` |
| `atan2(y, x)` | Four-quadrant arctangent |
| `sinh(x)`, `cosh(x)` | Input clamped to `[-20.0, 20.0]` |
| `tanh(x)` | Smooth waveshaper / saturator in `(-1, 1)` |

#### Exponential, Logarithmic & Roots
| Function | Behavior / Safety Guard |
|---|---|
| `exp(x)` | Input clamped to `[-50.0, 50.0]` |
| `log(x)`, `log2(x)`, `log10(x)` | Natural / base-2 / base-10 log; input clamped to `max(x, 1e-12)` |
| `pow(a, b)` | `a.powf(b)` |
| `sqrt(x)` | Input clamped to `max(x, 0.0)` |
| `hypot(a, b)` | $\sqrt{a^2 + b^2}$ without overflow |

#### Rounding, Clamping & Interpolation
| Function | Behavior |
|---|---|
| `abs(x)`, `floor(x)`, `ceil(x)`, `round(x)` | Standard rounding / magnitude |
| `fract(x)` | Fractional part `x - floor(x)` in `[0.0, 1.0)` |
| `sign(x)` | `-1.0`, `0.0`, or `1.0` |
| `min(a, b)`, `max(a, b)` | Minimum / maximum |
| `clamp(x, lo, hi)` | Clamps `x` to `[lo, hi]` (handles swapped `lo > hi` safely) |
| `lerp(a, b, t)` | Linear interpolation `a + (b - a) * t` |
| `smoothstep(e0, e1, x)` | Hermite S-curve $3t^2 - 2t^3$ for $t = \text{clamp}((x - e_0)/(e_1 - e_0), 0, 1)$ |
| `mod(a, b)` | **Euclidean modulo** `a.rem_euclid(b)` (always in `[0, b)`, or `0.0` if `b == 0.0`) |

#### Audio & Musical Conversions
| Function | Formula / Safety Guard |
|---|---|
| `db2lin(db)` | $10^{\text{clamp}(db, -120, 60) / 20}$ |
| `lin2db(x)` | $20 \log_{10}(\max(|x|, 10^{-6}))$ |
| `mtof(midi)` | $440 \cdot 2^{(\text{clamp}(midi, -24, 150) - 69) / 12}$ (MIDI note → Hz; `mtof(69) = 440`) |
| `ftom(hz)` | $69 + 12 \log_2(\max(hz, 1.0) / 440)$ (Hz → MIDI note) |

#### State Array, Delay & Spectral Intrinsics
| Intrinsic | Signature & Behavior |
|---|---|
| `arr[idx]` | Safe wrap-around read/write (`floor(idx).rem_euclid(len)`). Non-finite index reads `0.0` / ignores write. |
| `len(arr)` | Returns the declared length of `state` array `arr` as `f64`. |
| `buf_read_lerp(arr, pos)` | Linearly interpolated circular read at fractional index `pos` (wrapped modulo `len(arr)`). |
| `delay_read(arr, delay_samples, write_pos)` | Circular delay-line read with linear interpolation at `write_pos - max(delay_samples, 0.0)`. |
| `fft(re_buf, im_buf, size)` | In-place, zero-allocation radix-2 Cooley-Tukey **forward FFT** on two distinct `state` arrays. `size` must be a power of two in `16..=2048` and `<= len(re_buf), len(im_buf)`. Charges `size * log2(size)` fuel. Returns `0.0`. |
| `ifft(re_buf, im_buf, size)` | In-place radix-2 **inverse FFT**, normalized by `1 / size`. Same constraints and fuel charge as `fft`. Returns `0.0`. |

---

## 4. Built-in Starter Programs & DSP Cookbook

### 4.1 Built-in Starters (`crates/pandora/src/examples.rs`)

| Program ID | Name | Key DSP Techniques Demonstrated |
|---|---|---|
| `builtin_tape_grit` | **Tape Grit & Tilt** | Asymmetric `tanh` waveshaper helper `fn saturate(x, d, b)`, 1-pole DC blocker (`0.0005`), 1-pole tone low-pass (`1 - exp(-tau * tone / sample_rate)`), wet/dry `lerp`. |
| `builtin_shimmer_pitch_delay` | **Shimmer Pitch Delay** | Stereo circular delay lines (`state del_l[48000]`), cross-channel feedback, dual-tap Hann-windowed pitch shifter (`delay_read` + two phase-offset taps), high-frequency feedback damping, `tanh` feedback limiter. |
| `builtin_spectral_gate` | **Spectral Gate & Tilt** | Full 256-point STFT overlap-add (50% hop = 128) using `fn init()` to precompute a Hann window, `fft`/`ifft` intrinsics, per-bin magnitude gating (`hypot`), and spectral tilt (`pow(2.0, ...)`). |
| `builtin_stereo_auto_filter` | **Stereo Auto-Filter** | Chamberlin State-Variable Filter (SVF) with stereo-spread LFO modulation, frequency clamping (`sample_rate * 0.42`), and `tanh` bandpass saturation to keep high resonance musical and stable. |

### 4.2 Practical DSP Recipes

#### One-Pole Low-Pass & DC Blocker
```pandora
// Cutoff coefficient (0..1)
let a = clamp(1.0 - exp(-tau * cutoff_hz / sample_rate), 0.0001, 0.99);
lp += a * (x - lp);

// Gentle DC blocker (~4 Hz at 48 kHz)
dc += 0.0005 * (x - dc);
let ac = x - dc;
```

#### Tempo-Synced LFO
```pandora
// divisions: 0.25 = 16th, 0.5 = 8th, 1.0 = quarter note, 4.0 = 1 bar
let beats_per_sec = tempo_bpm / 60.0;
let lfo_hz = beats_per_sec / divisions;
phase = mod(phase + lfo_hz / sample_rate, 1.0);
let lfo = sin(tau * phase);
```

#### Circular Delay Line with Feedback
```pandora
state buf_l[48000];
state w = 0.0;

fn process(in_l, in_r) {
    let d_samps = clamp(time_ms * 0.001 * sample_rate, 1.0, len(buf_l) - 2.0);
    let delayed = delay_read(buf_l, d_samps, w);
    buf_l[w] = tanh(in_l + delayed * feedback);
    w = mod(w + 1.0, len(buf_l));
    out_l = lerp(in_l, delayed, mix);
}
```

#### STFT Overlap-Add Skeleton (`fft` / `ifft`)
```pandora
const N = 256.0;
const HOP = 128.0;
state in_l_buf[256];
state out_l_buf[256];
state win[256];
state re[256];
state im[256];
state pos = 0.0;
state hop = 0.0;

fn init() {
    for (let i = 0; i < 256; i += 1) {
        win[i] = 0.5 - 0.5 * cos(tau * i / 256.0);
    }
}
// Every HOP samples: window into re[] (im[]=0), call fft(re, im, 256),
// process bins 0..256 symmetrically, call ifft(re, im, 256),
// overlap-add re[i] * win[i] * (4.0 / 3.0) into out_l_buf[].
```

---

## 5. Runtime Architecture, Safety Guardrails & Limits

### 5.1 Compilation & Audio-Thread Pipeline

1. **Off-thread compilation (`crates/pandora` + `crates/engine/src/compile.rs`):** Source text is lexed, parsed, validated, and compiled into an immutable `Arc<CompiledProgram>` with an FNV-1a 64-bit `hash`. Parameter keys are pre-seeded on the `FxSlot` so automation never allocates on the audio thread.
2. **Zero-allocation execution (`crates/pandora/src/vm.rs`):** `PandoraVm` pre-allocates its operand stack, call-frame stack, locals buffer, scalars, and state arrays off-thread. `crates/pandora/tests/no_alloc.rs` verifies **0 heap allocations** during `process_block` (including 256-point STFT `fft`/`ifft` and telemetry writes) via `assert_no_alloc`.
3. **Seamless hot-swap (`crates/engine/src/fx.rs` `PandoraState::carry_from`):**
   - **Same program hash:** The existing `PandoraVm` is swapped into the new snapshot so delay lines, filter states, and LFO phases continue unbroken when tweaking parameters or unrelated project state.
   - **Different program hash:** The previous VM is moved into `fading_out` via `mem::swap` (zero allocation, zero drop on the audio thread) and crossfaded into the new VM over **~15 ms** (minimum 64 frames) using a raised-cosine curve $t = \frac{1}{2}(1 - \cos(\pi \cdot p))$.
   - **Parameter preservation:** When replacing code with `set_pandora_code`, any `param` whose `id` existed in the previous program keeps its current value (clamped to the new `[min..max]` range); new params start at their `default`.

### 5.2 Hard Compile-Time & Runtime Caps

| Limit | Value | Purpose |
|---|---|---|
| `MAX_SOURCE_BYTES` | `65,536` (64 KiB) | Bounds compile time and Loro document size |
| `MAX_PARAMS` | `32` | Bounds UI knob rack and pre-allocated param scratch |
| `MAX_SCALARS` | `256` | Bounds scalar state vector |
| `MAX_ARRAYS` | `64` | Bounds array table |
| `MAX_ARRAY_ELEMENTS` | `524,288` (`f64`, ~4 MiB) | Bounds total heap memory per Pandora instance |
| `MAX_BYTECODE_OPS` | `16,384` | Bounds compiled program size |
| `MAX_STACK` | `256` | Pre-allocated operand stack depth |
| `MAX_FRAMES` | `32` | Max nested helper call depth |
| `MAX_LOCALS` | `512` | Pre-allocated local variable slots |
| `MAX_OPS_PER_SAMPLE` | `2,000` (floor `32,768`/block) | Per-block instruction fuel budget |
| `INIT_FUEL` | `4,000,000` | Instruction budget for `fn init()` |
| `PARAM_SMOOTH_MS` | `5.0 ms` | Per-sample 1-pole parameter smoothing time constant |
| `FFT/IFFT size` | Power of 2 in `16..=2048` | Supported radix-2 spectral frame sizes |

### 5.3 Real-Time Safety Guardrails & Faults

Pandora is designed so a buggy or adversarial DSP program can **never** crash the audio thread, hang playback, or blow out a user's speakers:

- **Fuel metering (`RuntimeFault::FuelExceeded`):** Every VM instruction decrements block fuel (`fft`/`ifft` also charge $N \log_2 N$). If fuel hits `0` (e.g. an infinite `while (1)` loop), execution aborts cleanly and the remaining frames in the block fail safe to dry passthrough.
- **Stack protection (`RuntimeFault::StackOverflow`):** Exceeding `MAX_STACK`, `MAX_FRAMES`, or `MAX_LOCALS` aborts the frame and passes dry audio through.
- **Output sanitization (`sanitize_sample`):**
  - `NaN` / `±Inf` → replaced with `0.0` and counted in `non_finite_samples`.
  - Denormals `|x| < 1e-15` → flushed to `0.0`.
  - Soft-clipping knee at `±2.0` (+6 dBFS): levels above `2.0` are smoothly compressed with `2.0 + 2.0 * tanh((|x| - 2.0) / 2.0)`, giving a hard asymptotic ceiling of **`±4.0` (+12 dBFS)**.
- **Runaway latch (`RuntimeFault::UnstableOutput`):** If output is non-finite or exceeds `|x| > 16.0` for **2,400 consecutive samples** (~50 ms at 48 kHz), the VM latches `tripped = true` and fails safe to dry passthrough until a new program is loaded.

### 5.4 Lock-Free Telemetry (`TelemetrySnapshot`)

Every `FxSlot::pandora` owns an `Arc<PandoraTelemetry>` updated with `Relaxed` atomics on the audio thread and read via `get_pandora_status`:

| Field | Meaning |
|---|---|
| `blocks_processed` | Total audio blocks processed since VM creation |
| `avg_block_us` | Exponentially smoothed block execution time (µs) |
| `peak_block_us` | Worst-case single block time (µs) |
| `cpu_load_pct` | `avg_block_us` as a percentage of real-time block duration (capped at `999.99`) |
| `avg_ops_per_sample` | Average VM instructions executed per stereo sample in the last block |
| `peak_output_db` | Peak post-sanitizer output level in dBFS (`-120.0` when silent) |
| `clipped_samples` | Cumulative count of samples that engaged the `±2.0` soft-clipper |
| `non_finite_samples` | Cumulative count of NaN/Inf output samples caught |
| `fuel_exceeded_count` | Number of blocks that tripped the fuel budget |
| `fault` | `"none"`, `"fuel_exceeded"`, `"stack_overflow"`, or `"unstable_output"` |
| `program_hash` | 64-bit FNV-1a hash of the active compiled source |

---

## 6. LLM & Agent Playbook (Commands, Queries & MCP)

Every Pandora capability is exposed identically to the built-in agent and external MCP clients (`rdaw-headless --mcp-stdio`).

### 6.1 Tool Surface

#### Commands (mutate project or user library)

| Command | Undoable | Arguments | Notes |
|---|---|---|---|
| `add_effect` | Yes | `{"track":"t1","kind":"pandora"}` | `track` is a track ID, return-bus ID, or `"master"`. Returns the new `effect` ID (e.g. `"e1"`). |
| `set_pandora_code` | Yes | `{"track":"t1","effect":"e1","source":"...","name?":"Optional"}` | Compiles off-thread and hot-swaps. On compile error, returns `line:col` + hint and keeps the previous program active. Preserves matching `param` values. |
| `set_effect_param` | Yes | `{"track":"t1","effect":"e1","param":"drive","value":6.5}` | Sets any declared Pandora `param` (clamped to `[min..max]`). |
| `add_automation_lane` | Yes | `{"track":"t1","target":"fx:e1:drive"}` | Automates a declared Pandora parameter over time (pair with `set_automation_points`). |
| `load_pandora_program` | Yes | `{"track":"t1","effect":"e1","program_id":"builtin_tape_grit"}` | Loads a built-in or user-saved program into the slot. |
| `save_pandora_program` | No | `{"track":"t1","effect":"e1","name":"My FX","description?":"...","tags?":["..."]}` | Saves the slot's active DSP source to the local Pandora library; returns `{"program_id","name","description","tags","params"}`. |
| `delete_pandora_program` | No | `{"program_id":"user_my_fx"}` | Deletes a user-saved program (built-ins cannot be deleted). |

#### Queries (read-only)

| Query | Arguments | Returns |
|---|---|---|
| `compile_pandora` | `{"source":"..."}` | `{"ok":true,"name","hash","params":[...],"compile_us","bytecode_ops","state_bytes"}` or `{"ok":false,"error":{"line","col","message","hint"}}` |
| `get_pandora_status` | `{"track":"t1","effect":"e1"}` | `{"track","effect","name","source","preset_id","params_schema","params","bypass","telemetry":{...}\|null}` |
| `list_pandora_programs` | `{}` | `{"programs":[{"id","name","description","tags","source","builtin","params":[...]}]}` |
| `render_and_analyze` | `{"range":[0,7680],...}` | Offline audio analysis (RMS, peak, spectral centroid, etc.) to verify how your DSP sounds. |

### 6.2 Recommended Agent Workflow

1. **Discover or create the slot:** Read track/effect IDs from `get_context`. If no Pandora slot exists on the target strip, call `add_effect` with `{"track": "<id>", "kind": "pandora"}`.
2. **Check the library first (optional):** Call `list_pandora_programs` if a built-in or user-saved effect already matches or is a good starting point.
3. **Draft and validate:** Write clean, musical DSP code with well-named `param`s (including a `mix` parameter when appropriate). Optionally dry-run with `compile_pandora` before mutating the project.
4. **Apply & hot-swap:** Call `set_pandora_code`. If you receive a compile error, read the `line:col` and `hint`, fix the source, and retry.
5. **Verify sound and safety:**
   - Call `render_and_analyze` on a bar or two to confirm the effect is audible, balanced, and matches the musical request (avoid silent or overly loud output).
   - Call `get_pandora_status` to check `telemetry.fault == "none"`, `non_finite_samples == 0`, reasonable `clipped_samples`, and healthy `cpu_load_pct` / `avg_ops_per_sample`.
6. **Tune or save:** Adjust knobs with `set_effect_param`, add movement with `add_automation_lane` + `set_automation_points`, and save reusable effects with `save_pandora_program` when asked.

### 6.3 Common LLM Pitfalls (Avoid These)

- **No type annotations:** Do not write `let x: f64 = 0.0;` or `float x = 0.0;`. Everything is `f64`; write `let x = 0.0;`.
- **Use `mod(a, b)`, not `%`, for ring buffers and phasors:** `%` can return negative numbers when `a < 0`; `mod(a, b)` is Euclidean and always in `[0, b)`.
- **Parameters are read-only:** Never assign to a `param` identifier inside `fn process`. Copy it into a `let` local if you need to transform it.
- **No arrays as user-function arguments:** Reference `state` arrays by their top-level name inside helper functions, or pass them to `len`, `buf_read_lerp`, `delay_read`, `fft`, `ifft`.
- **Watch the `2,000` ops/sample fuel budget:** Avoid per-sample loops over large arrays. For FFT/spectral effects, run `fft`/`ifft` only every `HOP` samples (e.g., every 128 samples for a 256-point FFT).
- **Keep filters stable:** Clamp filter cutoffs to `<= sample_rate * 0.42`, clamp resonance `< 1.0`, and wrap feedback loops in `tanh(...)` so high feedback saturates instead of tripping `unstable_output`.
- **Valid `param` ranges:** Always ensure `min < max` and `min <= default <= max`, or compilation will reject the program.

---

## 7. Compact LLM Reference Card

Copy or inject this block when prompting an LLM to author Pandora DSP code:

```text
PANDORA DSP SPEC (all values f64; stereo f32 I/O):
Top-level:
  name "Title";
  param id ["Label"] = default [min..max] ["unit"];   // max 32, read-only, 5ms smoothed, auto-knob & automatable
  const NAME = 123.0;
  state x = 0.0;                                      // max 256 scalars (FTZ < 1e-15)
  state buf[N];                                       // max 64 arrays, <= 524288 total f64 (~4 MiB)
  fn init() { ... }                                   // optional, runs once off-thread
  fn helper(a, b) { return ...; }                     // optional user helpers (max depth 32)
  fn process(in_l, in_r) { out_l = ...; out_r = ...; }// required; out_l/out_r default to in_l/in_r

Statements: let x = e; | x =/+=/-=/*=//= e; | buf[i] = e; | if c {} else {} | while c {} | for (init; c; step) {} | break; | continue; | return [e];
Consts: pi, tau, e
Globals: sample_rate, tempo_bpm (20..400), block_size, sample_index, time_sec, playing (1 playing / 0 stopped), out_l, out_r
Built-ins:
  noise()
  sin cos tan asin acos atan sinh cosh tanh
  exp log log2 log10 pow(a,b) sqrt hypot(a,b) atan2(y,x)
  abs floor ceil round fract sign min(a,b) max(a,b)
  clamp(x,lo,hi) lerp(a,b,t) smoothstep(e0,e1,x) mod(a,b) [Euclidean]
  db2lin(db) lin2db(x) mtof(midi) ftom(hz)
  len(buf) buf_read_lerp(buf, pos) delay_read(buf, delay_samps, write_pos)
  fft(re, im, size) ifft(re, im, size)  // distinct state arrays, size pow2 in 16..=2048, ifft scales 1/N

Limits & Safety:
  64 KiB source | 16384 ops | 2000 ops/sample fuel | soft-clip > ±2.0 (cap ±4.0) | >16.0 or NaN for 2400 samples -> dry bypass
  Hot-swap: ~15 ms raised-cosine crossfade; compile error keeps last working program active.

Tools: add_effect(kind:"pandora") -> compile_pandora -> set_pandora_code -> set_effect_param / add_automation_lane -> get_pandora_status / render_and_analyze -> save_pandora_program / load_pandora_program / list_pandora_programs / delete_pandora_program
```
