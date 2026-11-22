import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const dispatch = async (
  transport: FakeTransport,
  cmd: { cmd: string; args: Record<string, unknown> },
) => {
  const r = await transport.dispatch(
    cmd as Parameters<FakeTransport["dispatch"]>[0],
  );
  if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
  return r.value as Record<string, unknown>;
};

/**
 * Seed a slicer track: a 4 s audio file, one instrument track flipped
 * to preset "slicer" on it, the given markers, and a pattern so Steps
 * opens on it. `wave` is laid out 320 px wide so gestures map pixels to
 * seconds (jsdom reports zero-sized rects).
 */
const renderSlicer = async (markers: number[] = [0, 0.5, 1.5]) => {
  const transport = new FakeTransport();
  const audio = transport.seedAudio({
    name: "break.wav",
    sample_rate: 44100,
    channels: 2,
    frames: 176400, // 4 s
  });
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  await dispatch(transport, {
    cmd: "set_instrument",
    args: { track: track_id, preset: "slicer", audio },
  });
  await dispatch(transport, {
    cmd: "set_slice_markers",
    args: { track: track_id, markers_sec: markers },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  const utils = render(() => <App transport={transport} />);
  await waitFor(() => utils.getByTestId("slicer-view"));
  const wave = utils.getByTestId("slicer-wave") as HTMLElement;
  wave.getBoundingClientRect = () =>
    ({
      left: 0,
      top: 0,
      right: 320,
      bottom: 56,
      width: 320,
      height: 56,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }) as DOMRect;
  return {
    transport,
    audio,
    trackId: track_id as string,
    patternId: pattern_id as string,
    wave,
    ...utils,
  };
};

const calls = (spy: { mock: { calls: unknown[][] } }, cmd: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === cmd);

const pointer = (
  el: Element,
  type: string,
  init: MouseEventInit & { clientX: number },
) => fireEvent(el, new MouseEvent(type, { bubbles: true, ...init }));

/** The window-level pointermove/pointerup a marker drag listens for. */
const windowPointer = (type: string, clientX: number) =>
  window.dispatchEvent(new MouseEvent(type, { clientX }));

describe("slicer view", () => {
  it("slicer view draws markers from the mirror", async () => {
    const { getByTestId, queryByTestId } = await renderSlicer();
    const view = getByTestId("slicer-view");
    expect(view.getAttribute("data-duration-sec")).toBe("4");
    expect(view.getAttribute("data-markers")).toBe("0,0.5,1.5");
    expect(getByTestId("slice-marker-0").getAttribute("data-sec")).toBe("0");
    expect(getByTestId("slice-marker-1").getAttribute("data-sec")).toBe("0.5");
    expect(getByTestId("slice-marker-2").getAttribute("data-sec")).toBe("1.5");
    expect(queryByTestId("slice-marker-3")).toBeNull();
  });

  it("the source picker and slice controls sit inside the slicer view's controls row", async () => {
    const { getByTestId } = await renderSlicer();
    const controls = getByTestId("slicer-controls");
    // The panel passes its Source row in as children so every slicer
    // control shares the one row above the full-width waveform.
    expect(controls.contains(getByTestId("slicer-audio-pick"))).toBe(true);
    expect(controls.contains(getByTestId("slicer-audio-import"))).toBe(true);
    expect(controls.contains(getByTestId("slicer-method"))).toBe(true);
    expect(controls.contains(getByTestId("slicer-auto-slice"))).toBe(true);
    expect(controls.contains(getByTestId("slicer-to-kit"))).toBe(true);
    expect(
      getByTestId("slicer-view").contains(getByTestId("slicer-wave")),
    ).toBe(true);
  });

  it("dragging a marker commits one set_slice_markers on release", async () => {
    const { transport, trackId, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");
    const marker = getByTestId("slice-marker-1");

    // 320 px = 4 s, so 40 px of travel moves marker 1 by 0.5 s. The
    // move itself never dispatches — only the release commits.
    pointer(marker, "pointerdown", { clientX: 40 });
    windowPointer("pointermove", 60);
    windowPointer("pointermove", 80);
    await new Promise((r) => setTimeout(r, 0));
    expect(calls(spy, "set_slice_markers")).toHaveLength(0);

    windowPointer("pointerup", 80);
    await waitFor(() =>
      expect(calls(spy, "set_slice_markers")).toHaveLength(1),
    );
    expect(calls(spy, "set_slice_markers")[0][0]).toEqual({
      cmd: "set_slice_markers",
      args: { track: trackId, markers_sec: [0, 1, 1.5] },
    });
    // The mirror swap lands: marker 1 now sits at 1.0 s.
    await waitFor(() =>
      expect(getByTestId("slicer-view").getAttribute("data-markers")).toBe(
        "0,1,1.5",
      ),
    );
  });

  it("pointercancel during a marker drag commits nothing", async () => {
    const { transport, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");
    const marker = getByTestId("slice-marker-1");

    pointer(marker, "pointerdown", { clientX: 40 });
    windowPointer("pointermove", 80);
    // The mid-drag preview moved marker 1 to 1.0 s, display only.
    await waitFor(() =>
      expect(getByTestId("slice-marker-1").getAttribute("data-sec")).toBe("1"),
    );

    // The gesture gets stolen: the preview drops back to the mirror
    // value and no set_slice_markers ever dispatches.
    windowPointer("pointercancel", 80);
    await new Promise((r) => setTimeout(r, 0));
    expect(calls(spy, "set_slice_markers")).toHaveLength(0);
    expect(getByTestId("slicer-view").getAttribute("data-markers")).toBe(
      "0,0.5,1.5",
    );
    expect(getByTestId("slice-marker-1").getAttribute("data-sec")).toBe("0.5");
  });

  it("double-click adds a marker", async () => {
    const { transport, trackId, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent(
      getByTestId("slicer-wave"),
      new MouseEvent("dblclick", { bubbles: true, clientX: 160 }),
    );

    // 160 px of 320 px on a 4 s file → a new marker at 2.0 s, sorted in.
    await waitFor(() =>
      expect(calls(spy, "set_slice_markers")).toHaveLength(1),
    );
    expect(calls(spy, "set_slice_markers")[0][0]).toEqual({
      cmd: "set_slice_markers",
      args: { track: trackId, markers_sec: [0, 0.5, 1.5, 2] },
    });
    await waitFor(() => expect(getByTestId("slice-marker-3")).toBeTruthy());
  });

  it("delete removes the selected marker", async () => {
    const { transport, trackId, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");
    const marker = getByTestId("slice-marker-1");

    // A click (down + up, no move) selects the marker without a commit.
    pointer(marker, "pointerdown", { clientX: 40 });
    windowPointer("pointerup", 40);
    await new Promise((r) => setTimeout(r, 0));
    expect(calls(spy, "set_slice_markers")).toHaveLength(0);

    fireEvent.keyDown(marker, { key: "Delete" });

    await waitFor(() =>
      expect(calls(spy, "set_slice_markers")).toHaveLength(1),
    );
    expect(calls(spy, "set_slice_markers")[0][0]).toEqual({
      cmd: "set_slice_markers",
      args: { track: trackId, markers_sec: [0, 1.5] },
    });
    await waitFor(() =>
      expect(getByTestId("slicer-view").getAttribute("data-markers")).toBe(
        "0,1.5",
      ),
    );
  });

  it("marker pointerdown focuses it and Delete removes it", async () => {
    const { transport, trackId, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");
    const marker = getByTestId("slice-marker-1") as HTMLElement;

    // pointerdown preventDefaults (no text selection), so the marker
    // must take focus explicitly for a real keypress to reach it.
    pointer(marker, "pointerdown", { clientX: 40 });
    windowPointer("pointerup", 40);
    expect(document.activeElement).toBe(marker);

    // A Delete aimed at whatever holds focus — the way a real
    // keypress lands — commits the list without this marker.
    fireEvent.keyDown(document.activeElement as Element, {
      key: "Delete",
    });
    await waitFor(() =>
      expect(calls(spy, "set_slice_markers")).toHaveLength(1),
    );
    expect(calls(spy, "set_slice_markers")[0][0]).toEqual({
      cmd: "set_slice_markers",
      args: { track: trackId, markers_sec: [0, 1.5] },
    });
  });

  it("auto-slice button sends auto_slice with method + sensitivity|count", async () => {
    const { transport, trackId, getByTestId } = await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");

    // Default: transients at sensitivity 0.5.
    fireEvent.click(getByTestId("slicer-auto-slice"));
    await waitFor(() => expect(calls(spy, "auto_slice")).toHaveLength(1));
    expect(calls(spy, "auto_slice")[0][0]).toEqual({
      cmd: "auto_slice",
      args: { track: trackId, method: "transients", sensitivity: 0.5 },
    });

    // Grid method swaps the sensitivity slider for a count field.
    fireEvent.change(getByTestId("slicer-method"), {
      target: { value: "grid" },
    });
    const countInput = await waitFor(() => getByTestId("slicer-count"));
    fireEvent.input(countInput, { target: { value: "8" } });
    fireEvent.click(getByTestId("slicer-auto-slice"));
    await waitFor(() => expect(calls(spy, "auto_slice")).toHaveLength(2));
    expect(calls(spy, "auto_slice")[1][0]).toEqual({
      cmd: "auto_slice",
      args: { track: trackId, method: "grid", count: 8 },
    });
  });

  it("convert to kit sends slicer_to_kit", async () => {
    const { transport, trackId, getByTestId, queryByTestId } =
      await renderSlicer();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("slicer-to-kit"));

    await waitFor(() => expect(calls(spy, "slicer_to_kit")).toHaveLength(1));
    expect(calls(spy, "slicer_to_kit")[0][0]).toEqual({
      cmd: "slicer_to_kit",
      args: { track: trackId },
    });
    // The mirror's instrument is a kit now — the strip swaps to the
    // kit hint and the slicer view unmounts.
    await waitFor(() =>
      expect(getByTestId("instrument-next").textContent).toContain("Steps"),
    );
    expect(queryByTestId("slicer-view")).toBeNull();
  });

  it("flags number each marker like Steps' Slice rows", async () => {
    // First marker away from 0 on purpose: slice 1 starts at marker 0
    // ([markers[0], markers[1])), so flag "1" rides marker 0 — there is
    // no implied slice before the first marker.
    const { getByTestId, queryByTestId, wave } = await renderSlicer([
      0.2, 1, 2.5,
    ]);

    // The canvas reports the slice count (one Steps row per marker)
    // so tests needn't read pixels.
    const canvas = wave.querySelector("canvas");
    expect(canvas?.getAttribute("data-slice-count")).toBe("3");

    // Flag N sits on marker N-1 — the same N Steps labels "Slice N"
    // on the row that plays it (key root + N-1).
    expect(wave.querySelectorAll("[data-slice-flag]")).toHaveLength(3);
    expect(getByTestId("slice-flag-0").textContent).toBe("1");
    expect(getByTestId("slice-flag-1").textContent).toBe("2");
    expect(getByTestId("slice-flag-2").textContent).toBe("3");
    expect(queryByTestId("slice-flag-3")).toBeNull();

    // Flags never widen a marker's drag target.
    expect(
      (getByTestId("slice-flag-0") as HTMLElement).style.pointerEvents,
    ).toBe("none");
  });

  it("the selected marker keeps the distinct selected colour and width", async () => {
    const { getByTestId } = await renderSlicer();
    const marker = getByTestId("slice-marker-1");
    const line = () => marker.firstElementChild as HTMLElement;

    // Plain marker: a 1 px accent line (jsdom may serialize the hex
    // as rgb, so match either form).
    expect(line().style.width).toBe("1px");
    expect(line().getAttribute("style") ?? "").toMatch(
      /#4f8cff|rgb\(79,\s*140,\s*255\)/i,
    );

    // A click selects it: the line swaps to 2 px --text-primary so the
    // selection still reads among the accent flags.
    pointer(marker, "pointerdown", { clientX: 40 });
    windowPointer("pointerup", 40);
    await waitFor(() =>
      expect(marker.getAttribute("data-selected")).toBe("true"),
    );
    expect(line().style.width).toBe("2px");
    expect(line().getAttribute("style") ?? "").toMatch(
      /#e7e9ee|rgb\(231,\s*233,\s*238\)/i,
    );

    // A neighbor stays the plain 1 px accent marker.
    const other = getByTestId("slice-marker-0")
      .firstElementChild as HTMLElement;
    expect(other.style.width).toBe("1px");
    expect(other.getAttribute("style") ?? "").toMatch(
      /#4f8cff|rgb\(79,\s*140,\s*255\)/i,
    );
  });
});
