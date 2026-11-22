#!/usr/bin/env bash
# Generates the PyTorch-Demucs reference fixture used by
# crates/ml/tests/demucs.rs::demucs_onnx_matches_pytorch_reference.
#
# Builds a deterministic 12 s stereo 44.1 kHz clip (longer than one 7.8 s
# HT-Demucs segment, so chunked overlap-add is exercised), runs
# demucs.apply.apply_model(split=True, overlap=0.25, shifts=0) on it with
# the pinned htdemucs checkpoint (signature 955717e8), and writes
# mix.wav + drums/bass/other/vocals.wav as 32-bit float stereo WAVs plus a
# `done` version stamp under the fixture dir.
#
# Idempotent: re-running after a successful run prints "ok demucs reference"
# and exits. Bump REF_VERSION to invalidate existing fixtures.
#
# Env:
#   RDAW_DEMUCS_REF_DIR  override the fixture output dir
#   XDG_DATA_HOME        base for fixture dir and the venv (default
#                        ~/.local/share)

set -euo pipefail

REF_VERSION="rdaw-demucs-ref-v1"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/ramiwebdaw"
OUT_DIR="${RDAW_DEMUCS_REF_DIR:-$DATA_DIR/fixtures/demucs-ref}"
VENV="$DATA_DIR/venv-demucs"

stamp_ok=0
if [[ -f "$OUT_DIR/done" && "$(cat "$OUT_DIR/done")" == "$REF_VERSION" ]]; then
  stamp_ok=1
fi
files_ok=1
for f in mix.wav drums.wav bass.wav other.wav vocals.wav; do
  [[ -f "$OUT_DIR/$f" ]] || files_ok=0
done
if [[ "$stamp_ok" == 1 && "$files_ok" == 1 ]]; then
  echo "ok demucs reference"
  exit 0
fi

if [[ ! -x "$VENV/bin/python" ]]; then
  python3 -m venv --system-site-packages "$VENV"
fi

# demucs.apply pulls openunmix -> torchaudio at import time only to reach
# openunmix.filtering.wiener (pure torch). The inference path never calls
# torchaudio, so if it is missing or ABI-incompatible with the installed
# torch, a stub satisfies the import; a real torchaudio is used when present.
# The same preamble gates the `import demucs.apply` check so a working but
# torchaudio-broken environment does not force a pip reinstall.
read -r -d '' TORCHAUDIO_STUB <<'PYSTUB' || true
import sys, types
try:
    import torchaudio  # noqa: F401
except Exception:
    _m = types.ModuleType("torchaudio")
    _m.__version__ = "0.0.0-stub"

    def _unavailable(*_a, **_k):
        raise RuntimeError("torchaudio stub: unavailable")

    _m.transforms = types.SimpleNamespace(Resample=_unavailable)
    _m.set_audio_backend = lambda *_a, **_k: None
    _m.get_audio_backend = lambda: "stub"
    _m.load = _m.save = _m.info = _unavailable
    sys.modules["torchaudio"] = _m
PYSTUB

if ! "$VENV/bin/python" -I -c "$TORCHAUDIO_STUB
import demucs.apply" >/dev/null 2>&1; then
  "$VENV/bin/pip" install demucs==4.0.1
fi
if ! "$VENV/bin/python" -I -c "$TORCHAUDIO_STUB
import demucs.apply" >/dev/null 2>&1; then
  echo "error: could not import demucs.apply in $VENV (pip install demucs==4.0.1 failed?)" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
"$VENV/bin/python" -I - "$OUT_DIR" "$REF_VERSION" <<'PYEOF'
import sys, types
try:
    import torchaudio  # noqa: F401
except Exception:
    _m = types.ModuleType("torchaudio")
    _m.__version__ = "0.0.0-stub"

    def _unavailable(*_a, **_k):
        raise RuntimeError("torchaudio stub: unavailable")

    _m.transforms = types.SimpleNamespace(Resample=_unavailable)
    _m.set_audio_backend = lambda *_a, **_k: None
    _m.get_audio_backend = lambda: "stub"
    _m.load = _m.save = _m.info = _unavailable
    sys.modules["torchaudio"] = _m

import glob
import hashlib
import os
import struct
import time

import numpy as np
import torch

torch.manual_seed(0)

OUT_DIR = sys.argv[1]
REF_VERSION = sys.argv[2]

SR = 44100
SEC = 12  # longer than one 7.8 s HT-Demucs segment -> chunked path
N = SR * SEC
t = np.arange(N) / SR
rs = np.random.RandomState(20261122)

mix = np.zeros((2, N), dtype=np.float64)

# --- drums: decaying-sine kick, noise-burst snare, short hats ---
drums = np.zeros(N)
BPM = 118.0
beat = 60.0 / BPM
for bar in range(int(SEC / (4 * beat)) + 1):
    for b in (0, 2):
        i = int((bar * 4 + b) * beat * SR)
        L = min(int(0.28 * SR), N - i)
        tt = np.arange(L) / SR
        f = 40 + 30 * np.exp(-tt * 18)
        drums[i:i + L] += np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-tt * 12)
sn_noise = rs.randn(int(0.2 * SR))
for bar in range(int(SEC / (4 * beat)) + 1):
    for b in (1, 3):
        i = int((bar * 4 + b) * beat * SR)
        L = min(len(sn_noise), N - i)
        tt = np.arange(L) / SR
        drums[i:i + L] += 0.8 * sn_noise[:L] * np.exp(-tt * 22) \
            + 0.5 * np.sin(2 * np.pi * 190 * tt) * np.exp(-tt * 18)
hat_noise = rs.randn(int(0.05 * SR))
for k in range(int(SEC / (beat / 2)) + 1):
    i = int(k * beat / 2 * SR)
    L = min(len(hat_noise), N - i)
    tt = np.arange(L) / SR
    hp = np.diff(np.concatenate([[0], hat_noise[:L]]))
    drums[i:i + L] += 0.35 * hp * np.exp(-tt * 60)
mix[0] += 0.55 * drums
mix[1] += 0.45 * np.roll(drums, 24)  # slight pan offset

# --- bass: saw through a one-pole lowpass, roots A1 F1 C2 G1 per bar ---
roots = np.array([55.0, 43.65, 65.41, 49.0])
bass = np.zeros(N)
bar_len = int(4 * beat * SR)
lp = 0.0
alpha = 1 - np.exp(-2 * np.pi * 700 / SR)
for i in range(N):
    bar = i // bar_len
    f = roots[bar % 4]
    ph = (f * (i % bar_len) / SR) % 1.0
    saw = 2 * ph - 1
    lp += alpha * (saw - lp)
    tt = (i % bar_len) / SR
    bass[i] = lp * min(1.0, tt / 0.01) * min(1.0, (bar_len / SR - tt) / 0.05)
mix[0] += 0.30 * bass
mix[1] += 0.30 * bass

# --- pad: sine triad with slow attack (A F C G) ---
chords = np.array([[220.0, 261.63, 329.63],
                   [174.61, 220.0, 261.63],
                   [130.81, 164.81, 196.0],
                   [196.0, 246.94, 293.66]])
pad = np.zeros(N)
for i in range(N):
    bar = i // bar_len
    tt = (i % bar_len) / SR
    s = 0.0
    for f in chords[bar % 4]:
        s += np.sin(2 * np.pi * f * t[i] + 0.4 * np.sin(2 * np.pi * 0.3 * t[i]))
    pad[i] = s / 3.0 * min(1.0, tt / 0.4) * min(1.0, (bar_len / SR - tt) / 0.3)
mix[0] += 0.16 * pad
mix[1] += 0.19 * np.roll(pad, 41)

# --- vocals: gated harmonic stack with vibrato so the vocals stem is
# --- non-trivial (kept loud enough that its reference RMS is > 0.01) ---
vox = np.zeros(N)
f0 = 220.0
harm_amp = np.array([1.0, 0.6, 0.9, 0.35, 0.25, 0.15, 0.08])
for i in range(N):
    vibr = 8.0 * np.sin(2 * np.pi * 5.2 * t[i])
    gate = min(1.0, (t[i] % 1.7) / 0.08) * min(1.0, (1.7 - t[i] % 1.7) / 0.12)
    ph = 2 * np.pi * (f0 + vibr) * t[i]
    s = 0.0
    for h, a in enumerate(harm_amp, 1):
        s += a * np.sin(h * ph)
    vox[i] = s * gate * 0.5
mix[0] += 0.90 * vox
mix[1] += 0.80 * np.roll(vox, 33)

mix *= 0.85 / np.abs(mix).max()
assert np.abs(mix).max() <= 0.9

from demucs.pretrained import get_model
from demucs.apply import apply_model

model = get_model("htdemucs")
model.eval()
assert type(model).__name__ == "BagOfModels", type(model).__name__
assert len(model.models) == 1 and all(w == 1.0 for w in model.weights[0])
assert model.models[0].samplerate == SR
assert int(float(model.models[0].segment) * SR) == 343980
assert model.sources == ["drums", "bass", "other", "vocals"]

# Assert the pinned checkpoint (signature 955717e8) the same way demucs'
# repo.check_checksum does: <sig>-<sha256[:8]>.th under the torch hub cache.
ckpts = glob.glob(
    os.path.expanduser("~/.cache/torch/hub/checkpoints/955717e8-*.th"))
assert ckpts, "htdemucs checkpoint 955717e8 not in torch hub cache"
sig, checksum = os.path.splitext(os.path.basename(ckpts[0]))[0].split("-")
assert sig == "955717e8", ckpts[0]
_sha = hashlib.sha256()
with open(ckpts[0], "rb") as _fh:
    for _buf in iter(lambda: _fh.read(1 << 20), b""):
        _sha.update(_buf)
assert _sha.hexdigest()[: len(checksum)] == checksum, "checkpoint checksum"

mt = torch.from_numpy(mix.astype(np.float32))[None]
t0 = time.time()
with torch.no_grad():
    stems = apply_model(model, mt, shifts=0, split=True, overlap=0.25,
                        progress=False)
assert tuple(stems.shape) == (1, 4, 2, N), stems.shape
print(f"apply_model: {time.time() - t0:.1f} s")


def write_wav_f32(path, arr):
    """Write `arr` ([channels, samples] float) as a 32-bit IEEE-float WAV.

    (The `wave` module only writes integer PCM format tags, so the RIFF
    header is written by hand with format tag 3.)
    """
    data = np.ascontiguousarray(arr.T.astype("<f4")).tobytes()
    n = len(data)
    with open(path, "wb") as fh:
        fh.write(b"RIFF" + struct.pack("<I", 36 + n) + b"WAVE")
        fh.write(b"fmt " + struct.pack("<IHHIIHH", 16, 3, arr.shape[0],
                                       SR, SR * arr.shape[0] * 4,
                                       arr.shape[0] * 4, 32))
        fh.write(b"data" + struct.pack("<I", n) + data)


write_wav_f32(os.path.join(OUT_DIR, "mix.wav"), mix)
for k, name in enumerate(model.sources):
    stem = stems[0, k].numpy().astype(np.float64)
    write_wav_f32(os.path.join(OUT_DIR, name + ".wav"), stem)
    print(f"{name} rms {float(np.sqrt((stem ** 2).mean())):.4f}")

with open(os.path.join(OUT_DIR, "done"), "w") as fh:
    fh.write(REF_VERSION + "\n")
print(f"wrote {OUT_DIR}")
PYEOF

echo "ok demucs reference"
