/**
 * WebSocket transport to `rdaw-headless --ws`, used in dev and by the
 * Playwright stories.
 *
 * Protocol (crates/headless/src/ws.rs): one JSON object per text frame.
 *
 * ```text
 * client → {"id":<n>,"cmd":"set_tempo","args":{"bpm":120}}
 *        | {"id":<n>,"query":"get_context","args":{}}
 * server → {"id":<n>,"ok":true,"value":<json>,"changed":<bool>}
 *        | {"id":<n>,"ok":false,"error":{"code":"…","message":"…"}}
 * push   → {"event":"project_changed"}
 * ```
 *
 * Replies are matched to requests by `id`. Sends made before the socket
 * opens are queued and flushed on `open`.
 */
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "./transport";
import { TransportError } from "./transport";

const DEFAULT_URL = "ws://127.0.0.1:8765";

/** The subset of the DOM WebSocket this transport uses (injectable for tests). */
export interface WebSocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(): void;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onclose: ((ev: unknown) => void) | null;
  onerror: ((ev: unknown) => void) | null;
}

export type WebSocketFactory = (url: string) => WebSocketLike;

type Reply =
  | { ok: true; value: unknown; changed: boolean }
  | { ok: false; error: { code: string; message: string } };

interface Pending {
  resolve: (r: Reply) => void;
  reject: (e: unknown) => void;
}

const WS_OPEN = 1;

/** `?ws=` query param → `VITE_RDAW_WS` → the built-in default. */
export function defaultWsUrl(): string {
  if (typeof window !== "undefined") {
    const fromQuery = new URLSearchParams(window.location.search).get("ws");
    if (fromQuery) {
      return /^wss?:\/\//.test(fromQuery) ? fromQuery : `ws://${fromQuery}`;
    }
  }
  const fromEnv = import.meta.env.VITE_RDAW_WS;
  if (typeof fromEnv === "string" && fromEnv.length > 0) return fromEnv;
  return DEFAULT_URL;
}

export class WsTransport implements Transport {
  private readonly url: string;
  private readonly factory: WebSocketFactory;
  private ws: WebSocketLike | null = null;
  private failed = false;
  private queue: string[] = [];
  private nextId = 1;
  private readonly pending = new Map<number, Pending>();
  private readonly listeners = new Set<() => void>();

  constructor(url?: string, factory?: WebSocketFactory) {
    this.url = url ?? defaultWsUrl();
    this.factory = factory ?? ((u) => new WebSocket(u) as WebSocketLike);
  }

  dispatch(cmd: Command, opts?: DispatchOptions): Promise<DispatchResult> {
    return this.request(
      cmd,
      opts?.origin === "agent" ? { origin: "agent" } : {},
    );
  }

  query(q: Query): Promise<unknown> {
    return this.request(q).then((r) =>
      r.ok
        ? r.value
        : Promise.reject(new TransportError(r.error.code, r.error.message)),
    );
  }

  onChange(cb: () => void): () => void {
    this.listeners.add(cb);
    // Open the socket so `project_changed` pushes can arrive.
    try {
      this.socket();
    } catch {
      // No socket (e.g. tests without WebSocket): listeners stay registered,
      // they just never fire until a later send connects us.
    }
    return () => this.listeners.delete(cb);
  }

  private request(
    body: Command | Query,
    extra: Record<string, unknown> = {},
  ): Promise<Reply> {
    return new Promise<Reply>((resolve, reject) => {
      const id = this.nextId++;
      this.pending.set(id, { resolve, reject });
      try {
        this.send(JSON.stringify({ id, ...body, ...extra }));
      } catch (e) {
        this.pending.delete(id);
        reject(e);
      }
    });
  }

  private send(data: string): void {
    const ws = this.socket();
    if (this.failed) throw new Error(`ws transport to ${this.url} is closed`);
    if (ws.readyState === WS_OPEN) ws.send(data);
    else this.queue.push(data);
  }

  private socket(): WebSocketLike {
    if (this.ws) return this.ws;
    const ws = this.factory(this.url);
    this.ws = ws;
    ws.onopen = () => {
      const queued = this.queue;
      this.queue = [];
      for (const frame of queued) ws.send(frame);
    };
    ws.onmessage = (ev) => this.onFrame(ev.data);
    ws.onerror = () => this.fail(new Error(`websocket to ${this.url} failed`));
    ws.onclose = () => this.fail(new Error(`websocket to ${this.url} closed`));
    return ws;
  }

  private onFrame(data: unknown): void {
    if (typeof data !== "string") return;
    let msg: unknown;
    try {
      msg = JSON.parse(data);
    } catch {
      return; // untrusted server frame: ignore, never throw
    }
    if (typeof msg !== "object" || msg === null) return;
    const frame = msg as Record<string, unknown>;
    if (frame.event === "project_changed") {
      for (const cb of this.listeners) cb();
      return;
    }
    const id = frame.id;
    const p = typeof id === "number" ? this.pending.get(id) : undefined;
    if (!p) return; // unknown/null id (e.g. a bad-frame reply): drop it
    this.pending.delete(id as number);
    if (frame.ok === true) {
      p.resolve({
        ok: true,
        value: frame.value,
        changed: frame.changed === true,
      });
    } else {
      const err =
        typeof frame.error === "object" && frame.error !== null
          ? (frame.error as { code?: unknown; message?: unknown })
          : {};
      p.resolve({
        ok: false,
        error: {
          code: typeof err.code === "string" ? err.code : "error",
          message:
            typeof err.message === "string" ? err.message : "request failed",
        },
      });
    }
  }

  /** The socket died: reject everything pending and refuse new sends. */
  private fail(cause: unknown): void {
    if (this.failed) return;
    this.failed = true;
    const pending = [...this.pending.values()];
    this.pending.clear();
    this.queue = [];
    for (const p of pending) p.reject(cause);
  }
}
