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
import { jsonSchema, tool, type JSONValue, type Tool, type ToolSet } from "ai";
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
 * (`undo`/`redo`), project/chat lifecycle commands are UI gestures,
 * not agent actions, and `get_mcp_server`/`set_mcp_server` stay a
 * Settings-page switch — the MCP bearer token must never reach the
 * in-app agent's provider. Names that do not exist in tools.json yet
 * are skipped silently.
 */
export const HIDDEN_TOOLS = new Set([
  "begin_tx",
  "end_tx",
  "undo",
  "redo",
  "new_project",
  "open_project",
  "add_chat_message",
  "clear_chat",
  "get_mcp_server",
  "set_mcp_server",
  // Letting a peer's native code run is the user's decision.
  "allow_plugin",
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
   * Whether the target model accepts image content; only
   * `view_spectrogram` consults it. When true the PNG goes to the model
   * as an image content part; when false the transport call is skipped
   * entirely (rendering a picture a blind model cannot see is wasted
   * work) and the tool returns a note pointing at `analyze_audio` /
   * `render_and_analyze` instead.
   */
  vision?: boolean;
  /**
   * Whether the target model accepts raw audio input (`audio/wav`); only
   * `listen` consults it. When true the WAV goes to the model as an audio
   * file content part; when false the transport call is skipped entirely
   * and the tool returns a note pointing at `hear` instead.
   */
  audioInput?: boolean;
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

const SPECTROGRAM_TOOL = "view_spectrogram";
const LISTEN_TOOL = "listen";

/**
 * What a text-only model gets for `view_spectrogram`: a pointer to the
 * audio-analysis tools, never the image it could not see anyway.
 */
const SPECTROGRAM_NO_VISION_RESULT = {
  note: "This model can't see images. Use analyze_audio (spectrum_bands, onsets, pitch …) or render_and_analyze to inspect the audio instead.",
};

/**
 * What a non-audio-input model gets for `listen`: a pointer to `hear`,
 * never a raw WAV payload it cannot hear.
 */
const LISTEN_NO_AUDIO_RESULT = {
  note: "This model can't hear raw audio. Use hear (calibrated perceptual audit: timing, masking, mud, tuning, stereo, artifacts, and before/after diff) or render_and_analyze instead.",
};

/**
 * `listen` output for an audio-capable model: the WAV goes as a file
 * content part (`audio/wav`) and the JSON metadata (caption, sample_rate,
 * duration_sec, range, tracks) as text — minus `wav_base64`.
 */
const listenModelOutput: NonNullable<Tool["toModelOutput"]> = ({ output }) => {
  const o =
    typeof output === "object" && output !== null
      ? (output as Record<string, unknown>)
      : {};
  const wav =
    typeof o.wav_base64 === "string" && o.wav_base64 !== ""
      ? o.wav_base64
      : null;
  if (wav === null) {
    return { type: "json", value: (output ?? null) as JSONValue };
  }
  const { wav_base64: _wav, ...meta } = o;
  return {
    type: "content",
    value: [
      { type: "text", text: JSON.stringify(meta) },
      {
        type: "file",
        mediaType: typeof o.mime === "string" ? o.mime : "audio/wav",
        data: { type: "data", data: wav },
      },
    ],
  };
};

/**
 * `view_spectrogram` output for a vision model: the PNG goes as an image
 * content part and the JSON metadata (caption, width, height, x_axis,
 * y_ticks_hz, source, mime) as text — minus `png_base64`, so the base64
 * never lands in plain text. Anything that is not a spectrogram payload
 * (error results, unexpected replies) stays an ordinary JSON tool result.
 */
const spectrogramModelOutput: NonNullable<Tool["toModelOutput"]> = ({
  output,
}) => {
  const o =
    typeof output === "object" && output !== null
      ? (output as Record<string, unknown>)
      : {};
  const png =
    typeof o.png_base64 === "string" && o.png_base64 !== ""
      ? o.png_base64
      : null;
  if (png === null) {
    return { type: "json", value: (output ?? null) as JSONValue };
  }
  const { png_base64: _png, ...meta } = o;
  return {
    type: "content",
    value: [
      { type: "text", text: JSON.stringify(meta) },
      {
        type: "file",
        mediaType: typeof o.mime === "string" ? o.mime : "image/png",
        data: { type: "data", data: png },
      },
    ],
  };
};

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

/** Calls `f` with the name of every `"$ref":"#/$defs/<name>"` in `v`. */
const eachRef = (v: unknown, f: (name: string) => void): void => {
  if (typeof v !== "object" || v === null) return;
  const ref = (v as { $ref?: unknown }).$ref;
  if (typeof ref === "string") f(ref.replace("#/$defs/", ""));
  Object.values(v).forEach((x) => eachRef(x, f));
};

/**
 * What the model sees for one tool, same as the MCP tool list: the
 * summary paragraph plus its `Example:`, and only the `$defs` the schema
 * uses. The full text stays reachable through `describe_tool`. Cuts the
 * per-request tool payload from ~420 KB to ~120 KB.
 */
export function modelToolDef(def: ToolDef): ToolDef {
  const paras = def.description.split("\n\n");
  const example = [...paras].reverse().find((p) => p.startsWith("Example:"));
  const description =
    example !== undefined && example !== paras[0]
      ? `${paras[0]}\n\n${example}`
      : paras[0];
  const { $defs, ...schema } = def.input_schema as {
    $defs?: Record<string, unknown>;
  } & Record<string, unknown>;
  if ($defs === undefined) return { ...def, description };
  const used = new Set<string>();
  const todo: unknown[] = [schema];
  while (todo.length > 0) {
    eachRef(todo.pop(), (name) => {
      if (!used.has(name)) {
        used.add(name);
        todo.push($defs[name]);
      }
    });
  }
  const kept = Object.fromEntries(
    Object.entries($defs).filter(([k]) => used.has(k)),
  );
  return {
    ...def,
    description,
    input_schema: used.size > 0 ? { ...schema, $defs: kept } : schema,
  };
}

/** The tool definitions the in-app agent sends: visible tools, slimmed. */
export const modelToolDefs = (toolsJson: ToolsJson): ToolDef[] =>
  toolsJson.tools
    .filter((d) => !HIDDEN_TOOLS.has(d.name))
    .map(modelToolDef);

export function buildTools(
  toolsJson: ToolsJson,
  transport: Transport,
  hooks: ToolHooks = {},
): ToolSet {
  const tools: ToolSet = {};
  for (const def of modelToolDefs(toolsJson)) {
    const spectrogram = def.name === SPECTROGRAM_TOOL;
    const listen = def.name === LISTEN_TOOL;
    tools[def.name] = tool({
      description: def.description,
      inputSchema: jsonSchema(def.input_schema),
      // Only a vision model gets the image conversion, and only an
      // audio-capable model gets the WAV audio conversion.
      ...(spectrogram && hooks.vision === true
        ? { toModelOutput: spectrogramModelOutput }
        : listen && hooks.audioInput === true
          ? { toModelOutput: listenModelOutput }
          : {}),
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
        if (spectrogram && hooks.vision !== true) {
          // Skip the transport call: rendering a PNG for a model that
          // cannot see it is wasted work — return the note instead.
          const result = SPECTROGRAM_NO_VISION_RESULT;
          hooks.onResult?.({
            id: toolCallId,
            ok: true,
            chip: chipText(def.name, input, result),
          });
          return result;
        }
        if (listen && hooks.audioInput !== true) {
          // Skip the transport call: rendering a WAV for a model that
          // cannot hear raw audio is wasted work — point it to `hear`.
          const result = LISTEN_NO_AUDIO_RESULT;
          hooks.onResult?.({
            id: toolCallId,
            ok: true,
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
