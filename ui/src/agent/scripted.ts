/**
 * The scripted provider: a LanguageModel that replays a fixed tool plan
 * instead of calling a network API. This is what evals and the Playwright
 * stories drive — a plan is an ideal sequence of tool calls for a hero
 * prompt, replayed one step per model call, so tests exercise the whole
 * agent loop (transactions, chips, history) with zero network.
 *
 * A step is either a literal `{text, toolCalls}` or a function that sees
 * the previous tool results — so a later step can use an ID an earlier
 * tool returned (e.g. `create_pattern` using the track `add_track` made).
 * When the plan is exhausted the model streams a short "Done." and stops.
 */
import type { LanguageModel } from "ai";
import { convertArrayToReadableStream, MockLanguageModelV4 } from "ai/test";
import { hero1Plan } from "./plans/hero1";
import { hero2Plan } from "./plans/hero2";
import { hero3Plan } from "./plans/hero3";
import { hero3Part2Plan } from "./plans/hero3part2";
import { hero5Plan } from "./plans/hero5";
import { anotherBasslinePlan } from "./plans/anotherBassline";

type StreamResult = Awaited<ReturnType<MockLanguageModelV4["doStream"]>>;
type StreamPart =
  StreamResult["stream"] extends ReadableStream<infer P> ? P : never;
type CallOptions = Parameters<MockLanguageModelV4["doStream"]>[0];
type PromptMessage = CallOptions["prompt"][number];

export interface ScriptedToolCall {
  name: string;
  args?: Record<string, unknown>;
}

export interface ScriptedStepResult {
  /** Assistant text streamed for this step. */
  text?: string;
  /** Tool calls emitted this step, dispatched in order. */
  toolCalls?: ScriptedToolCall[];
}

export interface ScriptedStepContext {
  /**
   * Outputs of the tool calls the previous step made, in call order.
   * JSON/text outputs are unwrapped to their value; a denied execution
   * arrives as `{type: "execution-denied"}`.
   */
  lastToolResults: unknown[];
  /** Text of the last user message in the prompt. */
  prompt: string;
}

export type ScriptedStep =
  ScriptedStepResult | ((ctx: ScriptedStepContext) => ScriptedStepResult);

export type ScriptedPlan = ScriptedStep[];

const USAGE = {
  inputTokens: { total: 0, noCache: 0, cacheRead: 0, cacheWrite: 0 },
  outputTokens: { total: 0, text: 0, reasoning: 0 },
};

const fin = (unified: "stop" | "tool-calls" | "interrupted"): StreamPart =>
  ({
    type: "finish",
    finishReason: { unified, raw: unified },
    usage: USAGE,
  }) as StreamPart;

const textParts = (id: string, text: string): StreamPart[] =>
  [
    { type: "text-start", id },
    { type: "text-delta", id, delta: text },
    { type: "text-end", id },
  ] as StreamPart[];

const toolCallPart = (id: string, call: ScriptedToolCall): StreamPart =>
  ({
    type: "tool-call",
    toolCallId: id,
    toolName: call.name,
    input: JSON.stringify(call.args ?? {}),
  }) as StreamPart;

/** Unwrap a tool-result output to the plain value the tool returned. */
const outputValue = (output: unknown): unknown => {
  if (typeof output === "object" && output !== null && "value" in output) {
    return (output as { value: unknown }).value;
  }
  return output;
};

const lastToolResults = (prompt: PromptMessage[]): unknown[] => {
  for (let i = prompt.length - 1; i >= 0; i--) {
    const message = prompt[i];
    if (message.role !== "tool") continue;
    return message.content
      .filter((p) => p.type === "tool-result")
      .map((p) => outputValue(p.output));
  }
  return [];
};

const lastUserText = (prompt: PromptMessage[]): string => {
  for (let i = prompt.length - 1; i >= 0; i--) {
    const message = prompt[i];
    if (message.role !== "user") continue;
    return message.content
      .filter((p) => p.type === "text")
      .map((p) => p.text)
      .join("\n");
  }
  return "";
};

/** A stream that emits `parts` but stops early if the signal aborts. */
const abortableStream = (
  parts: StreamPart[],
  signal?: AbortSignal,
): ReadableStream<StreamPart> => {
  let i = 0;
  return new ReadableStream<StreamPart>({
    pull(controller) {
      if (signal?.aborted === true || i >= parts.length) {
        controller.close();
        return;
      }
      controller.enqueue(parts[i++]);
    },
  });
};

/**
 * Build a LanguageModel that replays `plan`, one step per model call.
 * `modelId` is the plan name so tool chips and telemetry read sensibly.
 */
export function scriptedModel(
  plan: ScriptedPlan,
  modelId = "scripted",
): LanguageModel {
  let stepIndex = 0;
  let callIndex = 0;

  const resolveStep = (options: CallOptions): ScriptedStepResult => {
    if (stepIndex >= plan.length) return { text: "Done." };
    const step = plan[stepIndex++];
    return typeof step === "function"
      ? step({
          lastToolResults: lastToolResults(options.prompt),
          prompt: lastUserText(options.prompt),
        })
      : step;
  };

  const stepParts = (
    step: ScriptedStepResult,
    textId: string,
  ): StreamPart[] => {
    const parts: StreamPart[] = [{ type: "stream-start", warnings: [] }];
    if (step.text != null && step.text !== "") {
      parts.push(...textParts(textId, step.text));
    }
    for (const call of step.toolCalls ?? []) {
      parts.push(toolCallPart(`call_${++callIndex}`, call));
    }
    const called = (step.toolCalls?.length ?? 0) > 0;
    parts.push(fin(called ? "tool-calls" : "stop"));
    return parts;
  };

  return new MockLanguageModelV4({
    provider: "scripted",
    modelId,
    doStream: (options) => {
      // An already-aborted call streams nothing but an interrupted finish;
      // mid-stream aborts close early in `pull` above.
      if (options.abortSignal?.aborted === true) {
        return Promise.resolve({
          stream: convertArrayToReadableStream([
            { type: "stream-start", warnings: [] },
            fin("interrupted"),
          ] as StreamPart[]),
        });
      }
      const step = resolveStep(options);
      return Promise.resolve({
        stream: abortableStream(
          stepParts(step, `txt_${stepIndex}`),
          options.abortSignal,
        ),
      });
    },
    doGenerate: (options) => {
      const step = resolveStep(options);
      const content = [
        ...(step.text != null && step.text !== ""
          ? [{ type: "text" as const, text: step.text }]
          : []),
        ...(step.toolCalls ?? []).map((call) => ({
          type: "tool-call" as const,
          toolCallId: `call_${++callIndex}`,
          toolName: call.name,
          input: JSON.stringify(call.args ?? {}),
        })),
      ];
      const called = (step.toolCalls?.length ?? 0) > 0;
      return Promise.resolve({
        content,
        finishReason: {
          unified: called ? ("tool-calls" as const) : ("stop" as const),
          raw: called ? "tool-calls" : "stop",
        },
        usage: USAGE,
        warnings: [],
      });
    },
  }) as LanguageModel;
}

/**
 * Named plans the "scripted" provider can replay. `model` in the picker is
 * a key into this registry; evals and Playwright stories register their
 * hero plans here (e.g. `SCRIPTED_PLANS["hero3-1"] = [...]`).
 */
export const SCRIPTED_PLANS: Record<string, ScriptedPlan> = {
  hero1: hero1Plan,
  hero2: hero2Plan,
  hero3: hero3Plan,
  "hero3-part2": hero3Part2Plan,
  hero5: hero5Plan,
  "another-bassline": anotherBasslinePlan,
  demo: [
    { toolCalls: [{ name: "set_tempo", args: { bpm: 100 } }] },
    { text: "Tempo set to 100." },
  ],
};
