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
    # SoundFonts are offered in the app's Browser, not fetched with the models.
    if (path != "" && kind != "soundfont") {
      print name "\t" path "\t" url "\t" sha256
    }
    path = ""
    url = ""
    sha256 = ""
  }
  /^\[\[model\]\]/ {
    emit_file()
    name = ""
    kind = ""
    in_file = 0
    next
  }
  /^\[\[model\.files\]\]/ {
    emit_file()
    in_file = 1
    next
  }
  /^name = / && !in_file { name = unquote($0) }
  /^kind = / && !in_file { kind = unquote($0) }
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

# ONNX Runtime: Linux dev builds load libonnxruntime.so at runtime (ort's
# prebuilt static archive needs glibc >= 2.38). Windows/macOS link ort's
# prebuilt statically, so there is nothing to fetch there. Pinned PyPI wheel,
# sha256-verified; extract only the runtime libraries.
ORT_WHEEL_URL=https://files.pythonhosted.org/packages/a3/81/55845186c20cba59f614991f4065dea148e48eeb9749893768c85ce64327/onnxruntime-1.32.0-cp312-cp312-manylinux_2_28_x86_64.whl
ORT_WHEEL_SHA256=99e1074c4b2197accd5073052a465361be17b89c093b8ffb6e6bd8f986c52df8
ORT_SO=libonnxruntime.so.1.32.0
# sha256 of the extracted onnxruntime/capi/$ORT_SO inside the pinned wheel.
ORT_SO_SHA256=6c1585d1bbf45b0712ea4a21b705c5fcb4ba04ff2e30f1fbf81a49faf658638f

rt_dir="$(dirname "$dest_dir")/onnxruntime"

if [[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]]; then
  # file_hash follows the libonnxruntime.so symlink, so this verifies its
  # target (libonnxruntime.so.1.32.0).
  if [[ -e "$rt_dir/libonnxruntime.so" ]] &&
    [[ "$(file_hash "$rt_dir/libonnxruntime.so")" == "$ORT_SO_SHA256" ]]; then
    echo "ok onnxruntime"
  else
    ort_tmp="$(mktemp -d)"
    trap 'rm -rf "$ort_tmp"' EXIT
    mkdir -p "$rt_dir"
    curl -fL --retry 3 -o "$ort_tmp/onnxruntime.whl.part" "$ORT_WHEEL_URL"
    actual_hash="$(file_hash "$ort_tmp/onnxruntime.whl.part")"
    if [[ "$actual_hash" != "$ORT_WHEEL_SHA256" ]]; then
      echo "hash mismatch for onnxruntime wheel: expected $ORT_WHEEL_SHA256 got $actual_hash" >&2
      exit 1
    fi
    mv -f "$ort_tmp/onnxruntime.whl.part" "$ort_tmp/onnxruntime.whl"

    if command -v unzip >/dev/null 2>&1; then
      unzip -j -o "$ort_tmp/onnxruntime.whl" "onnxruntime/capi/$ORT_SO" -d "$rt_dir" >/dev/null ||
        {
          echo "error: onnxruntime/capi/$ORT_SO not found in wheel" >&2
          exit 1
        }
      unzip -j -o "$ort_tmp/onnxruntime.whl" \
        'onnxruntime/capi/libonnxruntime_providers_shared.so' -d "$rt_dir" >/dev/null 2>&1 ||
        rm -f "$rt_dir/libonnxruntime_providers_shared.so"
    elif command -v python3 >/dev/null 2>&1; then
      python3 -c '
import os, shutil, sys, zipfile
wheel, dest = sys.argv[1], sys.argv[2]
main = "onnxruntime/capi/libonnxruntime.so.1.32.0"
with zipfile.ZipFile(wheel) as z:
    names = set(z.namelist())
    if main not in names:
        sys.exit(f"error: {main} not found in wheel")
    for member in (main, "onnxruntime/capi/libonnxruntime_providers_shared.so"):
        if member in names:
            with z.open(member) as src, open(
                os.path.join(dest, os.path.basename(member)), "wb"
            ) as dst:
                shutil.copyfileobj(src, dst)
' "$ort_tmp/onnxruntime.whl" "$rt_dir"
    else
      echo "error: unzip or python3 is required to extract the onnxruntime wheel" >&2
      exit 1
    fi

    if [[ "$(file_hash "$rt_dir/$ORT_SO")" != "$ORT_SO_SHA256" ]]; then
      echo "hash mismatch for $ORT_SO extracted from wheel" >&2
      exit 1
    fi
    ln -sf "$ORT_SO" "$rt_dir/libonnxruntime.so"
    rm -rf "$ort_tmp"
    trap - EXIT
    echo "onnxruntime ready in $rt_dir"
  fi
else
  echo "onnxruntime: bundled by ort on this OS"
fi

echo "models ready in $dest_dir"
