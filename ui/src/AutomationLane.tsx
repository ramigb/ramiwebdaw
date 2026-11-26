/**
 * One automation lane under a Playlist track row — an SVG breakpoint
 * editor (docs/product.md §6.7; SVG instead of canvas so vitest can
 * hit-test points in jsdom).
 *
 * Everything reads the mirror passed in via `points`; nothing is
 * mutated locally. Every gesture previews in a local draft signal
 * and commits ONE `set_automation_points` with the whole sorted list
 * on pointerup — `onCommit` can swap that command (the energy lane
 * under the ruler sends `set_energy_points` through it). Click empty
 * lane space adds a point (snapped to the
 * Playlist snap), dragging a point moves it in ticks and value
 * (clamped to the target range), double-click or Delete/Backspace on
 * a focused point removes it. A point dragged or drawn onto an
 * existing tick replaces the point already there — the command
 * rejects duplicate ticks. The curve interpolates linearly between
 * points and holds the outermost value before the first and after
 * the last, like the engine reads it.
 */
import { createMemo, createSignal, For } from "solid-js";
import type { AutomationPoint } from "./gen/types";
import type { Command, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

/** Lane height — under the clip row, calm and flat (8 px grid). */
export const AUTOMATION_LANE_H_PX = 40;
/** Breakpoint circle radius. */
const POINT_R = 4;

export default function AutomationLane(props: {
  transport: Transport;
  /** The track carrying the lane (set_automation_points' `track`) —
   * required unless `onCommit` replaces the default dispatch. */
  trackId?: string;
  /** The lane id — the root carries data-testid="auto-lane-<laneId>". */
  laneId: string;
  /** The lane's mirrored breakpoints (untrusted reply data — sorted
   * defensively here). */
  points: () => AutomationPoint[];
  /** Inclusive target value range (dB for volume/send, −1–1 for pan,
   * the param's min–max otherwise). */
  min: number;
  max: number;
  /** Short label for the tooltip ("volume", "pan", "send → Reverb", …). */
  label: string;
  /** The timeline's right edge in ticks — the hold tail's x. */
  widthTicks: () => number;
  /** Timeline scale (shared with the Playlist). */
  ticksPerPx: number;
  /** The Playlist's snap: tick → snapped tick. */
  snapTick: (t: number) => number;
  /** True while a history preview is active — gestures commit nothing. */
  readOnly: () => boolean;
  /** Dispatch errors surface on the playlist's error line. */
  onError: (err: UiError | null) => void;
  /** Overrides the default commit (ONE set_automation_points on
   * `track`/`lane`). The energy lane under the ruler reuses this
   * editor and commits ONE set_energy_points instead. */
  onCommit?: (points: AutomationPoint[]) => void;
}) {
  // The in-flight gesture preview: an "add" draws a fresh breakpoint,
  // a "move" repositions the point at `index` in the base list. Never
  // written into the mirror — committed once on pointerup.
  const [draft, setDraft] = createSignal<{
    kind: "add" | "move";
    index: number;
    point: AutomationPoint;
  } | null>(null);
  let svgEl: SVGSVGElement | undefined;

  /** The mirror's breakpoints sorted by ticks (the display order
   * `auto-point-<i>` indexes into). */
  const base = () => [...props.points()].sort((a, b) => a.ticks - b.ticks);

  /** Base points with the draft upserted — a drawn/dragged point
   * replaces any point already on its tick so the committed list has
   * no duplicates. */
  const shown = createMemo<AutomationPoint[]>(() => {
    const d = draft();
    const list = base();
    if (d === null) return list;
    return [
      ...list.filter(
        (p, i) =>
          p.ticks !== d.point.ticks && !(d.kind === "move" && i === d.index),
      ),
      d.point,
    ].sort((a, b) => a.ticks - b.ticks);
  });

  const span = () => Math.max(1e-9, props.max - props.min);
  /** value → y inside the lane (range top → 0, range bottom → H). */
  const yOf = (v: number) =>
    AUTOMATION_LANE_H_PX * (1 - (v - props.min) / span());
  /** y → value, clamped to the target range and rounded to millis —
   * the preview can never leave the range the command accepts. */
  const valueAtY = (y: number): number => {
    const v = props.min + (1 - y / AUTOMATION_LANE_H_PX) * span();
    return Math.min(
      props.max,
      Math.max(props.min, Math.round(v * 1000) / 1000),
    );
  };

  /** Pointer event → the snapped tick and clamped value under it. */
  const posOf = (e: { clientX: number; clientY: number }) => {
    const rect = svgEl?.getBoundingClientRect();
    const x = e.clientX - (rect?.left ?? 0);
    const y = e.clientY - (rect?.top ?? 0);
    return {
      ticks: Math.max(0, props.snapTick(x * props.ticksPerPx)),
      value: valueAtY(y),
    };
  };

  /** The polyline the lane draws: first value held back to tick 0,
   * linear between points, last value held to the right edge. */
  const polyline = createMemo(() => {
    const list = shown();
    const right = props.widthTicks() / props.ticksPerPx;
    if (list.length === 0) return "";
    const pts = [`0,${yOf(list[0].value)}`];
    for (const p of list) {
      pts.push(`${p.ticks / props.ticksPerPx},${yOf(p.value)}`);
    }
    pts.push(`${right},${yOf(list[list.length - 1].value)}`);
    return pts.join(" ");
  });

  const commit = (points: AutomationPoint[]) => {
    if (props.readOnly()) return;
    if (props.onCommit !== undefined) {
      props.onCommit(points);
      return;
    }
    if (props.trackId === undefined) {
      props.onError({
        text: "Couldn't update the automation — the lane has no track to write to.",
        detail: "automation lane has no track to commit to",
      });
      return;
    }
    const cmd: Command = {
      cmd: "set_automation_points",
      args: { track: props.trackId, lane: props.laneId, points },
    };
    props.transport.dispatch(cmd).then(
      (r) =>
        props.onError(
          r.ok ? null : uiError("update the automation", r.error),
        ),
      (e: unknown) => props.onError(uiError("update the automation", e)),
    );
  };

  /** End a press gesture: install window move/up/cancel handlers that
   * keep the draft following the pointer and commit once on release. */
  const trackGesture = (
    fromEvent: (ev: { clientX: number; clientY: number }) => void,
    onRelease: (ev: { clientX: number; clientY: number }) => void,
  ) => {
    const move = (ev: PointerEvent) => fromEvent(ev);
    const up = (ev: PointerEvent) => {
      end();
      onRelease(ev);
    };
    const cancel = () => {
      end();
      // Gesture stolen (browser/OS) — drop the preview, commit nothing.
      setDraft(null);
    };
    const end = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
  };

  // Press on empty lane space: preview a new breakpoint where the
  // pointer is (snapped tick, range-clamped value), let the same press
  // keep drawing it, commit ONE set_automation_points on release.
  const onLanePointerDown = (e: PointerEvent) => {
    if (e.button !== 0 || props.readOnly()) return;
    e.preventDefault();
    const p = posOf(e);
    setDraft({ kind: "add", index: -1, point: p });
    trackGesture(
      (ev) => setDraft({ kind: "add", index: -1, point: posOf(ev) }),
      (ev) => {
        const q = posOf(ev);
        setDraft(null);
        commit(
          [...base().filter((pt) => pt.ticks !== q.ticks), q].sort(
            (a, b) => a.ticks - b.ticks,
          ),
        );
      },
    );
  };

  // Press on a breakpoint: select + focus it (so Delete/Backspace hit
  // its keydown) and start a move drag — the preview repositions it
  // (snapped tick, clamped value), the release commits ONE
  // set_automation_points. A press that never moved commits nothing.
  const onPointPointerDown = (e: PointerEvent, i: number) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    // preventDefault blocked the press's default focus — focus
    // explicitly so Delete/Backspace reach this point's keydown
    // (jsdom may lack SVGElement.focus — the call is optional).
    (e.currentTarget as { focus?: () => void }).focus?.();
    if (props.readOnly()) return;
    const orig = base()[i];
    if (orig === undefined) return;
    setDraft({ kind: "move", index: i, point: { ...orig } });
    trackGesture(
      (ev) => setDraft({ kind: "move", index: i, point: posOf(ev) }),
      (ev) => {
        const q = posOf(ev);
        setDraft(null);
        if (q.ticks === orig.ticks && q.value === orig.value) return;
        commit(
          [
            ...base().filter((pt, j) => j !== i && pt.ticks !== q.ticks),
            q,
          ].sort((a, b) => a.ticks - b.ticks),
        );
      },
    );
  };

  // Double-click a breakpoint: remove it — ONE set_automation_points.
  const onPointDblClick = (e: MouseEvent, i: number) => {
    e.preventDefault();
    e.stopPropagation();
    if (props.readOnly()) return;
    commit(base().filter((_, j) => j !== i));
  };

  // Delete/Backspace on a focused breakpoint: same one-command remove.
  const onPointKeyDown = (e: KeyboardEvent, i: number) => {
    if (
      (e.key !== "Delete" && e.key !== "Backspace") ||
      e.ctrlKey ||
      e.metaKey ||
      e.altKey
    ) {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (props.readOnly()) return;
    commit(base().filter((_, j) => j !== i));
  };

  /** Closed polygon under the curve for the subtle gradient area fill. */
  const areaPolygon = createMemo(() => {
    const line = polyline();
    if (!line) return "";
    const right = props.widthTicks() / props.ticksPerPx;
    return `0,${AUTOMATION_LANE_H_PX} ${line} ${right},${AUTOMATION_LANE_H_PX}`;
  });

  const gradId = () => `auto-grad-${props.laneId}`;

  return (
    <svg
      ref={svgEl}
      class="pl-auto-svg"
      classList={{
        readonly: props.readOnly(),
        "is-energy": props.laneId === "energy",
      }}
      data-testid={`auto-lane-${props.laneId}`}
      width={props.widthTicks() / props.ticksPerPx}
      height={AUTOMATION_LANE_H_PX}
      role="list"
      aria-label={`${props.label} automation lane`}
      onPointerDown={onLanePointerDown}
    >
      <title>{`${props.label} automation — click to add a point, drag one to move it, double-click or Delete to remove it.`}</title>
      <defs>
        <linearGradient id={gradId()} x1="0" y1="0" x2="0" y2="1">
          <stop
            offset="0%"
            stop-color={
              props.laneId === "energy"
                ? "var(--accent-ai-bright)"
                : "var(--accent)"
            }
            stop-opacity="0.32"
          />
          <stop
            offset="100%"
            stop-color={
              props.laneId === "energy"
                ? "var(--accent-ai)"
                : "var(--accent)"
            }
            stop-opacity="0.02"
          />
        </linearGradient>
      </defs>
      {areaPolygon() && (
        <polygon
          class="pl-auto-area-fill"
          points={areaPolygon()}
          fill={`url(#${gradId()})`}
        />
      )}
      <polyline class="pl-auto-curve" points={polyline()} />
      <For each={shown()}>
        {(p, i) => (
          <circle
            class="pl-auto-point"
            classList={{ preview: draft() !== null }}
            data-testid={`auto-point-${i()}`}
            data-ticks={p.ticks}
            data-value={p.value}
            cx={p.ticks / props.ticksPerPx}
            cy={yOf(p.value)}
            r={POINT_R}
            tabIndex={0}
            role="button"
            aria-label={`breakpoint at tick ${p.ticks}`}
            onPointerDown={(e) => onPointPointerDown(e, i())}
            onDblClick={(e) => onPointDblClick(e, i())}
            onKeyDown={(e) => onPointKeyDown(e, i())}
          />
        )}
      </For>
    </svg>
  );
}
