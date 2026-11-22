import { describe, expect, it } from "vitest";
import { latestAudioId } from "./latestAudio";
import type { ProjectContext } from "./store";

const project = (audio: Record<string, unknown>) =>
  ({ audio }) as ProjectContext["project"];

describe("latestAudioId", () => {
  it("returns undefined for no or empty audio", () => {
    expect(latestAudioId(undefined)).toBeUndefined();
    expect(latestAudioId(null)).toBeUndefined();
    expect(latestAudioId(project({}))).toBeUndefined();
  });

  it("picks the highest order even when map key order disagrees", () => {
    // Insertion order would name "old" last, but "new" imported later.
    expect(
      latestAudioId(
        project({
          new: { id: "new", order: 5 },
          old: { id: "old", order: 2 },
          mid: { id: "mid", order: 4 },
        }),
      ),
    ).toBe("new");
  });

  it("breaks an all-0 tie on the highest id, not the last key", () => {
    expect(
      latestAudioId(
        project({
          zzz: { id: "zzz" },
          aaa: { id: "aaa" },
          mid: { id: "mid" },
        }),
      ),
    ).toBe("zzz");
  });

  it("breaks an equal-order tie on the highest id", () => {
    expect(
      latestAudioId(
        project({
          b: { id: "b", order: 3 },
          a: { id: "a", order: 3 },
        }),
      ),
    ).toBe("b");
  });

  it("ignores entries without a string id and malformed orders", () => {
    expect(
      latestAudioId(
        project({
          noid: { name: "lost.wav", order: 99 },
          badorder: { id: "badorder", order: "later" },
          ok: { id: "ok", order: 1 },
          stray: "not-an-object",
        }),
      ),
    ).toBe("ok");
  });
});
