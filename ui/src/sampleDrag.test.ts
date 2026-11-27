import { afterEach, describe, expect, it, vi } from "vitest";
import { sampleDropTarget, startSampleDrag } from "./sampleDrag";

const ptr = (type: string, x: number, y: number) =>
  new MouseEvent(type, { clientX: x, clientY: y, button: 0 }) as PointerEvent;

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("sampleDrag", () => {
  it("drops the sample on the target under the pointer, after a real move", () => {
    const target = document.createElement("div");
    document.body.appendChild(target);
    const drop = vi.fn();
    const hover = vi.fn();
    sampleDropTarget(target, { drop, hover });
    // jsdom has no layout: elementFromPoint is stubbed to the target.
    document.elementFromPoint = vi.fn(() => target);

    startSampleDrag(ptr("pointerdown", 0, 0), "kit:snare", "snare");
    window.dispatchEvent(ptr("pointermove", 20, 0));
    expect(hover).toHaveBeenLastCalledWith(true);
    expect(document.querySelector(".sample-drag-ghost")?.textContent).toBe(
      "snare",
    );
    window.dispatchEvent(ptr("pointerup", 20, 0));

    expect(drop).toHaveBeenCalledWith("kit:snare");
    expect(hover).toHaveBeenLastCalledWith(false);
    expect(document.querySelector(".sample-drag-ghost")).toBeNull();
  });

  it("a press without a move is a click: nothing drops", () => {
    const target = document.createElement("div");
    document.body.appendChild(target);
    const drop = vi.fn();
    sampleDropTarget(target, { drop });
    document.elementFromPoint = vi.fn(() => target);

    startSampleDrag(ptr("pointerdown", 0, 0), "kit:snare", "snare");
    window.dispatchEvent(ptr("pointerup", 1, 0));
    expect(drop).not.toHaveBeenCalled();
  });
});
