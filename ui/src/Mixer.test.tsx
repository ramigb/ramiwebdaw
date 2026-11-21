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

const addTrack = async (transport: FakeTransport, name?: string) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument", ...(name !== undefined ? { name } : {}) },
  });
  return track_id as string;
};

interface Ctx {
  project: {
    tracks: {
      id: string;
      name: string;
      strip: { volume_db: number; sends: Record<string, number> };
    }[];
    returns: { id: string; name: string }[];
    master: { volume_db: number; fx: { kind: string }[] };
  };
}
const context = (t: FakeTransport) =>
  t.query({ query: "get_context", args: { full: true } }) as Promise<Ctx>;

/** Render the app and open the mixer through the `show` command — the
 * same path F9 takes. */
const renderMixer = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "mixer" } });
  await waitFor(() => utils.getByTestId("mixer"));
  return utils;
};

describe("mixer view", () => {
  it("F9 opens the mixer via show {view:'mixer'} and focuses it", async () => {
    const transport = new FakeTransport();
    await addTrack(transport);
    const utils = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { key: "F9" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "mixer" },
    });
    await waitFor(() => utils.getByTestId("mixer"));
    await waitFor(() =>
      expect(document.activeElement).toBe(utils.getByTestId("mixer")),
    );
  });

  it("shows one strip per track, then the two default returns, then master", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "Bass");
    const b = await addTrack(transport, "Keys");
    const { getByTestId, container } = await renderMixer(transport);

    const { returns } = (await context(transport)).project;
    expect(returns.map((r) => r.name)).toEqual(["Reverb", "Delay"]);

    const order = [...container.querySelectorAll("[data-testid^='strip-']")]
      .map((el) => el.getAttribute("data-testid"))
      .filter((id) => !/^(strip-(volume|pan|mute|solo|fx)-)/.test(id ?? ""));
    expect(order).toEqual([
      `strip-${a}`,
      `strip-${b}`,
      `strip-${returns[0].id}`,
      `strip-${returns[1].id}`,
      "strip-master",
    ]);
    expect(getByTestId(`strip-${returns[0].id}`).textContent).toContain(
      "Reverb",
    );
    expect(getByTestId(`strip-${returns[1].id}`).textContent).toContain(
      "Delay",
    );
    // The master strip carries its stock limiter.
    expect(getByTestId("strip-master").textContent).toContain("limiter");
  });

  it("dragging a fader previews locally and dispatches exactly one set_track_volume on release", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const volumes = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_track_volume",
      );

    const fader = getByTestId(`strip-volume-${track}`) as HTMLInputElement;
    fireEvent.input(fader, { target: { value: "-6" } });
    fireEvent.input(fader, { target: { value: "-12" } });
    // Preview only — nothing committed mid-gesture.
    expect(volumes()).toHaveLength(0);

    fireEvent.pointerUp(fader);
    expect(volumes()).toHaveLength(1);
    expect(volumes()[0][0]).toEqual({
      cmd: "set_track_volume",
      args: { track, volume_db: -12 },
    });
    // The mirror drives the readout after the dispatch lands.
    await waitFor(() =>
      expect(getByTestId(`strip-${track}`).textContent).toContain("-12.0 dB"),
    );
  });

  it("double-clicking a fader resets to 0 dB as one command", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    await dispatch(transport, {
      cmd: "set_track_volume",
      args: { track, volume_db: -9 },
    });
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`strip-volume-${track}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_volume",
      args: { track, volume_db: 0 },
    });
    await waitFor(() =>
      expect(getByTestId(`strip-${track}`).textContent).toContain("0.0 dB"),
    );
  });

  it("mute and solo dispatch the track commands on track strips only", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const { returns } = (await context(transport)).project;

    fireEvent.click(getByTestId(`strip-mute-${track}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_mute",
      args: { track, mute: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`strip-mute-${track}`).getAttribute("aria-pressed"),
      ).toBe("true"),
    );

    fireEvent.click(getByTestId(`strip-solo-${track}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_solo",
      args: { track, solo: true },
    });

    // No command targets return/master strip mute or solo — no buttons.
    expect(queryByTestId(`strip-mute-${returns[0].id}`)).toBeNull();
    expect(queryByTestId("strip-mute-master")).toBeNull();
    expect(queryByTestId("strip-solo-master")).toBeNull();
  });

  it("a send slider dispatches one set_send on release; double-click removes the send", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;
    const reverb = returns[0].id;
    const spy = vi.spyOn(transport, "dispatch");
    const sends = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_send",
      );

    const slider = getByTestId(`send-${track}-${reverb}`) as HTMLInputElement;
    fireEvent.input(slider, { target: { value: "-12" } });
    expect(sends()).toHaveLength(0);
    fireEvent.pointerUp(slider);
    expect(sends()).toHaveLength(1);
    expect(sends()[0][0]).toEqual({
      cmd: "set_send",
      args: { track, return_id: reverb, level_db: -12 },
    });

    // Returns and master have no sends section — only tracks send.
    const strip = getByTestId(`strip-${reverb}`);
    expect(strip.querySelectorAll(".strip-send")).toHaveLength(0);

    // Double-click removes the send through level_db:null.
    await waitFor(() =>
      expect(
        (getByTestId(`send-${track}-${reverb}`) as HTMLInputElement).value,
      ).toBe("-12"),
    );
    fireEvent.dblClick(getByTestId(`send-${track}-${reverb}`));
    expect(sends()).toHaveLength(2);
    expect(sends()[1][0]).toEqual({
      cmd: "set_send",
      args: { track, return_id: reverb, level_db: null },
    });
    await waitFor(() => {
      const ctx = (getByTestId(`send-${track}-${reverb}`) as HTMLInputElement)
        .value;
      expect(ctx).toBe("-120");
    });
  });

  it("add_return adds a bus strip; remove_return needs a second click and drops it", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(getByTestId("add-return-name"), {
      target: { value: "Chamber" },
    });
    fireEvent.click(getByTestId("add-return"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "add_return",
      args: { name: "Chamber" },
    });
    const rid = (await context(transport)).project.returns.find(
      (r) => r.name === "Chamber",
    )!.id;
    await waitFor(() => getByTestId(`strip-${rid}`));
    expect(getByTestId(`strip-${rid}`).textContent).toContain("Chamber");
    // The new bus shows up as a send target on track strips.
    expect(getByTestId(`send-${track}-${rid}`)).toBeTruthy();

    // First click arms; second click dispatches remove_return.
    fireEvent.click(getByTestId(`remove-return-${rid}`));
    expect(queryByTestId(`strip-${rid}`)).toBeTruthy();
    fireEvent.click(getByTestId(`remove-return-${rid}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "remove_return",
      args: { return_id: rid },
    });
    await waitFor(() => expect(queryByTestId(`strip-${rid}`)).toBeNull());
  });

  it("undo restores a fader move and a removed return", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;
    const reverb = returns[0].id;

    fireEvent.input(getByTestId(`strip-volume-${track}`), {
      target: { value: "-6" },
    });
    fireEvent.pointerUp(getByTestId(`strip-volume-${track}`));
    await waitFor(() =>
      expect(getByTestId(`strip-${track}`).textContent).toContain("-6.0 dB"),
    );

    await dispatch(transport, { cmd: "undo", args: {} });
    await waitFor(() =>
      expect(getByTestId(`strip-${track}`).textContent).toContain("0.0 dB"),
    );

    // Remove the stock Reverb return, then undo restores the bus.
    fireEvent.click(getByTestId(`remove-return-${reverb}`));
    fireEvent.click(getByTestId(`remove-return-${reverb}`));
    await waitFor(() => expect(queryByTestId(`strip-${reverb}`)).toBeNull());
    await dispatch(transport, { cmd: "undo", args: {} });
    await waitFor(() => getByTestId(`strip-${reverb}`));
    expect(getByTestId(`strip-${reverb}`).textContent).toContain("Reverb");
  });
});
