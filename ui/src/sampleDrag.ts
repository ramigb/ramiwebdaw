/**
 * Browser sample → drop target drag, on pointer events instead of
 * HTML5 drag-and-drop: Tauri's Windows webview swallows HTML5 drops
 * while its OS file-drop handler is on (the Playlist needs that for
 * dropping audio files), so a `draggable` item never lands there.
 *
 * A drop target is any element with `data-sample-drop`; it receives
 * `SAMPLE_ENTER`/`SAMPLE_LEAVE` while the pointer is over it and one
 * `SAMPLE_DROP` CustomEvent (`detail` = the sample ref) on release.
 */
export const SAMPLE_ENTER = "rdaw-sample-enter";
export const SAMPLE_LEAVE = "rdaw-sample-leave";
export const SAMPLE_DROP = "rdaw-sample-drop";

const DRAG_PX = 4;

/** Call from a sample item's pointerdown. A press that never moves
 * DRAG_PX stays a plain click (the item's own onClick previews). */
export function startSampleDrag(e: PointerEvent, sample: string, label: string) {
  if (e.button !== 0) return;
  const x0 = e.clientX;
  const y0 = e.clientY;
  let ghost: HTMLDivElement | null = null;
  let over: Element | null = null;

  const targetAt = (x: number, y: number) =>
    document.elementFromPoint(x, y)?.closest("[data-sample-drop]") ?? null;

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
      ghost.className = "sample-drag-ghost";
      ghost.textContent = label;
      document.body.appendChild(ghost);
    }
    ghost.style.left = `${ev.clientX + 12}px`;
    ghost.style.top = `${ev.clientY + 8}px`;
    const t = targetAt(ev.clientX, ev.clientY);
    if (t !== over) {
      over?.dispatchEvent(new CustomEvent(SAMPLE_LEAVE));
      t?.dispatchEvent(new CustomEvent(SAMPLE_ENTER));
      over = t;
    }
  };

  const end = (ev: PointerEvent, drop: boolean) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    if (ghost === null) return;
    ghost.remove();
    over?.dispatchEvent(new CustomEvent(SAMPLE_LEAVE));
    const t = drop ? targetAt(ev.clientX, ev.clientY) : null;
    t?.dispatchEvent(new CustomEvent(SAMPLE_DROP, { detail: sample }));
  };
  const up = (ev: PointerEvent) => end(ev, true);
  const cancel = (ev: PointerEvent) => end(ev, false);

  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", cancel);
}

/** Wire an element as a drop target (use as a Solid `ref`). */
export function sampleDropTarget(
  el: HTMLElement,
  handlers: { drop: (sample: string) => void; hover?: (on: boolean) => void },
) {
  el.setAttribute("data-sample-drop", "");
  el.addEventListener(SAMPLE_ENTER, () => handlers.hover?.(true));
  el.addEventListener(SAMPLE_LEAVE, () => handlers.hover?.(false));
  el.addEventListener(SAMPLE_DROP, (ev) => {
    const sample = (ev as CustomEvent<unknown>).detail;
    if (typeof sample === "string" && sample !== "") handlers.drop(sample);
  });
}
