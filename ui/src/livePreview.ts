/**
 * Throttled runtime-only `preview_param` dispatch for continuous UI
 * gestures. The document still receives exactly one committed setter on
 * release; this channel only keeps the audible engine value moving while
 * the pointer is down.
 */
import type { Command, Transport } from "./transport";

export interface LivePreview {
  /** Queue the newest preview value, flushing at most once per interval. */
  send(cmd: Command): void;
  /** Drop a queued preview without sending it (used just before the release commit). */
  cancel(): void;
}

export function createLivePreview(
  transport: Transport,
  intervalMs = 30,
): LivePreview {
  let pending: Command | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lastFlush = Number.NEGATIVE_INFINITY;

  const flush = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    const cmd = pending;
    if (cmd === null) return;
    pending = null;
    lastFlush = performance.now();
    // Previews are best-effort: a stale or unsupported one must never
    // surface as a UI error, and the release commit remains authoritative.
    void transport.dispatch(cmd).then(
      () => {},
      () => {},
    );
  };

  return {
    send(cmd) {
      pending = cmd;
      const wait = lastFlush + intervalMs - performance.now();
      if (wait <= 0) {
        flush();
      } else if (timer === undefined) {
        timer = setTimeout(flush, wait);
      }
    },
    cancel() {
      pending = null;
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    },
  };
}
