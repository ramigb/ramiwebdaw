# Handoff: check.sh speed tiers (`devin/osmium`)

## What changed and why

`scripts/check.sh` used to run every check serially on every iteration. It now has explicit tiers:

- `scripts/check.sh --quick`: fmt + `cargo check --workspace --all-targets` + UI typecheck. Measured warm wall time: **2.75 s**. Not a commit gate.
- `scripts/check.sh --fast`: everything except Playwright. Not a commit gate.
- `scripts/check.sh`: the full commit gate, still running every automated check.
- `scripts/check.sh --serial`: the old one-step-at-a-time behavior for debugging ordering/timing failures.

Full/fast mode compiles the Rust test binaries once, then `scripts/test-parallel.mjs` runs them in bounded parallel lanes. The lanes are memory-aware because this WSL box has 16 cores but only about 8 GB RAM:

- small test binaries run up to `RDAW_TEST_JOBS=4` at a time;
- the strict `rdaw-ml/index` timing microbenchmark runs alone first;
- rdaw-headless integration binaries run one binary at a time and cap their internal test threads at 4;
- the multi-GB `rdaw-headless/rdaw_headless` unit binary and `rdaw-ml/demucs` run one after another;
- vitest is capped at 4 workers;
- vitest and the scripted agent-vs-headless turns start only after the Rust lanes finish, because the agent harness also drives Demucs.

The integration-thread cap is significant: `rdaw-headless/render_analyze` alone measured **2.51 GB max RSS** with Cargo's default test-thread count versus **0.97 GB** at four threads, while costing only about one second (2.5 s -> 3.5 s).

Full mode now shards Playwright with `RDAW_E2E_SHARDS` (default 3). Each shard gets isolated websocket ports, Vite ports, settings/taste directories, capture input, slice input, export paths, and taste-export paths. The shards use the already-built `target/debug/rdaw-headless` instead of competing for Cargo's target lock. Playwright server readiness now waits for stdout lines rather than TCP probes because closed-loopback TCP connects can hang inside WSL.

The parallel validation exposed a real race in plugin scanning: a scan could finish between `poll_scan()` and `Rack::list()`, producing `scanning: false` with the pre-scan plugin catalog. `Rack::list()` now consumes scan completion and samples scan state under one lock acquisition, and the dispatcher updates the core catalog only when that list call adopted a finished scan. No tests were deleted or weakened.

`ui/src/HistoryScrubber.tsx` now skips canvas drawing in vitest's `test` mode. This is a test-environment guard only; production drawing is unchanged.

This commit also adds the previously untracked agentic-synth design/review notes under `docs/ideas/` and documents the check modes in `README.md` and `docs/architecture.md`.

## How it was tested

Full commit gate run in `/home/ramigb/code/ramiwebdaw-devin-osmium`:

- Final result: `check.sh: OK`
- Wall time: **4:57.81** (`/usr/bin/time -v`; max RSS 3,033,540 KB)
- Playwright: **37/37 passed** in three shards (16/16, 9/9, 12/12; longest shard 2.9 min)
- vitest: **64 files / 768 tests passed**
- scripted agent-vs-headless turns: all 13 passed
- Rust small lane: 74/74 test binaries passed, plus doc tests
- Rust headless integration lane: 16/16 test binaries passed
- Rust model-heavy lane: `rdaw-headless/rdaw_headless` 86/86 passed and `rdaw-ml/demucs` 2/2 passed
- fmt, clippy, schema freshness, UI typecheck: passed
- no Playwright/headless/Vite processes leaked after the run

Additional mode checks:

- `scripts/check.sh --quick`: `check.sh: OK (quick iteration mode; not a commit gate)`, warm wall **2.75 s**
- `scripts/check.sh --fast`: `check.sh: OK (fast mode; Playwright skipped, not a commit gate)` with the same Rust/vitest/agent checks green

## What was not done / known risks

- No Windows or Tauri validation; WSL cannot build `src-tauri`. Rami still needs the normal Windows check.
- No real-LLM evals were run.
- Parallel execution is intentionally memory-conscious, but it still uses more simultaneous memory than `--serial`. On a tighter machine use `--serial`, lower `RDAW_E2E_SHARDS`, or lower `RDAW_TEST_JOBS`.
- Playwright sharding is uneven because Playwright keeps whole spec files together: the shard containing `first-time.spec.ts` is the critical path. Further speedup would need test-file splitting or a custom balanced sharder.
- The plugin-scan race is fixed structurally, but I did not add a deterministic regression test for the exact interleaving; the existing scan tests and the full parallel gate now pass.
