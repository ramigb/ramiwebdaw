#!/usr/bin/env bash
# Visual UX review of a milestone's screenshots by Gemini (Antigravity CLI, read-only plan mode).
# Usage: .epoptes/bin/ux-critic.sh <M-id> <screenshot dir>   → JSON on stdout, also saved to target/ux-critic-<M-id>.json
set -euo pipefail
m="${1:?milestone id, e.g. M14.5}"; dir="${2:?screenshot dir}"
cd "$(dirname "$0")/../.."
ls "$dir"/*.png >/dev/null 2>&1 || { echo "no .png files in $dir" >&2; exit 2; }
mkdir -p target
out="target/ux-critic-$m.json"
prompt="$(cat .epoptes/agents/ux-critic.md)

Milestone: $m. Screenshots (open each with your file tool; you can't run shell commands):
$(ls "$dir"/*.png)"
timeout 1000 agy -p "$prompt" --model gemini-4-neon-high --mode plan --print-timeout 900s > "$out" 2>&1 \
	|| { echo "ux-critic failed (exit $?); see $out" >&2; exit 1; }
grep -q '"top_fixes"' "$out" || { echo "ux-critic gave no JSON; see $out" >&2; exit 1; }  # agy exits 0 even when a tool is denied
cat "$out"
