/**
 * The agent turn loop.
 *
 * `runTurn` runs ONE turn: injects the project context into the user
 * message, opens a `begin_tx … end_tx` transaction so the whole turn is a
 * single undo step, streams the model with the tools built from
 * `tools.json`, and — whatever happens, including Stop (abort) — closes
 * the transaction exactly once, after every in-flight tool dispatch has
 * settled. No DOM: this file runs under Node as well.
 */
import {
  streamText,
  type LanguageModel,
  type ModelMessage,
  type StepResult,
  type ToolSet,
} from "ai";
import toolsJsonData from "../gen/tools.json" with { type: "json" };
import type {
  Command,
  DispatchResult,
  Transport,
} from "../transport/transport";
import { buildTools, type ToolsJson } from "./tools";

export const DEFAULT_MAX_TOOL_CALLS = 50;

export type AgentEvent =
  | { type: "text"; delta: string }
  | { type: "tool"; id: string; name: string; args: unknown; chip: string }
  | { type: "tool_result"; id: string; ok: boolean; chip: string }
  | { type: "error"; message: string; statusCode?: number }
  | { type: "done"; stopped: boolean };

export interface RunTurnOptions {
  transport: Transport;
  model: LanguageModel;
  /** System prompt text — the UI imports `./system.md?raw`, evals read the file. */
  system: string;
  /** Conversation so far; the new user message is appended. */
  history?: ModelMessage[];
  prompt: string;
  /** AbortSignal wired to the Stop button. Aborting is not an error. */
  signal?: AbortSignal;
  onEvent?: (event: AgentEvent) => void;
  /** Max tool calls per turn; call maxToolCalls+1 gets an error result. */
  maxToolCalls?: number;
  /** Tool definitions; defaults to the generated `gen/tools.json`. */
  toolsJson?: ToolsJson;
  /**
   * Whether the model can see image content — drives `view_spectrogram`
   * (PNG image part vs. a note to use `analyze_audio`).
   */
  vision?: boolean;
}

const errorMessage = (e: unknown): string =>
  e instanceof Error ? e.message : String(e);

/**
 * The HTTP status a failed model call carried, when it carried one —
 * `statusCode` on `APICallError`, on `StreamProviderError` (an
 * in-stream provider error normalized by the SDK), or on a
 * `RetryError`'s last attempt. Duck-typed rather than class-checked:
 * providers report refused keys/credits through several error shapes
 * and a paid eval batch must stop on every one of them. undefined for
 * non-HTTP failures.
 */
const errorStatusCode = (e: unknown): number | undefined => {
  const read = (v: unknown): number | undefined => {
    if (v === null || typeof v !== "object") return undefined;
    const c = (v as { statusCode?: unknown }).statusCode;
    return typeof c === "number" ? c : undefined;
  };
  if (e === null || typeof e !== "object") return undefined;
  return read(e) ?? read((e as { lastError?: unknown }).lastError);
};

const dispatchAgent = (
  transport: Transport,
  cmd: string,
  args: Record<string, unknown>,
): Promise<DispatchResult> =>
  transport.dispatch({ cmd, args } as Command, { origin: "agent" });

/** Total tool calls the model has made across finished steps. */
const toolCallsSoFar = (steps: ReadonlyArray<StepResult<ToolSet>>): number =>
  steps.reduce((n, s) => n + s.toolCalls.length, 0);

const SPECTROGRAM_IMAGE_PLACEHOLDER =
  "[spectrogram image omitted from history]";

/** The part variants that can carry the spectrogram's PNG bytes. */
const isImagePart = (part: { type: string }): boolean =>
  part.type === "file" || part.type.startsWith("image-");

/**
 * History hygiene: a `view_spectrogram` image is only useful while the
 * turn that produced it is running. On the next turn the image part in
 * any past `view_spectrogram` tool result becomes a short text
 * placeholder — the model still sees that a spectrogram was rendered,
 * but megabytes of base64 are not re-sent every turn. The current turn's
 * images are untouched: they are generated after this runs, and the
 * sanitized messages are also what the returned history keeps.
 */
const stripSpectrogramImages = (history: ModelMessage[]): ModelMessage[] =>
  history.map((m) => {
    if (m.role !== "tool") return m;
    const content = m.content.map((part) => {
      if (
        part.type !== "tool-result" ||
        part.toolName !== "view_spectrogram" ||
        part.output.type !== "content" ||
        !part.output.value.some(isImagePart)
      ) {
        return part;
      }
      return {
        ...part,
        output: {
          type: "content" as const,
          value: part.output.value.map((p) =>
            isImagePart(p)
              ? { type: "text" as const, text: SPECTROGRAM_IMAGE_PLACEHOLDER }
              : p,
          ),
        },
      };
    });
    return { ...m, content };
  });

export async function runTurn(
  options: RunTurnOptions,
): Promise<ModelMessage[]> {
  const {
    transport,
    model,
    system,
    history = [],
    prompt,
    signal,
    onEvent,
    maxToolCalls = DEFAULT_MAX_TOOL_CALLS,
    toolsJson = toolsJsonData as ToolsJson,
    vision = false,
  } = options;

  // 1. Context injection: the project snapshot rides at the top of the
  //    user message so "make THIS louder" can resolve the selection.
  let context: unknown = null;
  try {
    context = await transport.query({
      query: "get_context",
      args: {},
    } as Parameters<Transport["query"]>[0]);
  } catch {
    // No context available yet (e.g. no project): the turn still runs.
  }
  // The active taste profile rides along too — name + notes only (the
  // stats stay reachable through the get_taste tool, so the block stays
  // small). Best effort: a failed get_taste or a note-less profile
  // adds nothing and the turn still runs.
  let tasteBlock = "";
  try {
    const reply = (await transport.query({
      query: "get_taste",
      args: {},
    } as Parameters<Transport["query"]>[0])) as {
      active?: { name?: unknown; notes?: unknown };
    };
    const active = reply?.active;
    const notes = Array.isArray(active?.notes)
      ? active.notes.filter((n): n is string => typeof n === "string")
      : [];
    if (notes.length > 0) {
      const name = typeof active?.name === "string" ? active.name : "";
      tasteBlock = `<taste>\n${JSON.stringify({ name, notes })}\n</taste>\n\n`;
    }
  } catch {
    // No taste store reachable: the turn still runs without <taste>.
  }
  const userText =
    (context === null
      ? ""
      : `<context>\n${JSON.stringify(context)}\n</context>\n\n`) +
    tasteBlock +
    prompt;
  const messages: ModelMessage[] = [
    ...stripSpectrogramImages(history),
    { role: "user", content: userText },
  ];

  // 2. One transaction per turn, labeled and sent as the agent. A stale
  //    open transaction (tx_open) is closed once and begin_tx retried —
  //    but only when that end_tx succeeds: a failed close means another
  //    session owns the tx, so the turn stops with that error.
  const label = `Agent: ${[...prompt].slice(0, 40).join("")}`;
  let begin: DispatchResult;
  try {
    begin = await dispatchAgent(transport, "begin_tx", { label });
    if (!begin.ok && begin.error.code === "tx_open") {
      const end = await dispatchAgent(transport, "end_tx", {});
      if (!end.ok) {
        onEvent?.({
          type: "error",
          message: `Another session's transaction is open (${end.error.message}). Wait for it to finish, then try again.`,
        });
        onEvent?.({ type: "done", stopped: signal?.aborted === true });
        return messages;
      }
      begin = await dispatchAgent(transport, "begin_tx", { label });
    }
  } catch (e) {
    onEvent?.({
      type: "error",
      message: errorMessage(e),
      statusCode: errorStatusCode(e),
    });
    onEvent?.({ type: "done", stopped: signal?.aborted === true });
    return messages;
  }
  if (!begin.ok) {
    onEvent?.({ type: "error", message: begin.error.message });
    onEvent?.({ type: "done", stopped: signal?.aborted === true });
    return messages;
  }

  // 3. The streamed turn. The wrapper counts executions and refuses calls
  //    past the cap; stopWhen ends the loop between steps.
  const pending = new Set<Promise<unknown>>();
  let toolCalls = 0;
  const tools = buildTools(toolsJson, transport, {
    vision,
    refuse: () =>
      ++toolCalls > maxToolCalls
        ? `This turn is limited to ${maxToolCalls} tool calls and the limit was reached. Stop calling tools and summarize what was done.`
        : null,
    track: (execution) => {
      pending.add(execution);
      void execution.finally(() => pending.delete(execution));
    },
    onCall: (c) => onEvent?.({ type: "tool", ...c }),
    onResult: (r) => onEvent?.({ type: "tool_result", ...r }),
  });

  let stopped = signal?.aborted === true;
  const result = streamText({
    model,
    system,
    messages,
    tools,
    abortSignal: signal,
    stopWhen: ({ steps }) => toolCallsSoFar(steps) >= maxToolCalls,
  });
  try {
    for await (const part of result.fullStream) {
      if (part.type === "text-delta") {
        onEvent?.({ type: "text", delta: part.text });
      } else if (part.type === "abort") {
        stopped = true;
      } else if (part.type === "error") {
        onEvent?.({
          type: "error",
          message: errorMessage(part.error),
          statusCode: errorStatusCode(part.error),
        });
      }
    }
  } catch (e) {
    if (signal?.aborted === true) {
      stopped = true; // Stop is not an error.
    } else {
      onEvent?.({
        type: "error",
        message: errorMessage(e),
        statusCode: errorStatusCode(e),
      });
    }
  } finally {
    // Wait for every in-flight tool execution so no dispatch lands after
    // end_tx, then close the transaction exactly once — even on Stop.
    while (pending.size > 0) await Promise.allSettled([...pending]);
    try {
      await dispatchAgent(transport, "end_tx", {});
    } catch {
      // Closing is best-effort; the core reports a missing tx as an error
      // reply anyway, and there is nothing the UI can do about a dead
      // transport here.
    }
    onEvent?.({ type: "done", stopped });
  }

  // 4. The updated history: input messages plus what the steps generated.
  try {
    const steps = await result.steps;
    const generated = steps.flatMap(
      (s) => s.response.messages as ModelMessage[],
    );
    return [...messages, ...generated];
  } catch {
    return messages;
  }
}
