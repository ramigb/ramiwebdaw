import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { HIDDEN_TOOLS } from "./tools";
import { FakeTransport } from "../transport/fake";
import { cliFailure, cliParser, cliPrompt, runCliTurn, type CliRunner } from "./cli";
import type { AgentEvent } from "./loop";

const j = (v: unknown) => JSON.stringify(v);

describe("cliParser (claude stream-json)", () => {
  it("turns text, MCP tool calls and results into agent events", () => {
    const p = cliParser("claude");
    const ev = [
      j({ type: "system", subtype: "init" }),
      j({ type: "assistant", message: { content: [{ type: "text", text: "On it." }] } }),
      j({ type: "assistant", message: { content: [{ type: "tool_use", id: "t1", name: "mcp__rdaw__set_tempo", input: { bpm: 85 } }] } }),
      j({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: "t1", content: [{ type: "text", text: "{}" }] }] } }),
      j({ type: "assistant", message: { content: [{ type: "tool_use", id: "t2", name: "mcp__rdaw__add_track", input: {} }] } }),
      j({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: "t2", is_error: true, content: "kind must be drums or synth" }] } }),
      j({ type: "assistant", message: { content: [{ type: "text", text: "Done." }] } }),
      "not json",
    ].flatMap(p.feed);
    expect(ev).toEqual([
      { type: "text", delta: "On it." },
      { type: "tool", id: "t1", name: "set_tempo", args: { bpm: 85 }, chip: "Set tempo to 85 BPM" },
      { type: "tool_result", id: "t1", ok: true, chip: "Set tempo to 85 BPM" },
      { type: "tool", id: "t2", name: "add_track", args: {}, chip: "Added a track" },
      { type: "tool_result", id: "t2", ok: false, chip: "✗ add_track: kind must be drums or synth" },
      { type: "text", delta: "\n\nDone." },
    ]);
    expect(p.state.failure).toBeNull();
    p.feed(j({ type: "result", is_error: true, result: "Not logged in" }));
    expect(p.state.failure).toBe("Not logged in");
  });
});

describe("cliParser (codex --json)", () => {
  it("reads mcp_tool_call items and agent messages", () => {
    const p = cliParser("codex");
    const ev = [
      j({ type: "item.started", item: { id: "i1", type: "mcp_tool_call", server: "rdaw", tool: "set_tempo", arguments: { bpm: 90 } } }),
      j({ type: "item.completed", item: { id: "i1", type: "mcp_tool_call", server: "rdaw", tool: "set_tempo", arguments: { bpm: 90 }, status: "completed" } }),
      j({ type: "item.completed", item: { id: "i2", type: "agent_message", text: "Tempo is 90." } }),
    ].flatMap(p.feed);
    expect(ev.map((e) => e.type)).toEqual(["tool", "tool_result", "text"]);
    expect(ev[1]).toMatchObject({ ok: true, chip: "Set tempo to 90 BPM" });
    p.feed(j({ type: "turn.failed", error: { message: "usage limit reached" } }));
    expect(p.state.failure).toBe("usage limit reached");
  });
});

describe("cliPrompt / cliFailure", () => {
  it("carries the chat history into a fresh CLI run", () => {
    expect(cliPrompt([], "hi")).toBe("hi");
    const p = cliPrompt([{ role: "user", content: "make a beat" }, { role: "assistant", content: "Made one." }], "faster");
    expect(p).toContain("User: make a beat");
    expect(p).toContain("You (assistant): Made one.");
    expect(p.endsWith("New message from the user:\nfaster")).toBe(true);
  });
  it("says how to fix sign-in and limits in plain words", () => {
    expect(cliFailure("Claude Code", "Not logged in · Please run /login", "")).toMatch(/not signed in/);
    expect(cliFailure("Codex CLI", null, "429 Too Many Requests")).toMatch(/usage limit/);
    expect(cliFailure("Codex CLI", null, "boom")).toBe("Codex CLI stopped with an error: boom");
  });
});

/** A runner whose CLI prints `lines` and exits with `code`. */
const fakeRunner = (lines: string[], code: number | null = 0): CliRunner & { started: unknown[] } => {
  const started: unknown[] = [];
  return {
    started,
    list: async () => [{ id: "claude", label: "Claude Code", installed: true }],
    start: async (o, onLine) => {
      started.push(o);
      lines.forEach(onLine);
      return { code, stderr: "" };
    },
    stop: vi.fn(async () => {}),
  };
};

describe("runCliTurn", () => {
  it("wraps the run in one agent transaction and streams events", async () => {
    const transport = new FakeTransport();
    const dispatch = vi.spyOn(transport, "dispatch");
    const runner = fakeRunner([j({ type: "assistant", message: { content: [{ type: "text", text: "Hi" }] } })]);
    const events: AgentEvent[] = [];
    await runCliTurn({
      transport, runner, agent: "claude", label: "Claude Code", system: "SYS",
      history: [], prompt: "make a beat", signal: new AbortController().signal, onEvent: (e) => events.push(e),
    });
    const cmds = dispatch.mock.calls.map((c) => (c[0] as { cmd: string }).cmd);
    expect(cmds).toEqual(["begin_tx", "end_tx"]);
    expect(dispatch.mock.calls[0][1]).toEqual({ origin: "agent" });
    expect(events).toEqual([{ type: "text", delta: "Hi" }, { type: "done", stopped: false }]);
    expect(runner.started[0]).toMatchObject({
      agent: "claude",
      prompt: expect.stringMatching(/^<context>[\s\S]*make a beat$/),
    });
    expect((runner.started[0] as { system: string }).system).toMatch(/^SYS[\s\S]*Never call begin_tx/);
  });

  it.each(["claude", "codex"])("sends fresh context and taste to %s, ahead of chat history", async (agent) => {
    const transport = new FakeTransport();
    const context = { project: { name: "Hejaz sketch", tempo_bpm: 96 }, selection: { track: "tr1" } };
    const taste = { active: { name: "My taste", notes: ["Swing the hats"], stats: { swing: 0.6 } } };
    const query = vi.spyOn(transport, "query").mockImplementation(async (q) =>
      (q as { query: string }).query === "get_context" ? context : taste,
    );
    const runner = fakeRunner([]);
    await runCliTurn({
      transport, runner, agent, label: agent, system: "SYS", effort: "high",
      history: [{ role: "user", content: "make a beat" }],
      prompt: "make this track louder", signal: new AbortController().signal, onEvent: () => {},
    });
    expect(query.mock.calls.map(([q]) => (q as { query: string }).query)).toEqual(["get_context", "get_taste"]);
    expect(runner.started[0]).toMatchObject({
      agent,
      effort: "high",
      prompt: `<context>\n${j(context)}\n</context>\n\n<taste>\n${j({ name: "My taste", notes: ["Swing the hats"] })}\n</taste>\n\nConversation so far:\nUser: make a beat\n\nNew message from the user:\nmake this track louder`,
      system: expect.stringMatching(/^SYS[\s\S]*Never call begin_tx/),
    });
  });

  it("still runs if context and taste queries fail", async () => {
    const transport = new FakeTransport();
    vi.spyOn(transport, "query").mockRejectedValue(new Error("unavailable"));
    const runner = fakeRunner([]);
    await runCliTurn({
      transport, runner, agent: "codex", label: "Codex CLI", system: "SYS",
      history: [], prompt: "make a beat", signal: new AbortController().signal, onEvent: () => {},
    });
    expect(runner.started[0]).toMatchObject({ prompt: "make a beat" });
  });

  it("does not launch the CLI if stopped while collecting context", async () => {
    const transport = new FakeTransport();
    const dispatch = vi.spyOn(transport, "dispatch");
    const ac = new AbortController();
    vi.spyOn(transport, "query").mockImplementation(async () => {
      ac.abort();
      return null;
    });
    const runner = fakeRunner([]);
    const events: AgentEvent[] = [];
    await runCliTurn({
      transport, runner, agent: "codex", label: "Codex CLI", system: "SYS",
      history: [], prompt: "make a beat", signal: ac.signal, onEvent: (e) => events.push(e),
    });
    expect(runner.started).toEqual([]);
    expect(dispatch).not.toHaveBeenCalled();
    expect(events).toEqual([{ type: "done", stopped: true }]);
  });

  it("reports a failed exit and a start that cannot happen", async () => {
    const transport = new FakeTransport();
    const events: AgentEvent[] = [];
    const base = {
      transport, agent: "claude", label: "Claude Code", system: "", history: [], prompt: "x",
      signal: new AbortController().signal, onEvent: (e: AgentEvent) => events.push(e),
    };
    await runCliTurn({ ...base, runner: fakeRunner([], 1) });
    expect(events[0]).toEqual({ type: "error", message: "Claude Code stopped with an error." });
    events.length = 0;
    const broken = fakeRunner([]);
    broken.start = async () => {
      throw new Error("Claude Code is not installed on this computer.");
    };
    await runCliTurn({ ...base, runner: broken });
    expect(events[0]).toEqual({ type: "error", message: "Claude Code is not installed on this computer." });
    // The transaction was closed both times.
    expect((await transport.query({ query: "get_context", args: {} }) as { open_tx_label: unknown }).open_tx_label ?? null).toBeNull();
  });

  it("Stop kills the CLI run", async () => {
    const ac = new AbortController();
    const runner = fakeRunner([]);
    runner.start = async (o) => {
      ac.abort();
      return { code: null, stderr: "" };
    };
    const events: AgentEvent[] = [];
    await runCliTurn({
      transport: new FakeTransport(), runner, agent: "claude", label: "Claude Code", system: "",
      history: [], prompt: "x", signal: ac.signal, onEvent: (e) => events.push(e),
    });
    expect(runner.stop).toHaveBeenCalled();
    expect(events).toEqual([{ type: "done", stopped: true }]);
  });
});

describe("CLI agents hide what the in-app agent hides", () => {
  it("HIDDEN_TOOLS in cli_agent.rs equals tools.ts HIDDEN_TOOLS", () => {
    // vitest runs from ui/ (see tauriAllowlist.test.ts).
    const rs = readFileSync("../crates/headless/src/cli_agent.rs", "utf8");
    const m = rs.match(/pub const HIDDEN_TOOLS: \[&str; \d+\] = \[([^\]]*)\]/);
    expect(m, "HIDDEN_TOOLS not found in cli_agent.rs").not.toBeNull();
    const ids = [...(m?.[1] ?? "").matchAll(/"([^"]+)"/g)].map((x) => x[1]);
    expect(ids.sort()).toEqual([...HIDDEN_TOOLS].sort());
  });
});
