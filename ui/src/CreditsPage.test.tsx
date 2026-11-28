import { describe, expect, it } from "vitest";
import thirdParty from "../../THIRD_PARTY.md?raw";
import { thirdPartyRows } from "./CreditsPage";

describe("thirdPartyRows", () => {
  it("lists every table row of THIRD_PARTY.md, without headers", () => {
    const rows = thirdPartyRows(thirdParty);
    expect(rows.map((r) => r.name)).toContain("loro");
    expect(rows.map((r) => r.name)).toContain("solid-js");
    expect(rows.find((r) => r.name === "loro")?.role).toBe("MIT");
    expect(rows.some((r) => r.name === "Name" || r.name.startsWith("-"))).toBe(false);
  });
});
