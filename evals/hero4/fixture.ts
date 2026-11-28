/**
 * The hero-4 fixture: a synthetic 8-second stereo "song" for
 * "Take the drums from this song and make me a kit."
 * (docs/product.md §7 hero 4). The drum loop is built from the
 * committed starter-kit one-shots `assets/kit/kick.wav` and
 * `snare.wav` — mono 24-bit 48 kHz, decoded by the tiny WAV reader
 * below and resampled to 44.1 kHz by linear interpolation — so the
 * stem-split check measures a real split against real drum audio,
 * not a synth the eval could accidentally favor. Kick sits on beats
 * 1 & 3, snare on 2 & 4 at 120 BPM with a half-beat offset, so hits
 * land every 0.5 s from 0.25 s — none at 0, which keeps the
 * "no extra slice" rule honest when auto_slice legitimately marks
 * the file start. The bass is a one-pole low-passed saw (A1, F1, C2,
 * G1 — one note per 2 s bar); the pad a 3-note sine chord per bar
 * with a 0.3 s attack. Mixed at drums 0.5 / bass 0.3 / pad 0.2 and
 * clamped (it never actually clips: peak ≈ 0.73). The unsplit mix
 * correlates with the loop at ≈0.4 — well under the 0.8 pass bar, so
 * pointing the slicer at the source can't fake a split.
 *
 * Hits run 0.25 → 7.75 s (16 hits): the formula and the count win
 * over the "last < duration − 0.3" margin — the final snare's tail
 * is cut at the file end, but its onset, the only thing the slicer
 * keys on, is intact. 8 s spans two Demucs segments (~7.8 s each).
 * The eval writes the mix as a 16-bit stereo WAV; the only binaries
 * committed are the kit one-shots the loop is built from.
 */
import { readFileSync } from "node:fs";

export const SAMPLE_RATE = 44_100;
export const DURATION_SEC = 8;

/** Planted drum hits — every 0.5 s starting at 0.25 s (none at 0). */
export const HIT_TIMES_SEC: number[] = Array.from(
  { length: 16 },
  (_, i) => 0.25 + 0.5 * i,
);

/** The slice contract: markers within ±10 ms of the known hits. */
export const SLICE_TOL_SEC = 0.01;

/** The stem contract: corr(drums stem, source drum loop) ≥ 0.8. */
export const DRUMS_CORR_MIN = 0.8;

const MIX_DRUMS = 0.5;
const MIX_BASS = 0.3;
const MIX_PAD = 0.2;

const BPM = 120;
/** Beats per 2 s bar at 120 BPM — one bass note / chord per bar. */
const BAR_SEC = (60 / BPM) * 4;

/** Bass roots, one per bar: A1, F1, C2, G1. */
const BASS_FREQS = [55.0, 43.65, 65.41, 49.0];
/** Pad chords matching the bass roots: Am, F, C, G. */
const PAD_CHORDS = [
  [220.0, 261.63, 329.63],
  [174.61, 220.0, 261.63],
  [261.63, 329.63, 392.0],
  [196.0, 246.94, 293.66],
];

export interface DecodedWav {
  /** Mono samples, normalized to [-1, 1]. */
  samples: Float32Array;
  sampleRate: number;
}

/**
 * A tiny WAV reader: canonical RIFF, arbitrary chunk order, PCM 8/16/24-bit
 * and 32-bit float, any channel count (downmixed to mono). Returns `null`
 * on anything it can't parse — remote blobs are untrusted, never panic.
 * The eval reuses it for the stem WAV `save_project` leaves in the media
 * dir (16-bit PCM or 32-bit float there).
 */
export function decodeWavMono(bytes: Uint8Array): DecodedWav | null {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const tag = (o: number, s: string): boolean => {
    for (let i = 0; i < s.length; i++) {
      if (bytes[o + i] !== s.charCodeAt(i)) return false;
    }
    return true;
  };
  if (bytes.length < 12 || !tag(0, "RIFF") || !tag(8, "WAVE")) return null;

  let format = 0;
  let channels = 0;
  let sampleRate = 0;
  let bits = 0;
  let dataOff = -1;
  let dataLen = 0;
  let off = 12;
  while (off + 8 <= bytes.length) {
    const size = v.getUint32(off + 4, true);
    const body = off + 8;
    if (body > bytes.length) break;
    if (tag(off, "fmt ") && body + 16 <= bytes.length) {
      format = v.getUint16(body, true);
      channels = v.getUint16(body + 2, true);
      sampleRate = v.getUint32(body + 4, true);
      bits = v.getUint16(body + 14, true);
      // WAVE_FORMAT_EXTENSIBLE carries the real codec tag in the first
      // two bytes of the SubFormat GUID (the kit one-shots use it).
      if (format === 0xfffe && body + 40 <= bytes.length) {
        format = v.getUint16(body + 24, true);
      }
    } else if (tag(off, "data")) {
      dataOff = body;
      dataLen = Math.min(size, bytes.length - body);
    }
    off = body + size + (size % 2);
  }
  if (dataOff < 0 || channels < 1 || sampleRate <= 0) return null;

  const bytesPerSample = bits / 8;
  if (bytesPerSample < 1 || !Number.isInteger(bytesPerSample)) return null;
  const block = bytesPerSample * channels;
  const frames = Math.floor(dataLen / block);
  if (frames === 0) return null;
  const out = new Float32Array(frames);
  for (let i = 0; i < frames; i++) {
    let sum = 0;
    for (let c = 0; c < channels; c++) {
      const o = dataOff + i * block + c * bytesPerSample;
      if (format === 1) {
        if (bits === 16) {
          sum += v.getInt16(o, true) / 32768;
        } else if (bits === 24) {
          let s = bytes[o] | (bytes[o + 1] << 8) | (bytes[o + 2] << 16);
          if (s >= 0x800000) s -= 0x1000000;
          sum += s / 8388608;
        } else if (bits === 8) {
          sum += (bytes[o] - 128) / 128;
        } else {
          return null;
        }
      } else if (format === 3 && bits === 32) {
        sum += v.getFloat32(o, true);
      } else {
        return null;
      }
    }
    out[i] = sum / channels;
  }
  return { samples: out, sampleRate };
}

/** A kit one-shot decoded and resampled to the fixture rate. */
function kitSample(name: string): Float32Array {
  const url = new URL(`../../assets/kit/${name}`, import.meta.url);
  // vitest's import.meta.url is file:///@fs/<abs path>; Windows paths start /C:/.
  const src = decodeURIComponent(url.pathname)
    .replace(/^\/@fs/, "")
    .replace(/^\/([A-Za-z]:)/, "$1");
  const wav = decodeWavMono(readFileSync(src));
  if (wav === null) {
    throw new Error(`could not decode ${url.pathname} as a PCM/float WAV`);
  }
  // The kit WAVs carry their mix staging (snare 12 dB under the kick);
  // this loop wants equal hits, so each is peak-normalized to −1 dBFS.
  const out = resampleLinear(wav.samples, wav.sampleRate, SAMPLE_RATE);
  const peak = out.reduce((m, v) => Math.max(m, Math.abs(v)), 0);
  if (peak > 0) out.forEach((v, i) => (out[i] = (v / peak) * 0.891_250_938));
  return out;
}

/** Nearest-neighbor-free linear resampler: `dst[i]` lerps `src` at i·srcRate/dstRate. */
export function resampleLinear(
  src: Float32Array,
  srcRate: number,
  dstRate: number,
): Float32Array {
  if (srcRate === dstRate || src.length === 0) return src.slice();
  const ratio = srcRate / dstRate;
  const n = Math.floor(src.length / ratio);
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const pos = i * ratio;
    const j = Math.floor(pos);
    const a = src[j];
    const b = j + 1 < src.length ? src[j + 1] : a;
    out[i] = a + (b - a) * (pos - j);
  }
  return out;
}

interface Mix {
  /** The drums component alone, at mix scale (× MIX_DRUMS). */
  drums: Float64Array;
  /** The clamped stereo-agnostic mix (same signal on L and R). */
  mix: Float64Array;
}

let built: Mix | null = null;

/**
 * The synthesized signal, built once. Deterministic: no Math.random —
 * the drum loop is the kit one-shots, the rest is pure oscillators.
 */
function buildMix(): Mix {
  if (built !== null) return built;
  const frames = Math.round(DURATION_SEC * SAMPLE_RATE);
  const kick = kitSample("kick.wav");
  const snare = kitSample("snare.wav");
  const drums = new Float64Array(frames);
  const bass = new Float64Array(frames);
  const pad = new Float64Array(frames);

  // Kick on beats 1 & 3, snare on 2 & 4 — hits alternate, every 0.5 s.
  HIT_TIMES_SEC.forEach((t, i) => {
    const src = i % 2 === 0 ? kick : snare;
    const s0 = Math.round(t * SAMPLE_RATE);
    for (let j = 0; j < src.length && s0 + j < frames; j++) {
      drums[s0 + j] += src[j];
    }
  });

  // Low-passed saw, one note per bar; phase and filter reset per note.
  const barFrames = Math.round(BAR_SEC * SAMPLE_RATE);
  const alpha = 1 - Math.exp((-2 * Math.PI * 400) / SAMPLE_RATE);
  for (let b = 0; b < BASS_FREQS.length; b++) {
    const f = BASS_FREQS[b];
    let phase = 0;
    let y = 0;
    for (let i = 0; i < barFrames && b * barFrames + i < frames; i++) {
      phase += f / SAMPLE_RATE;
      y += alpha * (2 * (phase % 1) - 1 - y);
      bass[b * barFrames + i] = y;
    }
  }

  // 3-note sine chord per bar, 0.3 s attack + a 50 ms release into the
  // bar line so the chord changes don't click.
  const attack = Math.round(0.3 * SAMPLE_RATE);
  const release = Math.round(0.05 * SAMPLE_RATE);
  for (let b = 0; b < PAD_CHORDS.length; b++) {
    const chord = PAD_CHORDS[b];
    for (let i = 0; i < barFrames && b * barFrames + i < frames; i++) {
      let env = Math.min(1, i / attack);
      if (i > barFrames - release) env *= (barFrames - i) / release;
      let s = 0;
      for (const f of chord) {
        s += Math.sin((2 * Math.PI * f * i) / SAMPLE_RATE);
      }
      pad[b * barFrames + i] = (0.9 * s * env) / chord.length;
    }
  }

  const mix = new Float64Array(frames);
  for (let i = 0; i < frames; i++) {
    const s = MIX_DRUMS * drums[i] + MIX_BASS * bass[i] + MIX_PAD * pad[i];
    mix[i] = Math.max(-1, Math.min(1, s));
    drums[i] *= MIX_DRUMS;
  }
  built = { drums, mix };
  return built;
}

/** The source drums alone, mono, at the same scale they sit in the mix. */
export function drumLoopMono(): Float32Array {
  const { drums } = buildMix();
  const out = new Float32Array(drums.length);
  for (let i = 0; i < drums.length; i++) out[i] = drums[i];
  return out;
}

/**
 * The whole song mix, mono. Exported so the checker's unit test can
 * prove the unsplit mix can't fake a split (its corr with the drum
 * loop is ≈0.4, under DRUMS_CORR_MIN).
 */
export function mixMono(): Float32Array {
  const { mix } = buildMix();
  const out = new Float32Array(mix.length);
  for (let i = 0; i < mix.length; i++) out[i] = mix[i];
  return out;
}

/** A stereo 16-bit PCM WAV of the mix (canonical 44-byte header). */
export function fixtureWavBytes(): Uint8Array {
  const { mix } = buildMix();
  const data = mix.length * 4; // stereo × int16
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
  v.setUint16(22, 2, true); // stereo
  v.setUint32(24, SAMPLE_RATE, true);
  v.setUint32(28, SAMPLE_RATE * 4, true); // byte rate
  v.setUint16(32, 4, true); // block align
  v.setUint16(34, 16, true); // bits per sample
  w(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < mix.length; i++) {
    const s = Math.round(mix[i] * 32767);
    v.setInt16(44 + i * 4, s, true);
    v.setInt16(46 + i * 4, s, true);
  }
  return buf;
}
