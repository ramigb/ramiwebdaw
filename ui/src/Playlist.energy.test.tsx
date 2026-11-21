/**
 * The energy lane under the playlist ruler (docs/product.md §6.14):
 * the AutomationLane breakpoint editor reused with a 0–1 range, every
 * gesture committing ONE `set_energy_points` (the whole sorted curve)
 * on release — never per point.
 */
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import Playlist from "./Playlist";
import type { ProjectContext } from "./store";
import type { Command, Transport } from "./transport";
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

/** Render the app and focus the playlist through the `show` command —
 * the same path F5 takes. */
const renderPlaylist = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
  await waitFor(() => utils.getByTestId("playlist"));
  return utils;
};

/** `set_energy_points` calls among a dispatch spy's recorded calls. */
const energyCalls = (spy: { mock: { calls: unknown[][] } }) =>
  (spy.mock.calls as [Command][]).filter(
    ([c]) => c.cmd === "set_energy_points",
  );

const pointsOf = (call: [Command]) =>
  (call[0] as { args: { points: { tick: number; value: number }[] } }).args
    .points;

describe("playlist energy lane", () => {
  it("mounts under the ruler; each draw commits exactly one set_energy_points with the whole sorted curve", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // The docked row sits between the bar ruler and the sections row.
    const wrapper = getByTestId("energy-lane");
    const svg = getByTestId("auto-lane-energy");
    expect(wrapper.contains(svg)).toBe(true);
    expect(wrapper.querySelector(".pl-auto-name")!.textContent).toBe("energy");

    // First draw: x=24 px → 960 ticks → snapped to the bar grid → 0;
    // y=10 of the 40 px lane → value 0.75. Nothing dispatches mid-press.
    fireEvent.pointerDown(svg, { clientX: 24, clientY: 10, button: 0 });
    expect(energyCalls(spy)).toHaveLength(0);
    fireEvent.pointerUp(window, { clientX: 24, clientY: 10 });
    expect(energyCalls(spy)).toHaveLength(1);
    expect(pointsOf(energyCalls(spy)[0])).toEqual([{ tick: 0, value: 0.75 }]);

    // The mirror re-renders the committed point, then a second draw
    // commits the whole sorted curve — again exactly one call.
    await waitFor(() => getByTestId("auto-point-0"));
    fireEvent.pointerDown(svg, { clientX: 150, clientY: 4, button: 0 });
    fireEvent.pointerUp(window, { clientX: 150, clientY: 4 });
    const calls = energyCalls(spy);
    expect(calls).toHaveLength(2);
    const pts = pointsOf(calls[1]);
    // x=150 px → 6000 ticks → snapped to the bar grid → 7680, drawn
    // before its neighbor in x but committed sorted ascending.
    expect(pts).toEqual([
      { tick: 0, value: 0.75 },
      { tick: 7680, value: 0.9 },
    ]);
    for (const p of pts) {
      expect(p.value).toBeGreaterThanOrEqual(0);
      expect(p.value).toBeLessThanOrEqual(1);
    }
    await waitFor(() => getByTestId("auto-point-1"));
  });

  it("dragging a point above the lane clamps the value to 1", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "set_energy_points",
      args: { points: [{ tick: 0, value: 0.5 }] },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // The mirrored point renders: tick 0 → cx 0, value 0.5 → cy 20.
    const pt = getByTestId("auto-point-0");
    expect(pt.getAttribute("cx")).toBe("0");
    expect(pt.getAttribute("cy")).toBe("20");

    // Drag it right and above the lane top — the preview clamps, the
    // release commits once.
    fireEvent.pointerDown(pt, { clientX: 0, clientY: 20, button: 0 });
    fireEvent.pointerMove(window, { clientX: 96, clientY: -40 });
    expect(energyCalls(spy)).toHaveLength(0);
    fireEvent.pointerUp(window, { clientX: 96, clientY: -40 });

    const calls = energyCalls(spy);
    expect(calls).toHaveLength(1);
    expect(pointsOf(calls[0])).toEqual([{ tick: 3840, value: 1 }]);
  });

  it("is read-only during a history preview — gestures dispatch nothing", () => {
    const dispatched: Command[] = [];
    const transport: Transport = {
      dispatch: (c) => {
        dispatched.push(c);
        return Promise.resolve({ ok: true, value: {}, changed: true });
      },
      query: () => Promise.reject(new Error("no queries in this test")),
      onChange: () => () => {},
    };
    const ctx: ProjectContext = {
      project: {
        name: "T",
        tempo_bpm: 120,
        schema_version: 1,
        energy: [{ tick: 0, value: 0.5 }],
      },
      previewing: "3@123",
      can_undo: false,
      can_redo: false,
      project_path: null,
      open_tx_label: null,
      warnings: [],
    };
    const { getByTestId } = render(() => (
      <Playlist transport={transport} context={() => ctx} />
    ));

    const svg = getByTestId("auto-lane-energy");
    expect(svg.classList.contains("readonly")).toBe(true);
    // The mirrored curve still draws — previewing shows the moment.
    expect(getByTestId("auto-point-0")).toBeTruthy();

    // A draw on empty lane space and a drag on the point both bail
    // before a draft or a dispatch.
    fireEvent.pointerDown(svg, { clientX: 24, clientY: 10, button: 0 });
    fireEvent.pointerUp(window, { clientX: 24, clientY: 10 });
    fireEvent.pointerDown(getByTestId("auto-point-0"), {
      clientX: 0,
      clientY: 20,
      button: 0,
    });
    fireEvent.pointerUp(window, { clientX: 96, clientY: 0 });
    expect(dispatched).toHaveLength(0);
  });

  it("drops malformed mirror points and clamps out-of-range values", () => {
    const transport: Transport = {
      dispatch: () => Promise.resolve({ ok: true, value: {}, changed: true }),
      query: () => Promise.reject(new Error("no queries in this test")),
      onChange: () => () => {},
    };
    const ctx: ProjectContext = {
      project: {
        name: "T",
        tempo_bpm: 120,
        schema_version: 1,
        energy: [
          { tick: 3840, value: 1.7 },
          { tick: 1920, value: -0.4 },
          { tick: Number.NaN, value: 0.5 },
          { tick: -5, value: 0.5 },
          // Malformed entries a remote op could carry — they drop out.
          { tick: "x", value: 0.5 } as unknown as {
            tick: number;
            value: number;
          },
          { tick: 480, value: Number.NaN },
        ],
      },
      can_undo: false,
      can_redo: false,
      project_path: null,
      open_tx_label: null,
      warnings: [],
    };
    const { getByTestId, queryByTestId } = render(() => (
      <Playlist transport={transport} context={() => ctx} />
    ));

    // Sorted by tick, values clamped to 0–1: (1920, 0) then (3840, 1).
    const p0 = getByTestId("auto-point-0");
    expect(p0.getAttribute("data-ticks")).toBe("1920");
    expect(p0.getAttribute("data-value")).toBe("0");
    const p1 = getByTestId("auto-point-1");
    expect(p1.getAttribute("data-ticks")).toBe("3840");
    expect(p1.getAttribute("data-value")).toBe("1");
    expect(queryByTestId("auto-point-2")).toBeNull();
  });
});
