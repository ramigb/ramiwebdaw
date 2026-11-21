/**
 * Parity lint — goal D3: "the UI never mutates project state itself"
 * (CLAUDE.md Non-negotiables). Every state change must go through
 * `transport.dispatch`; the read-only mirror in store.ts is populated
 * only from `get_context` replies.
 *
 * This test reads every non-test `*.ts`/`*.tsx` file under ui/src —
 * except ui/src/gen (generated), ui/src/transport (the seam itself), and
 * store.ts (the one file allowed to write the mirror) — and fails with
 * file:line when a file:
 *
 *  (a) imports a setter/writable from the store module. store.ts exports
 *      only `createMirror`/`createTransportMirror` as values (the
 *      `createSignal` setters stay private), so any other value import —
 *      a default or namespace import included — is forbidden.
 *  (b) calls or imports `createStore`/`produce`/`reconcile`, the Solid
 *      primitives that build a writable nested store. Neither store.ts
 *      nor any component uses them — view-local state lives in signals —
 *      so all three are forbidden outright (no project-data carve-out
 *      needed).
 *  (c) touches `transport.<member>` where member is not `dispatch`,
 *      `query` or `onChange` — the complete Transport interface
 *      (ui/src/transport/transport.ts). `dispatch` is the only mutation
 *      path; anything else is off-interface. The convention this relies
 *      on: the transport receiver is always named `transport`
 *      (`props.transport`, a `transport` param/local).
 */
import { describe, expect, it } from "vitest";

// Vite inlines each matching file's source at test time (the same
// mechanism as agent/nodom.test.ts) — no fs access, no new deps.
const sources = import.meta.glob<string>("./**/*.{ts,tsx}", {
  query: "?raw",
  import: "default",
  eager: true,
});

/** Value imports the store module legitimately exports (mirror factories). */
const ALLOWED_STORE_VALUE_IMPORTS = new Set([
  "createMirror",
  "createTransportMirror",
]);

/** Writable-store primitives that would let a component hold project data. */
const STORE_PRIMITIVES = new Set(["createStore", "produce", "reconcile"]);

/** The complete Transport interface; `dispatch` is the only mutator. */
const ALLOWED_TRANSPORT_METHODS = new Set(["dispatch", "query", "onChange"]);

type Rule = "store-setter" | "store-primitive" | "transport-mutation";

interface Violation {
  file: string;
  line: number;
  rule: Rule;
  detail: string;
}

/**
 * Parity violations that are knowingly tolerated. Each entry must carry a
 * `// shortcut:` comment explaining why the component can't comply yet;
 * an entry goes stale (stops matching) as soon as the line moves.
 * `file` is the path relative to ui/src, e.g. "Playlist.tsx".
 */
const ALLOWED: Array<{ file: string; line: number; rule: Rule }> = [];

/** A specifier that resolves to ui/src/store.ts (there are no path aliases). */
const STORE_SPEC = /^\.{1,2}\/(?:.*\/)?store$/;

const IMPORT_RE =
  /\b(?:import|export)\s+(type\s+)?([^'";]*?)\s+from\s*['"]([^'"]+)['"]/g;
const DYNAMIC_IMPORT_RE = /\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g;
const STORE_PRIMITIVE_CALL_RE = /\b(createStore|produce|reconcile)\s*\(/g;
const TRANSPORT_MEMBER_RE = /\btransport\.([A-Za-z_$][\w$]*)/g;

/**
 * Blanks out comments (and, unless keepStrings, string/template
 * contents) with spaces while preserving newlines, so a match offset in
 * the masked text maps to the same line in the original. Contents of
 * `${}` inside templates are treated as opaque — the rules here never
 * target code that could legitimately live inside one.
 */
function maskSource(src: string, keepStrings: boolean): string {
  const out = src.split("");
  const n = out.length;
  const wipe = (i: number) => {
    if (i < n && out[i] !== "\n") out[i] = " ";
  };
  let i = 0;
  while (i < n) {
    const c = src[i];
    if (c === "/" && src[i + 1] === "/") {
      while (i < n && src[i] !== "\n") wipe(i++);
    } else if (c === "/" && src[i + 1] === "*") {
      wipe(i++);
      wipe(i++);
      while (i < n && !(src[i] === "*" && src[i + 1] === "/")) wipe(i++);
      wipe(i++);
      wipe(i++);
    } else if (c === "'" || c === '"' || c === "`") {
      const q = c;
      i++;
      while (i < n && src[i] !== q) {
        if (src[i] === "\\") {
          if (!keepStrings) {
            wipe(i);
            wipe(i + 1);
          }
          i += 2;
        } else {
          if (!keepStrings) wipe(i);
          i++;
        }
      }
      i++; // closing quote
    } else {
      i++;
    }
  }
  return out.join("");
}

function lineOf(src: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index; i++) if (src[i] === "\n") line++;
  return line;
}

/**
 * The exported names an `import`/`export … from` clause pulls in:
 * `{ A, type B, C as D }` → `["A", "C"]` (a `type` item is type-only;
 * `as` renames the binding, not the export). Returns null when the
 * exported names can't be enumerated — a default or `* as ns` import —
 * which for the store module is itself a violation.
 */
function namedImports(clause: string): string[] | null {
  const names: string[] = [];
  const inner = clause.match(/\{([\s\S]*)\}/);
  const outside = (inner ? clause.replace(inner[0], " ") : clause).trim();
  if (outside) return null; // `X`, `X, {...}` or `* as ns`
  if (!inner) return names;
  for (const item of inner[1].split(",")) {
    const t = item.trim();
    if (!t || /^type\s/.test(t)) continue;
    names.push(t.split(/\s+as\s+/)[0].trim());
  }
  return names;
}

/** All violations in one source file (file is for messages only). */
function checkSource(src: string, file: string): Violation[] {
  const violations: Violation[] = [];
  // Comments blanked, strings kept — for import analysis.
  const noComments = maskSource(src, true);
  // Comments and string contents blanked — for call/member analysis.
  const codeOnly = maskSource(src, false);
  const push = (index: number, rule: Rule, detail: string) =>
    violations.push({ file, line: lineOf(src, index), rule, detail });

  for (const m of noComments.matchAll(IMPORT_RE)) {
    const [, typeOnly, clause, spec] = m;
    const names = typeOnly ? [] : namedImports(clause.trim());
    if (STORE_SPEC.test(spec) && names === null) {
      push(
        m.index,
        "store-setter",
        `non-named import from "${spec}": only ` +
          `${[...ALLOWED_STORE_VALUE_IMPORTS].join("/")} may be imported ` +
          "from the store module",
      );
    }
    for (const name of names ?? []) {
      if (STORE_SPEC.test(spec) && !ALLOWED_STORE_VALUE_IMPORTS.has(name)) {
        push(
          m.index,
          "store-setter",
          `"${name}" imported from the store module: only ` +
            `${[...ALLOWED_STORE_VALUE_IMPORTS].join("/")} are value ` +
            "exports; the mirror's setter must never leave store.ts",
        );
      }
      if (STORE_PRIMITIVES.has(name)) {
        push(
          m.index,
          "store-primitive",
          `"${name}" imported: writable-store primitives can't hold ` +
            "project data — the mirror is read-only",
        );
      }
    }
  }

  for (const m of noComments.matchAll(DYNAMIC_IMPORT_RE)) {
    if (STORE_SPEC.test(m[1])) {
      push(
        m.index,
        "store-setter",
        `dynamic import of "${m[1]}": exposes the whole store module, ` +
          "including any setter",
      );
    }
  }

  for (const m of codeOnly.matchAll(STORE_PRIMITIVE_CALL_RE)) {
    push(
      m.index,
      "store-primitive",
      `${m[1]}() called: writable-store primitives can't hold project ` +
        "data — the mirror is read-only",
    );
  }

  for (const m of codeOnly.matchAll(TRANSPORT_MEMBER_RE)) {
    if (!ALLOWED_TRANSPORT_METHODS.has(m[1])) {
      push(
        m.index,
        "transport-mutation",
        `transport.${m[1]} is not part of the Transport interface ` +
          "(dispatch/query/onChange): state changes go through dispatch",
      );
    }
  }

  return violations;
}

// Keys look like "./agent/tools.ts". Scanned: every non-test ts/tsx
// except gen/ (generated), transport/ (the seam) and store.ts itself —
// the one file that owns the mirror's setter.
const files = Object.keys(sources)
  .map((k) => k.slice(2))
  .filter(
    (f) =>
      !f.includes(".test.") &&
      !f.startsWith("gen/") &&
      !f.startsWith("transport/") &&
      f !== "store.ts",
  )
  .sort();

describe("parity lint: the UI never mutates state itself", () => {
  it("scans a representative share of ui/src", () => {
    expect(files.length).toBeGreaterThan(10);
  });

  it("flags a synthetic offending source", () => {
    const bad = [
      'import { setContext } from "./store";',
      'import { produce } from "immer";',
      "export function f(transport: Transport) {",
      "  transport.commit();",
      "  createStore({ notes: [] });",
      "}",
    ].join("\n");
    const rules = checkSource(bad, "synthetic.tsx").map((v) => v.rule);
    expect(rules).toContain("store-setter");
    expect(rules).toContain("store-primitive");
    expect(rules).toContain("transport-mutation");
    // The allowed members must not trip the rule.
    const good = "props.transport.dispatch(cmd); transport.query(q);";
    expect(checkSource(good, "synthetic.tsx")).toEqual([]);
  });

  for (const file of files) {
    it(`${file} keeps parity`, () => {
      const violations = checkSource(sources[`./${file}`], file).filter(
        (v) =>
          !ALLOWED.some(
            (a) => a.file === file && a.line === v.line && a.rule === v.rule,
          ),
      );
      expect(
        violations.map((v) => `${v.file}:${v.line} [${v.rule}] ${v.detail}`),
        `${file} writes project state outside transport.dispatch`,
      ).toEqual([]);
    });
  }
});
