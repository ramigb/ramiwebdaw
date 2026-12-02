/**
 * Mixer FX slot → FX chain drag, on pointer events instead of HTML5
 * drag-and-drop for the same reason as sampleDrag.ts: Tauri's Windows
 * webview can swallow HTML5 drops while its OS file-drop handler is on.
 *
 * A drop target is any element wired through `fxDropTarget`. It receives
 * `FX_ENTER`/`FX_LEAVE` while the pointer is over it and one `FX_DROP`
 * CustomEvent on release. The drop detail carries the source strip/effect,
 * the release coordinates (the target turns the Y coordinate into an
 * insertion index) and whether Shift was held at release (copy rather
 * than move).
 */
export const FX_ENTER = "rdaw-fx-enter";
export const FX_LEAVE = "rdaw-fx-leave";
export const FX_DROP = "rdaw-fx-drop";

const DRAG_PX = 4;

export interface FxDragPayload {
  /** Source strip id: a track id, a return-bus id, or "master". */
  strip: string;
  /** Effect id on the source strip. */
  effect: string;
  /** Display name for the drag ghost. */
  label: string;
}

export interface FxDropPayload extends FxDragPayload {
  clientX: number;
  clientY: number;
  /** Shift at release: copy the effect instead of moving it. */
  copy: boolean;
}

/** Call from an FX name's pointerdown. A press that never moves DRAG_PX
 * stays a plain click (opening the effect's inspector). */
export function startFxDrag(e: PointerEvent, payload: FxDragPayload) {
  if (e.button !== 0) return;
  const x0 = e.clientX;
  const y0 = e.clientY;
  let ghost: HTMLDivElement | null = null;
  let over: Element | null = null;

  const targetAt = (x: number, y: number) =>
    document.elementFromPoint(x, y)?.closest("[data-fx-drop]") ?? null;

  const move = (ev: PointerEvent) => {
    if (
      ghost === null &&
      Math.max(Math.abs(ev.clientX - x0), Math.abs(ev.clientY - y0)) < DRAG_PX
    ) {
      return;
    }
    ev.preventDefault();
    if (ghost === null) {
      ghost = document.createElement("div");
      ghost.className = "fx-drag-ghost";
      document.body.appendChild(ghost);
    }
    ghost.textContent = `${ev.shiftKey ? "Copy " : ""}${payload.label}`;
    ghost.style.left = `${ev.clientX + 12}px`;
    ghost.style.top = `${ev.clientY + 8}px`;
    const t = targetAt(ev.clientX, ev.clientY);
    if (t !== over) {
      over?.dispatchEvent(new CustomEvent(FX_LEAVE));
      t?.dispatchEvent(new CustomEvent(FX_ENTER));
      over = t;
    }
  };

  const suppressClick = (ev: MouseEvent) => {
    ev.preventDefault();
    ev.stopPropagation();
  };

  const end = (ev: PointerEvent, drop: boolean) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    if (ghost === null) return;
    ghost.remove();
    over?.dispatchEvent(new CustomEvent(FX_LEAVE));
    // A completed drag is never a click on the effect name, even when
    // the pointer lands back on the same slot.
    window.addEventListener("click", suppressClick, {
      capture: true,
      once: true,
    });
    const t = drop ? targetAt(ev.clientX, ev.clientY) : null;
    const detail: FxDropPayload = {
      ...payload,
      clientX: ev.clientX,
      clientY: ev.clientY,
      copy: ev.shiftKey,
    };
    t?.dispatchEvent(new CustomEvent(FX_DROP, { detail }));
  };
  const up = (ev: PointerEvent) => end(ev, true);
  const cancel = (ev: PointerEvent) => end(ev, false);

  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", cancel);
}

/** Wire an element as an FX-chain drop target (use as a Solid `ref`). */
export function fxDropTarget(
  el: HTMLElement,
  handlers: { drop: (drop: FxDropPayload) => void; hover?: (on: boolean) => void },
) {
  el.setAttribute("data-fx-drop", "");
  el.addEventListener(FX_ENTER, () => handlers.hover?.(true));
  el.addEventListener(FX_LEAVE, () => handlers.hover?.(false));
  el.addEventListener(FX_DROP, (ev) => {
    const drop = (ev as CustomEvent<unknown>).detail as Partial<FxDropPayload> | null;
    if (
      drop !== null &&
      typeof drop === "object" &&
      typeof drop.strip === "string" &&
      typeof drop.effect === "string" &&
      typeof drop.clientY === "number" &&
      typeof drop.copy === "boolean"
    ) {
      handlers.drop(drop as FxDropPayload);
    }
  });
}

/** The insertion index a client Y coordinate means inside an FX-chain
 * list: before the first slot whose vertical midpoint is below the
 * pointer, or the chain end. This is the pre-removal index; same-strip
 * moves convert it to the final index at the call site. */
export function fxDropIndex(list: HTMLElement, clientY: number): number {
  const rows = [...list.querySelectorAll<HTMLElement>("[data-fx-slot]")];
  for (const [i, row] of rows.entries()) {
    const r = row.getBoundingClientRect();
    if (clientY < r.top + r.height / 2) return i;
  }
  return rows.length;
}
