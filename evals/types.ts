/**
 * Shared eval types. An eval module exports an `EvalDefinition` as its
 * default export; `run.mjs` discovers those, drives `setup` → one agent
 * turn → `check` (+ `afterTurn` assertions) per trial, and prints a JSON
 * line per trial.
 *
 * `EvalTransport` is the minimal slice of `ui/src/transport/transport.ts`
 * the evals need — declared structurally so this directory stays
 * independent of ui/ imports.
 */

export type DispatchReply =
  | { ok: true; value: unknown; changed: boolean }
  | { ok: false; error: { code: string; message: string } };

export interface EvalTransport {
  dispatch(body: {
    cmd: string;
    args: Record<string, unknown>;
  }): Promise<DispatchReply>;
  query(body: {
    query: string;
    args: Record<string, unknown>;
  }): Promise<unknown>;
}

export interface CheckResult {
  pass: boolean;
  /** One readable sentence per failure. */
  failures: string[];
}

export interface EvalDefinition {
  /** Stable id used by `--eval <id>`. */
  id: string;
  /** The user prompt sent to the agent turn. */
  prompt: string;
  /**
   * Scripted plan name (a key of SCRIPTED_PLANS) used when
   * `--provider scripted` runs without an explicit `--model`.
   */
  plan?: string;
  /** Reset the project so every trial starts from the same state. */
  setup(transport: EvalTransport): Promise<void>;
  /**
   * Deterministic checker over the post-turn state. `context` is the
   * `get_context` result; `patterns` is `context.project.patterns`.
   */
  check(context: unknown, patterns: unknown): CheckResult;
  /**
   * Extra assertions after the turn (e.g. one undo step). Returns failure
   * sentences, `[]` when clean.
   */
  afterTurn?(transport: EvalTransport): Promise<string[]>;
}
