/**
 * The seam between the UI and the Rust core.
 *
 * The UI never mutates project state itself: every change goes through
 * `dispatch`, every read through `query`, and the UI keeps a read-only
 * mirror refreshed whenever `onChange` fires.
 *
 * Wire format (fixed by crates/core/src/command.rs): commands serialize as
 * `{"cmd":"<snake_case_name>","args":{...}}` and queries as
 * `{"query":"<snake_case_name>","args":{...}}`.
 *
 * `cmd`/`q` are `unknown` for now: the generated types land in ui/src/gen/
 * and the concrete WsTransport/TauriTransport tighten them. UI code should
 * already build objects in the wire shape above.
 */

export type DispatchResult =
  | { ok: true; value: unknown; changed: boolean }
  | { ok: false; error: { code: string; message: string } };

export interface Transport {
  /** Send a command to the core. Never throws for a command the core understood but rejected — that returns `{ ok: false }`. */
  dispatch(cmd: unknown): Promise<DispatchResult>;
  /** Read from the core (e.g. `{"query":"get_context","args":{}}`). */
  query(q: unknown): Promise<unknown>;
  /** Subscribe to change notifications. Returns an unsubscribe function. */
  onChange(cb: () => void): () => void;
}
