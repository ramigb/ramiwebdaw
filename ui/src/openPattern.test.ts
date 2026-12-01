import { describe, expect, it } from "vitest";
import {
  parsePattern,
  patternEditorChoice,
  patternPlayPos,
  patternSongTick,
} from "./openPattern";
import type { ProjectContext } from "./store";

// One 1-bar pattern "p" in slot "s", clipped at bar 2 for 2 bars with a
// half-bar offset — the engine plays loop pos (ph − start + offset) % len.
const ctx = (muted = false) =>
  ({
    project: {
      patterns: { p: { id: "p", length_ticks: 3840 } },
      slots: { s: { id: "s", track: "t", variants: ["p"], active: 0 } },
      tracks: [
        {
          id: "t",
          clips: [
            {
              type: "pattern_clip",
              id: "c",
              slot: "s",
              start: 3840,
              len: 7680,
              offset: 1920,
              muted,
            },
          ],
        },
      ],
    },
  }) as unknown as ProjectContext;

describe("patternPlayPos", () => {
  it("maps the song playhead into the clip's loop position", () => {
    expect(patternPlayPos(ctx(), "p", 3840)).toBe(1920);
    expect(patternPlayPos(ctx(), "p", 3840 + 1920 + 240)).toBe(240);
  });
  it("is null outside the clip, on a muted clip, or another pattern", () => {
    expect(patternPlayPos(ctx(), "p", 0)).toBeNull();
    expect(patternPlayPos(ctx(), "p", 3840 + 7680)).toBeNull();
    expect(patternPlayPos(ctx(true), "p", 4000)).toBeNull();
    expect(patternPlayPos(ctx(), "q", 4000)).toBeNull();
  });
});

describe("patternSongTick", () => {
  it("inverts patternPlayPos on the pattern's clip", () => {
    const tick = patternSongTick(ctx(), "p", 240);
    expect(tick).toBe(6000);
    expect(patternPlayPos(ctx(), "p", tick!)).toBe(240);
  });
  it("is null with no unmuted clip of the pattern", () => {
    expect(patternSongTick(ctx(true), "p", 0)).toBeNull();
    expect(patternSongTick(ctx(), "q", 0)).toBeNull();
  });
});

const editorCtx = (instrument: unknown, keys: number[] = []) =>
  ({
    project: {
      tracks: [
        {
          id: "t",
          kind: { type: "instrument", instrument },
          clips: [],
        },
      ],
      patterns: {
        p: {
          id: "p",
          name: "Pattern 1",
          length_ticks: 3840,
          notes: keys.map((key, i) => ({
            id: `n${i}`,
            key,
            start: 0,
            len: 240,
            vel: 0.8,
            detune: 0,
          })),
        },
      },
      slots: { s: { id: "s", track: "t", variants: ["p"], active: 0 } },
    },
  }) as unknown as ProjectContext;

const kitInstrument = {
  type: "sampler",
  mode: { type: "kit", pads: [{ id: "pad", key: 36 }] },
};
const synthInstrument = { type: "synth", params: {} };

describe("parsePattern performance", () => {
  const reply = (performance: unknown) => ({
    pattern: {
      id: "p",
      name: "Pattern",
      length_ticks: 3840,
      swing: 0,
      row_lengths: {},
      notes: [],
      performance,
    },
  });

  it("keeps good per-note gestures", () => {
    const parsed = parsePattern(
      reply({
        on: false,
        notes: {
          n1: {
            shift_ms: 12,
            gate: 1.5,
            bend: [
              [90, 0],
              [0, -80],
            ],
            vibrato: {
              delay_ms: 40,
              ramp_ms: 80,
              rate_hz: 5.5,
              depth_cents: 20,
              rate_end_hz: 7,
            },
            expr: [
              [0, 0.4],
              [100, 1],
            ],
          },
        },
      }),
    );
    expect(parsed?.perf_on).toBe(false);
    expect(parsed?.performed).toEqual(["n1"]);
    expect(parsed?.performance.n1).toEqual({
      shift_ms: 12,
      gate: 1.5,
      bend: [
        [0, -80],
        [90, 0],
      ],
      vibrato: {
        delay_ms: 40,
        ramp_ms: 80,
        rate_hz: 5.5,
        depth_cents: 20,
        rate_end_hz: 7,
      },
      expr: [
        [0, 0.4],
        [100, 1],
      ],
    });
  });

  it("reads a missing performance as no performed notes", () => {
    const parsed = parsePattern(reply(undefined));
    expect(parsed?.perf_on).toBe(true);
    expect(parsed?.performed).toEqual([]);
    expect(parsed?.performance).toEqual({});
  });

  it("skips malformed entries and bad fields without throwing", () => {
    const parsed = parsePattern(
      reply({
        on: false,
        notes: {
          nullEntry: null,
          arrayEntry: [],
          badPrimitive: 4,
          n1: {
            shift_ms: 99999,
            gate: 0,
            bend: [
              [0, -80],
              ["bad", 20],
              [20, 99999],
              null,
            ],
            vibrato: { rate_hz: 99, depth_cents: 20 },
            expr: [[0, 2]],
          },
        },
      }),
    );
    expect(parsed?.performed).toEqual(["n1"]);
    expect(parsed?.performance.n1).toEqual({
      bend: [
        [0, -80],
      ],
      expr: [],
    });
  });
});

describe("patternEditorChoice", () => {
  it("sends a rowless instrument to Piano even when its pattern is empty", () => {
    expect(patternEditorChoice(editorCtx(synthInstrument), "t")).toEqual({
      view: "piano",
      patternId: "p",
    });
  });

  it("sends an empty kit pattern to Steps because its rows are available", () => {
    expect(patternEditorChoice(editorCtx(kitInstrument), "t")).toEqual({
      view: "steps",
      patternId: "p",
    });
  });

  it("keeps populated pad-row notes in Steps when Piano is populated too", () => {
    expect(patternEditorChoice(editorCtx(kitInstrument, [36]), "t")).toEqual({
      view: "steps",
      patternId: "p",
    });
  });

  it("sends notes outside the step rows to Piano", () => {
    expect(patternEditorChoice(editorCtx(kitInstrument, [60]), "t")).toEqual({
      view: "piano",
      patternId: "p",
    });
    expect(patternEditorChoice(editorCtx(synthInstrument, [60]), "t")).toEqual({
      view: "piano",
      patternId: "p",
    });
  });

  it("treats a kit with no pads as unavailable for Steps", () => {
    const emptyKit = {
      type: "sampler",
      mode: { type: "kit", pads: [] },
    };
    expect(patternEditorChoice(editorCtx(emptyKit), "t")).toEqual({
      view: "piano",
      patternId: "p",
    });
  });
});
