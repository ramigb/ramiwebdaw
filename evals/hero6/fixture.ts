/**
 * The hero-6 fixture: a deterministic 9-second mono "sung" melody for
 * "Turn my humming into a synth lead." (docs/product.md §7 hero 6,
 * docs/milestones.md M13). Sixteen C-major notes start every 0.5 s from
 * 0.5 s and hold 0.4 s — at 120 BPM and PPQ 960 the onsets land exactly
 * on ticks 960, 1920, 2880, … (quarter-note spacing), so the checker's
 * ±one-16th-step (240-tick) window never touches a neighbour.
 *
 * Each note is a vowel-ish "ah" tone: harmonics 1–20 of f0 weighted by
 * a three-formant gain curve (800/1150/2900 Hz — the "ah" vowel), with
 * a 5.5 Hz ±15-cent vibrato folded into every harmonic's phase — the
 * same ratio modulates f0, so harmonic h's instantaneous frequency is
 * h·f0·2^(vib(t)/1200) and its phase is that frequency integrated
 * sample by sample. A 20 ms linear attack keeps the onset sharp for a
 * note tracker and a 60 ms linear release ends the note without a
 * click. The summed harmonics are normalized to peak 0.5, then the
 * envelope is applied. A −50 dBFS white-noise floor from a fixed-seed
 * xorshift32 covers the whole file — no Math.random anywhere, so the
 * WAV is bit-identical on every run. The same recipe is implemented in
 * Rust for the M13 hum path — keep it exact.
 */
export const SAMPLE_RATE = 44_100;
export const TEMPO = 120;
/** The project key the lead must land in — the `set_key` arg shape. */
export const KEY = { root: "C", scale: "major" } as const;
export const DURATION_SEC = 9;

const NOTE_START_SEC = 0.5;
const NOTE_STEP_SEC = 0.5;
const NOTE_SEC = 0.4;
const HARMONICS = 20;
const VIBRATO_HZ = 5.5;
const VIBRATO_CENTS = 15;
const ATTACK_SEC = 0.02;
const RELEASE_SEC = 0.06;
const NOTE_PEAK = 0.5;
const NOISE_DBFS = -50;
const NOISE_SEED = 0x6d2b79f5;

/** The "ah" formants: center Hz, bandwidth Hz, gain. */
const FORMANTS = [
  { f: 800, bw: 80, gain: 1.0 },
  { f: 1150, bw: 90, gain: 0.5 },
  { f: 2900, bw: 120, gain: 0.25 },
] as const;

/** One expected note: MIDI key, onset and length in seconds. */
export interface ExpectedNote {
  midi: number;
  startSec: number;
  durSec: number;
}

const MIDI = [60, 62, 64, 65, 67, 65, 64, 62, 60, 64, 67, 72, 71, 69, 67, 60];

/** The 16 notes the checker matches the transcription against. */
export const NOTES: ExpectedNote[] = MIDI.map((midi, k) => ({
  midi,
  startSec: NOTE_START_SEC + NOTE_STEP_SEC * k,
  durSec: NOTE_SEC,
}));

/** Equal-tempered frequency of a MIDI note (69 = A4 = 440 Hz). */
const f0 = (midi: number): number => 440 * 2 ** ((midi - 69) / 12);

/** The "ah" formant gain at `freq` Hz — the recipe's Lorentzian sum. */
const formantGain = (freq: number): number => {
  let a = 0;
  for (const { f, bw, gain } of FORMANTS) {
    a += gain / (1 + ((freq - f) / bw) ** 2);
  }
  return a;
};

let built: Float64Array | null = null;

/**
 * The sung signal, built once. Deterministic: pure oscillators plus a
 * seeded xorshift32 noise floor — no Math.random.
 */
function buildMix(): Float64Array {
  if (built !== null) return built;
  const frames = Math.round(DURATION_SEC * SAMPLE_RATE);
  const mix = new Float64Array(frames);
  const noteFrames = Math.round(NOTE_SEC * SAMPLE_RATE);
  const attack = Math.round(ATTACK_SEC * SAMPLE_RATE);
  const release = Math.round(RELEASE_SEC * SAMPLE_RATE);

  for (const note of NOTES) {
    const base = f0(note.midi);
    const amps: number[] = [];
    for (let h = 1; h <= HARMONICS; h++) amps.push(formantGain(h * base));
    // The vibrato ratio modulates f0; each harmonic integrates its own
    // phase so all 20 wobble together (same cents offset, not the same Hz).
    const phases = new Float64Array(HARMONICS + 1);
    const raw = new Float64Array(noteFrames);
    for (let i = 0; i < noteFrames; i++) {
      const t = i / SAMPLE_RATE;
      const vib =
        2 ** ((VIBRATO_CENTS * Math.sin(2 * Math.PI * VIBRATO_HZ * t)) / 1200);
      let s = 0;
      for (let h = 1; h <= HARMONICS; h++) {
        phases[h] += (h * base * vib) / SAMPLE_RATE;
        s += amps[h - 1] * Math.sin(2 * Math.PI * phases[h]);
      }
      raw[i] = s;
    }
    // Normalize the note to peak 0.5, then apply the envelope.
    let peak = 0;
    for (const s of raw) peak = Math.max(peak, Math.abs(s));
    const scale = peak > 0 ? NOTE_PEAK / peak : 0;
    const s0 = Math.round(note.startSec * SAMPLE_RATE);
    for (let i = 0; i < noteFrames && s0 + i < frames; i++) {
      let env = Math.min(1, i / attack);
      if (i > noteFrames - release) env *= (noteFrames - i) / release;
      mix[s0 + i] += raw[i] * scale * env;
    }
  }

  // White-noise floor at −50 dBFS over the whole file, from a
  // fixed-seed xorshift32 — the same stream every run.
  let rng = NOISE_SEED >>> 0;
  const noiseAmp = 10 ** (NOISE_DBFS / 20);
  for (let i = 0; i < frames; i++) {
    rng = (rng ^ (rng << 13)) >>> 0;
    rng = (rng ^ (rng >>> 17)) >>> 0;
    rng = (rng ^ (rng << 5)) >>> 0;
    mix[i] += ((rng / 4294967296) * 2 - 1) * noiseAmp;
  }
  built = mix;
  return built;
}

/** The sung signal, mono. Exported for the fixture test. */
export function sungMono(): Float32Array {
  const mix = buildMix();
  const out = new Float32Array(mix.length);
  for (let i = 0; i < mix.length; i++) out[i] = mix[i];
  return out;
}

/** A mono 16-bit PCM WAV of the sung melody (canonical 44-byte header). */
export function fixtureWavBytes(): Uint8Array {
  const mix = buildMix();
  const data = mix.length * 2; // mono × int16
  const buf = new Uint8Array(44 + data);
  const v = new DataView(buf.buffer);
  const w = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++) buf[o + i] = s.charCodeAt(i);
  };
  w(0, "RIFF");
  v.setUint32(4, 36 + data, true);
  w(8, "WAVE");
  w(12, "fmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true); // PCM
  v.setUint16(22, 1, true); // mono
  v.setUint32(24, SAMPLE_RATE, true);
  v.setUint32(28, SAMPLE_RATE * 2, true); // byte rate
  v.setUint16(32, 2, true); // block align
  v.setUint16(34, 16, true); // bits per sample
  w(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < mix.length; i++) {
    const s = Math.max(-1, Math.min(1, mix[i]));
    v.setInt16(44 + i * 2, Math.round(s * 32767), true);
  }
  return buf;
}
