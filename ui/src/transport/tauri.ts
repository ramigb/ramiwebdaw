/**
 * Tauri IPC transport — the transport inside the desktop app.
 *
 * Mirrors the ws wire format: the frontend sends the same `{"cmd":…,"args":…}`
 * / `{"query":…,"args":…}` objects, wrapped as `{request}` args to the
 * `dispatch` / `query` Tauri commands in src-tauri. `dispatch` resolves a
 * DispatchResult-shaped object (core rejections come back as
 * `{ok:false,error}`, never as a rejected promise). `query` resolves
 * `{ok:true,value}` or `{ok:false,error}`; this transport unwraps it like
 * WsTransport does. `project_changed` events from the backend drive onChange.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "./transport";
import { TransportError } from "./transport";

export class TauriTransport implements Transport {
  dispatch(cmd: Command, opts?: DispatchOptions): Promise<DispatchResult> {
    const request =
      opts?.origin === "agent" ? { ...cmd, origin: "agent" } : cmd;
    return invoke<DispatchResult>("dispatch", { request });
  }

  query(q: Query): Promise<unknown> {
    return invoke<{
      ok: boolean;
      value?: unknown;
      error?: { code: string; message: string };
    }>("query", { request: q }).then((r) =>
      r.ok
        ? r.value
        : Promise.reject(
            new TransportError(
              r.error?.code ?? "error",
              r.error?.message ?? "query failed",
            ),
          ),
    );
  }

  onChange(cb: () => void): () => void {
    const unlisten = listen("project_changed", () => cb());
    return () => {
      void unlisten.then((off) => off());
    };
  }
}
