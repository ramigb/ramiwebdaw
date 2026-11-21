/**
 * Drift guard (critic M9 follow-up): every tool in `ui/src/gen/tools.json`
 * must get a real answer from `FakeTransport` — validation errors on `{}`
 * args are fine and expected, the "unknown command"/"unknown query"
 * catch-all is not. Tools the fake deliberately does not model live in
 * `FAKE_UNSUPPORTED` with a one-line reason each; the second test keeps
 * the list honest — it fails when an entry rots out of tools.json or
 * when the fake learns a tool that stays allowlisted.
 */
import { describe, expect, it } from "vitest";
import toolsJsonData from "../gen/tools.json" with { type: "json" };
import { FakeTransport } from "./fake";

interface GenTool {
  name: string;
  kind: "command" | "query";
}

const TOOLS = (toolsJsonData as { tools: GenTool[] }).tools;

const FAKE_UNSUPPORTED: Record<string, string> = {
  save_project:
    "writes project.loro into a real directory — the fake has no filesystem",
  open_project:
    "reads a saved project.loro from disk — the fake has no filesystem",
  delete_range:
    "range clip surgery (delete/trim/split across clip kinds, with take offsets) not yet ported",
  chord_notes: "chord-quality spelling not yet ported to the fake",
  analyze_audio:
    "measures real audio samples (levels/onsets/pitch) — engine-side only, the fake holds no sample data",
  render_and_analyze:
    "offline render through the real engine — engine-side only",
  view_spectrogram:
    "STFT + PNG of real audio or an offline render — engine-side only",
  download_model:
    "fetches model files over the network + kicks background indexing — host-side job the fake does not model",
  ml_status:
    "reports ONNX runtime, download and background indexing state — host-side only",
};

const UNKNOWN_COMMAND_CODE = "unknown_command";
const UNKNOWN_QUERY_PREFIX = "unknown query";

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

describe("fake.ts ↔ tools.json drift guard", () => {
  it("fake.ts never answers unknown command/query for any gen tool", async () => {
    const failures: string[] = [];
    for (const tool of TOOLS) {
      if (tool.name in FAKE_UNSUPPORTED) continue;
      const t = new FakeTransport();
      if (tool.kind === "command") {
        let r;
        try {
          r = await t.dispatch({ cmd: tool.name, args: {} });
        } catch (e) {
          failures.push(`${tool.name}: dispatch threw — ${msg(e)}`);
          continue;
        }
        if (!r.ok && r.error.code === UNKNOWN_COMMAND_CODE) {
          failures.push(`${tool.name}: ${r.error.message.slice(0, 80)}`);
        }
      } else {
        try {
          await t.query({ query: tool.name, args: {} });
        } catch (e) {
          // A validation rejection names the bad arg; only the
          // catch-all "unknown query" answer signals drift.
          if (msg(e).startsWith(UNKNOWN_QUERY_PREFIX)) {
            failures.push(`${tool.name}: ${msg(e).slice(0, 80)}`);
          }
        }
      }
    }
    expect(failures).toEqual([]);
  });

  it("FAKE_UNSUPPORTED names still exist in tools.json and stay unhandled", async () => {
    const names = new Set(TOOLS.map((t) => t.name));
    const stale = Object.keys(FAKE_UNSUPPORTED).filter((n) => !names.has(n));
    expect(
      stale,
      `allowlist names no longer in tools.json — remove them: ${stale.join(", ")}`,
    ).toEqual([]);

    const nowHandled: string[] = [];
    for (const name of Object.keys(FAKE_UNSUPPORTED)) {
      const tool = TOOLS.find((t) => t.name === name);
      if (tool === undefined) continue;
      const t = new FakeTransport();
      if (tool.kind === "command") {
        const r = await t.dispatch({ cmd: name, args: {} });
        if (r.ok || r.error.code !== UNKNOWN_COMMAND_CODE) {
          nowHandled.push(name);
        }
      } else {
        try {
          await t.query({ query: name, args: {} });
          nowHandled.push(name);
        } catch (e) {
          if (!msg(e).startsWith(UNKNOWN_QUERY_PREFIX)) {
            nowHandled.push(name);
          }
        }
      }
    }
    expect(
      nowHandled,
      `allowlisted tools the fake now handles — remove the entry: ${nowHandled.join(", ")}`,
    ).toEqual([]);
  });
});
