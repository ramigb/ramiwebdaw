/**
 * The bottom-docked history scrubber: the whole session as one canvas
 * strip, oldest → newest left → right, with "now" pinned to the right
 * end. Click a moment to preview it (`preview_moment` — the engine
 * plays the project as it was then), click the "now" end or press
 * Escape to return to the live project, and step with Left/Right when
 * the strip has focus. While a preview is active a docked banner names
 * the moment and offers Restore (`restore_moment` — one undo step,
 * history stays append-only) and Back to now.
 *
 * The strip is a single canvas — never one DOM node per moment — so it
 * stays usable at 100k moments: ticks are drawn per pixel bucket. The
 * mirror stays read-only; every action here is a dispatch.
 * `preview_moment` replies `changed:false` (no change event follows),
 * so the context mirror is re-queried manually after each preview.
 */
import { createEffect, createSignal, onCleanup, onMount, Show } from "solid-js";
import type { Transport } from "./transport";
import type { ContextMirror } from "./store";
import { uiError, type UiError } from "./uiError";

/** A `list_history` entry (`{id, origin, message, timestamp, peer}`). */
interface HistoryEntry {
  id: string;
  origin: string | null;
  message: string;
  timestamp: number;
  peer: string;
}

const HISTORY_LIMIT = 1000;
/** Right-edge gutter reserved for "now" — the live project. */
const NOW_GUTTER_PX = 32;
// Canvas colors: theme.css tokens can't be read cheaply from a 2d context.
const COLOR_TRACK = "#161b28"; // --bg-2
const COLOR_TRACK_FILL = "rgba(34, 211, 238, 0.35)"; // --accent at 35%
const COLOR_TICK = "#5d6785"; // --text-muted
const COLOR_TICK_AGENT = "#c084fc"; // --track-10
const COLOR_TICK_RESTORE = "#f59e0b"; // --track-3
const COLOR_PREVIEWED = "#22d3ee"; // --accent
const COLOR_HOVERED = "#edf1fc"; // --text-primary
const COLOR_TEXT = "#98a3c2"; // --text-secondary
const COLOR_LINE = "#22283a"; // --border

const isHistoryEntry = (e: unknown): e is HistoryEntry =>
  typeof e === "object" &&
  e !== null &&
  typeof (e as HistoryEntry).id === "string" &&
  typeof (e as HistoryEntry).message === "string" &&
  typeof (e as HistoryEntry).timestamp === "number";

/** Compact human-friendly timestamp so the action message stays visible. */
const formatTime = (ts: number): string => {
  const diffSec = Math.round(Date.now() / 1000 - ts);
  if (diffSec >= 0 && diffSec < 60) return "just now";
  if (diffSec >= 60 && diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec >= 3600 && diffSec < 86400)
    return `${Math.floor(diffSec / 3600)}h ago`;
  return new Date(ts * 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  });
};

const entryKind = (e: HistoryEntry): "agent" | "restore" | "user" => {
  if (e.origin?.startsWith("agent:")) return "agent";
  if (e.message.startsWith("Restore:")) return "restore";
  return "user";
};

export default function HistoryScrubber(props: {
  transport: Transport;
  context: ContextMirror;
}) {
  const [entries, setEntries] = createSignal<HistoryEntry[]>([]);
  // entries index (newest-first) under the pointer, "now" over the
  // gutter, null when the pointer is gone or over empty space.
  const [hovered, setHovered] = createSignal<number | "now" | null>(null);
  const [previewMessage, setPreviewMessage] = createSignal<string | null>(null);
  const [error, setError] = createSignal<UiError | null>(null);
  const [resizeTick, setResizeTick] = createSignal(0);
  let canvas: HTMLCanvasElement | undefined;

  const previewing = () => props.context()?.previewing ?? null;

  /** Label shown for the active preview: the entry's message when the
   * id is in the fetched window, else the dispatch reply's message. */
  const previewLabel = () => {
    const id = previewing();
    if (id === null) return null;
    return (
      entries().find((e) => e.id === id)?.message ?? previewMessage() ?? id
    );
  };

  // Newest-first moments, re-fetched on mount and after every change
  // event (a restore lands a new "Restore: …" moment).
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    props.transport
      .dispatch({ cmd: "list_history", args: { limit: HISTORY_LIMIT } })
      .then(
        (r) => {
          if (mine !== seq) return;
          if (r.ok) {
            const v = r.value as { entries?: unknown };
            setEntries(
              Array.isArray(v.entries) ? v.entries.filter(isHistoryEntry) : [],
            );
            setError(null);
          } else {
            setError(uiError("load the history", r.error));
          }
        },
        (e) => setError(uiError("load the history", e)),
      );
  };
  onMount(() => {
    refresh();
    if (typeof ResizeObserver !== "undefined" && canvas !== undefined) {
      const ro = new ResizeObserver(() => setResizeTick((t) => t + 1));
      ro.observe(canvas);
      onCleanup(() => ro.disconnect());
    }
  });
  onCleanup(props.transport.onChange(refresh));

  const preview = (moment: string | null) => {
    props.transport.dispatch({ cmd: "preview_moment", args: { moment } }).then(
      (r) => {
        if (r.ok) {
          const v = r.value as { message?: unknown };
          setPreviewMessage(typeof v.message === "string" ? v.message : null);
          setError(null);
          // preview_moment reports changed:false — no change event
          // follows, so re-query the mirror for `previewing` here.
          props.context.refresh();
        } else {
          setError(uiError("preview that moment", r.error));
        }
      },
      (e) => setError(uiError("preview that moment", e)),
    );
  };

  const restore = () => {
    const id = previewing();
    if (id === null) return;
    props.transport
      .dispatch({ cmd: "restore_moment", args: { moment: id } })
      .then(
        (r) => {
          if (!r.ok) setError(uiError("restore that moment", r.error));
          else setError(null);
        },
        (e) => setError(uiError("restore that moment", e)),
      );
  };

  // Geometry: moments are laid out oldest → newest across drawWidth;
  // the right gutter is "now". jsdom reports clientWidth 0 — the
  // fallbacks keep hit-testing consistent in tests.
  const stripWidth = () => canvas?.clientWidth || 320;
  const stripHeight = () => canvas?.clientHeight || 40;
  const drawWidth = () => Math.max(1, stripWidth() - NOW_GUTTER_PX);

  /** The entries index (newest-first) at strip x; null over the "now"
   * gutter or with no history at all. */
  const hitAt = (x: number): number | null => {
    const n = entries().length;
    if (n === 0 || x >= drawWidth()) return null;
    const j = Math.min(n - 1, Math.max(0, Math.floor((x / drawWidth()) * n)));
    return n - 1 - j;
  };

  /** Strip x coordinate of an event, relative to the canvas. */
  const stripX = (e: { clientX: number }) =>
    e.clientX - (canvas?.getBoundingClientRect().left ?? 0);

  const onClick = (e: MouseEvent) => {
    const i = hitAt(stripX(e));
    preview(i === null ? null : entries()[i].id);
  };

  const onPointerMove = (e: PointerEvent) => {
    const x = stripX(e);
    setHovered(x >= drawWidth() ? "now" : hitAt(x));
  };

  /** Display position: 0 = oldest … n-1 = newest, n = "now". */
  const position = () => {
    const n = entries().length;
    const id = previewing();
    if (id === null) return n;
    const i = entries().findIndex((e) => e.id === id);
    return i === -1 ? n : n - 1 - i;
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const n = entries().length;
    if (e.key === "Escape") {
      if (previewing() !== null) {
        e.preventDefault();
        e.stopPropagation();
        preview(null);
      }
      return;
    }
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    e.stopPropagation();
    const j = position();
    if (e.key === "ArrowLeft") {
      // Older: from "now" (n) step to the newest moment; at the oldest
      // moment stay put.
      if (n > 0 && j > 0) preview(entries()[n - j].id);
    } else if (j < n) {
      // Newer: from the newest moment step to "now".
      preview(j + 1 === n ? null : entries()[n - j - 2].id);
    }
  };

  const hoverText = () => {
    const h = hovered();
    if (h === null) return "";
    if (h === "now") return "Now — the live project";
    const e = entries()[h];
    if (e === undefined) return "";
    const prefix = entryKind(e) === "agent" ? "Agent · " : "";
    return `${prefix}${e.message} · ${formatTime(e.timestamp)}`;
  };

  // One canvas draw per entries/preview/hover/resize change. jsdom has
  // no 2d context — draw() simply no-ops there.
  createEffect(() => {
    const list = entries();
    const pv = previewing();
    const hov = hovered();
    resizeTick();
    if (canvas === undefined || import.meta.env.MODE === "test") return;
    const g = canvas.getContext("2d");
    if (g === null) return;
    const w = stripWidth();
    const h = stripHeight();
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    const n = list.length;
    const dw = drawWidth();
    const midY = Math.floor(h / 2);
    g.clearRect(0, 0, w, h);

    // Subtle rail track across the timeline.
    const railH = 4;
    const railY = midY - railH / 2;
    g.fillStyle = COLOR_TRACK;
    g.fillRect(0, railY, dw, railH);

    // Progress fill up to the active moment (or full rail when live).
    let activeX = dw;
    if (pv !== null && n > 0) {
      const idx = list.findIndex((e) => e.id === pv);
      if (idx !== -1) {
        activeX = Math.floor(((n - 1 - idx) * dw) / n);
      }
    }
    if (n > 0) {
      g.fillStyle = COLOR_TRACK_FILL;
      g.fillRect(0, railY, Math.max(2, activeX), railH);
    }

    const tickW = Math.max(2, Math.min(3, Math.floor(dw / Math.max(1, n))));
    const baseTickH = Math.round(h * 0.44);
    const specialTickH = Math.round(h * 0.62);
    for (let i = 0; i < n; i++) {
      // Pixel bucket per moment: x is the bucket's left edge — when
      // moments outnumber pixels, several land in one column.
      const x = Math.floor(((n - 1 - i) * dw) / n);
      const kind = entryKind(list[i]);
      const isPv = list[i].id === pv;
      const isHov = hov === i;
      const th =
        isPv || isHov
          ? Math.round(h * 0.72)
          : kind !== "user"
            ? specialTickH
            : baseTickH;
      const ty = Math.floor(midY - th / 2);
      g.fillStyle = isPv
        ? COLOR_PREVIEWED
        : isHov
          ? COLOR_HOVERED
          : kind === "agent"
            ? COLOR_TICK_AGENT
            : kind === "restore"
              ? COLOR_TICK_RESTORE
              : COLOR_TICK;
      g.fillRect(x, ty, tickW, th);

      if (isPv || isHov) {
        g.beginPath();
        g.arc(x + tickW / 2, midY, isPv ? 4 : 3, 0, Math.PI * 2);
        g.fillStyle = isPv ? COLOR_PREVIEWED : COLOR_HOVERED;
        g.fill();
      }
    }

    // "now" gutter: divider, label (accent while the live project is
    // showing), and a small live indicator dot.
    g.fillStyle = COLOR_LINE;
    g.fillRect(dw, 4, 1, h - 8);
    if (pv === null) {
      g.beginPath();
      g.arc(dw + 6, midY, 2.5, 0, Math.PI * 2);
      g.fillStyle = COLOR_PREVIEWED;
      g.fill();
    }
    g.fillStyle = pv === null ? COLOR_PREVIEWED : hov === "now" ? COLOR_HOVERED : COLOR_TEXT;
    g.font = "12px 'Inter Variable', system-ui, sans-serif";
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillText("now", dw + NOW_GUTTER_PX / 2 + (pv === null ? 3 : 0), midY, NOW_GUTTER_PX - 6);
  });

  return (
    <div class="hist" data-testid="history-panel">
      <Show when={previewing() !== null}>
        <div class="hist-banner" data-testid="preview-banner" role="status">
          <span class="hist-banner-label" data-testid="preview-label">
            Previewing: {previewLabel()}
          </span>
          <span class="hist-banner-hint">Restore or go back to edit</span>
          <button
            type="button"
            data-testid="history-restore"
            title="Make the project exactly what it was at this moment — one undo step, nothing is lost."
            onClick={restore}
          >
            Restore
          </button>
          <button
            type="button"
            data-testid="history-back"
            title="Leave the preview and return to the live project."
            onClick={() => preview(null)}
          >
            Back to now
          </button>
        </div>
      </Show>
      <div
        class="hist-row"
        title="Every change you made. Click a point to preview the project at that moment."
      >
        <p class="region-label hist-label">History</p>
        <canvas
          ref={(el) => {
            canvas = el;
          }}
          class="hist-canvas"
          data-testid="history-canvas"
          role="slider"
          aria-label="History scrubber"
          aria-valuemin={0}
          aria-valuemax={entries().length}
          aria-valuenow={position()}
          aria-valuetext={previewLabel() ?? "Now — the live project"}
          tabIndex={0}
          title={
            hovered() !== null
              ? hoverText()
              : "Session history: click a moment to preview it, the right end is now; Left/Right steps, Esc returns."
          }
          onClick={onClick}
          onPointerMove={onPointerMove}
          onPointerLeave={() => setHovered(null)}
          onKeyDown={onKeyDown}
        />
        <p class="hist-status" data-testid="history-status">
          {hovered() !== null
            ? hoverText()
            : entries().length === 0
              ? "No history yet"
              : `${entries().length} moment${entries().length === 1 ? "" : "s"} · click one to preview`}
        </p>
      </div>
      <Show when={error() !== null}>
        <p
          class="field-error"
          data-testid="history-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
    </div>
  );
}
