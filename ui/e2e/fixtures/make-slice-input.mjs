#!/usr/bin/env node
// Writes <repo>/target/e2e-slice-input.wav — the deterministic "file on
// this computer" the C-308 first-time-user story 3 types into the
// Slicer Source picker's Import… inline path field. 2.0 s mono
// 48 kHz 16-bit PCM: six percussive hits with silence between them so
// the Slicer's "transients" auto-slice finds several markers (the
// story asserts ≥ 3). Same recipe slicer.spec.ts's writeClicksWav
// proves lands exactly one onset per hit: a −70 dBFS hash-noise floor,
// then 5 ms exponentially decaying noise bursts — steady or slowly
// decaying hits would double-count (a gate-off splashes the spectrum
// into a fake second onset). No Math.random: every sample comes from
// the integer hash, so the WAV is byte-identical on every run.

import { mkdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const REPO_ROOT = join(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
  "..",
);
const OUT =
  process.argv[2] ?? join(REPO_ROOT, "target", "e2e-slice-input.wav");

const SR = 48_000;
const SECONDS = 2.0;
// Six hits, ~0.3 s apart, first at 0.2 s — a quiet baseline before the
// first onset is what lets the detector call it a transient at all.
const HIT_SECS = [0.2, 0.5, 0.8, 1.1, 1.4, 1.7];
const HIT_AMPS = [0.8, 0.6, 0.7, 0.5, 0.75, 0.55];

const frames = Math.round(SECONDS * SR);
const dataLen = frames * 2;
const buf = new Uint8Array(44 + dataLen);
const v = new DataView(buf.buffer);
const ascii = (off, s) => {
  for (let i = 0; i < s.length; i++) buf[off + i] = s.charCodeAt(i);
};
ascii(0, "RIFF");
v.setUint32(4, 36 + dataLen, true);
ascii(8, "WAVE");
ascii(12, "fmt ");
v.setUint32(16, 16, true);
v.setUint16(20, 1, true);
v.setUint16(22, 1, true);
v.setUint32(24, SR, true);
v.setUint32(28, SR * 2, true);
v.setUint16(32, 2, true);
v.setUint16(34, 16, true);
ascii(36, "data");
v.setUint32(40, dataLen, true);

// −70 dBFS floor, then the hits on top — same hashing as
// writeClicksWav in slicer.spec.ts / write_hits_wav in
// crates/core/tests/slicer.rs.
const pcm = new Float64Array(frames);
for (let i = 0; i < frames; i++) {
  const h = Math.imul(i >>> 0, 2654435761) >>> 0;
  pcm[i] = 3.16e-4 * ((h >>> 8) / 8388608 - 1);
}
const burst = Math.round(SR * 0.005); // 5 ms
for (const [k, t] of HIT_SECS.entries()) {
  const s0 = Math.round(t * SR);
  for (let i = 0; i < burst && s0 + i < frames; i++) {
    const h = (Math.imul(i >>> 0, 747796405) + k) >>> 0;
    const n = (h >>> 8) / 8388608 - 1;
    pcm[s0 + i] += HIT_AMPS[k] * n * Math.exp(-i / 72);
  }
}
for (let i = 0; i < frames; i++) {
  const s = Math.max(-1, Math.min(1, pcm[i]));
  v.setInt16(44 + i * 2, Math.round(s * 32_767), true);
}

mkdirSync(dirname(OUT), { recursive: true });
writeFileSync(OUT, buf);
console.log(
  `wrote ${OUT} (${SECONDS}s mono ${SR} Hz, ${HIT_SECS.length} hits)`,
);
