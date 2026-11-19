/**
 * In-memory Transport for tests. It mirrors the core's command validation
 * and get_context shape so UI tests exercise realistic behavior.
 *
 * It is a test double only: the UI must never treat transport responses —
 * or any local state — as truth. The Loro doc in the Rust core is truth.
 */
import type { DispatchResult, Transport } from "./transport";

const TEMPO_MIN = 40;
const TEMPO_MAX = 300;
const NAME_MAX_CHARS = 100;
const SCHEMA_VERSION = 1;

const COMMANDS = "set_tempo, rename_project, undo, redo";
const QUERIES = "get_context";

interface Snapshot {
  name: string;
  tempo_bpm: number;
}

function err(code: string, message: string): DispatchResult {
  return { ok: false, error: { code, message } };
}

function ok(value: unknown, changed: boolean): DispatchResult {
  return { ok: true, value, changed };
}

export class FakeTransport implements Transport {
  private project: Snapshot = {
    name: "Untitled",
    tempo_bpm: 90,
  };
  private undoStack: Snapshot[] = [];
  private redoStack: Snapshot[] = [];
  private listeners = new Set<() => void>();

  dispatch(cmd: unknown): Promise<DispatchResult> {
    const result = this.apply(cmd);
    if (result.ok && result.changed) this.emit();
    return Promise.resolve(result);
  }

  query(q: unknown): Promise<unknown> {
    const name = isWire(q, "query") ? q.query : undefined;
    if (name === "get_context") {
      return Promise.resolve({
        project: {
          name: this.project.name,
          tempo_bpm: this.project.tempo_bpm,
          schema_version: SCHEMA_VERSION,
        },
        can_undo: this.undoStack.length > 0,
        can_redo: this.redoStack.length > 0,
        project_path: null,
        open_tx_label: null,
        warnings: [],
      });
    }
    return Promise.reject(
      new Error(
        `unknown query ${JSON.stringify(name)}. Valid queries: ${QUERIES}`,
      ),
    );
  }

  onChange(cb: () => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  private apply(cmd: unknown): DispatchResult {
    if (!isWire(cmd, "cmd")) {
      return err(
        "invalid_args",
        `command must look like {"cmd":"<name>","args":{...}}. Valid commands: ${COMMANDS}`,
      );
    }
    const args = (cmd.args ?? {}) as Record<string, unknown>;

    switch (cmd.cmd) {
      case "set_tempo": {
        const bpm = args.bpm;
        if (
          typeof bpm !== "number" ||
          !Number.isFinite(bpm) ||
          bpm < TEMPO_MIN ||
          bpm > TEMPO_MAX
        ) {
          return err(
            "invalid_args",
            `bpm must be between ${TEMPO_MIN} and ${TEMPO_MAX} (got ${JSON.stringify(bpm)}). Example: {"bpm":120}`,
          );
        }
        this.commit();
        this.project = { ...this.project, tempo_bpm: bpm };
        return ok({ tempo_bpm: bpm }, true);
      }
      case "rename_project": {
        const name = typeof args.name === "string" ? args.name.trim() : "";
        if (name.length === 0) {
          return err(
            "invalid_args",
            'name must not be empty or whitespace. Example: {"name":"My Song"}',
          );
        }
        if ([...name].length > NAME_MAX_CHARS) {
          return err(
            "invalid_args",
            `name must be at most ${NAME_MAX_CHARS} characters (got ${[...name].length})`,
          );
        }
        this.commit();
        this.project = { ...this.project, name };
        return ok({ name }, true);
      }
      case "undo": {
        const prev = this.undoStack.pop();
        if (!prev) return ok({ undone: false }, false);
        this.redoStack.push(this.project);
        this.project = prev;
        return ok({ undone: true }, true);
      }
      case "redo": {
        const next = this.redoStack.pop();
        if (!next) return ok({ redone: false }, false);
        this.undoStack.push(this.project);
        this.project = next;
        return ok({ redone: true }, true);
      }
      default:
        return err(
          "unknown_command",
          `unknown command ${JSON.stringify(cmd.cmd)}. Valid commands: ${COMMANDS}`,
        );
    }
  }

  /** Push the current state onto the undo stack before an undoable change. */
  private commit(): void {
    this.undoStack.push(this.project);
    this.redoStack = [];
  }

  private emit(): void {
    for (const cb of this.listeners) cb();
  }
}

/** Narrow an unknown wire object to `{ [tag]: string, args: object }`. */
function isWire<T extends string>(
  v: unknown,
  tag: T,
): v is Record<T, string> & { args?: Record<string, unknown> } {
  return (
    typeof v === "object" &&
    v !== null &&
    tag in v &&
    typeof (v as Record<string, unknown>)[tag] === "string"
  );
}
