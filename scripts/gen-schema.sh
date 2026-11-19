#!/usr/bin/env bash
# Regenerates ui/src/gen/ (tools.json, schema.json, README.md, types.ts) from
# the Command/Query doc comments. Usage: scripts/gen-schema.sh [out dir]
set -euo pipefail

cd "$(dirname "$0")/.."
OUT="${1:-ui/src/gen}"

cargo run -q -p rdaw-headless -- --dump-schema --out "$OUT"
node ui/scripts/gen-types.mjs "$OUT"
