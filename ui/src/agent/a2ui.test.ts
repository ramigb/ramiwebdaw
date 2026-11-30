import { describe, expect, it } from "vitest";
import { parseSurface, splitStudioReply, STUDIO_UI_PROMPT } from "./a2ui";

const example = STUDIO_UI_PROMPT.match(/```a2ui\n([\s\S]+?)\n```/)![1];

describe("bounded A2UI v0.9.1", () => {
  it("renders the exact protocol advertised to agents", () => {
    const surface = parseSurface(example);
    expect(surface?.components.get("root")).toMatchObject({ component: "Row" });
    expect(surface?.components.get("a")).toMatchObject({
      component: "Button",
      action: { event: { name: "suggestPrompt" } },
    });
  });
  it("keeps prose and cards separate and tolerates a partial streaming turn", () => {
    const message = "Choose a direction.\n\n```a2ui\n" + example + "\n```";
    expect(splitStudioReply(message)).toMatchObject({
      text: "Choose a direction.", unavailable: false, pending: false,
      surfaces: [expect.anything()],
    });
    expect(splitStudioReply(message.slice(0, -3), true)).toMatchObject({
      text: "Choose a direction.", pending: true, surfaces: [],
    });
    expect(splitStudioReply(message.slice(0, -3))).toMatchObject({
      text: "Choose a direction.", unavailable: true, surfaces: [],
    });
  });
  it("rejects malformed, oversized, unsupported, or cyclic surfaces", () => {
    expect(parseSurface("not JSON")).toBeNull();
    expect(parseSurface(example.repeat(20))).toBeNull();
    expect(parseSurface(example.replace("suggestPrompt", "dispatch"))).toBeNull();
    expect(parseSurface(example.replace('"component":"Text"', '"component":"Image"'))).toBeNull();
    expect(parseSurface(example.replace('"children":["a","b"]', '"children":["root","b"]'))).toBeNull();
    expect(parseSurface(example.replace('"child":"al"', '"child":"missing"'))).toBeNull();
    expect(parseSurface(example.replace('"surfaceId":"ideas","components"', '"surfaceId":"other","components"'))).toBeNull();
    expect(parseSurface(example.replace('"id":"bl"', '"id":"a"'))).toBeNull();
  });
  it("uses readable fallback for invalid cards and never exposes wire JSON", () => {
    expect(splitStudioReply("Listen first.\n```a2ui\n{broken}\n```")).toEqual({
      text: "Listen first.", surfaces: [], unavailable: true, pending: false,
    });
  });
});
