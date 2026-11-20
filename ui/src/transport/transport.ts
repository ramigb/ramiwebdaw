/**
 * The seam between the UI and the Rust core.
 *
 * The UI never mutates project state itself: every change goes through
 * `dispatch`, every read through `query`, and the UI keeps a read-only
 * mirror refreshed whenever `onChange` fires.
 *
 * Wire format (fixed by crates/core/src/command.rs): commands serialize as
 * `{"cmd":"<snake_case_name>","args":{...}}` and queries as
 * `{"query":"<snake_case_name>","args":{...}}`. `Command` and `Query` are
 * generated from the Rust schema in ui/src/gen/ — never hand-edit them.
 */
import type { Command, Query } from "../gen/types";

export type { Command, Query };

export type DispatchResult =
  | { ok: true; value: unknown; changed: boolean }
  | { ok: false; error: { code: string; message: string } };

/** Who originated a dispatch. Commands the agent sends carry `"agent"`. */
export type DispatchOrigin = "user" | "agent";

export interface DispatchOptions {
  origin?: DispatchOrigin;
}

/** An error reply from the core, thrown by `query`. */
export class TransportError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "TransportError";
  }
}

export interface Transport {
  /** Send a command to the core. Never throws for a command the core understood but rejected — that returns `{ ok: false }`. */
  dispatch(cmd: Command, opts?: DispatchOptions): Promise<DispatchResult>;
  /** Read from the core (e.g. `{"query":"get_context","args":{}}`). Resolves the reply `value`, rejects with `TransportError` on an error reply. */
  query(q: Query): Promise<unknown>;
  /** Subscribe to change notifications. Returns an unsubscribe function. */
  onChange(cb: () => void): () => void;
}
