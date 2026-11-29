/**
 * The energy lane under the playlist ruler (docs/product.md §6.14):
 * the AutomationLane breakpoint editor reused with a 0–1 range, every
 * gesture committing ONE `set_energy_points` (the whole sorted curve)
 * on release — never per point.
 */
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import Playlist from "./Playlist";
import type { ProjectContext } from "./store";
import type { Command, Transport } from "./transport";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);
// The lane is hidden by default; these tests work with it shown.
beforeEach(() => localStorage.setItem("rdaw.energy.shown", "1"));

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
  it("is hidden by default and the toolbar Energy button toggles it", async () => {
    localStorage.removeItem("rdaw.energy.shown");
    const transport = new FakeTransport();
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const toggle = getByTestId("playlist-energy-toggle");
    expect(queryByTestId("energy-lane")).toBeNull();
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(toggle);
    await waitFor(() => getByTestId("energy-lane"));
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(toggle);
    await waitFor(() => expect(queryByTestId("energy-lane")).toBeNull());
  });

  it("shows the empty-lane hint until a point commits", async () => {
    const transport = new FakeTransport();
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);

    // No curve yet — the lane explains itself (pointer-events:none in
    // .pl-energy-empty, so drawing on the svg passes through it).
    const hint = getByTestId("energy-empty-hint");
    expect(hint.classList.contains("pl-energy-empty")).toBe(true);
    expect(hint.textContent).toContain("intensity");
    expect(hint.textContent).toContain("Fill");

    await dispatch(transport, {
      cmd: "set_energy_points",
      args: { points: [{ tick: 0, value: 0.5 }] },
    });
    await waitFor(() => expect(queryByTestId("energy-empty-hint")).toBeNull());
  });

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

describe("playlist Fill from curve button", () => {
  /** A minimal fillable project: one clip track, one section, a curve. */
  const seedFillable = async (transport: FakeTransport) => {
    const tr = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", name: "drums" },
    });
    const track = tr.track_id as string;
    await dispatch(transport, {
      cmd: "set_track_role",
      args: { track, role: "drums" },
    });
    const pat = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, slot: pat.slot_id, start: 0, len: 3840 },
    });
    await dispatch(transport, {
      cmd: "add_section",
      args: { name: "Intro", start: 0, end: 15360 },
    });
    await dispatch(transport, {
      cmd: "set_energy_points",
      args: { points: [{ tick: 0, value: 0.5 }] },
    });
  };

  it("dispatches ONE fill_from_curve then ONE switch_branch to the returned branch", async () => {
    const transport = new FakeTransport();
    await seedFillable(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const btn = getByTestId("energy-fill") as HTMLButtonElement;
    expect(btn.disabled).toBe(false);
    fireEvent.click(btn);

    // The button's dispatches: ONE fill_from_curve immediately followed
    // by ONE switch_branch (later calls are the app's own refreshes —
    // the scrubber re-reads history after the branch switch).
    await waitFor(() =>
      expect(
        spy.mock.calls.map(([c]) => (c as Command).cmd).slice(0, 2),
      ).toEqual(["fill_from_curve", "switch_branch"]),
    );
    const calls = () => spy.mock.calls.map(([c]) => c as Command);
    expect(calls().filter((c) => c.cmd === "fill_from_curve")).toHaveLength(1);
    expect(calls().filter((c) => c.cmd === "switch_branch")).toHaveLength(1);
    const fillResult = (await spy.mock.results[0].value) as {
      ok: true;
      value: { branch_id: string };
    };
    const sw = calls()[1];
    expect((sw.args as { branch: string }).branch).toBe(
      fillResult.value.branch_id,
    );

    // The user lands on the new fill branch so they hear it.
    await waitFor(async () => {
      const ctx = (await transport.query({
        query: "get_context",
        args: {},
      })) as { branch: { name: string } };
      expect(ctx.branch.name).toBe("fill-1");
    });
  });

  it("is disabled until sections AND a curve exist, its title naming the gap", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const fillCalls = () =>
      spy.mock.calls.filter(([c]) => (c as Command).cmd === "fill_from_curve");
    const btn = () => getByTestId("energy-fill") as HTMLButtonElement;

    // No sections, no curve → disabled, the title names the first gap.
    expect(btn().disabled).toBe(true);
    expect(btn().title).toContain("section");

    // Sections but no curve → still disabled, the reason moves on.
    await dispatch(transport, {
      cmd: "add_section",
      args: { name: "Intro", start: 0, end: 15360 },
    });
    await waitFor(() => expect(btn().title).toContain("energy"));
    expect(btn().disabled).toBe(true);

    // Both in place → enabled, the title is the feature tooltip.
    await dispatch(transport, {
      cmd: "set_energy_points",
      args: { points: [{ tick: 0, value: 0.5 }] },
    });
    await waitFor(() => expect(btn().disabled).toBe(false));
    expect(btn().title).toContain("NEW branch");

    // Enabled now — but with no clip track the command's error lands
    // on the playlist error line, not in a popup.
    fireEvent.click(btn());
    await waitFor(() => getByTestId("playlist-error"));
    // Plain language on screen; the raw add_pattern_clip hint stays
    // on the title tooltip.
    expect(getByTestId("playlist-error").textContent).toContain("Couldn't");
    expect(getByTestId("playlist-error").title).toContain("add_pattern_clip");
    expect(fillCalls()).toHaveLength(1);
  });

  it("fill switch failure names the created branch", async () => {
    const dispatched: Command[] = [];
    const transport: Transport = {
      dispatch: (c) => {
        dispatched.push(c);
        if (c.cmd === "fill_from_curve") {
          return Promise.resolve({
            ok: true,
            value: { branch_id: "b1", name: "fill-3", sections: [] },
            changed: false,
          });
        }
        if (c.cmd === "switch_branch") {
          return Promise.resolve({
            ok: false,
            error: {
              code: "tx_open",
              message: "a transaction is still open",
            },
          });
        }
        return Promise.resolve({ ok: true, value: {}, changed: false });
      },
      query: () => Promise.reject(new Error("no queries in this test")),
      onChange: () => () => {},
    };
    // Sections + a curve, not previewing → Fill is enabled.
    const ctx: ProjectContext = {
      project: {
        name: "T",
        tempo_bpm: 120,
        schema_version: 1,
        sections: [{ id: "s1", name: "Intro", start: 0, end: 15360 }],
        energy: [{ tick: 0, value: 0.5 }],
      },
      can_undo: false,
      can_redo: false,
      project_path: null,
      open_tx_label: null,
      warnings: [],
    };
    const { getByTestId } = render(() => (
      <Playlist transport={transport} context={() => ctx} />
    ));

    const btn = getByTestId("energy-fill") as HTMLButtonElement;
    expect(btn.disabled).toBe(false);
    fireEvent.click(btn);

    // The branch was made — only the jump failed, so the error line
    // names it and points at the branch picker.
    await waitFor(() => getByTestId("playlist-error"));
    const error = getByTestId("playlist-error").textContent ?? "";
    expect(error).toContain("Created fill-3");
    expect(error).toContain("branch picker");

    expect(dispatched.filter((c) => c.cmd === "fill_from_curve")).toHaveLength(
      1,
    );
    const switches = dispatched.filter((c) => c.cmd === "switch_branch");
    expect(switches).toHaveLength(1);
    expect((switches[0].args as { branch: string }).branch).toBe("b1");
  });
});
