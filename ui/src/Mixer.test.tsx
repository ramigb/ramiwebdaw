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
    // The master strip carries its stock limiter — shown under its
    // display name once list_effect_kinds lands.
    await waitFor(() =>
      expect(getByTestId("strip-master").textContent).toContain("Limiter"),
    );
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

describe("mixer insert chains", () => {
  interface Fx {
    id: string;
    kind: string;
    params: Record<string, number>;
    bypass: boolean;
    sidechain: string | null;
  }
  const stripFx = async (t: FakeTransport, strip: string): Promise<Fx[]> => {
    const ctx = (await t.query({
      query: "get_context",
      args: {},
    })) as {
      project: {
        tracks: { id: string; strip: { fx: Fx[] } }[];
        returns: { id: string; strip: { fx: Fx[] } }[];
        master: { fx: Fx[] };
      };
    };
    if (strip === "master") return ctx.project.master.fx;
    const track = ctx.project.tracks.find((x) => x.id === strip);
    if (track !== undefined) return track.strip.fx;
    return ctx.project.returns.find((x) => x.id === strip)!.strip.fx;
  };
  const addFx = async (
    transport: FakeTransport,
    track: string,
    kind: string,
  ) => {
    const { effect_id } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind },
    });
    return effect_id as string;
  };
  /** Expand an effect's params: the name button inside `fx-<id>`. */
  const expand = (
    utils: { getByTestId: (id: string) => HTMLElement },
    id: string,
  ) =>
    fireEvent.click(utils.getByTestId(`fx-${id}`).querySelector(".fx-name")!);

  it("the kind picker dispatches add_effect and the effect lands on the strip", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const picker = getByTestId(`fx-add-${track}`) as HTMLSelectElement;
    // list_effect_kinds feeds the options once the query lands.
    await waitFor(() =>
      expect([...picker.options].map((o) => o.value)).toEqual([
        "",
        "eq",
        "reverb",
        "delay",
        "compressor",
        "limiter",
      ]),
    );
    fireEvent.change(picker, { target: { value: "eq" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "add_effect",
      args: { track, kind: "eq" },
    });
    const [fx] = await waitFor(async () => {
      const fx = await stripFx(transport, track);
      expect(fx).toHaveLength(1);
      return fx;
    });
    expect(fx.kind).toBe("eq");
    await waitFor(() => getByTestId(`fx-${fx.id}`));
    // The picker resets to its placeholder after the pick.
    expect(picker.value).toBe("");
  });

  it("params expand inline; a drag dispatches one set_effect_param on release; double-click resets", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const fx = await addFx(transport, track, "eq");
    const utils = await renderMixer(transport);
    const { getByTestId, queryByTestId } = utils;

    // Collapsed: no param sliders until the effect is selected.
    expect(queryByTestId(`fx-param-${fx}-hpf_hz`)).toBeNull();
    expand(utils, fx);
    // The param rows appear once list_effect_kinds lands.
    await waitFor(() => getByTestId(`fx-param-${fx}-hpf_hz`));
    const slider = getByTestId(`fx-param-${fx}-hpf_hz`) as HTMLInputElement;
    const spy = vi.spyOn(transport, "dispatch");
    const sets = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_effect_param",
      );

    fireEvent.input(slider, { target: { value: "80" } });
    fireEvent.input(slider, { target: { value: "100" } });
    // Preview only — nothing committed mid-gesture.
    expect(sets()).toHaveLength(0);
    fireEvent.pointerUp(slider);
    expect(sets()).toHaveLength(1);
    expect(sets()[0][0]).toEqual({
      cmd: "set_effect_param",
      args: { track, effect: fx, param: "hpf_hz", value: 100 },
    });
    await waitFor(async () => {
      const [e] = await stripFx(transport, track);
      expect(e.params.hpf_hz).toBe(100);
    });

    // The mirror refresh re-creates the row — re-acquire the slider.
    const slider2 = getByTestId(`fx-param-${fx}-hpf_hz`) as HTMLInputElement;
    // Double-click resets to the descriptor default (20) as one command.
    fireEvent.dblClick(slider2);
    expect(sets()).toHaveLength(2);
    expect(sets()[1][0]).toEqual({
      cmd: "set_effect_param",
      args: { track, effect: fx, param: "hpf_hz", value: 20 },
    });
    await waitFor(async () => {
      const [e] = await stripFx(transport, track);
      expect(e.params.hpf_hz).toBe(20);
    });

    // pointercancel drops the preview without a dispatch.
    const slider3 = getByTestId(`fx-param-${fx}-hpf_hz`) as HTMLInputElement;
    fireEvent.input(slider3, { target: { value: "500" } });
    fireEvent.pointerCancel(slider3);
    expect(sets()).toHaveLength(2);
  });

  it("bypass toggles, ↑/↓ move reorders, × removes — each one command", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const eq = await addFx(transport, track, "eq");
    const delay = await addFx(transport, track, "delay");
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`fx-bypass-${eq}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_effect_bypass",
      args: { track, effect: eq, bypass: true },
    });
    await waitFor(() =>
      expect(getByTestId(`fx-bypass-${eq}`).getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );

    // ↑ on the second effect moves it to index 0.
    fireEvent.click(getByTestId(`fx-up-${delay}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "move_effect",
      args: { track, effect: delay, index: 0 },
    });
    await waitFor(async () => {
      const fx = await stripFx(transport, track);
      expect(fx.map((e) => e.id)).toEqual([delay, eq]);
    });
    // Now delay is first: its ↑ is disabled, ↓ moves it back to 1.
    await waitFor(() =>
      expect(
        (getByTestId(`fx-up-${delay}`) as HTMLButtonElement).disabled,
      ).toBe(true),
    );
    fireEvent.click(getByTestId(`fx-down-${delay}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "move_effect",
      args: { track, effect: delay, index: 1 },
    });

    fireEvent.click(getByTestId(`fx-remove-${delay}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "remove_effect",
      args: { track, effect: delay },
    });
    await waitFor(() => expect(queryByTestId(`fx-${delay}`)).toBeNull());
    const fx = await stripFx(transport, track);
    expect(fx.map((e) => e.id)).toEqual([eq]);
  });

  it("a 9th add shows the max-8 error inline on the strip", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    for (let i = 0; i < 8; i++) {
      await addFx(transport, track, "eq");
    }
    const { getByTestId } = await renderMixer(transport);

    const picker = getByTestId(`fx-add-${track}`) as HTMLSelectElement;
    await waitFor(() => expect(picker.options.length).toBeGreaterThan(1));
    fireEvent.change(picker, {
      target: { value: "reverb" },
    });
    await waitFor(() => getByTestId(`strip-error-${track}`));
    expect(getByTestId(`strip-error-${track}`).textContent).toContain(
      "8 effects",
    );
    // A successful dispatch clears the strip error.
    const first = (await stripFx(transport, track))[0].id;
    fireEvent.click(getByTestId(`fx-remove-${first}`));
    await waitFor(() =>
      expect(
        document.querySelector(`[data-testid="strip-error-${track}"]`),
      ).toBeNull(),
    );
  });

  it("a compressor's sidechain select dispatches set_compressor_sidechain; a cycle shows the error inline", async () => {
    const transport = new FakeTransport();
    const kick = await addTrack(transport, "Kick");
    const bass = await addTrack(transport, "Bass");
    const comp = await addFx(transport, bass, "compressor");
    const utils = await renderMixer(transport);
    const { getByTestId } = utils;
    expand(utils, comp);

    const picker = getByTestId(`fx-sidechain-${comp}`) as HTMLSelectElement;
    // Tracks only — returns and "master" are not options.
    expect([...picker.options].map((o) => o.value)).toEqual(["", kick, bass]);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(picker, { target: { value: kick } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_compressor_sidechain",
      args: { track: bass, effect: comp, source: kick },
    });
    await waitFor(async () => {
      const [e] = await stripFx(transport, bass);
      expect(e.sidechain).toBe(kick);
    });

    // The strip's own track would close a cycle — the core's
    // sidechain_cycle error lands inline on the strip.
    fireEvent.change(picker, { target: { value: bass } });
    await waitFor(() => getByTestId(`strip-error-${bass}`));
    expect(getByTestId(`strip-error-${bass}`).textContent).toContain("cycle");
    const [e] = await stripFx(transport, bass);
    expect(e.sidechain).toBe(kick);
  });

  it("undo restores a removed effect and its sidechain", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "A");
    const b = await addTrack(transport, "B");
    const comp = await addFx(transport, a, "compressor");
    await dispatch(transport, {
      cmd: "set_compressor_sidechain",
      args: { track: a, effect: comp, source: b },
    });
    const { getByTestId, queryByTestId } = await renderMixer(transport);

    fireEvent.click(getByTestId(`fx-remove-${comp}`));
    await waitFor(() => expect(queryByTestId(`fx-${comp}`)).toBeNull());

    await dispatch(transport, { cmd: "undo", args: {} });
    await waitFor(() => getByTestId(`fx-${comp}`));
    const [e] = await stripFx(transport, a);
    expect(e.kind).toBe("compressor");
    expect(e.sidechain).toBe(b);
  });

  it("the stock Reverb/Delay returns and master Limiter show their params", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = await renderMixer(transport);
    const utils = { getByTestId };
    const { returns } = (await context(transport)).project;

    const reverb = (await stripFx(transport, returns[0].id))[0];
    expand(utils, reverb.id);
    await waitFor(() => getByTestId(`fx-param-${reverb.id}-size`));
    getByTestId(`fx-param-${reverb.id}-mix`);

    const delay = (await stripFx(transport, returns[1].id))[0];
    expand(utils, delay.id);
    await waitFor(() => getByTestId(`fx-param-${delay.id}-sync`));
    getByTestId(`fx-param-${delay.id}-feedback`);

    const limiter = (await stripFx(transport, "master"))[0];
    expand(utils, limiter.id);
    await waitFor(() => getByTestId(`fx-param-${limiter.id}-ceiling_db`));
  });
});
