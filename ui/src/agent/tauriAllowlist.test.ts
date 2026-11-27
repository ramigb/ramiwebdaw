import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { REAL_PROVIDERS } from "./realProviders";

// src-tauri can't build under WSL, so these Windows-only allowlists drift silently
// (OpenRouter shipped without them on 2026-11-27). Keep them in sync with REAL_PROVIDERS.
// vitest runs from ui/, like App.settings.test.tsx.
const lib = readFileSync("../src-tauri/src/lib.rs", "utf8");
const caps = readFileSync("../src-tauri/capabilities/default.json", "utf8");
const DEFAULT_HOSTS: Record<string, string> = {
  anthropic: "https://api.anthropic.com/*",
  openai: "https://api.openai.com/*",
  google: "https://generativelanguage.googleapis.com/*",
  openrouter: "https://openrouter.ai/*",
};

describe("Tauri allowlists match the keyed providers", () => {
  const keyed = REAL_PROVIDERS.filter((p) => p.needsKey).map((p) => p.id);

  it("KEY_PROVIDERS in src-tauri/src/lib.rs lists every keyed provider", () => {
    const m = lib.match(/const KEY_PROVIDERS: \[&str; \d+\] = \[([^\]]*)\]/);
    expect(m, "KEY_PROVIDERS not found in lib.rs").not.toBeNull();
    const ids = [...(m?.[1] ?? "").matchAll(/"([^"]+)"/g)].map((x) => x[1]);
    expect(ids.sort()).toEqual([...keyed].sort());
  });

  it("the http capability allows each keyed provider's API host", () => {
    const allowed = JSON.parse(caps).permissions.flatMap(
      (p: { allow?: { url: string }[] }) => p.allow?.map((a) => a.url) ?? [],
    );
    for (const id of keyed) {
      expect(DEFAULT_HOSTS[id], `add ${id}'s API host to DEFAULT_HOSTS`).toBeDefined();
      expect(allowed).toContain(DEFAULT_HOSTS[id]);
    }
  });
});
