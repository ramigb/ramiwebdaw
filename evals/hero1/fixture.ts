/**
 * The hero-1 fixture: a synthesized "drum loop" — four exponentially
 * decaying noise bursts (5 ms, 1.5 ms decay) over a −70 dBFS hash-noise
 * floor, the same construction as ui/e2e/slicer.spec.ts and
 * crates/core/tests/slicer.rs `auto_slice_transients_within_5ms`, which
 * proves `auto_slice "transients"` lands exactly one marker per hit
 * within ~1 ms. (Steady bursts double-count: a constant-amplitude
 * gate-off splashes the spectrum into a second fake onset, and a slow
 * decay keeps feeding the flux.)
 *
 * The eval writes it into a fresh temp dir as a mono 16-bit 48 kHz WAV
 * — nothing binary is committed. The layout constants live here so the
 * writer and the check agree.
 */
export const SAMPLE_RATE = 48_000;
export const DURATION_SEC = 2.0;

/** The four planted hit times, in seconds — none at 0 (see below). */
export const HIT_TIMES_SEC = [0.2, 0.7, 1.2, 1.7];
export const HIT_COUNT = HIT_TIMES_SEC.length;

/** Per-hit peak amplitudes, matched to the hit times by index. */
export const HIT_AMPS = [0.8, 0.6, 0.7, 0.5];

/**
 * The slice contract the check asserts — the hero1 plan calls
 * `auto_slice` `"transients"`, and docs/product.md §7.1 passes when the
 * markers sit within ±5 ms of the real hits.
 */
export const MARKER_TOL_SEC = 0.005;

/** The whole loop as signed-16 PCM samples. */
function pcm(): Int16Array {
  const frames = Math.round(DURATION_SEC * SAMPLE_RATE);
  const out = new Int16Array(frames);
  const f = new Float64Array(frames);
  // −70 dBFS floor, then the clicks on top — same hashing as
  // write_hits_wav in crates/core/tests/slicer.rs.
  for (let i = 0; i < frames; i++) {
    const h = Math.imul(i >>> 0, 2654435761) >>> 0;
    f[i] = 3.16e-4 * ((h >>> 8) / 8388608 - 1);
  }
  const burst = Math.round(SAMPLE_RATE * 0.005); // 5 ms
  for (const [k, t] of HIT_TIMES_SEC.entries()) {
    const s0 = Math.round(t * SAMPLE_RATE);
    for (let i = 0; i < burst && s0 + i < frames; i++) {
      const h = (Math.imul(i >>> 0, 747796405) + k) >>> 0;
      const n = (h >>> 8) / 8388608 - 1;
      f[s0 + i] += HIT_AMPS[k] * n * Math.exp(-i / 72);
    }
  }
  for (let i = 0; i < frames; i++) {
    const s = Math.max(-1, Math.min(1, f[i]));
    out[i] = Math.round(s * 32_767);
  }
  return out;
}

/** A mono 16-bit PCM WAV of the loop (canonical 44-byte header). */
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
