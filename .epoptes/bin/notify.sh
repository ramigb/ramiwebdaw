#!/usr/bin/env bash
# Sends one short Telegram line to Rami via the moto phone (milestone, blocked, done only).
# Usage: .epoptes/bin/notify.sh "<message>"   (prefixed with "Claude Code (ramiwebdaw):")
msg="Claude Code (ramiwebdaw): ${1:?message}"
ssh -o ConnectTimeout=10 -o BatchMode=yes moto "~/tgbot/notify.sh $(printf '%q' "$msg")" 2>/dev/null \
	|| adb -s ZY3266T3Q9 shell run-as com.termux files/home/tgbot/notify.sh "$(printf '%q' "$msg")" 2>/dev/null \
	|| echo "notify failed (phone unreachable); the dashboard still has the event"
