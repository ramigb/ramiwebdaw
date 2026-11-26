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
const COLOR_TICK = "#5d6785"; // --text-muted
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

const formatTime = (ts: number): string => new Date(ts * 1000).toLocaleString();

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
    return e === undefined ? "" : `${e.message} — ${formatTime(e.timestamp)}`;
  };

  // One canvas draw per entries/preview/hover/resize change. jsdom has
  // no 2d context — draw() simply no-ops there.
  createEffect(() => {
    const list = entries();
    const pv = previewing();
    const hov = hovered();
    resizeTick();
    if (canvas === undefined) return;
    const g = canvas.getContext("2d");
    if (g === null) return;
    const w = stripWidth();
    const h = stripHeight();
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    const n = list.length;
    const dw = drawWidth();
    g.clearRect(0, 0, w, h);
    g.fillStyle = COLOR_LINE;
    g.fillRect(0, h - 1, w, 1);
    const tickW = Math.max(1, Math.min(3, Math.floor(dw / Math.max(1, n))));
    const tickH = Math.round(h * 0.55);
    const tickY = Math.floor((h - 1 - tickH) / 2);
    for (let i = 0; i < n; i++) {
      // Pixel bucket per moment: x is the bucket's left edge — when
      // moments outnumber pixels, several land in one column.
      const x = Math.floor(((n - 1 - i) * dw) / n);
      g.fillStyle =
        list[i].id === pv
          ? COLOR_PREVIEWED
          : hov === i
            ? COLOR_HOVERED
            : COLOR_TICK;
      g.fillRect(x, tickY, tickW, tickH);
    }
    // "now" gutter: divider, label (accent while the live project is
    // showing), and a marker the newest edge points at.
    g.fillStyle = COLOR_LINE;
    g.fillRect(dw, 0, 1, h);
    g.fillStyle = pv === null ? COLOR_PREVIEWED : COLOR_TEXT;
    g.font = "12px system-ui, sans-serif";
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillText("now", dw + NOW_GUTTER_PX / 2, h / 2, NOW_GUTTER_PX - 4);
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
