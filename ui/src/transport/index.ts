export type { Command, DispatchResult, Query, Transport } from "./transport";
export { TransportError } from "./transport";
export { FakeTransport } from "./fake";
export { WsTransport, defaultWsUrl } from "./ws";
export { TauriTransport } from "./tauri";

import type { Transport } from "./transport";
import { TauriTransport } from "./tauri";
import { WsTransport } from "./ws";

/**
 * Tauri IPC inside the desktop app, WebSocket to `rdaw-headless --ws`
 * everywhere else (dev server, Playwright).
 */
export function pickTransport(): Transport {
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    return new TauriTransport();
  }
  return new WsTransport();
}
