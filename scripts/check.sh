#!/usr/bin/env bash
# RamiWebDAW: runs every automated check. Must pass before every commit.
#
# fmt + clippy + cargo test + schema freshness (ui/src/gen/) + UI typecheck +
# vitest. Later milestones extend this script with Playwright.
# It must keep excluding rdaw-app (src-tauri) — that package is not a workspace
# member and is only built on Windows; if it ever joins the workspace, add
# `--exclude rdaw-app` to the clippy and test invocations.
set -euo pipefail

cd "$(dirname "$0")/.."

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

echo "check.sh: OK"
