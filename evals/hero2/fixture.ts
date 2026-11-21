/**
 * The hero-2 fixture: a synthesized "vocal take" — 0.5 s of silence,
 * three 0.6 s bursts of a 440 Hz sine at −12 dBFS peak separated by
 * 0.8 s of silence, then a 0.5 s tail. The eval writes it into a fresh
 * temp dir as a mono 16-bit 48 kHz WAV — nothing binary is committed.
 * The layout constants live here so the writer and the check agree.
 */
export const SAMPLE_RATE = 48_000;
export const BURST_COUNT = 3;
export const LEAD_SILENCE_SEC = 0.5;
export const BURST_SEC = 0.6;
export const GAP_SEC = 0.8;
export const TAIL_SILENCE_SEC = 0.5;
export const BURST_HZ = 440;
export const BURST_PEAK_DB = -12;

/**
 * The strip/normalize contract the check asserts — the hero2 plan calls
 * `strip_silence` and `normalize_clips` at their defaults: 10 ms pad,
 * ≥5 ms fades, −1 dBFS peak.
 */
export const PAD_MS = 10;
export const FADE_MS = 5;
export const TARGET_DB = -1;
export const PEAK_TOL_DB = 0.1;

/** Burst onsets in seconds: 0.5, 1.9, 3.3. */
export const BURST_ONSETS_SEC: number[] = Array.from(
  { length: BURST_COUNT },
  (_, i) => LEAD_SILENCE_SEC + i * (BURST_SEC + GAP_SEC),
);

export const DURATION_SEC =
  LEAD_SILENCE_SEC +
  BURST_COUNT * BURST_SEC +
  (BURST_COUNT - 1) * GAP_SEC +
  TAIL_SILENCE_SEC;

const BURST_AMP = Math.pow(10, BURST_PEAK_DB / 20);

/** The whole take as signed-16 PCM samples (bursts start at a zero crossing). */
function pcm(): Int16Array {
  const total = Math.round(DURATION_SEC * SAMPLE_RATE);
  const out = new Int16Array(total);
  for (const onset of BURST_ONSETS_SEC) {
    const lo = Math.round(onset * SAMPLE_RATE);
    const hi = Math.min(lo + Math.round(BURST_SEC * SAMPLE_RATE), total);
    for (let i = lo; i < hi; i++) {
      const t = (i - lo) / SAMPLE_RATE;
      out[i] = Math.round(
        BURST_AMP * 32767 * Math.sin(2 * Math.PI * BURST_HZ * t),
      );
    }
  }
  return out;
}

/** A mono 16-bit PCM WAV of the take (canonical 44-byte header). */
export function fixtureWavBytes(): Uint8Array {
  const samples = pcm();
  const data = samples.length * 2;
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
  for (let i = 0; i < samples.length; i++) {
    v.setInt16(44 + i * 2, samples[i], true);
  }
  return buf;
}
