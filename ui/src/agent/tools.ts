/**
 * Builds the AI SDK tool set from `ui/src/gen/tools.json`.
 *
 * Every tool maps 1:1 onto a transport call: `kind:"command"` →
 * `dispatch` with origin `"agent"`, `kind:"query"` → `query`. A rejected
 * command or a failed query is RETURNED to the model as
 * `{error:{code,message}}` — never thrown — so the model can read the
 * error and fix the call.
 *
 * Loop-owned commands (transactions, undo, project switching, chat) are
 * hidden from the model; `runTurn` dispatches them itself.
 */
import { jsonSchema, tool, type ToolSet } from "ai";
import type { Command, Query, Transport } from "../transport/transport";
import { TransportError } from "../transport/transport";
import { chipText } from "./chips";

/** The shape of `ui/src/gen/tools.json`. */
export interface ToolsJson {
  version: number;
  tools: ToolDef[];
}

export interface ToolDef {
  name: string;
  kind: "command" | "query";
  description: string;
  input_schema: Record<string, unknown>;
}

/**
 * Tools the model never sees: the turn loop owns transactions
 * (`begin_tx`/`end_tx`), undo lives behind one transaction per turn
 * (`undo`/`redo`), and project/chat lifecycle commands are UI gestures,
 * not agent actions. Names that do not exist in tools.json yet are
 * skipped silently.
 */
const HIDDEN_TOOLS = new Set([
  "begin_tx",
  "end_tx",
  "undo",
  "redo",
  "new_project",
  "open_project",
  "add_chat_message",
]);

export interface ToolCallInfo {
  id: string;
  name: string;
  args: unknown;
  chip: string;
}

export interface ToolResultInfo {
  id: string;
  ok: boolean;
  chip: string;
}

export interface ToolHooks {
  /**
   * Gate checked before each tool execution. Return a refusal message to
   * reject the call — the model receives it as an error result — or
   * null/undefined to let it run. Used by the turn loop for the
   * per-turn tool-call cap.
   */
  refuse?(name: string): string | null;
  /**
   * Register an in-flight tool execution so the caller can wait for it
   * to settle. Lets `runTurn` close the transaction only after every
   * dispatch has landed.
   */
  track?(execution: Promise<unknown>): void;
  /** A tool call began executing (args are final). */
  onCall?(call: ToolCallInfo): void;
  /** A tool execution finished. `ok` is false for `{error:…}` results. */
  onResult?(result: ToolResultInfo): void;
}

/** A tool result that carries an error back to the model. */
export interface ToolErrorResult {
  error: { code: string; message: string };
}

export function isToolError(result: unknown): result is ToolErrorResult {
  return (
    typeof result === "object" &&
    result !== null &&
    typeof (result as ToolErrorResult).error === "object" &&
    (result as ToolErrorResult).error !== null
  );
}

const toolError = (code: string, message: string): ToolErrorResult => ({
  error: { code, message },
});

const normalizeError = (e: unknown): ToolErrorResult =>
  e instanceof TransportError
    ? toolError(e.code, e.message)
    : e instanceof Error
      ? toolError("transport", e.message)
      : toolError("transport", String(e));

async function runTool(
  def: ToolDef,
  transport: Transport,
  input: unknown,
): Promise<unknown> {
  const args =
    typeof input === "object" && input !== null
      ? (input as Record<string, unknown>)
      : {};
  try {
    if (def.kind === "command") {
      const r = await transport.dispatch({ cmd: def.name, args } as Command, {
        origin: "agent",
      });
      return r.ok
        ? (r.value ?? { ok: true })
        : toolError(r.error.code, r.error.message);
    }
    return await transport.query({ query: def.name, args } as Query);
  } catch (e) {
    return normalizeError(e);
  }
}

export function buildTools(
  toolsJson: ToolsJson,
  transport: Transport,
  hooks: ToolHooks = {},
): ToolSet {
  const tools: ToolSet = {};
  for (const def of toolsJson.tools) {
    if (HIDDEN_TOOLS.has(def.name)) continue;
    tools[def.name] = tool({
      description: def.description,
      inputSchema: jsonSchema(def.input_schema),
      execute: (input, { toolCallId }) => {
        hooks.onCall?.({
          id: toolCallId,
          name: def.name,
          args: input,
          chip: chipText(def.name, input),
        });
        const refusal = hooks.refuse?.(def.name);
        if (refusal != null) {
          const result = toolError("tool_limit", refusal);
          hooks.onResult?.({
            id: toolCallId,
            ok: false,
            chip: chipText(def.name, input, result),
          });
          return result;
        }
        const execution = runTool(def, transport, input).then((result) => {
          hooks.onResult?.({
            id: toolCallId,
            ok: !isToolError(result),
            chip: chipText(def.name, input, result),
          });
          return result;
        });
        hooks.track?.(execution);
        return execution;
      },
    });
  }
  return tools;
}
