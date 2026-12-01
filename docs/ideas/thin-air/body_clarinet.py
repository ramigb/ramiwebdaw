"""Claude's clarinet body, written from what is known about the instrument (no samples).

A ResynthModel for the app's Resynth engine: python3 docs/ideas/thin-air/body_clarinet.py > docs/ideas/thin-air/body_clarinet.json
- Cylindrical bore closed at the reed: odd harmonics strong, even ones weak below ~1.5 kHz, both even out above it.
- Body resonance (spectral envelope) smooth: flat to ~1.2 kHz, then about -12 dB/octave. It lives in each partial's
  env peak, so the engine's formant preservation keeps it fixed across pitches; the odd/even pattern lives in
  `gain`, so it moves with the played note (it belongs to the bore, not the body).
- Onset: the fundamental speaks first, upper partials enter over ~100-200 ms; a small breath/tongue noise burst,
  then a soft breath floor around 1-4 kHz.
"""
import json, math

F0 = 369.99  # F#4, middle of the phrase (D4-F#5)
DUR = 1.6    # longest performed note in balkan_clarinet.json is 1.36 s
N_ENV = 16
N_PART = 24

def spectral_env(f):
    return 1.0 / math.sqrt(1.0 + (f / 1200.0) ** 4)

partials = []
for k in range(1, N_PART + 1):
    f = k * F0
    odd = k % 2 == 1
    # even-harmonic weakness fades out above ~1.5 kHz (the bore's cutoff region)
    even_gain = 0.08 + 0.72 * min(1.0, max(0.0, (f - 1500.0) / 1500.0))
    gain = 1.0 / k ** 0.35 if odd else even_gain / k ** 0.35
    s = spectral_env(f)
    # higher partials enter later: start level falls with k
    start = max(0.05, 0.6 - 0.05 * k)
    env = []
    for i in range(N_ENV):
        t = i / (N_ENV - 1) * DUR
        if i == 0:
            a = start
        elif t < 0.25:
            a = start + (1.0 - start) * min(1.0, t / (0.08 + 0.008 * k))
        else:
            a = 1.0 - 0.03 * (t - 0.25) / (DUR - 0.25)  # tiny sag over a long note
        env.append(round(s * a, 5))
    partials.append({"freq_ratio": float(k), "gain": round(gain, 4), "env": env})

# octave bands 31.5 63 125 250 500 1k 2k 4k 8k 16k (RMS, linear)
breath = [0, 0, 0, 0.002, 0.004, 0.010, 0.014, 0.010, 0.004, 0.001]
noise = []
for i in range(N_ENV):
    burst = 2.5 if i == 0 else 1.0
    noise.append([round(b * burst, 5) for b in breath])

model = {
    "source_name": "claude_clarinet",
    "f0_hz": F0,
    "root_key": 66,
    "duration_sec": DUR,
    "partials": partials,
    "noise_bands": noise,
    "attack_audio": None,
    "attack_ms": 0.0,
    "brightness": 0.0,
    "decay_stretch": 1.0,
    "freeze_sec": None,
    "morph_amount": 0.0,
    "morph_target": None,
}
print(json.dumps(model, indent=1))
