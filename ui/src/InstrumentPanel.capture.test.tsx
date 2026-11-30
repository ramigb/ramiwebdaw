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

const callsOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === name);

const queriesOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([q]) => (q as { query?: string }).query === name);

describe("hum onboarding + input meter", () => {
  it("a first-time user without the hum model sees a Download step, then the Hum button", async () => {
    const transport = new FakeTransport({ humModel: false });
    await seedClippedTrack(transport, "synth_basic");
    const utils = render(() => <App transport={transport} />);
    const hint = await waitFor(() => utils.getByTestId("capture-model-hint"));
    expect(hint.textContent).toContain("Download it once");
    expect(utils.queryByTestId("capture-start")).toBeNull();
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(utils.getByTestId("capture-download-model"));
    expect(callsOf(spy, "download_model")).toEqual([
      [{ cmd: "download_model", args: { name: "basic-pitch" } }],
    ]);
    await waitFor(() => utils.getByTestId("capture-start"));
    expect(utils.queryByTestId("capture-model-hint")).toBeNull();
  });

  it("a failed hum model download says why; no runtime says so instead of offering a download", async () => {
    const transport = new FakeTransport({ humModel: false });
    await seedClippedTrack(transport, "synth_basic");
    const status = transport.query.bind(transport);
    let downloads = 0;
    let runtime = true;
    vi.spyOn(transport, "query").mockImplementation(async (q) => {
      const v = await status(q);
      if ((q as { query?: string }).query !== "ml_status") return v;
      const s = v as { models: { name: string }[] };
      return {
        ...s,
        runtime_available: runtime,
        models: s.models.map((m) =>
          m.name !== "basic-pitch"
            ? m
            : downloads === 0
              ? { ...m, ready: false }
              : { ...m, ready: false, downloading: false, error: "checksum mismatch" },
        ),
      };
    });
    vi.spyOn(transport, "dispatch").mockImplementation(async (c) => {
      if ((c as { cmd?: string }).cmd === "download_model") {
        downloads++;
        return { ok: true, value: { status: "downloading" }, changed: false } as DispatchResult;
      }
      throw new Error("unexpected dispatch");
    });
    const utils = render(() => <App transport={transport} />);
    fireEvent.click(await waitFor(() => utils.getByTestId("capture-download-model")));
    await waitFor(() => expect(utils.getByTestId("capture-status").textContent).toMatch(/download the hum model/i));
    expect(utils.getByTestId("capture-download-model")).toBeTruthy();
    cleanup();

    runtime = false;
    const u2 = render(() => <App transport={transport} />);
    await waitFor(() => expect(u2.getByTestId("capture-model-hint").textContent).toContain("no AI runtime"));
    expect(u2.queryByTestId("capture-download-model")).toBeNull();
  });

  it("shows the live input level while recording, and says when it hears nothing", async () => {
    const transport = new FakeTransport();
    await seedClippedTrack(transport, "synth_basic");
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("capture-start"));
    fireEvent.click(utils.getByTestId("capture-start"));
    const meter = await waitFor(() => utils.getByTestId("capture-meter"));
    await waitFor(() => expect(meter.getAttribute("aria-valuenow")).toBe("-12"));
    expect(utils.queryByTestId("capture-quiet")).toBeNull();
    cleanup();

    // A silent mic: the take says so after the first bar.
    const quiet = new FakeTransport();
    await seedClippedTrack(quiet, "synth_basic");
    const query = quiet.query.bind(quiet);
    vi.spyOn(quiet, "query").mockImplementation(async (q) => {
      const v = await query(q);
      return (q as { query?: string }).query === "job_status" && (v as { state?: string }).state === "running"
        ? { ...(v as object), input_peak_db: -90 }
        : v;
    });
    const u2 = render(() => <App transport={quiet} />);
    fireEvent.click(await waitFor(() => u2.getByTestId("capture-start")));
    await waitFor(() => u2.getByTestId("capture-quiet"), { timeout: 3000 });
  });
});

describe("instrument panel capture (hum / beatbox)", () => {
  it("Hum on a synth track starts a capture job; polls count bars until the take lands — one undo step", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      const { trackId, slotId } = await seedClippedTrack(
        transport,
        "synth_basic",
      );
      const before = await getSlot(transport, slotId);
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-hum"));
      expect(utils.queryByTestId("capture-beatbox")).toBeNull();
      // The bars picker defaults to 4.
      expect(
        (utils.getByTestId("capture-bars") as HTMLSelectElement).value,
      ).toBe("4");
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

      // The job starts: the status counts bars and the docked Stop
      // shows while the take runs.
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording bar 1 of 2…",
        ),
      );
      await vi.waitFor(() => utils.getByTestId("capture-stop"));
      expect(
        (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
      ).toBe(true);

      // Bar 2 records, then the model step, then the landing.
      await vi.advanceTimersByTimeAsync(250);
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "Recording bar 2 of 2…",
      );
      await vi.advanceTimersByTimeAsync(250);
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "Got it — turning it into notes, this takes a few seconds…",
      );
      expect(
        utils.getByTestId("capture-status").classList.contains("processing"),
      ).toBe(true);
      await vi.advanceTimersByTimeAsync(250);
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "New alternative added",
      );
      expect(utils.queryByTestId("capture-stop")).toBeNull();
      expect(
        (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
      ).toBe(false);

      expect(callsOf(spy, "hum_to_notes")).toEqual([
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
    } finally {
      vi.useRealTimers();
    }
  });

  it("unchecking Snap to key sends key_snap false in the one hum_to_notes call", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      const { trackId } = await seedClippedTrack(transport, "synth_basic");
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-hum"));

      // Default checked; uncheck before recording.
      const snap = utils.getByTestId("capture-key-snap") as HTMLInputElement;
      expect(snap.checked).toBe(true);
      fireEvent.click(snap);
      expect(snap.checked).toBe(false);

      const spy = vi.spyOn(transport, "dispatch");
      fireEvent.click(utils.getByTestId("capture-start"));

      // Four bars: 4 running polls + the landing poll.
      await vi.waitFor(() => utils.getByTestId("capture-stop"));
      await vi.advanceTimersByTimeAsync(250 * 5);
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "New alternative added",
        ),
      );
      expect(callsOf(spy, "hum_to_notes")).toEqual([
        [
          {
            cmd: "hum_to_notes",
            args: { track: trackId, record_bars: 4, key_snap: false },
          },
        ],
      ]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("Beatbox on a kit track starts a capture job and lands a new active alternative in one undo step", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      const { trackId, slotId } = await seedClippedTrack(
        transport,
        "starter_kit",
      );
      const before = await getSlot(transport, slotId);
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-beatbox"));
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
      // 8 recorded bars + the landing poll.
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording bar 1 of 8…",
        ),
      );
      await vi.advanceTimersByTimeAsync(250 * 9);
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "New alternative added",
        ),
      );
      expect(callsOf(spy, "beatbox_to_pattern")).toEqual([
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
    } finally {
      vi.useRealTimers();
    }
  });

  it("the docked Stop sends ONE cancel_job and the status says nothing was added", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      const { slotId } = await seedClippedTrack(transport, "synth_basic");
      const before = await getSlot(transport, slotId);
      const undoBefore = (await undoLabels(transport)).length;
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-hum"));
      fireEvent.change(utils.getByTestId("capture-bars"), {
        target: { value: "8" },
      });
      const spy = vi.spyOn(transport, "dispatch");
      fireEvent.click(utils.getByTestId("capture-start"));

      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording bar 1 of 8…",
        ),
      );
      const stop = utils.getByTestId("capture-stop") as HTMLButtonElement;
      expect(stop.getAttribute("aria-label")).toBe("Stop recording hum");

      fireEvent.click(stop);
      // The button latches off and ONE cancel_job carries the take's id.
      await vi.waitFor(() => expect(stop.disabled).toBe(true));
      await vi.waitFor(() =>
        expect(callsOf(spy, "cancel_job")).toHaveLength(1),
      );
      const cancelArgs = callsOf(spy, "cancel_job")[0][0] as {
        args: { job_id: string };
      };
      expect(cancelArgs.args.job_id).toMatch(/^capture-/);

      // The next poll reports cancelled — the note docks and the
      // block is ready for another take.
      await vi.advanceTimersByTimeAsync(250);
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording stopped. Nothing was added.",
        ),
      );
      expect(utils.queryByTestId("capture-stop")).toBeNull();
      expect(
        (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
      ).toBe(false);
      // Still ONE cancel_job — the take reports its end through the
      // poll, not through a second click.
      expect(callsOf(spy, "cancel_job")).toHaveLength(1);

      // Nothing landed and no undo step was recorded.
      const after = await getSlot(transport, slotId);
      expect(after.variants).toHaveLength(before.variants.length);
      expect(await undoLabels(transport)).toHaveLength(undoBefore);
    } finally {
      vi.useRealTimers();
    }
  });

  it("the job poll stops after the take ends and after the panel unmounts", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      await seedClippedTrack(transport, "synth_basic");
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-hum"));
      fireEvent.change(utils.getByTestId("capture-bars"), {
        target: { value: "1" },
      });
      const querySpy = vi.spyOn(transport, "query");

      fireEvent.click(utils.getByTestId("capture-start"));
      await vi.waitFor(() => utils.getByTestId("capture-stop"));
      // One bar + the landing poll → done.
      await vi.advanceTimersByTimeAsync(250 * 2);
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "New alternative added",
        ),
      );
      // No more polls after the terminal state.
      const afterDone = queriesOf(querySpy, "job_status").length;
      await vi.advanceTimersByTimeAsync(2000);
      expect(queriesOf(querySpy, "job_status").length).toBe(afterDone);

      // A running take's timer dies with the panel: unmount mid-take
      // stops the polls — nothing lands in the fake either.
      fireEvent.change(utils.getByTestId("capture-bars"), {
        target: { value: "8" },
      });
      fireEvent.click(utils.getByTestId("capture-start"));
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording bar 1 of 8…",
        ),
      );
      const running = queriesOf(querySpy, "job_status").length;
      utils.unmount();
      await vi.advanceTimersByTimeAsync(2000);
      expect(queriesOf(querySpy, "job_status").length).toBe(running);
    } finally {
      vi.useRealTimers();
    }
  });

  it("switching tracks mid-take keeps the running status + Stop, named for the take's track — no second take", async () => {
    vi.useFakeTimers();
    try {
      const transport = new FakeTransport();
      const first = await seedClippedTrack(transport, "synth_basic");
      const second = await seedClippedTrack(transport, "synth_basic");
      const utils = render(() => <App transport={transport} />);
      await vi.waitFor(() => utils.getByTestId("capture-hum"));
      const spy = vi.spyOn(transport, "dispatch");

      fireEvent.click(utils.getByTestId("capture-start"));
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording bar 1 of 4…",
        ),
      );

      // Move the panel to the second track: the take runs on, the
      // line names its own track, and Stop stays reachable.
      await dispatch(transport, {
        cmd: "show",
        args: { view: "steps", target: second.trackId },
      });
      await vi.waitFor(() =>
        expect(utils.getByTestId("instrument-track").textContent).toBe(
          "Synth 2",
        ),
      );
      expect(utils.getByTestId("capture-status").textContent).toBe(
        "Recording bar 1 of 4 on Synth…",
      );
      await vi.waitFor(() => utils.getByTestId("capture-stop"));
      expect(
        (utils.getByTestId("capture-start") as HTMLButtonElement).disabled,
      ).toBe(true);

      // Stop from the other track still ends THIS take — one
      // cancel_job, and nothing lands.
      fireEvent.click(utils.getByTestId("capture-stop"));
      await vi.advanceTimersByTimeAsync(250);
      await vi.waitFor(() =>
        expect(utils.getByTestId("capture-status").textContent).toBe(
          "Recording stopped on Synth. Nothing was added.",
        ),
      );
      expect(callsOf(spy, "cancel_job")).toHaveLength(1);
      expect(callsOf(spy, "hum_to_notes")).toHaveLength(1);
      expect((await getSlot(transport, first.slotId)).variants).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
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
