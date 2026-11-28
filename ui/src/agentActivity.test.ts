import { describe, expect, it } from "vitest";
import { agentBeat, agentDid, humanLine, idsIn } from "./agentActivity";

describe("agent activity", () => {
  it("finds entity ids in tool args, nested, capped", () => {
    expect(
      idsIn({
        track: "10r2c9yw49fbf-1",
        notes: [{ key: 36, start: 0 }],
        clips: ["10r2c9yw49fbf-i", "not an id", "x-1"],
        name: "Drums",
      }),
    ).toEqual(["10r2c9yw49fbf-1", "10r2c9yw49fbf-i"]);
    expect(idsIn(null)).toEqual([]);
    const many = Array.from({ length: 40 }, (_, i) => `abcdefgh-${i}`);
    expect(idsIn(many)).toHaveLength(16);
  });

  it("turns tool names into words and cuts long lines", () => {
    expect(humanLine("add_notes")).toBe("Add notes");
    expect(humanLine('Rename track "A" to "B"')).toBe('Rename track "A" to "B"');
    expect(humanLine("x".repeat(100))).toHaveLength(62);
  });

  it("each action is a new beat", () => {
    agentDid("Added 4 notes", ["a1b2c3d4-1"]);
    const first = agentBeat()!;
    agentDid("Added 4 notes");
    expect(agentBeat()!.seq).toBe(first.seq + 1);
    expect(first.ids).toEqual(["a1b2c3d4-1"]);
  });
});
