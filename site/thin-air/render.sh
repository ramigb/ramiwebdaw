#!/usr/bin/env bash
# Regenerates the clips for site/thin-air/ from the scores in docs/ideas/thin-air/.
# Needs cargo and ffmpeg. Run from the repo root: site/thin-air/render.sh
set -euo pipefail
out=site/thin-air
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build -q -p rdaw-engine --example perform
for name in balkan_clarinet violin guitar; do
  score=docs/ideas/thin-air/$name.json
  cargo run -q -p rdaw-engine --example perform -- "$score" "$tmp/${name}_agent.wav"
  cargo run -q -p rdaw-engine --example perform -- "$score" "$tmp/${name}_flat.wav" --flat
  # Both clips of a pair get the same length: pad the shorter one with silence.
  len=$(for v in agent flat; do ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp/${name}_$v.wav"; done | sort -g | tail -1)
  for v in agent flat; do
    ffmpeg -v error -y -i "$tmp/${name}_$v.wav" -af "apad=whole_dur=$len" -codec:a libmp3lame -b:a 192k "$out/${name}_$v.mp3"
  done
done
ls -la "$out"/*.mp3
