#!/usr/bin/env bash
# Sends one short Telegram line to Rami via the moto phone (milestone, blocked, done only).
# Usage: .epoptes/bin/notify.sh "<message>"   (prefixed with "Claude Code (ramiwebdaw):")
msg="Claude Code (ramiwebdaw): ${1:?message}"
q=$(printf '%q' "$msg")
send_ssh() { ssh -o ConnectTimeout=10 -o BatchMode=yes moto "~/tgbot/notify.sh $q" 2>/dev/null; }
# The phone's Wi-Fi power save can miss the first connection ("No route to host"): ping wakes it, then retry once.
# Over USB, run-as gives no Termux env, so set HOME/PREFIX/PATH or notify.sh can't find .env or curl.
send_ssh \
	|| { ping -c 3 -W 2 192.168.1.232 >/dev/null 2>&1; send_ssh; } \
	|| adb -s ZY3266T3Q9 shell run-as com.termux files/usr/bin/bash -c "$(printf '%q' "export HOME=/data/data/com.termux/files/home PREFIX=/data/data/com.termux/files/usr; export PATH=\$PREFIX/bin LD_LIBRARY_PATH=\$PREFIX/lib; \$HOME/tgbot/notify.sh $q")" 2>/dev/null \
	|| echo "notify failed (phone unreachable); the dashboard still has the event"
