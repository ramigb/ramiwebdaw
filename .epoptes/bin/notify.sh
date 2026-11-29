#!/usr/bin/env bash
# Sends one short line to the human (milestone, blocked, done only).
# The real sender is machine-specific and gitignored: .epoptes/bin/notify.local.sh.
here="$(dirname "$0")"
if [ -x "$here/notify.local.sh" ]; then exec "$here/notify.local.sh" "$@"; fi
echo "notify skipped (no .epoptes/bin/notify.local.sh on this machine); the dashboard still has the event"
