/**
 * The hero-3-part-1 checker (evals/hero3/check.ts): the untouched default
 * project must fail (swing 0, no notes), a hand-built boom-bap bar passes,
 * and a snare moved off beat 4 fails.
 */
import { describe, expect, it } from "vitest";
import { checkHero3Part1 } from "../../../evals/hero3/check";

const defaultContext = () => ({
  project: {
    tempo_bpm: 90,
    tracks: [{ id: "t1", name: "Drums", role: "drums" }],
    slots: {
      s1: { id: "s1", track: "t1", variants: ["p1"], active: 0 },
    },
  },
});

const pattern = (over: Record<string, unknown> = {}) => ({
  id: "p1",
  name: "Pattern 1",
  length_ticks: 3840,
  swing: 0,
  notes: [],
  ...over,
});

const note = (key: number, start: number, vel = 0.8) => ({
  id: `n-${key}-${start}`,
  key,
  start,
  len: 240,
  vel,
  detune: 0,
});

// Kick on 1 & the "and" of 3 (+ ghost), snare on beats 2 and 4, hats on
// every 8th — the boom-bap grid the hero prompt asks for.
const goodNotes = [
  note(36, 0),
  note(36, 1920),
  note(36, 2400, 0.45),
  note(38, 960),
  note(38, 2880),
  ...[0, 480, 960, 1440, 1920, 2400, 2880, 3360].map((t) => note(42, t)),
];

describe("checkHero3Part1", () => {
  it("fails the untouched default project with swing + notes failures", () => {
    const result = checkHero3Part1(defaultContext(), { p1: pattern() });
    expect(result.pass).toBe(false);
    const text = result.failures.join("\n");
    expect(text).toMatch(/swing is 0/);
    expect(text).toMatch(/no kick notes/);
    expect(text).toMatch(/no snare notes/);
    expect(text).toMatch(/no hat notes/);
    // No tempo failure — the default project is already 90 BPM.
    expect(text).not.toMatch(/tempo/);
  });

  it("fails a non-90 tempo", () => {
    const ctx = defaultContext();
    ctx.project.tempo_bpm = 120;
    const result = checkHero3Part1(ctx, {
      p1: pattern({ swing: 0.3, notes: goodNotes }),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/tempo is 120 BPM/);
  });

  it("passes a hand-built boom-bap pattern", () => {
    const result = checkHero3Part1(defaultContext(), {
      p1: pattern({ swing: 0.3, notes: goodNotes }),
    });
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when the snare is on beat 3 instead of beat 4", () => {
    const notes = goodNotes.map((n) =>
      n.key === 38 && n.start === 2880 ? note(38, 1920) : n,
    );
    const result = checkHero3Part1(defaultContext(), {
      p1: pattern({ swing: 0.3, notes }),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /no snare \(key 38 or 40\) at tick 2880/,
    );
  });
});
