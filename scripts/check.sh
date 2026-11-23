#!/usr/bin/env bash
# RamiWebDAW: runs every automated check. Must pass before every commit.
#
# fmt + clippy + cargo test + schema freshness (ui/src/gen/) + UI typecheck +
# vitest + agent-vs-headless turn checks + Playwright.
# The `ramiwebdaw` Tauri package (src-tauri) is excluded in the root Cargo.toml
# and is only built on Windows.
set -euo pipefail

cd "$(dirname "$0")/.."

# Tests must never write into the real user taste dir: spawned headless
# binaries get a fresh tempdir (C-268). Left in /tmp.
export RDAW_TASTE_DIR="${RDAW_TASTE_DIR:-$(mktemp -d)}"
# Same for the app settings file (C-334): never the real settings.json.
export RDAW_SETTINGS_DIR="${RDAW_SETTINGS_DIR:-$(mktemp -d)}"

# Agent cycles pile up stale test binaries (hit 93 GB once); wipe the debug cache past 30 GB so WSL can't fill up.
if [ -d target/debug ] && [ "$(du -s --block-size=1G target/debug | cut -f1)" -gt 30 ]; then rm -rf target/debug; fi

echo "== fmt =="
cargo fmt --all -- --check

echo "== clippy =="
cargo clippy --workspace --all-targets -- -D warnings

echo "== test =="
cargo test --workspace

echo "== schema freshness =="
bash scripts/check-schema.sh

if [ ! -d ui/node_modules ]; then
    echo "== npm ci =="
    (cd ui && npm ci)
fi

echo "== ui typecheck =="
(cd ui && npm run typecheck)

echo "== vitest =="
(cd ui && npm test)

echo "== agent vs headless =="
cargo build -q -p rdaw-headless
(cd ui && node ../evals/turns.mjs)

echo "== playwright =="
(cd ui && npm run e2e)

echo "check.sh: OK"
