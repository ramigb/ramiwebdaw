import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import Mixer, { dbToFader, faderToDb } from "./Mixer";
import { bindPeers, inSession, peerColor, pollPeers } from "./peers";
import { createMirror } from "./store";
import { FakeTransport } from "./transport/fake";

afterEach(() => {
  cleanup();
  delete (document as Partial<Document>).elementFromPoint;
  // The peers store is module-level — drop any session a test bound.
  bindPeers(null);
});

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
      .filter(
        (id) => !/^(strip-(volume|pan|mute|solo|fx|meter|select)-)/.test(id ?? ""),
      );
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

  it("clicking a track strip selects it in core view state; clicking again clears the selection", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "Bass");
    const { getByTestId } = await renderMixer(transport);

    fireEvent.click(getByTestId(`strip-select-${track}`));
    // Context updates re-parse the strip rows, so re-query the button
    // instead of holding a node the For loop may have replaced.
    await waitFor(() =>
      expect(
        getByTestId(`strip-select-${track}`).getAttribute("aria-pressed"),
      ).toBe("true"),
    );
    expect(getByTestId(`strip-${track}`).hasAttribute("data-selected")).toBe(
      true,
    );
    let ctx = (await transport.query({
      query: "get_context",
      args: {},
    })) as { view?: { selection?: string[] } };
    expect(ctx.view?.selection).toEqual([track]);

    fireEvent.click(getByTestId(`strip-select-${track}`));
    await waitFor(() =>
      expect(
        getByTestId(`strip-select-${track}`).getAttribute("aria-pressed"),
      ).toBe("false"),
    );
    ctx = (await transport.query({
      query: "get_context",
      args: {},
    })) as { view?: { selection?: string[] } };
    expect(ctx.view?.selection).toEqual([]);

    // Empty strip space selects too — controls inside the strip keep
    // their own click behavior.
    fireEvent.click(getByTestId(`strip-${track}`));
    await waitFor(() =>
      expect(
        getByTestId(`strip-select-${track}`).getAttribute("aria-pressed"),
      ).toBe("true"),
    );
  });

  const pointer = (type: string, x: number, y: number, shiftKey = false) =>
    new MouseEvent(type, {
      clientX: x,
      clientY: y,
      button: 0,
      shiftKey,
    }) as PointerEvent;

  const dragFx = (
    name: Element,
    target: HTMLElement,
    from: { x: number; y: number },
    to: { x: number; y: number },
    shiftKey = false,
  ) => {
    document.elementFromPoint = vi.fn(() => target);
    fireEvent.pointerDown(name, {
      clientX: from.x,
      clientY: from.y,
      button: 0,
    });
    window.dispatchEvent(pointer("pointermove", to.x, to.y, shiftKey));
    window.dispatchEvent(pointer("pointerup", to.x, to.y, shiftKey));
    // A real pointer drag ends in one click, which the drag helper
    // suppresses. jsdom doesn't synthesize it, so dispatch it here —
    // otherwise the one-shot suppressor would swallow the next test's click.
    window.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  };

  it("dragging an effect onto another track moves it there with one move_effect command", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "Bass");
    const b = await addTrack(transport, "Keys");
    const { effect_id: eqId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track: a, kind: "eq" },
    });
    const eq = eqId as string;
    await dispatch(transport, {
      cmd: "add_effect",
      args: { track: b, kind: "reverb" },
    });
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const name = getByTestId(`fx-${eq}`).querySelector(".fx-name");
    expect(name).not.toBeNull();
    dragFx(
      name!,
      getByTestId(`fx-chain-${b}`),
      { x: 0, y: 0 },
      { x: 40, y: 30 },
    );

    await waitFor(() => {
      expect(
        getByTestId(`fx-chain-${b}`).querySelector(`[data-testid='fx-${eq}']`),
      ).not.toBeNull();
    });
    expect(
      getByTestId(`fx-chain-${a}`).querySelector(`[data-testid='fx-${eq}']`),
    ).toBeNull();
    const moves = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "move_effect",
    );
    expect(moves).toHaveLength(1);
    expect(moves[0][0]).toEqual({
      cmd: "move_effect",
      args: { track: a, effect: eq, to_track: b, index: 1 },
    });
  });

  it("shift-dragging an effect onto another track copies it and leaves the source", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "Bass");
    const b = await addTrack(transport, "Keys");
    const { effect_id: eqId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track: a, kind: "eq" },
    });
    const eq = eqId as string;
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const name = getByTestId(`fx-${eq}`).querySelector(".fx-name");
    expect(name).not.toBeNull();
    dragFx(
      name!,
      getByTestId(`fx-chain-${b}`),
      { x: 0, y: 0 },
      { x: 40, y: 30 },
      true,
    );

    await waitFor(() => {
      const copies = getByTestId(`fx-chain-${b}`).querySelectorAll(".fx");
      expect(copies.length).toBe(1);
    });
    expect(
      getByTestId(`fx-chain-${a}`).querySelector(`[data-testid='fx-${eq}']`),
    ).not.toBeNull();
    const moves = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "move_effect",
    );
    expect(moves).toHaveLength(1);
    expect(moves[0][0]).toEqual({
      cmd: "move_effect",
      args: { track: a, effect: eq, to_track: b, index: 0, copy: true },
    });
  });

  it("dragging an effect lower in the same chain reorders it", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "Bass");
    const { effect_id: eqId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "eq" },
    });
    const { effect_id: reverbId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "reverb" },
    });
    const eq = eqId as string;
    const reverb = reverbId as string;
    const { getByTestId } = await renderMixer(transport);

    const chain = () =>
      [...getByTestId(`fx-chain-${track}`).querySelectorAll("[data-fx-slot]")]
        .map((el) => el.getAttribute("data-testid"));
    expect(chain()).toEqual([`fx-${eq}`, `fx-${reverb}`]);

    const name = getByTestId(`fx-${eq}`).querySelector(".fx-name");
    expect(name).not.toBeNull();
    dragFx(
      name!,
      getByTestId(`fx-chain-${track}`),
      { x: 0, y: 0 },
      { x: 4, y: 30 },
    );

    await waitFor(() =>
      expect(chain()).toEqual([`fx-${reverb}`, `fx-${eq}`]),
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
    const previews = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "preview_param",
      );

    const fader = getByTestId(`strip-volume-${track}`) as HTMLInputElement;
    fireEvent.input(fader, { target: { value: String(dbToFader(-6)) } });
    fireEvent.input(fader, { target: { value: String(dbToFader(-12)) } });
    // Preview only — nothing committed mid-gesture, but the engine fast
    // path hears the first throttled move immediately.
    expect(volumes()).toHaveLength(0);
    expect(previews().length).toBeGreaterThan(0);
    expect(previews()[0][0]).toEqual({
      cmd: "preview_param",
      args: {
        target: { kind: "track_volume", track },
        value: -6,
      },
    });

    fireEvent.pointerUp(fader);
    // No rubber-band: the released value stays rendered while the command
    // round-trip and mirror refresh catch up.
    expect(Number(fader.value)).toBeCloseTo(dbToFader(-12), 5);
    expect(getByTestId(`strip-${track}`).textContent).toContain("-12.0 dB");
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

  it("a fast second gesture uses the in-flight commit as its baseline", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const volumes = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_track_volume",
      );
    const fader = getByTestId(`strip-volume-${track}`) as HTMLInputElement;

    fireEvent.input(fader, { target: { value: String(dbToFader(-6)) } });
    fireEvent.pointerUp(fader);
    expect(volumes()).toHaveLength(1);

    // Before the mirror can catch up, drag back to the original 0 dB. That
    // still needs a second commit: the document is already on its way to -6,
    // even though the stale mirror is what the control can currently read.
    fireEvent.input(fader, { target: { value: String(dbToFader(0)) } });
    fireEvent.pointerUp(fader);
    expect(volumes()).toHaveLength(2);
    expect(volumes()[1][0]).toEqual({
      cmd: "set_track_volume",
      args: { track, volume_db: 0 },
    });
    expect(Number(fader.value)).toBeCloseTo(dbToFader(0), 5);
  });

  it("tapered fader curve maps 0 to -inf and concentrates travel in -60..+6 dB", () => {
    expect(faderToDb(0)).toBe(-120);
    expect(faderToDb(1)).toBe(6);
    expect(dbToFader(-120)).toBe(0);
    expect(dbToFader(6)).toBe(1);
    // 0 dB sits comfortably in the upper quarter (~83%), and -12..+6 dB
    // uses almost half the physical fader travel.
    const pos0 = dbToFader(0);
    const posNeg12 = dbToFader(-12);
    expect(pos0).toBeGreaterThan(0.75);
    expect(pos0).toBeLessThan(0.9);
    expect(1 - posNeg12).toBeGreaterThan(0.4);
    expect(faderToDb(pos0)).toBe(0);
    expect(faderToDb(posNeg12)).toBe(-12);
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
    fireEvent.input(slider, { target: { value: String(dbToFader(-12)) } });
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
        Number(
          (getByTestId(`send-${track}-${reverb}`) as HTMLInputElement).value,
        ),
      ).toBeCloseTo(dbToFader(-12), 2),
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
      expect(ctx).toBe("0");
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

  it("every strip renders the same row slots (header, fx, sends, meter, pan, fader)", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;

    const slots = [
      ".strip-head",
      ".strip-fx",
      ".strip-sends",
      ".strip-meter",
      ".strip-pan",
      ".strip-volume",
    ];
    for (const id of [track, returns[0].id, returns[1].id, "master"]) {
      const strip = getByTestId(`strip-${id}`);
      for (const slot of slots) {
        expect(
          strip.querySelector(slot),
          `${id} is missing ${slot}`,
        ).toBeTruthy();
      }
    }
    // Only the track strip fills its sends row — and it carries the
    // "Sends" label above its send sliders.
    expect(
      getByTestId(`strip-${track}`).querySelector(".sends-label")?.textContent,
    ).toBe("Sends");
    expect(
      getByTestId(`strip-${returns[0].id}`).querySelectorAll(".strip-send"),
    ).toHaveLength(0);
    expect(
      getByTestId("strip-master").querySelectorAll(".strip-send"),
    ).toHaveLength(0);
  });

  it('each strip\'s pan row carries a visible "Pan" label and the slider is named', async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "Bass");
    const { getByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;

    for (const id of [track, returns[0].id, returns[1].id, "master"]) {
      const label = getByTestId(`strip-${id}`).querySelector(
        ".strip-pan .pan-label",
      );
      expect(label?.textContent, `${id} is missing the Pan label`).toBe("Pan");
    }
    expect(getByTestId(`strip-pan-${track}`).getAttribute("aria-label")).toBe(
      "Pan Bass",
    );
  });

  it("undo restores a fader move and a removed return", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;
    const reverb = returns[0].id;

    fireEvent.input(getByTestId(`strip-volume-${track}`), {
      target: { value: String(dbToFader(-6)) },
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
        "scan-plugins",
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

  it("the fx edit button expands/collapses the params — a local toggle, no dispatch", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const fx = await addFx(transport, track, "eq");
    const { getByTestId, queryByTestId } = await renderMixer(transport);

    const edit = getByTestId(`fx-edit-${fx}`);
    expect(edit.getAttribute("aria-expanded")).toBe("false");
    expect(queryByTestId(`fx-param-${fx}-hpf_hz`)).toBeNull();

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(edit);
    // The same params region the name button opens.
    await waitFor(() => getByTestId(`fx-param-${fx}-hpf_hz`));
    expect(edit.getAttribute("aria-expanded")).toBe("true");

    fireEvent.click(edit);
    expect(queryByTestId(`fx-param-${fx}-hpf_hz`)).toBeNull();
    expect(edit.getAttribute("aria-expanded")).toBe("false");
    // A view toggle — nothing is dispatched.
    expect(spy).not.toHaveBeenCalled();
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
    // The visible line is plain language; the raw detail (with the
    // chain limit) stays on the title tooltip.
    expect(getByTestId(`strip-error-${track}`).textContent).toContain(
      "Couldn't",
    );
    expect(getByTestId(`strip-error-${track}`).title).toContain("8 effects");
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
    // Plain-language text; the raw sidechain_cycle message stays on
    // the title tooltip.
    expect(getByTestId(`strip-error-${bass}`).textContent).toContain(
      "feed the strip back",
    );
    expect(getByTestId(`strip-error-${bass}`).title).toContain("cycle");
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

  it("add-effect picker shows + Add FX and resets after adding", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const picker = getByTestId(`fx-add-${track}`) as HTMLSelectElement;
    await waitFor(() => expect(picker.options.length).toBeGreaterThan(1));

    // The placeholder reads "+ Add FX", never an effect name — a
    // first-time user must not read it as a loaded effect.
    const shown = () => picker.options[picker.selectedIndex]?.textContent;
    expect(picker.value).toBe("");
    expect(shown()).toBe("+ Add FX");

    fireEvent.change(picker, { target: { value: "eq" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "add_effect",
      args: { track, kind: "eq" },
    });
    // After the pick the picker resets to the placeholder.
    await waitFor(() => expect(picker.value).toBe(""));
    expect(shown()).toBe("+ Add FX");
  });

  it("bypass button is an icon with aria-label and title", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const eq = await addFx(transport, track, "eq");
    const { getByTestId } = await renderMixer(transport);

    const btn = getByTestId(`fx-bypass-${eq}`);
    // A lucide icon, not a text glyph — no missing-glyph box.
    expect(btn.querySelector("svg")).toBeTruthy();
    expect(btn.textContent?.trim()).toBe("");
    expect(btn.getAttribute("aria-label")).toBeTruthy();
    expect(btn.getAttribute("title")).toBeTruthy();
    expect(btn.getAttribute("aria-pressed")).toBe("false");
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

describe("mixer meters", () => {
  /** A track holding a clip — the fake's stand-in for "audible". */
  const addClippedTrack = async (transport: FakeTransport) => {
    const track = await addTrack(transport);
    const { slot_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, slot: slot_id, start: 0 },
    });
    return track;
  };

  /** Mount the Mixer directly with fake timers already running — the
   * meter poll's interval is created by the `playing` effect, so the
   * clock must be fake before the signal flips (vi.waitFor advances
   * it). `setPlaying` stands in for the app's transport mirror. */
  const renderMixerTimers = async (transport: FakeTransport) => {
    vi.useFakeTimers();
    const [playing, setPlaying] = createSignal(false);
    const utils = render(() => {
      const context = createMirror(transport);
      return (
        <Mixer transport={transport} context={context} playing={playing} />
      );
    });
    // Strips land once the context mirror resolves — master is last.
    await vi.waitFor(() => utils.getByTestId("strip-master"));
    return { ...utils, setPlaying };
  };

  it("meters show the floor when stopped", async () => {
    const transport = new FakeTransport();
    const track = await addClippedTrack(transport);
    const { getByTestId } = await renderMixer(transport);
    const { returns } = (await context(transport)).project;

    for (const id of [track, returns[0].id, returns[1].id, "master"]) {
      await waitFor(() => getByTestId(`strip-meter-${id}`));
      expect(
        getByTestId(`strip-meter-${id}`).getAttribute("data-peak-db"),
      ).toBe("-96.0");
    }
  });

  it("meters poll get_meters while playing and render data-peak-db", async () => {
    const transport = new FakeTransport();
    const track = await addClippedTrack(transport);
    const { returns } = (await context(transport)).project;
    const { getByTestId, setPlaying } = await renderMixerTimers(transport);
    const spy = vi.spyOn(transport, "query");
    const meterCalls = () =>
      spy.mock.calls.filter(
        ([q]) => (q as { query?: string }).query === "get_meters",
      );
    try {
      // Stopped: the `playing` prop gates the poll — no get_meters.
      await vi.advanceTimersByTimeAsync(250);
      expect(meterCalls()).toHaveLength(0);
      expect(
        getByTestId(`strip-meter-${track}`).getAttribute("data-peak-db"),
      ).toBe("-96.0");

      // The fake reports levels while its transport plays; flipping the
      // playing accessor (a signal here) opens the meter poll.
      await dispatch(transport, { cmd: "play", args: {} });
      setPlaying(true);
      await vi.advanceTimersByTimeAsync(0); // let the effect start the poll
      await vi.advanceTimersByTimeAsync(250);
      expect(meterCalls().length).toBeGreaterThan(0);
      expect(
        getByTestId(`strip-meter-${track}`).getAttribute("data-peak-db"),
      ).toBe("-12.0");
      expect(
        getByTestId("strip-meter-master").getAttribute("data-peak-db"),
      ).toBe("-12.0");
      // Nothing sends to the stock returns — they stay at the floor.
      for (const r of returns) {
        expect(
          getByTestId(`strip-meter-${r.id}`).getAttribute("data-peak-db"),
        ).toBe("-96.0");
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("meters stop polling after stop", async () => {
    const transport = new FakeTransport();
    const track = await addClippedTrack(transport);
    const { getByTestId, setPlaying, unmount } =
      await renderMixerTimers(transport);
    const spy = vi.spyOn(transport, "query");
    const meterCalls = () =>
      spy.mock.calls.filter(
        ([q]) => (q as { query?: string }).query === "get_meters",
      );
    try {
      await dispatch(transport, { cmd: "play", args: {} });
      setPlaying(true);
      await vi.advanceTimersByTimeAsync(0); // let the effect start the poll
      await vi.advanceTimersByTimeAsync(250);
      const whilePlaying = meterCalls().length;
      expect(whilePlaying).toBeGreaterThan(0);
      expect(
        getByTestId(`strip-meter-${track}`).getAttribute("data-peak-db"),
      ).toBe("-12.0");

      await dispatch(transport, { cmd: "stop", args: {} });
      setPlaying(false);
      await vi.advanceTimersByTimeAsync(0); // run the effect cleanup
      await vi.advanceTimersByTimeAsync(500);
      expect(meterCalls()).toHaveLength(whilePlaying);
      expect(
        getByTestId(`strip-meter-${track}`).getAttribute("data-peak-db"),
      ).toBe("-96.0");

      // Unmounting the view kills the poll — no queries at all after.
      unmount();
      const flat = spy.mock.calls.length;
      await vi.advanceTimersByTimeAsync(500);
      expect(spy.mock.calls).toHaveLength(flat);
      expect(meterCalls()).toHaveLength(whilePlaying);
    } finally {
      vi.useRealTimers();
    }
  });

  it("meter poll survives frequent transport updates", async () => {
    const transport = new FakeTransport();
    const track = await addClippedTrack(transport);
    vi.useFakeTimers();
    // The live app's accessor reads the transport mirror's `state()` —
    // a FRESH object on every get_transport reply (~one per frame while
    // playing). The poll's gate must dedupe the boolean, not the
    // object: otherwise each reply re-ran the effect and cleared the
    // 100 ms interval before it ever fired (e2e C-185 regression).
    const [tview, setTview] = createSignal<{ playing: boolean }>({
      playing: false,
    });
    const utils = render(() => {
      const context = createMirror(transport);
      return (
        <Mixer
          transport={transport}
          context={context}
          playing={() => tview().playing === true}
        />
      );
    });
    await vi.waitFor(() => utils.getByTestId("strip-master"));
    const spy = vi.spyOn(transport, "query");
    const meterCalls = () =>
      spy.mock.calls.filter(
        ([q]) => (q as { query?: string }).query === "get_meters",
      );
    try {
      await dispatch(transport, { cmd: "play", args: {} });
      setTview({ playing: true });
      await vi.advanceTimersByTimeAsync(0); // let the effect start the poll

      // ~500 ms of playback at ~60 fps — every "reply" is a new object.
      for (let i = 0; i < 31; i++) {
        setTview({ playing: true });
        await vi.advanceTimersByTimeAsync(16);
      }
      expect(meterCalls().length).toBeGreaterThanOrEqual(3);
      expect(
        utils.getByTestId(`strip-meter-${track}`).getAttribute("data-peak-db"),
      ).toBe("-12.0");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("mixer remote-edit flashes", () => {
  /** A mutable list_peers reply — push recent_edits, then pollPeers(). */
  const replyWith = () => ({
    peers: [{ peer: "peer-dd", name: "Sam", connected: true }],
    hosting: true,
    joined: false,
    following: null,
    recent_edits: [] as {
      seq: number;
      peer: string | null;
      doc_peer: string;
      agent: boolean;
      entities: string[];
    }[],
  });

  const mockListPeers = (
    transport: FakeTransport,
    reply: Record<string, unknown>,
  ) => {
    const real = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
  };

  it("a track edit rings the strip and an effect edit its fx row, one name tag per peer", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { effect_id } = (await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "eq" },
    })) as { effect_id: string };
    const reply = replyWith();
    mockListPeers(transport, reply);
    const { getByTestId, queryByTestId } = await renderMixer(transport);
    await waitFor(() => expect(inSession()).toBe(true));
    await waitFor(() => getByTestId(`fx-${effect_id}`));

    // A remote track edit rings the strip in the peer's color and
    // tags it; an effect edit rings the fx row. The strip is the first
    // flashed element in view order, so it keeps the one tag.
    reply.recent_edits = [
      {
        seq: 1,
        peer: "peer-dd",
        doc_peer: "3",
        agent: false,
        entities: [track, effect_id],
      },
    ];
    pollPeers();
    await waitFor(() => getByTestId(`mixer-flash-strip-${track}`));
    expect(
      getByTestId(`mixer-flash-strip-${track}`).getAttribute("style") ?? "",
    ).toContain(`inset 0 0 0 2px ${peerColor("peer-dd")}`);
    getByTestId(`mixer-flash-fx-${effect_id}`);
    const tag = getByTestId(`mixer-flash-tag-strip-${track}`);
    expect(tag.textContent).toBe("Sam");
    expect(queryByTestId(`mixer-flash-tag-fx-${effect_id}`)).toBeNull();

    // …and the rings go away when the flash ends (~1.5 s).
    await waitFor(
      () => expect(queryByTestId(`mixer-flash-strip-${track}`)).toBeNull(),
      { timeout: 4000 },
    );
    expect(queryByTestId(`mixer-flash-fx-${effect_id}`)).toBeNull();
  });
});
