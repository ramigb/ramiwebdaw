#!/usr/bin/env bash
# Fails if the committed ui/src/gen/ doesn't match a fresh generation.
set -euo pipefail

cd "$(dirname "$0")/.."

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

bash scripts/gen-schema.sh "$TMP/gen" >/dev/null

if ! diff -r "$TMP/gen" ui/src/gen; then
    echo "ui/src/gen is stale: run scripts/gen-schema.sh" >&2
    exit 1
fi
