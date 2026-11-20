/**
 * The hero-3-part-2 checker (evals/hero3/check.ts): a hand-built 808
 * line over Am F C G in A minor passes; a wrong root on bar 3, an
 * out-of-key note, and a bassline on a kit track all fail.
 */
import { describe, expect, it } from "vitest";
import { checkHero3Part2 } from "../../../evals/hero3/check";

const CHORDS = ["Am", "F", "C", "G"];

const kit = { type: "sampler", mode: { type: "kit", pads: [] } };
const synth = { type: "synth", params: { mono: 1, glide_ms: 80 } };

const instrument = (instr: unknown) => ({
  type: "instrument",
  instrument: instr,
});

const drumTrack = {
  id: "t1",
  name: "Drums",
  role: "drums",
  kind: instrument(kit),
};
const bassTrack = {
  id: "t2",
  name: "808",
  role: "bass",
  kind: instrument(synth),
};

const context = (tracks: unknown[] = [drumTrack, bassTrack]) => ({
  project: {
    tempo_bpm: 90,
    key: { root: "A", scale: "minor" },
    tracks,
    slots: {
      s1: { id: "s1", track: "t1", variants: ["p1"], active: 0 },
      s2: { id: "s2", track: "t2", variants: ["p2"], active: 0 },
    },
  },
});

const note = (key: number, start: number, vel = 0.8) => ({
  id: `n-${key}-${start}`,
  key,
  start,
  len: 240,
  vel,
  detune: 0,
});

const pattern = (id: string, notes: unknown[], length_ticks = 15360) => ({
  id,
  name: "Pattern",
  length_ticks,
  swing: 0,
  notes,
});

// The line the scripted plan writes: chord root on each downbeat
// (A1 F1 C1 G1), fifth on beat 3, octave on beat 4, in-key approach on
// the "and" of 4 — every pitch class in A minor.
const goodBass = [
  note(33, 0), // A1 — Am root
  note(40, 1920), // E2 fifth
  note(45, 2880), // A2 octave
  note(28, 3360), // E1 → F
  note(29, 3840), // F1 — F root
  note(36, 5760), // C2 fifth
  note(41, 6720), // F2 octave
  note(26, 7200), // D1 → C
  note(24, 7680), // C1 — C root
  note(31, 9600), // G1 fifth
  note(36, 10560), // C2 octave
  note(29, 11040), // F1 → G
  note(31, 11520), // G1 — G root
  note(38, 13440), // D2 fifth
  note(43, 14400), // G2 octave
  note(31, 14880), // G1 → A
];

const patterns = (bass: unknown[]) => ({
  p1: pattern("p1", [], 3840),
  p2: pattern("p2", bass),
});

describe("checkHero3Part2", () => {
  it("passes a hand-built 808 line over Am F C G in A minor", () => {
    const result = checkHero3Part2(context(), patterns(goodBass), CHORDS);
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when bar 3's downbeat is not the C chord root", () => {
    const bass = goodBass.map(
      (n) => (n.start === 7680 ? note(26, 7680) : n), // D1 instead of C1
    );
    const result = checkHero3Part2(context(), patterns(bass), CHORDS);
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /bar 3 downbeat plays D1, expected the C chord root \(C\)/,
    );
  });

  it("fails on an out-of-key note", () => {
    const bass = [...goodBass, note(34, 480)]; // A#1 is not in A minor
    const result = checkHero3Part2(context(), patterns(bass), CHORDS);
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /note A#1 \(key 34\) at tick 480 in pattern "p2" is out of key A minor/,
    );
  });

  it("fails when the bassline sits on a kit track, not a synth", () => {
    const kitBass = { ...bassTrack, kind: instrument(kit) };
    const result = checkHero3Part2(
      context([drumTrack, kitBass]),
      patterns(goodBass),
      CHORDS,
    );
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /no pattern on a synth track.*Synth\/808/,
    );
  });
});
