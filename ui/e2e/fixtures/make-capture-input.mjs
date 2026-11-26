#!/usr/bin/env node
// Writes <repo>/target/e2e-capture-input.wav — the deterministic
// "recording input" the shared Playwright headless serves through
// `--fake-input` (see playwright.config.ts). A fake `Buffer` input
// replays from frame 0 on EVERY take, so ONE file serves both M13
// capture stories:
//
//   - a hero-6-style "sung" C-major melody (the evals/hero6/fixture.ts
//     recipe — 20 formant-weighted "ah" harmonics, 5.5 Hz ±15-cent
//     vibrato, 20 ms attack): the hum story's take;
//   - a synthesized beatbox groove layered over the same first two
//     bars (eighth-note hits from 0.5 s, kick/hat/snare/hat — the
//     crates/analysis/src/drums.rs fixture recipes): the beatbox
//     story's take.
//
// Notes and hits share every other onset — that is deliberate: the
// hum story asserts ≥ 1 transcribed note and the beatbox story ≥ 1
// labeled hit, never exact counts (the Rust tests own accuracy).
// Deterministic everywhere: a fixed-seed xorshift32 stands in for
// noise, no Math.random, so the WAV is byte-identical on every run.

import { mkdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";

const REPO_ROOT = join(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
  "..",
);
const OUT = process.argv[2]
  ? resolve(process.cwd(), process.argv[2])
  : join(REPO_ROOT, "target", "e2e-capture-input.wav");

const SR = 44_100;
const SECONDS = 9.2;

// ── shared noise source ────────────────────────────────────────────
let rng = 0x6d2b79f5 >>> 0;
/** xorshift32 in [-1, 1) — the same stream every run. */
const noise = () => {
  rng = (rng ^ (rng << 13)) >>> 0;
  rng = (rng ^ (rng >>> 17)) >>> 0;
  rng = (rng ^ (rng << 5)) >>> 0;
  return (rng / 4294967296) * 2 - 1;
};

// ── the sung melody (evals/hero6/fixture.ts, verbatim) ─────────────
const MIDIS = [60, 62, 64, 65, 67, 65, 64, 62, 60, 64, 67, 72, 71, 69, 67, 60];
const NOTE_START = 0.5;
const NOTE_STEP = 0.5;
const NOTE_SEC = 0.4;
const FORMANTS = [
  { f: 800, bw: 80, gain: 1.0 },
  { f: 1150, bw: 90, gain: 0.5 },
  { f: 2900, bw: 120, gain: 0.25 },
];
const HARMONICS = 20;
const VIBRATO_HZ = 5.5;
const VIBRATO_CENTS = 15;
const ATTACK = Math.round(0.02 * SR);
const RELEASE = Math.round(0.06 * SR);
const NOTE_PEAK = 0.5;

const f0 = (midi) => 440 * 2 ** ((midi - 69) / 12);
const formantGain = (freq) =>
  FORMANTS.reduce(
    (a, { f, bw, gain }) => a + gain / (1 + ((freq - f) / bw) ** 2),
    0,
  );

/** One "ah" note's raw harmonics (pre-envelope), normalized to NOTE_PEAK. */
function vowel(midi) {
  const n = Math.round(NOTE_SEC * SR);
  const base = f0(midi);
  const amps = [];
  for (let h = 1; h <= HARMONICS; h++) amps.push(formantGain(h * base));
  const phases = new Float64Array(HARMONICS + 1);
  const raw = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const t = i / SR;
    const vib =
      2 ** ((VIBRATO_CENTS * Math.sin(2 * Math.PI * VIBRATO_HZ * t)) / 1200);
    let s = 0;
    for (let h = 1; h <= HARMONICS; h++) {
      phases[h] += (h * base * vib) / SR;
      s += amps[h - 1] * Math.sin(2 * Math.PI * phases[h]);
    }
    raw[i] = s;
  }
  let peak = 0;
  for (const s of raw) peak = Math.max(peak, Math.abs(s));
  const scale = peak > 0 ? NOTE_PEAK / peak : 0;
  for (let i = 0; i < n; i++) {
    let env = Math.min(1, i / ATTACK);
    if (i > n - RELEASE) env *= (n - i) / RELEASE;
    raw[i] *= scale * env;
  }
  return raw;
}

// ── the beatbox hits (crates/analysis/src/drums.rs fixture) ────────
/** In-place one-pole low-pass at fc (a = 1 − e^(−2πfc/sr)). */
const lp = (x, fc) => {
  const a = 1 - Math.exp((-2 * Math.PI * fc) / SR);
  let y = 0;
  for (let i = 0; i < x.length; i++) {
    y += a * (x[i] - y);
    x[i] = y;
  }
};
/** In-place one-pole high-pass: the sample minus its one-pole lp. */
const hp = (x, fc) => {
  const a = 1 - Math.exp((-2 * Math.PI * fc) / SR);
  let y = 0;
  for (let i = 0; i < x.length; i++) {
    y += a * (x[i] - y);
    x[i] -= y;
  }
};
const normalize = (x) => {
  const p = x.reduce((m, s) => Math.max(m, Math.abs(s)), 0);
  if (p > 0) for (let i = 0; i < x.length; i++) x[i] /= p;
};

/** "b/boom": a 120→50 Hz pitch-dropping sine plus a ~2 ms broadband
 * click; ~150 ms, 55 ms decay. */
function kick() {
  const n = Math.round(0.15 * SR);
  let phase = 0;
  const out = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const t = i;
    const f = 50 + 70 * Math.exp(-t / (0.025 * SR));
    phase += (2 * Math.PI * f) / SR;
    const env = (1 - Math.exp(-t / 44.1)) * Math.exp(-t / (0.055 * SR));
    const click = i < 88 ? noise() * 0.45 * Math.exp(-t / (0.001 * SR)) : 0;
    out[i] = Math.sin(phase) * env + click;
  }
  return out;
}

/** "pf/k": noise band-shaped to ~1–5 kHz plus a ~180 Hz body; ~120 ms,
 * 40 ms decay. */
function snare() {
  const n = Math.round(0.12 * SR);
  const nz = new Float64Array(n).map(() => noise());
  hp(nz, 1_000);
  hp(nz, 1_000);
  lp(nz, 5_000);
  lp(nz, 5_000);
  let phase = 0;
  const out = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const t = i;
    phase += (2 * Math.PI * 180) / SR;
    const env = (1 - Math.exp(-t / 22.05)) * Math.exp(-t / (0.04 * SR));
    const body = Math.sin(phase) * 0.5 * Math.exp(-t / (0.035 * SR));
    out[i] = (nz[i] * 1.6 + body) * env;
  }
  return out;
}

/** "ts": noise high-passed above ~6 kHz; ~50 ms, 12 ms decay. */
function hat() {
  const n = Math.round(0.05 * SR);
  const out = new Float64Array(n).map(() => noise());
  hp(out, 6_000);
  hp(out, 6_000);
  for (let i = 0; i < n; i++) {
    const t = i;
    out[i] *= (1 - Math.exp(-t / 13.2)) * Math.exp(-t / (0.012 * SR));
  }
  return out;
}

// ── the mix ────────────────────────────────────────────────────────
const frames = Math.round(SECONDS * SR);
const mix = new Float64Array(frames);

for (const [k, midi] of MIDIS.entries()) {
  const note = vowel(midi);
  const s0 = Math.round((NOTE_START + NOTE_STEP * k) * SR);
  for (let i = 0; i < note.length && s0 + i < frames; i++)
    mix[s0 + i] += note[i];
}

// Two bars of eighth-note hits (120 BPM) from 0.5 s — the first two
// bars a 2-bar capture records at 120 BPM, and a longer capture keeps
// finding hits past them too.
const GROOVE = [
  kick,
  hat,
  snare,
  hat,
  kick,
  hat,
  snare,
  hat,
  kick,
  hat,
  snare,
  hat,
  kick,
  hat,
  snare,
  hat,
];
const HIT_GAIN = 0.45;
for (const [k, synth] of GROOVE.entries()) {
  const hit = synth();
  normalize(hit);
  const s0 = Math.round((0.5 + 0.25 * k) * SR);
  for (let i = 0; i < hit.length && s0 + i < frames; i++) {
    mix[s0 + i] += hit[i] * HIT_GAIN;
  }
}

// −50 dBFS white-noise floor over the whole file.
const floor = 10 ** (-50 / 20);
for (let i = 0; i < frames; i++) mix[i] += noise() * floor;

// Canonical 44-byte-header mono 16-bit PCM WAV.
const data = frames * 2;
const buf = new Uint8Array(44 + data);
const v = new DataView(buf.buffer);
const w = (o, s) => {
  for (let i = 0; i < s.length; i++) buf[o + i] = s.charCodeAt(i);
};
w(0, "RIFF");
v.setUint32(4, 36 + data, true);
w(8, "WAVE");
w(12, "fmt ");
v.setUint32(16, 16, true);
v.setUint16(20, 1, true);
v.setUint16(22, 1, true);
v.setUint32(24, SR, true);
v.setUint32(28, SR * 2, true);
v.setUint16(32, 2, true);
v.setUint16(34, 16, true);
w(36, "data");
v.setUint32(40, data, true);
for (let i = 0; i < frames; i++) {
  const s = Math.max(-1, Math.min(1, mix[i]));
  v.setInt16(44 + i * 2, Math.round(s * 32_767), true);
}

mkdirSync(dirname(OUT), { recursive: true });
writeFileSync(OUT, buf);
console.log(`wrote ${OUT} (${SECONDS}s mono ${SR} Hz)`);
