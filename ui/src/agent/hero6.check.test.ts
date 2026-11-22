/**
 * The hero-6 fixture and checker (evals/hero6): the WAV is
 * byte-deterministic and 9.0 s long. A hand-made good reply set — the
 * seeded Synth track's slot grown from [p0] to [p0, p1] with all 16
 * expected notes at their exact ticks — passes. One wrong note still
 * passes (15/16 ≥ 90%); two fail. An out-of-key note, an overwritten
 * (not appended) alternative stack, and a non-Synth target each fail
 * with a readable reason that names the fix.
 */
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import {
  checkHero6,
  expectedTick,
  newAlternative,
  type Hero6Replies,
} from "../../../evals/hero6/check";
import {
  DURATION_SEC,
  fixtureWavBytes,
  NOTES,
  SAMPLE_RATE,
} from "../../../evals/hero6/fixture";

const SYNTH_TRACK = "t_lead";
const AUDIO_TRACK = "t_hum";
const SLOT = "sl1";
const SEED_PATTERN = "p0";
const NEW_PATTERN = "p1";

const synthTrack = (
  instrument: Record<string, unknown> = { type: "synth" },
) => ({
  id: SYNTH_TRACK,
  name: "Lead",
  kind: { type: "instrument", instrument },
  clips: [
    { id: "pc1", type: "pattern_clip", start: 0, slot: SLOT, len: 19200 },
  ],
});

const humTrack = () => ({
  id: AUDIO_TRACK,
  name: "Humming",
  kind: { type: "audio", arm: false, monitor: false },
  clips: [
    {
      id: "c1",
      type: "audio_clip",
      start: 0,
      len: 17280,
      gain_db: 0,
      takes: [{ audio: "a1", src_offset_sec: 0 }],
      active: 0,
    },
  ],
});

const context = (
  variants: string[],
  instrument: Record<string, unknown> = { type: "synth" },
) => ({
  project: {
    tempo_bpm: 120,
    key: { root: "C", scale: "major" },
    audio: {
      a1: {
        id: "a1",
        hash: "h_hum",
        name: "humming.wav",
        sample_rate: SAMPLE_RATE,
        channels: 1,
        frames: Math.round(DURATION_SEC * SAMPLE_RATE),
      },
    },
    slots: {
      [SLOT]: {
        id: SLOT,
        track: SYNTH_TRACK,
        variants,
        active: variants.length - 1,
      },
    },
    tracks: [synthTrack(instrument), humTrack()],
  },
});

const BEFORE = context([SEED_PATTERN]);
const AFTER = context([SEED_PATTERN, NEW_PATTERN]);

/** The exact transcription: every expected note at its expected tick. */
const goodNotes = () =>
  NOTES.map((n) => ({
    key: n.midi,
    start: expectedTick(n.startSec),
    len: Math.round(n.durSec * 1920),
  }));

const goodPatterns = (
  notes: { key: number; start: number; len: number }[],
) => ({
  [NEW_PATTERN]: { pattern: { notes } },
});

const goodReplies = (): Hero6Replies => ({
  trackId: SYNTH_TRACK,
  before: BEFORE,
  patterns: goodPatterns(goodNotes()),
});

describe("hero6 fixture", () => {
  it("is byte-deterministic", () => {
    const hash = (b: Uint8Array) =>
      createHash("sha256").update(b).digest("hex");
    expect(fixtureWavBytes()).toEqual(fixtureWavBytes());
    expect(hash(fixtureWavBytes())).toBe(hash(fixtureWavBytes()));
  });

  it("is a 9.0 s 16-bit mono 44.1 kHz WAV", () => {
    const wav = fixtureWavBytes();
    const v = new DataView(wav.buffer, wav.byteOffset, wav.byteLength);
    expect(v.getUint16(22, true)).toBe(1); // mono
    expect(v.getUint32(24, true)).toBe(SAMPLE_RATE);
    expect(v.getUint16(34, true)).toBe(16);
    expect(v.getUint32(40, true)).toBe(
      Math.round(DURATION_SEC * SAMPLE_RATE) * 2,
    );
    expect(wav.length).toBe(44 + Math.round(DURATION_SEC * SAMPLE_RATE) * 2);
  });

  it("expects 16 C-major notes on a 0.5 s grid inside the file", () => {
    expect(NOTES).toHaveLength(16);
    const cMajor = new Set([0, 2, 4, 5, 7, 9, 11]);
    for (const n of NOTES) {
      expect(cMajor.has(n.midi % 12)).toBe(true);
      expect(n.startSec).toBeGreaterThan(0);
      expect(n.startSec + n.durSec).toBeLessThanOrEqual(DURATION_SEC);
      expect(expectedTick(n.startSec) % 240).toBe(0);
    }
  });
});

describe("checkHero6", () => {
  it("passes a hand-made good reply set", () => {
    const result = checkHero6(AFTER, goodReplies());
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("names the grown alternative", () => {
    expect(newAlternative(BEFORE, AFTER, SYNTH_TRACK)).toBe(NEW_PATTERN);
    expect(newAlternative(BEFORE, BEFORE, SYNTH_TRACK)).toBeNull();
  });

  it("passes with exactly 1 wrong note", () => {
    const notes = goodNotes();
    notes[5] = { ...notes[5], key: 64 }; // F4 sung as E4 — still in key
    const result = checkHero6(AFTER, {
      ...goodReplies(),
      patterns: goodPatterns(notes),
    });
    expect(result.pass).toBe(true);
  });

  it("passes on onsets exactly one 16th step off", () => {
    const notes = goodNotes().map((n, i) =>
      i === 0 ? { ...n, start: n.start - 240 } : n,
    );
    const result = checkHero6(AFTER, {
      ...goodReplies(),
      patterns: goodPatterns(notes),
    });
    expect(result.pass).toBe(true);
  });

  it("fails with 2 wrong notes", () => {
    const notes = goodNotes();
    notes[5] = { ...notes[5], key: 64 };
    notes[9] = { ...notes[9], key: 60 };
    const result = checkHero6(AFTER, {
      ...goodReplies(),
      patterns: goodPatterns(notes),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /only 14\/16 expected notes matched.*key_snap true/s,
    );
  });

  it("fails on an out-of-key note", () => {
    const notes = [...goodNotes(), { key: 61, start: 240, len: 240 }];
    const result = checkHero6(AFTER, {
      ...goodReplies(),
      patterns: goodPatterns(notes),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /note C#4 \(key 61\).*out of key C major.*key_snap true/s,
    );
  });

  it("fails when the alternative replaced instead of added", () => {
    const result = checkHero6(context([NEW_PATTERN]), {
      ...goodReplies(),
      patterns: goodPatterns(goodNotes()),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /earlier alternatives were overwritten.*add_alternative/s,
    );
  });

  it("fails when the stack is unchanged", () => {
    const result = checkHero6(BEFORE, goodReplies());
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /no new alternative.*hum_to_notes/s,
    );
  });

  it("fails on a non-Synth track", () => {
    const result = checkHero6(
      context([SEED_PATTERN, NEW_PATTERN], {
        type: "sampler",
        mode: { type: "kit", pads: [] },
      }),
      goodReplies(),
    );
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /not a Synth instrument track.*synth_basic/s,
    );
  });
});
