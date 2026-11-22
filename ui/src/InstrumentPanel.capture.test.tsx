import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";
import type { DispatchResult, Transport } from "./transport";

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

/** One instrument track of the given preset with a pattern whose slot
 * is on the timeline — the take lands in that slot's stack. */
const seedClippedTrack = async (transport: FakeTransport, preset: string) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument", instrument_preset: preset },
  });
  const { slot_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  await dispatch(transport, {
    cmd: "add_pattern_clip",
    args: { track: track_id, slot: slot_id, start: 0 },
  });
  return { trackId: track_id as string, slotId: slot_id as string };
};

interface SlotReply {
  active: number;
  variants: { pattern_id: string; origin: { type: string } | null }[];
}

const getSlot = (transport: FakeTransport, slotId: string) =>
  transport.query({
    query: "get_slot",
    args: { slot: slotId },
  }) as Promise<SlotReply>;

const undoLabels = (transport: FakeTransport) =>
  transport
    .query({ query: "undo_history", args: { limit: 5 } })
    .then((v) => (v as { undo: { label: string }[] }).undo.map((e) => e.label));

describe("instrument panel capture (hum / beatbox)", () => {
  it("Hum on a synth track dispatches one hum_to_notes and lands a new active alternative in one undo step", async () => {
    const transport = new FakeTransport();
    const { trackId, slotId } = await seedClippedTrack(
      transport,
      "synth_basic",
    );
    const before = await getSlot(transport, slotId);
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("capture-hum"));
    expect(utils.queryByTestId("capture-beatbox")).toBeNull();
    // The bars picker defaults to 4.
    expect((utils.getByTestId("capture-bars") as HTMLSelectElement).value).toBe(
      "4",
    );
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(utils.getByTestId("capture-bars"), {
      target: { value: "2" },
    });
    fireEvent.click(utils.getByTestId("capture-start"));

    // The pending status shows synchronously while the command runs.
    expect(utils.getByTestId("capture-status").textContent).toBe(
      "Recording 2 bars…",
    );
    expect(
      (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
    ).toBe(true);

    await waitFor(() =>
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "New alternative added",
      ),
    );
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "hum_to_notes",
      ),
    ).toEqual([
      [
        {
          cmd: "hum_to_notes",
          args: { track: trackId, record_bars: 2, key_snap: true },
        },
      ],
    ]);

    const after = await getSlot(transport, slotId);
    expect(after.variants).toHaveLength(before.variants.length + 1);
    expect(after.active).toBe(after.variants.length - 1);
    expect(after.variants[after.active].origin).toEqual({ type: "hum" });
    expect((await undoLabels(transport))[0]).toBe("Hum to notes");
  });

  it("unchecking Snap to key sends key_snap false in the one hum_to_notes call", async () => {
    const transport = new FakeTransport();
    const { trackId } = await seedClippedTrack(transport, "synth_basic");
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("capture-hum"));

    // Default checked; uncheck before recording.
    const snap = utils.getByTestId("capture-key-snap") as HTMLInputElement;
    expect(snap.checked).toBe(true);
    fireEvent.click(snap);
    expect(snap.checked).toBe(false);

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(utils.getByTestId("capture-start"));

    await waitFor(() =>
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "New alternative added",
      ),
    );
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "hum_to_notes",
      ),
    ).toEqual([
      [
        {
          cmd: "hum_to_notes",
          args: { track: trackId, record_bars: 4, key_snap: false },
        },
      ],
    ]);
  });

  it("Beatbox on a kit track dispatches one beatbox_to_pattern and lands a new active alternative in one undo step", async () => {
    const transport = new FakeTransport();
    const { trackId, slotId } = await seedClippedTrack(
      transport,
      "starter_kit",
    );
    const before = await getSlot(transport, slotId);
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("capture-beatbox"));
    expect(utils.queryByTestId("capture-hum")).toBeNull();
    // Snap to key is hum-only — a kit's beatbox block never shows it.
    expect(utils.queryByTestId("capture-key-snap")).toBeNull();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(utils.getByTestId("capture-bars"), {
      target: { value: "8" },
    });
    fireEvent.click(utils.getByTestId("capture-start"));

    expect(utils.getByTestId("capture-status").textContent).toBe(
      "Recording 8 bars…",
    );
    await waitFor(() =>
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "New alternative added",
      ),
    );
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "beatbox_to_pattern",
      ),
    ).toEqual([
      [
        {
          cmd: "beatbox_to_pattern",
          args: { track: trackId, record_bars: 8 },
        },
      ],
    ]);

    const after = await getSlot(transport, slotId);
    expect(after.variants).toHaveLength(before.variants.length + 1);
    expect(after.active).toBe(after.variants.length - 1);
    expect(after.variants[after.active].origin).toEqual({
      type: "beatbox",
    });
    expect((await undoLabels(transport))[0]).toBe("Beatbox to pattern");
  });

  it("a slicer track shows no capture block — Hum stays on melodic instruments", async () => {
    const transport = new FakeTransport();
    const audio = transport.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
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
      cmd: "create_pattern",
      args: { track: track_id },
    });
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("slicer-view"));

    // The slicer row is for slicing: no Hum, no Beatbox, no bars.
    expect(utils.queryByTestId("capture-hum")).toBeNull();
    expect(utils.queryByTestId("capture-beatbox")).toBeNull();
    expect(utils.queryByTestId("capture-bars")).toBeNull();
    expect(utils.queryByTestId("capture-start")).toBeNull();
  });

  it("on a melodic sampler track the capture block precedes the param strip, so no control hides under it", async () => {
    const transport = new FakeTransport();
    await seedClippedTrack(transport, "sampler_melodic");
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("capture-hum"));
    await waitFor(() => utils.getByTestId("instrument-params"));

    // DOM order: capture-hum before the param strip — the block used
    // to sit after the kind-specific content and its flex:none
    // squeezed the flex:1 content so its controls overflowed
    // underneath (e2e/slicer.spec.ts).
    const capture = utils.getByTestId("capture-hum");
    const params = utils.getByTestId("instrument-params");
    expect(
      capture.compareDocumentPosition(params) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("an audio track shows no capture block", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "audio" },
    });
    // Point the view at the audio track so the panel targets it.
    await dispatch(transport, {
      cmd: "show",
      args: { view: "steps", target: track_id },
    });
    const utils = render(() => <App transport={transport} />);

    await waitFor(() => utils.getByTestId("instrument-audio-hint"));
    expect(utils.queryByTestId("capture-hum")).toBeNull();
    expect(utils.queryByTestId("capture-beatbox")).toBeNull();
    expect(utils.queryByTestId("capture-bars")).toBeNull();
    expect(utils.queryByTestId("capture-start")).toBeNull();
  });

  it("a dispatch error lands as plain text in capture-status, raw on the title", async () => {
    const transport = new FakeTransport();
    await seedClippedTrack(transport, "synth_basic");
    // A transport that fails only hum_to_notes, like the document
    // core's engine_required answer on a bare core.
    const failing: Transport = {
      dispatch: (c, o) =>
        c.cmd === "hum_to_notes"
          ? Promise.resolve<DispatchResult>({
              ok: false,
              error: {
                code: "engine_required",
                message: "hum_to_notes needs the app host",
              },
            })
          : transport.dispatch(c, o),
      query: (q) => transport.query(q),
      onChange: (cb) => transport.onChange(cb),
    };
    const utils = render(() => <App transport={failing} />);
    await waitFor(() => utils.getByTestId("capture-hum"));

    fireEvent.click(utils.getByTestId("capture-start"));

    await waitFor(() =>
      expect(utils.getByTestId("capture-status").textContent).toContain(
        "Couldn't turn the hum into notes.",
      ),
    );
    // The raw tool text stays on the title tooltip, never rendered.
    expect(utils.getByTestId("capture-status").title).toBe(
      "hum_to_notes needs the app host",
    );
    expect(
      (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
    ).toBe(false);
  });
});
