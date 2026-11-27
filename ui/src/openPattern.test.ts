import { describe, expect, it } from "vitest";
import { patternPlayPos, patternSongTick } from "./openPattern";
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
