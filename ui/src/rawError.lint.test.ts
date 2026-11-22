/**
 * Raw-error lint — goal C-306: "never a tool/JSON error on screen".
 * Core/tool error text is written for agents (ids, `invalid_args`
 * detail, "Valid …:" fix lists, JSON examples); a person-visible
 * error must be built by `uiError(action, err)` — its `text` is the
 * plain sentence, its `detail` the raw message for a `title`
 * tooltip only.
 *
 * This test reads every non-test `*.tsx` under ui/src plus
 * trackActions.ts and audioDrop.ts — agent/ is excluded on purpose
 * (tool results go back to the LLM raw, which is correct) and so is
 * transport/ (the seam that produces the errors) — and fails with
 * file:line when a line:
 *
 *  (a) reads `x.error.message` — the raw dispatch message — anywhere
 *      except inside a `uiError(...)` or `new DispatchError(...)`
 *      call on the same line;
 *  (b) reads any `.message` on a line that also hands text to a
 *      signal setter (`setX(...)`), an `onError(` prop, a
 *      `new Error(...)`, or a `message:` object property — the four
 *      ways raw text used to reach the screen — unless `uiError` /
 *      `DispatchError` appears on the same line;
 *  (c) calls `new Error(` with a non-literal first argument — a raw
 *      message re-thrown loses the wire `code`; use `DispatchError`.
 *
 * Comments and string contents are blanked before matching (the same
 * maskSource parity.lint.test.ts uses), so reasons written in
 * literals never trip it.
 */
import { describe, expect, it } from "vitest";

// Vite inlines each matching file's source at test time — no fs
// access, no new deps.
const sources = import.meta.glob<string>("./**/*.{ts,tsx}", {
  query: "?raw",
  import: "default",
  eager: true,
});

type Rule = "error-message" | "setter-message" | "rethrown-error";

interface Violation {
  file: string;
  line: number;
  rule: Rule;
  detail: string;
}

/**
 * Raw-error sites that are knowingly fine. Each entry must say why;
 * an entry goes stale (stops matching) as soon as the line moves.
 * `file` is the path relative to ui/src, e.g. "Playlist.tsx".
 */
const ALLOWED: Array<{ file: string; line: number; rule: Rule; why: string }> = [
  {
    file: "HistoryScrubber.tsx",
    line: 113,
    rule: "setter-message",
    // `v.message` is the preview_moment reply's human-written moment
    // label ("Restore: add track"), not an error — it renders as the
    // "Previewing <name>" banner text.
    why: "preview_moment's `message` is a moment label, not an error",
  },
];

const RAW_MESSAGE_RE = /\b[A-Za-z_$][\w$]*\.error\.message\b/;
const ANY_MESSAGE_RE = /\b[A-Za-z_$][\w$]*\.message\b/;
const SINK_RE =
  /\bset[A-Z][\w$]*\s*\(|\bonError\s*\(|\bnew\s+Error\s*\(|\bmessage\s*:/;
const RETHROWN_RE = /\bnew\s+Error\s*\(\s*[^'"`\s]/;
const SAFE_RE = /\buiError\s*\(|\bDispatchError\b/;

/**
 * Blanks out comments (and, unless keepStrings, string/template
 * contents) with spaces while preserving newlines — copied from
 * parity.lint.test.ts so both lints scan identically.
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

/** All violations in one source file (file is for messages only). */
function checkSource(src: string, file: string): Violation[] {
  const violations: Violation[] = [];
  const codeOnly = maskSource(src, false);
  const push = (line: number, rule: Rule, detail: string) =>
    violations.push({ file, line, rule, detail });
  codeOnly.split("\n").forEach((line, index) => {
    if (SAFE_RE.test(line)) return;
    if (RAW_MESSAGE_RE.test(line)) {
      push(
        index + 1,
        "error-message",
        "raw `*.error.message` reaches the screen — route it through " +
          "uiError(action, r.error) or throw new DispatchError(code, message)",
      );
      return;
    }
    if (ANY_MESSAGE_RE.test(line) && SINK_RE.test(line)) {
      push(
        index + 1,
        "setter-message",
        "a raw `.message` lands in a setter/onError/new Error — build " +
          "the visible text with uiError(action, err) instead",
      );
    }
    if (RETHROWN_RE.test(line)) {
      push(
        index + 1,
        "rethrown-error",
        "new Error(<non-literal>) rethrows a raw message and loses the " +
          "wire code — throw new DispatchError(r.error.code, r.error.message)",
      );
    }
  });
  return violations;
}

// Keys look like "./Playlist.tsx". Scanned: every non-test tsx plus
// the two multi-command helpers whose errors surface on screen;
// agent/ (LLM-facing raw results are correct) and transport/ (the
// seam) are out of scope, gen/ is generated.
const files = Object.keys(sources)
  .map((k) => k.slice(2))
  .filter(
    (f) =>
      !f.includes(".test.") &&
      !f.startsWith("gen/") &&
      !f.startsWith("transport/") &&
      !f.startsWith("agent/") &&
      (f.endsWith(".tsx") || f === "trackActions.ts" || f === "audioDrop.ts"),
  )
  .sort();

describe("raw-error lint: no tool/JSON error text on screen", () => {
  it("scans a representative share of ui/src", () => {
    expect(files.length).toBeGreaterThan(10);
  });

  it("flags a synthetic offending source", () => {
    const bad = [
      "function f(r, e, msg, setError, setRow) {",
      "  setError(r.error.message);",
      "  throw new Error(msg);",
      "  setRow({ kind: 'x', message: e.message });",
      "}",
    ].join("\n");
    const rules = checkSource(bad, "synthetic.tsx").map((v) => v.rule);
    expect(rules).toContain("error-message");
    expect(rules).toContain("rethrown-error");
    expect(rules).toContain("setter-message");
    // The two safe forms must not trip the lint.
    const good = [
      "setError(uiError('add the clip', r.error));",
      "throw new DispatchError(r.error.code, r.error.message);",
      'throw new Error("create_pattern returned no pattern_id");',
    ].join("\n");
    expect(checkSource(good, "synthetic.tsx")).toEqual([]);
  });

  for (const file of files) {
    it(`${file} shows no raw error text`, () => {
      const violations = checkSource(sources[`./${file}`], file).filter(
        (v) =>
          !ALLOWED.some(
            (a) => a.file === file && a.line === v.line && a.rule === v.rule,
          ),
      );
      expect(
        violations.map((v) => `${v.file}:${v.line} [${v.rule}] ${v.detail}`),
        `${file} shows raw core/tool error text to a person`,
      ).toEqual([]);
    });
  }
});
