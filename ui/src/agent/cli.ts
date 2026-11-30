/**
 * CLI agents: the user's own installed `claude` (Claude Code) or `codex`
 * run on this computer with their own subscription, and edit the project
 * through this app's MCP server (crates/headless/src/cli_agent.rs).
 *
 * The Rust host streams raw stdout lines; this file turns them into the
 * same AgentEvents the AI-SDK loop emits, so the panel shows one chat.
 * Desktop app only: `pickCliRunner()` (ui/src/cliRunner.ts) is null in
 * the browser.
 */
import { chipText } from "./chips";
import { withPromptContext } from "./promptContext";
import type { AgentEvent } from "./loop";
import type { Command, Transport } from "../transport/transport";

export interface CliAgentInfo {
  id: string;
  label: string;
  installed: boolean;
  /** The CLI's own model list (Codex reads its models cache). */
  models?: string[];
  defaultModel?: string;
}

export interface CliRunner {
  list(): Promise<CliAgentInfo[]>;
  /** Resolves when the CLI exits (code null = stopped or timed out). */
  start(
    o: { run: number; agent: string; prompt: string; system: string; model?: string; effort?: string },
    onLine: (line: string) => void,
  ): Promise<{ code: number | null; stderr: string }>;
  stop(run: number): Promise<void>;
}

/** Provider-picker ids are `cli:<agent>`. */
export const CLI_PREFIX = "cli:";

/** Picker defaults per agent: Claude takes aliases; Codex uses its own default. */
export const CLI_MODELS: Record<string, { models: string[]; defaultModel?: string }> = {
  claude: { models: ["sonnet", "opus", "haiku"], defaultModel: "sonnet" },
  codex: { models: [] },
};

/** Effort levels both CLIs accept (cli_agent.rs EFFORTS); "" = the CLI's default. */
export const CLI_EFFORTS = ["low", "medium", "high", "xhigh", "max"];

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (typeof v === "object" && v !== null ? (v as Obj) : {});
const MCP_PREFIX = /^mcp__rdaw__/;

/** Text of a tool_result's content (string or [{type:"text",text}]). */
const contentText = (c: unknown): string =>
  typeof c === "string"
    ? c
    : Array.isArray(c)
      ? c.map((b) => (typeof obj(b).text === "string" ? (obj(b).text as string) : "")).join("\n")
      : "";

/**
 * A stateful line parser for one run. Returns the events each line adds,
 * plus `failure`: the CLI's own error text, if it reported one.
 */
export function cliParser(agent: string) {
  const calls = new Map<string, { name: string; args: unknown }>();
  let wrote = false;
  const text = (t: string): AgentEvent[] => {
    if (t.trim() === "") return [];
    const delta = (wrote ? "\n\n" : "") + t.trim();
    wrote = true;
    return [{ type: "text", delta }];
  };
  const call = (id: string, rawName: string, args: unknown): AgentEvent[] => {
    const name = rawName.replace(MCP_PREFIX, "");
    calls.set(id, { name, args });
    return [{ type: "tool", id, name, args, chip: chipText(name, args) }];
  };
  const result = (id: string, ok: boolean, message: string): AgentEvent[] => {
    const c = calls.get(id);
    if (c === undefined) return [];
    const res = ok ? undefined : { error: { code: "error", message } };
    return [{ type: "tool_result", id, ok, chip: chipText(c.name, c.args, res) }];
  };
  const state = { failure: null as string | null };

  const feed = (line: string): AgentEvent[] => {
    let m: Obj;
    try {
      m = obj(JSON.parse(line));
    } catch {
      return []; // Not JSON: a banner or warning line.
    }
    const out: AgentEvent[] = [];
    if (agent === "claude") {
      const content = obj(m.message).content;
      if (m.type === "assistant" && Array.isArray(content)) {
        for (const b of content.map(obj)) {
          if (b.type === "text" && typeof b.text === "string") out.push(...text(b.text));
          if (b.type === "tool_use" && typeof b.id === "string" && typeof b.name === "string") {
            out.push(...call(b.id, b.name, b.input));
          }
        }
      } else if (m.type === "user" && Array.isArray(content)) {
        for (const b of content.map(obj)) {
          if (b.type === "tool_result" && typeof b.tool_use_id === "string") {
            out.push(...result(b.tool_use_id, b.is_error !== true, contentText(b.content)));
          }
        }
      } else if (m.type === "result" && m.is_error === true) {
        state.failure = typeof m.result === "string" ? m.result : String(m.subtype ?? "error");
      }
    } else if (agent === "codex") {
      const it = obj(m.item);
      if (it.type === "mcp_tool_call" && typeof it.id === "string") {
        if (m.type === "item.started") {
          out.push(...call(it.id, String(it.tool ?? "tool"), it.arguments ?? it.args));
        } else if (m.type === "item.completed") {
          if (!calls.has(it.id)) out.push(...call(it.id, String(it.tool ?? "tool"), it.arguments ?? it.args));
          const failed = it.status === "failed" || it.error != null;
          out.push(...result(it.id, !failed, contentText(obj(it.error).message ?? it.error ?? "")));
        }
      } else if (m.type === "item.completed" && it.type === "agent_message" && typeof it.text === "string") {
        out.push(...text(it.text));
      } else if (m.type === "turn.failed" || m.type === "error") {
        state.failure = String(obj(m.error).message ?? m.message ?? "error");
      }
    }
    return out;
  };
  return { feed, state };
}

/** History + the new message as one prompt (each CLI run starts fresh). */
export function cliPrompt(history: { role: string; content: string }[], prompt: string): string {
  if (history.length === 0) return prompt;
  const lines = history
    .slice(-20)
    .map((h) => `${h.role === "user" ? "User" : "You (assistant)"}: ${h.content}`);
  return `Conversation so far:\n${lines.join("\n\n")}\n\nNew message from the user:\n${prompt}`;
}

/** A failed run as one plain sentence with the fix. */
export function cliFailure(label: string, failure: string | null, stderr: string): string {
  const raw = `${failure ?? ""} ${stderr}`;
  if (/log ?in|logged in|auth|api key|unauthori[sz]ed|401/i.test(raw)) {
    return `${label} is not signed in. Open a terminal, run it once and sign in, then try again.`;
  }
  if (/rate.?limit|usage limit|quota|429/i.test(raw)) {
    return `${label} hit its usage limit. Wait for it to reset, or pick another provider.`;
  }
  const detail = (failure ?? stderr).trim().split("\n").slice(-2).join(" ").slice(0, 200);
  return `${label} stopped with an error${detail ? `: ${detail}` : "."}`;
}

/**
 * One chat turn through a CLI agent. Events stream to `onEvent`; the
 * abort signal kills the CLI. Throws only if the run cannot start.
 */
/** Added to the DAW system prompt: the app, not the CLI, owns the undo group. */
export const CLI_SYSTEM_NOTE =
  "\n\nYou are running as a command-line agent connected to RamiWebDAW over MCP (the rdaw server). Use only its tools. Never call begin_tx or end_tx: the app already groups your whole reply into one undo step.";

export async function runCliTurn(o: {
  transport: Transport;
  runner: CliRunner;
  agent: string;
  label: string;
  model?: string;
  effort?: string;
  system: string;
  history: { role: string; content: string }[];
  prompt: string;
  signal: AbortSignal;
  onEvent: (e: AgentEvent) => void;
}): Promise<void> {
  const run = Date.now() * 1000 + Math.floor(Math.random() * 1000);
  const parser = cliParser(o.agent);
  const prompt = await withPromptContext(o.transport, cliPrompt(o.history, o.prompt));
  if (o.signal.aborted) {
    o.onEvent({ type: "done", stopped: true });
    return;
  }
  const stop = () => void o.runner.stop(run).catch(() => {});
  // MCP edits share the in-app agent's origin, so this tx makes the whole reply one undo step.
  const tx = (cmd: string, args: Record<string, unknown>) =>
    o.transport.dispatch({ cmd, args } as Command, { origin: "agent" });
  const label = `${o.label}: ${[...o.prompt].slice(0, 40).join("")}`;
  let begin = await tx("begin_tx", { label });
  if (!begin.ok && begin.error.code === "tx_open" && (await tx("end_tx", {})).ok) {
    begin = await tx("begin_tx", { label });
  }
  if (!begin.ok) {
    o.onEvent({ type: "error", message: `Could not start: ${begin.error.message}` });
    o.onEvent({ type: "done", stopped: false });
    return;
  }
  o.signal.addEventListener("abort", stop, { once: true });
  try {
    if (o.signal.aborted) {
      o.onEvent({ type: "done", stopped: true });
      return;
    }
    let exit: { code: number | null; stderr: string };
    try {
      exit = await o.runner.start(
        { run, agent: o.agent, prompt, system: o.system + CLI_SYSTEM_NOTE, model: o.model, effort: o.effort },
        (line) => parser.feed(line).forEach(o.onEvent),
      );
    } catch (e) {
      // Not installed, MCP failed to start: the host's message says how to fix it.
      o.onEvent({ type: "error", message: e instanceof Error ? e.message : String(e) });
      o.onEvent({ type: "done", stopped: false });
      return;
    }
    const { code, stderr } = exit;
    const stopped = o.signal.aborted;
    if (!stopped && (code !== 0 || parser.state.failure !== null)) {
      o.onEvent({ type: "error", message: cliFailure(o.label, parser.state.failure, stderr) });
    }
    o.onEvent({ type: "done", stopped });
  } finally {
    o.signal.removeEventListener("abort", stop);
    await tx("end_tx", {}).catch(() => {});
  }
}
