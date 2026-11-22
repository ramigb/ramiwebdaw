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

interface TransportReply {
  playing: boolean;
  recording: { start_tick: number; tracks: string[] } | null;
}

const getTransport = (t: FakeTransport) =>
  t.query({ query: "get_transport", args: {} }) as Promise<TransportReply>;

const callsOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === name);

/**
 * A starter-kit instrument track with a pattern (the piano target),
 * plus an audio track — record-armed when `arm` is true.
 */
const seed = async (opts: { arm?: boolean } = {}) => {
  const transport = new FakeTransport();
  const inst = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: inst.track_id },
  });
  const audio = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "audio" },
  });
  const audioTrack = audio.track_id as string;
  if (opts.arm === true) {
    await dispatch(transport, {
      cmd: "set_track_arm",
      args: { track: audioTrack, arm: true },
    });
  }
  const utils = render(() => <App transport={transport} />);
  // The step grid only renders once the context mirror has loaded —
  // so by now `anyAudioArmed` sees the seeded arm flag.
  await waitFor(() => utils.getByTestId("step-grid"));
  return { transport, audioTrack, ...utils };
};

const recPressed = (getByTestId: (id: string) => HTMLElement) =>
  getByTestId("record-toggle").getAttribute("aria-pressed");

describe("R / Rec audio recording rule", () => {
  it("with an armed audio track, R starts then stops recording and plays no note", async () => {
    const { transport, audioTrack, getByTestId } = await seed({
      arm: true,
    });
    const spy = vi.spyOn(transport, "dispatch");

    // R is a piano key, but armed takes precedence: start_recording
    // goes out and no audition or note write happens.
    fireEvent.keyDown(window, { code: "KeyR", key: "r" });
    expect(callsOf(spy, "start_recording")).toHaveLength(1);
    expect(callsOf(spy, "audition_note")).toHaveLength(0);
    expect(callsOf(spy, "add_notes")).toHaveLength(0);

    // The running take comes from the get_transport mirror — it also
    // drives the Rec button's pressed state.
    await waitFor(() => expect(recPressed(getByTestId)).toBe("true"));
    const t1 = await getTransport(transport);
    expect(t1.recording).toEqual({ start_tick: 0, tracks: [audioTrack] });
    expect(t1.playing).toBe(true);

    // R while recording stops it — again with no note.
    fireEvent.keyDown(window, { code: "KeyR", key: "r" });
    expect(callsOf(spy, "stop_recording")).toHaveLength(1);
    expect(callsOf(spy, "audition_note")).toHaveLength(0);
    await waitFor(() => expect(recPressed(getByTestId)).toBe("false"));
    expect((await getTransport(transport)).recording).toBeNull();
  });

  it("with an armed audio track, R inside an editable control does not record", async () => {
    const { transport, getByTestId } = await seed({ arm: true });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(getByTestId("tempo-input"), {
      code: "KeyR",
      key: "r",
    });
    await Promise.resolve();
    expect(callsOf(spy, "start_recording")).toHaveLength(0);
    expect(callsOf(spy, "audition_note")).toHaveLength(0);
  });

  it("with nothing armed, R stays a piano key (audition_note)", async () => {
    const { transport } = await seed({ arm: false });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyR", key: "r" });
    expect(callsOf(spy, "audition_note")).toHaveLength(1);
    expect(callsOf(spy, "start_recording")).toHaveLength(0);
  });

  it("with nothing armed, the Rec button still toggles piano record mode", async () => {
    const { transport, getByTestId } = await seed({ arm: false });
    const spy = vi.spyOn(transport, "dispatch");

    const rec = getByTestId("record-toggle");
    expect(rec.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(rec);
    expect(rec.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(rec);
    expect(rec.getAttribute("aria-pressed")).toBe("false");
    expect(callsOf(spy, "start_recording")).toHaveLength(0);
  });

  it("with an armed audio track, the Rec button starts and stops recording", async () => {
    const { transport, audioTrack, getByTestId } = await seed({
      arm: true,
    });
    const spy = vi.spyOn(transport, "dispatch");

    const rec = getByTestId("record-toggle");
    expect(rec.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(rec);
    expect(callsOf(spy, "start_recording")).toHaveLength(1);
    await waitFor(() => expect(recPressed(getByTestId)).toBe("true"));

    fireEvent.click(rec);
    expect(callsOf(spy, "stop_recording")).toHaveLength(1);
    await waitFor(() => expect(recPressed(getByTestId)).toBe("false"));
    const t = await getTransport(transport);
    expect(t.recording).toBeNull();
    expect(t.playing).toBe(true); // stop_recording keeps playback

    // Piano record mode stayed off: a key while playing writes nothing.
    fireEvent.keyDown(window, { code: "KeyQ", key: "q" });
    expect(callsOf(spy, "add_notes")).toHaveLength(0);
  });

  it("a rejected start/stop dispatch lands in the command-error line", async () => {
    const { transport, getByTestId } = await seed({ arm: true });
    // A recording started behind the mirror's back (start_recording is
    // changed:false — no onChange, no refresh): the stale mirror makes
    // R dispatch start_recording again, which the core rejects.
    await dispatch(transport, { cmd: "start_recording", args: {} });

    fireEvent.keyDown(window, { code: "KeyR", key: "r" });
    await waitFor(() => {
      const el = getByTestId("tempo-error");
      // Plain-language text; the raw "already recording" detail stays
      // on the title tooltip.
      expect(el.textContent).toContain("start the recording");
      expect(el.title).toContain("already recording");
    });
  });
});
