#!/usr/bin/env bash
# Runs Devin CLI workers for the Epoptes orchestrator (adapted from the Dungineer harness).
# Each role file in .epoptes/workers/<role>.md sets `devin_model:` in its frontmatter; the body is the role prompt.
# Workers run in accept-edits mode with .epoptes/devin.json's allow/deny lists (no git writes, pkill, curl, env...).
#   worker.sh start <role> <task-id> <brief-file>   launch in the background, print the pid
#   worker.sh wait  <task-id> [seconds=540]         block until done (or timeout); print the report
#   worker.sh fix   <task-id> <message-file>        resume the same Devin session with a follow-up
#   worker.sh status                                list workers and whether they are running
# No fallback engine (the human's choice): a USAGE_LIMIT line means block the card and wait for Devin.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIR="$ROOT/.epoptes/run/workers"
mkdir -p "$DIR"

running() { [ -f "$DIR/$1.pid" ] && kill -0 "$(cat "$DIR/$1.pid")" 2>/dev/null; }
field() { sed -n "s/^$1: *//p" "$ROOT/.epoptes/workers/$2.md" | head -1; }

launch() { # task role prompt-file [resume-session-id]
	local task=$1 role=$2 prompt=$3 session=${4:-} model; model=$(field devin_model "$role")
	echo "$role" > "$DIR/$task.role"
	rm -f "$DIR/$task.md"
	local args=(-p --prompt-file "$prompt" --model "$model" --permission-mode accept-edits --respect-workspace-trust false
		--config "$ROOT/.epoptes/devin.json" --export "$DIR/$task.export.json")
	[ -n "$session" ] && args+=(-r "$session")
	(cd "$ROOT" && nohup devin "${args[@]}" > "$DIR/$task.out" 2>> "$DIR/$task.err" < /dev/null &
		echo $! > "$DIR/$task.pid")
	echo "started $task ($role, devin $model) pid $(cat "$DIR/$task.pid")"
}

case "${1:-}" in
start)
	role=$2 task=$3 brief=$4
	[ -f "$ROOT/.epoptes/workers/$role.md" ] || { echo "no role file .epoptes/workers/$role.md" >&2; exit 2; }
	running "$task" && { echo "$task is already running" >&2; exit 2; }
	# Role body (frontmatter stripped) followed by the brief.
	{ awk 'BEGIN{n=0} /^---$/{n++; next} n>=2' "$ROOT/.epoptes/workers/$role.md"; echo; cat "$brief"; } > "$DIR/$task.prompt"
	rm -f "$DIR/$task.export.json"
	launch "$task" "$role" "$DIR/$task.prompt"
	;;
wait)
	task=$2 secs=${3:-540}
	[ -f "$DIR/$task.pid" ] || { echo "unknown task $task" >&2; exit 2; }
	timeout "$secs" tail --pid="$(cat "$DIR/$task.pid")" -f /dev/null || true
	if running "$task"; then echo "RUNNING $task (call wait again)"; exit 0; fi
	echo "DONE $task"
	# The report is the last agent message in the export (stdout also holds progress text).
	[ -s "$DIR/$task.export.json" ] && python3 -c 'import json,sys
m=[s.get("message") for s in json.load(open(sys.argv[1]))["steps"] if s.get("source")=="agent" and s.get("message")]
print(m[-1] if m else "")' "$DIR/$task.export.json" > "$DIR/$task.md"
	if [ -s "$DIR/$task.md" ]; then cat "$DIR/$task.md"; else echo "(no report; last stderr lines:)"; tail -15 "$DIR/$task.err"; fi
	if grep -qiE 'usage limit|rate.?limit|quota|429|too many requests|insufficient credits' "$DIR/$task.err" 2>/dev/null; then
		echo "USAGE_LIMIT $task: Devin is out of usage. Block the card and wait (no fallback engine)."
	fi
	;;
fix)
	task=$2 msg=$3
	running "$task" && { echo "$task is still running" >&2; exit 2; }
	session=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["session_id"])' "$DIR/$task.export.json")
	launch "$task" "$(cat "$DIR/$task.role")" "$msg" "$session"
	;;
status)
	for p in "$DIR"/*.pid; do
		[ -e "$p" ] || { echo "no workers"; exit 0; }
		t=$(basename "$p" .pid)
		if running "$t"; then echo "$t running ($(cat "$DIR/$t.role"))"; else echo "$t done ($(cat "$DIR/$t.role"))"; fi
	done
	;;
*)
	sed -n '2,9p' "$0"; exit 2
	;;
esac
