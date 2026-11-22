import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import AutomationLane from "./AutomationLane";
import type { AutomationPoint } from "./gen/types";
import type { Command, Transport } from "./transport";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const BAR = 3840;
/** Playlist scale: 96 px per bar → 40 ticks per px. */
const TICKS_PER_PX = 40;
/** Volume lane range — STRIP_VOLUME_MIN/MAX_DB in model.rs. */
const V_MIN = -120;
const V_MAX = 6;

/** A transport that only records dispatches — the commit-on-release
 * assertions count them. */
const mockTransport = () => {
  const dispatched: { cmd: string; args: Record<string, unknown> }[] = [];
  const transport: Transport = {
    dispatch: (c) => {
      dispatched.push(c as { cmd: string; args: Record<string, unknown> });
      return Promise.resolve({ ok: true, value: {}, changed: true });
    },
    query: () => Promise.reject(new Error("no queries in this test")),
    onChange: () => () => {},
  };
  return { transport, dispatched };
};

/** Mount one volume lane standalone. jsdom's getBoundingClientRect
 * returns all zeros, so clientX maps straight to px. */
const mountLane = (initial: AutomationPoint[] = []) => {
  const { transport, dispatched } = mockTransport();
  const [points] = createSignal<AutomationPoint[]>(initial);
  const utils = render(() => (
    <AutomationLane
      transport={transport}
      trackId="track1"
      laneId="lane1"
      points={points}
      min={V_MIN}
      max={V_MAX}
      label="Volume"
      widthTicks={() => 8 * BAR}
      ticksPerPx={TICKS_PER_PX}
      snapTick={(t) => Math.round(t / 40) * 40}
      readOnly={() => false}
      onError={() => {}}
    />
  ));
  return { ...utils, dispatched };
};

describe("automation lane gestures", () => {
  it("adds a point on click and commits exactly one set_automation_points on release", () => {
    const { getByTestId, dispatched } = mountLane();
    const lane = getByTestId("auto-lane-lane1");

    fireEvent.pointerDown(lane, { clientX: 20, clientY: 20, button: 0 });
    // The draft previews the new breakpoint before it commits:
    // x=20 px → 800 ticks (snapped to 40), y=20 → -57 dB.
    const preview = getByTestId("auto-point-0");
    expect(preview.getAttribute("cx")).toBe("20");
    expect(dispatched).toHaveLength(0);

    fireEvent.pointerUp(window, { clientX: 20, clientY: 20 });
    expect(dispatched).toHaveLength(1);
    expect(dispatched[0].cmd).toBe("set_automation_points");
    expect(dispatched[0].args).toEqual({
      track: "track1",
      lane: "lane1",
      points: [{ ticks: 800, value: -57 }],
    });
  });

  it("drag moves a point and commits once on release", () => {
    const { getByTestId, dispatched } = mountLane([{ ticks: 0, value: -57 }]);
    const pt = getByTestId("auto-point-0");
    expect(pt.getAttribute("cx")).toBe("0");
    expect(pt.getAttribute("cy")).toBe("20");

    fireEvent.pointerDown(pt, { clientX: 0, clientY: 20, button: 0 });
    fireEvent.pointerMove(window, { clientX: 48, clientY: -40 });
    // Mid-gesture the preview follows the pointer (clamped to the top
    // of the range) but nothing has been dispatched.
    expect(dispatched).toHaveLength(0);
    fireEvent.pointerUp(window, { clientX: 48, clientY: -40 });

    expect(dispatched).toHaveLength(1);
    expect(dispatched[0].cmd).toBe("set_automation_points");
    expect(dispatched[0].args).toEqual({
      track: "track1",
      lane: "lane1",
      // 48 px → 1920 ticks; the value clamps at the range max 6.
      points: [{ ticks: 1920, value: 6 }],
    });
  });

  it("a press with no move commits nothing", () => {
    const { getByTestId, dispatched } = mountLane([{ ticks: 0, value: -57 }]);
    const pt = getByTestId("auto-point-0");
    fireEvent.pointerDown(pt, { clientX: 0, clientY: 20, button: 0 });
    fireEvent.pointerUp(window, { clientX: 0, clientY: 20 });
    expect(dispatched).toHaveLength(0);
  });

  it("onCommit replaces the set_automation_points dispatch — no trackId needed", () => {
    const { transport, dispatched } = mockTransport();
    const committed: AutomationPoint[][] = [];
    const { getByTestId } = render(() => (
      <AutomationLane
        transport={transport}
        laneId="energy"
        points={() => []}
        min={0}
        max={1}
        label="energy"
        widthTicks={() => 8 * BAR}
        ticksPerPx={TICKS_PER_PX}
        snapTick={(t) => Math.round(t / 40) * 40}
        readOnly={() => false}
        onError={() => {}}
        onCommit={(pts) => committed.push(pts)}
      />
    ));

    const lane = getByTestId("auto-lane-energy");
    fireEvent.pointerDown(lane, { clientX: 20, clientY: 20, button: 0 });
    fireEvent.pointerUp(window, { clientX: 20, clientY: 20 });

    // The commit went to the callback, not the transport: 20 px →
    // 800 ticks, y=20 of the 0–1 range → 0.5.
    expect(dispatched).toHaveLength(0);
    expect(committed).toEqual([[{ ticks: 800, value: 0.5 }]]);
  });

  it("delete removes a point — double-click and Delete key both commit once", () => {
    const { getByTestId, dispatched } = mountLane([
      { ticks: 0, value: -57 },
      { ticks: 3840, value: 0 },
    ]);

    fireEvent.dblClick(getByTestId("auto-point-0"));
    expect(dispatched).toHaveLength(1);
    expect(dispatched[0].args).toEqual({
      track: "track1",
      lane: "lane1",
      points: [{ ticks: 3840, value: 0 }],
    });

    // Delete on the remaining focused point removes it the same way.
    fireEvent.keyDown(getByTestId("auto-point-1"), { key: "Delete" });
    expect(dispatched).toHaveLength(2);
    expect(dispatched[1].args).toEqual({
      track: "track1",
      lane: "lane1",
      points: [{ ticks: 0, value: -57 }],
    });
  });
});

describe("automation lanes in the playlist", () => {
  const dispatch = async (
    transport: FakeTransport,
    cmd: { cmd: string; args: Record<string, unknown> },
  ) => {
    const r = await transport.dispatch(cmd as Command);
    if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
    return r.value as Record<string, unknown>;
  };

  it("the + Automation control docks a picker listing the track's targets, and picking adds the lane", async () => {
    const transport = new FakeTransport();
    const { track_id: track } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: "synth_basic" },
    });
    const { returns } = (
      (await transport.query({ query: "get_context", args: {} })) as {
        project: { returns: { id: string; name: string }[] };
      }
    ).project;

    const { getByTestId, container } = render(() => (
      <App transport={transport} />
    ));
    await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
    await waitFor(() => getByTestId("playlist"));

    fireEvent.click(getByTestId(`track-add-lane-${track}`));
    const picker = await waitFor(() =>
      getByTestId(`track-lane-picker-${track}`),
    );
    expect(picker).toBeTruthy();
    // Strip targets and one send per default return dock inline.
    expect(getByTestId(`lane-target-${track}-volume`)).toBeTruthy();
    expect(getByTestId(`lane-target-${track}-pan`)).toBeTruthy();
    expect(
      getByTestId(`lane-target-${track}-send-${returns[0].id}`),
    ).toBeTruthy();
    // Instrument params land once list_param_descriptors resolves.
    await waitFor(() => getByTestId(`lane-target-${track}-iparam-cutoff_hz`));

    // Picking dispatches add_automation_lane and the lane mounts under
    // the track row. Queries scope to the track element — the energy
    // lane under the ruler is an auto-lane too, but not this track's —
    // and they re-query each time because a mirror update rebuilds the
    // track element.
    fireEvent.click(getByTestId(`lane-target-${track}-volume`));
    const trackLanes = () =>
      getByTestId(`playlist-track-${track}`).querySelectorAll(
        '[data-testid^="auto-lane-"]',
      );
    await waitFor(() => expect(trackLanes()).not.toHaveLength(0));

    // The volume target is taken — the reopened picker no longer
    // offers it, and the lane row carries a remove button.
    fireEvent.click(getByTestId(`track-add-lane-${track}`));
    await waitFor(() => getByTestId(`track-lane-picker-${track}`));
    expect(
      container.querySelector(`[data-testid="lane-target-${track}-volume"]`),
    ).toBeNull();
    const lanes = trackLanes();
    expect(lanes).toHaveLength(1);
    const laneId = lanes[0]
      .getAttribute("data-testid")!
      .slice("auto-lane-".length);
    expect(getByTestId(`lane-remove-${laneId}`)).toBeTruthy();
  });
});
