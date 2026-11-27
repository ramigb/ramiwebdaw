import { describe, expect, it } from "vitest";
import { browserKey } from "./nativeFeel";

const k = (key: string, mods: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({
  key, ctrlKey: false, metaKey: false, altKey: false, ...mods,
});

describe("browserKey", () => {
  it("blocks reload, print, find, zoom and history keys", () => {
    for (const e of [k("F5"), k("r", { ctrlKey: true }), k("P", { metaKey: true }), k("f", { ctrlKey: true }),
      k("=", { ctrlKey: true }), k("0", { ctrlKey: true }), k("ArrowLeft", { altKey: true }), k("BrowserBack")]) {
      expect(browserKey(e), e.key).toBe(true);
    }
  });
  it("leaves app and editing keys alone", () => {
    for (const e of [k("r"), k("f"), k("z", { ctrlKey: true }), k("c", { ctrlKey: true }), k("v", { ctrlKey: true }),
      k("a", { ctrlKey: true }), k("k", { ctrlKey: true }), k("s", { ctrlKey: true }), k("F6"), k("F9"), k("ArrowLeft")]) {
      expect(browserKey(e), e.key).toBe(false);
    }
  });
});
