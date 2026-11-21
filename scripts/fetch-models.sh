#!/usr/bin/env bash
set -euo pipefail

dest_dir="${1:-${RDAW_MODELS_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/ramiwebdaw/models}}"
manifest="$(dirname "$0")/../crates/ml/models.toml"

if ! command -v curl >/dev/null 2>&1; then
  echo "error: curl is required to download models" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  file_hash() {
    sha256sum "$1" | awk '{print $1}'
  }
elif command -v shasum >/dev/null 2>&1; then
  file_hash() {
    shasum -a 256 "$1" | awk '{print $1}'
  }
else
  echo "error: sha256sum or shasum is required to verify models" >&2
  exit 1
fi

awk '
  function unquote(value) {
    sub(/^[^"]*"/, "", value)
    sub(/".*$/, "", value)
    return value
  }
  function emit_file() {
    if (path != "") {
      print name "\t" path "\t" url "\t" sha256
      path = ""
      url = ""
      sha256 = ""
    }
  }
  /^\[\[model\]\]/ {
    emit_file()
    name = ""
    in_file = 0
    next
  }
  /^\[\[model\.files\]\]/ {
    emit_file()
    in_file = 1
    next
  }
  /^name = / && !in_file { name = unquote($0) }
  /^path = / && in_file { path = unquote($0) }
  /^url = / && in_file { url = unquote($0) }
  /^sha256 = / && in_file { sha256 = unquote($0) }
  END { emit_file() }
' "$manifest" | while IFS=$'\t' read -r model path url expected_hash; do
  target="$dest_dir/$model/$path"
  part="$target.part"

  if [[ -f "$target" ]] && [[ "$(file_hash "$target")" == "$expected_hash" ]]; then
    echo "ok $path"
    continue
  fi

  mkdir -p "$(dirname "$target")"
  curl -fL --retry 3 -o "$part" "$url"
  actual_hash="$(file_hash "$part")"
  if [[ "$actual_hash" != "$expected_hash" ]]; then
    rm -f "$part"
    echo "hash mismatch for $path: expected $expected_hash got $actual_hash" >&2
    exit 1
  fi

  mv -f "$part" "$target"
  echo "downloaded $path"
done

echo "models ready in $dest_dir"
