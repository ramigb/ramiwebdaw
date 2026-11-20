/**
 * The agent module must stay DOM-free: it runs under Node (evals, MCP
 * tooling) as well as in the app. This test reads every non-test `.ts`
 * file in ui/src/agent and fails on DOM/Solid references or imports of
 * UI components.
 */
import { describe, expect, it } from "vitest";

const FORBIDDEN: Array<{ pattern: RegExp; label: string }> = [
  { pattern: /\bdocument\b/, label: "document" },
  { pattern: /\bwindow\b/, label: "window" },
  { pattern: /solid-js/, label: "solid-js" },
  { pattern: /\bHTMLElement\b/, label: "HTMLElement" },
  { pattern: /\bHTMLCanvasElement\b/, label: "HTMLCanvasElement" },
  // Imports of UI components are forbidden; ../transport/ and ../gen/ are
  // the allowed seams (transport types, generated schema).
  {
    pattern: /from\s+["']\.\.\/(?!transport\/|gen\/)/,
    label: 'import from "../" outside transport/gen',
  },
  { pattern: /\.tsx["']/, label: "import of a .tsx component" },
  { pattern: /import\.meta\.env/, label: "import.meta.env" },
];

// Vite inlines each matching file's source at build/test time.
const sources = import.meta.glob<string>("./*.ts", {
  query: "?raw",
  import: "default",
  eager: true,
});

describe("ui/src/agent has no DOM dependencies", () => {
  const files = Object.keys(sources)
    .filter((f) => !f.endsWith(".test.ts"))
    .sort();
  it("has source files to check", () => {
    expect(files.length).toBeGreaterThan(0);
  });
  for (const file of files) {
    it(`${file} is DOM-free`, () => {
      const src = sources[file];
      for (const { pattern, label } of FORBIDDEN) {
        expect(src, `${file} references ${label}`).not.toMatch(pattern);
      }
    });
  }
});
