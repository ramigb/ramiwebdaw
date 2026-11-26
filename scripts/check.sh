#!/usr/bin/env bash
# RamiWebDAW: verification tiers.
#
#   scripts/check.sh          full commit gate: every automated check
#   scripts/check.sh --fast   everything except Playwright
#   scripts/check.sh --quick  static iteration check: fmt + compile + typecheck
#   scripts/check.sh --serial disable parallel jobs and e2e sharding
#
# The `ramiwebdaw` Tauri package (src-tauri) is excluded in the root Cargo.toml
# and is only built on Windows.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$(pwd)"

usage() {
    cat >&2 <<'EOF'
Usage: scripts/check.sh [--full|--fast|--quick] [--serial]

  --full    fmt, clippy, Rust tests, schema freshness, UI typecheck, vitest,
            agent-vs-headless turns, and sharded Playwright (default)
  --fast    everything except Playwright; not a commit gate
  --quick   fmt, cargo check --all-targets, and UI typecheck; not a commit gate
  --serial  run steps one at a time and force one Playwright shard

Environment:
  RDAW_E2E_SHARDS   Playwright shards in full mode (default: 3)
  RDAW_TEST_JOBS    parallel small Rust test binaries (default: 4)
EOF
}

MODE="full"
SERIAL=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --full)
            MODE="full"
            ;;
        --fast|--no-e2e)
            MODE="fast"
            ;;
        --quick|-q)
            MODE="quick"
            ;;
        --serial)
            SERIAL=1
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage
            echo "unknown argument: $1" >&2
            exit 2
            ;;
    esac
    shift
done

# Tests must never write into the real user taste dir: spawned headless
# binaries get a fresh tempdir (C-268). Left in /tmp.
export RDAW_TASTE_DIR="${RDAW_TASTE_DIR:-$(mktemp -d)}"
# Same for the app settings file (C-334): never the real settings.json.
export RDAW_SETTINGS_DIR="${RDAW_SETTINGS_DIR:-$(mktemp -d)}"

# Agent cycles pile up stale test binaries (hit 93 GB once); wipe the debug cache past 30 GB so WSL can't fill up.
if [ -d target/debug ] && [ "$(du -s --block-size=1G target/debug | cut -f1)" -gt 30 ]; then rm -rf target/debug; fi

if [ ! -d ui/node_modules ]; then
    echo "== npm ci =="
    (cd ui && npm ci)
fi

LOG_DIR="$(mktemp -d)"
trap 'rm -rf "$LOG_DIR"' EXIT
JOB_NAMES=()
JOB_PIDS=()
JOB_LOGS=()

run_step() {
    local name="$1"
    shift
    echo "== $name =="
    "$@"
}

start_job() {
    local name="$1"
    shift
    local log="$LOG_DIR/$name.log"
    ( "$@" ) >"$log" 2>&1 &
    JOB_NAMES+=("$name")
    JOB_PIDS+=("$!")
    JOB_LOGS+=("$log")
    echo "== $name (parallel) =="
}

finish_jobs() {
    local failed=0
    local i status
    for i in "${!JOB_PIDS[@]}"; do
        if wait "${JOB_PIDS[$i]}"; then
            status="ok"
        else
            status="FAILED"
            failed=1
        fi
        echo
        echo "== ${JOB_NAMES[$i]}: $status =="
        cat "${JOB_LOGS[$i]}"
    done
    JOB_NAMES=()
    JOB_PIDS=()
    JOB_LOGS=()
    [ "$failed" -eq 0 ]
}

ui_typecheck() {
    (cd ui && npm run typecheck)
}

ui_vitest() {
    # Vitest otherwise starts close to one jsdom worker per file. On this
    # class of machine that is multiple GB by itself; four workers cost only
    # a few seconds and leave enough headroom for the Rust lanes.
    (cd ui && npm test -- --maxWorkers=4)
}

agent_turns() {
    (cd ui && node ../evals/turns.mjs)
}

compile_rust_tests() {
    local artifacts="$LOG_DIR/rust-test-artifacts.jsonl"
    local cargo_err="$LOG_DIR/rust-test-compile.stderr"
    if ! cargo test --workspace --no-run --message-format json >"$artifacts" 2>"$cargo_err"; then
        cat "$cargo_err"
        return 1
    fi
    cat "$cargo_err"
}

rust_tests_small() {
    node scripts/test-parallel.mjs "$LOG_DIR/rust-test-artifacts.jsonl" \
        --exclude-prefix=rdaw-headless/ \
        --exclude=rdaw-ml/demucs \
        --exclude=rdaw-ml/index
    cargo test --workspace --doc
}

rust_tests_headless_integration() {
    # Each rdaw-headless integration binary owns renderers and audio buffers.
    # They are short but memory-hungry under load, so the binaries get a serial
    # lane and each one caps its own test threads instead of multiplying the
    # big unit-test binary's multi-GB peak.
    RDAW_TEST_JOBS=1 node scripts/test-parallel.mjs "$LOG_DIR/rust-test-artifacts.jsonl" \
        --only-prefix=rdaw-headless/ \
        --exclude=rdaw-headless/rdaw_headless \
        --test-threads=4
}

rust_tests_timing_sensitive() {
    # This microbenchmark has a strict wall-clock assertion. Cargo's normal
    # serial-binary scheduling gives it an uncontended machine; keep that
    # meaning instead of measuring noise from the parallel lanes.
    node scripts/test-parallel.mjs "$LOG_DIR/rust-test-artifacts.jsonl" \
        --only=rdaw-ml/index
}

rust_tests_model_heavy() {
    RDAW_TEST_JOBS=1 node scripts/test-parallel.mjs "$LOG_DIR/rust-test-artifacts.jsonl" \
        --only=rdaw-ml/demucs \
        --only=rdaw-headless/rdaw_headless \
        --test-threads=4
}

run_e2e_shard() {
    local shard="$1"
    local shards="$2"
    local ws_port=$((8766 + (shard - 1) * 10))
    local ws_b_port=$((ws_port + 1))
    local vite_port=$((5174 + (shard - 1) * 10))
    (
        cd ui
        export RDAW_E2E_WS_URL="ws://127.0.0.1:$ws_port"
        export RDAW_E2E_WS_B_URL="ws://127.0.0.1:$ws_b_port"
        export RDAW_E2E_WS_PORT="$ws_port"
        export RDAW_E2E_WS_B_PORT="$ws_b_port"
        export RDAW_E2E_VITE_PORT="$vite_port"
        export RDAW_E2E_SCRATCH_SUFFIX="-s$shard"
        npm run e2e -- --shard="$shard/$shards"
    )
}

run_playwright() {
    local shards="${RDAW_E2E_SHARDS:-3}"
    if [ "$SERIAL" -eq 1 ]; then
        shards=1
    fi
    if ! [[ "$shards" =~ ^[0-9]+$ ]] || [ "$shards" -lt 1 ]; then
        echo "RDAW_E2E_SHARDS must be a positive integer, got: $shards" >&2
        exit 2
    fi

    # check.sh just built this binary. Using it directly avoids every shard
    # serializing on cargo's target lock while the servers start.
    export RDAW_E2E_HEADLESS_BIN="${RDAW_E2E_HEADLESS_BIN:-$ROOT/target/debug/rdaw-headless}"

    if [ "$shards" -eq 1 ]; then
        run_step "playwright" ui_playwright_serial
        return
    fi

    echo "== playwright ($shards shards) =="
    local shard
    for shard in $(seq 1 "$shards"); do
        start_job "playwright-shard-$shard" run_e2e_shard "$shard" "$shards"
    done
    finish_jobs
}

ui_playwright_serial() {
    (cd ui && npm run e2e)
}

echo "== mode: $MODE$([ "$SERIAL" -eq 1 ] && printf ' (serial)' || true) =="
run_step "fmt" cargo fmt --all -- --check

if [ "$MODE" = "quick" ]; then
    echo "quick mode: clippy, tests, schema freshness, agent turns and Playwright are skipped"
    if [ "$SERIAL" -eq 1 ]; then
        run_step "cargo check" cargo check --workspace --all-targets
        run_step "ui typecheck" ui_typecheck
    else
        start_job "cargo check" cargo check --workspace --all-targets
        start_job "ui typecheck" ui_typecheck
        finish_jobs
    fi
    echo "check.sh: OK (quick iteration mode; not a commit gate)"
    exit 0
fi

run_step "clippy" cargo clippy --workspace --all-targets -- -D warnings
run_step "build headless" cargo build -q -p rdaw-headless

if [ "$SERIAL" -eq 1 ]; then
    run_step "test" cargo test --workspace
    run_step "schema freshness" bash scripts/check-schema.sh
    run_step "ui typecheck" ui_typecheck
    run_step "vitest" ui_vitest
    run_step "agent vs headless" agent_turns
else
    # cargo runs test binaries one after another. Compile once, then run the
    # binaries in memory-aware lanes: many small tests in parallel, short but
    # renderer-heavy headless integration binaries serially, and the multi-GB
    # model suites one at a time. Vitest and the agent harness wait for those
    # lanes: both are memory-hungry, and the agent harness drives Demucs too.
    run_step "compile rust tests" compile_rust_tests
    run_step "rust timing-sensitive tests" rust_tests_timing_sensitive
    start_job "rust small tests" rust_tests_small
    start_job "rust headless integration tests" rust_tests_headless_integration
    start_job "rust model-heavy tests" rust_tests_model_heavy
    start_job "schema freshness" bash scripts/check-schema.sh
    start_job "ui typecheck" ui_typecheck
    finish_jobs
    start_job "vitest" ui_vitest
    start_job "agent vs headless" agent_turns
    finish_jobs
fi

if [ "$MODE" = "fast" ]; then
    echo "check.sh: OK (fast mode; Playwright skipped, not a commit gate)"
    exit 0
fi

run_playwright

echo "check.sh: OK"
