#!/usr/bin/env bash
# RamiWebDAW: runs every automated check. Must pass before every commit.
#
# Later milestones extend this script with: schema freshness (ui/src/gen/),
# Command/Query ↔ tools.json parity, UI typecheck, vitest, and Playwright.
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

echo "check.sh: OK"
