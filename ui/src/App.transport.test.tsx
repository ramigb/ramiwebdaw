import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(() => {
  cleanup();
  localStorage.removeItem("rdaw.position.mode");
});

const renderApp = () => {
  const transport = new FakeTransport();
  const utils = render(() => <App transport={transport} />);
  return { transport, ...utils };
};

const dispatches = (spy: { mock: { calls: unknown[][] } }, cmd: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === cmd).length;

describe("transport bar", () => {
  it("dispatches play then stop and flips the button label", async () => {
    const { transport, getByRole } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByRole("button", { name: "Play" }));
    expect(spy).toHaveBeenCalledWith({ cmd: "play", args: {} });
    await waitFor(() => getByRole("button", { name: "Stop" }));

    fireEvent.click(getByRole("button", { name: "Stop" }));
    expect(spy).toHaveBeenCalledWith({ cmd: "stop", args: {} });
    await waitFor(() => getByRole("button", { name: "Play" }));
  });

  it("Space toggles play but not inside the tempo input", async () => {
    const { transport, getByRole, getByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");
    const input = getByTestId("tempo-input");

    fireEvent.keyDown(input, { key: " " });
    await Promise.resolve();
    expect(spy).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: " " });
    await waitFor(() => getByRole("button", { name: "Stop" }));
    expect(dispatches(spy, "play")).toBe(1);

    fireEvent.keyDown(input, { key: " " });
    await Promise.resolve();
    expect(dispatches(spy, "stop")).toBe(0);

    fireEvent.keyDown(window, { key: " " });
    await waitFor(() => getByRole("button", { name: "Play" }));
    expect(dispatches(spy, "stop")).toBe(1);
  });

  it('formats the position readout as "bars.beats.sixteenths"', async () => {
    const { transport, getByRole, getByTestId } = renderApp();
    await waitFor(() =>
      expect(getByTestId("position").textContent).toBe("1.1.1"),
    );

    // set_playhead is runtime state (changed:false, no onChange): start
    // playback so the rAF get_transport poll picks the new position up.
    await transport.dispatch({ cmd: "set_playhead", args: { ticks: 5040 } });
    fireEvent.click(getByRole("button", { name: "Play" }));
    await waitFor(() =>
      expect(getByTestId("position").textContent).toBe("2.2.2"),
    );

    fireEvent.click(getByRole("button", { name: "Stop" }));
    await waitFor(() => getByRole("button", { name: "Play" }));
  });

  it("loop and metronome toggles dispatch set_loop/set_metronome and reflect state", async () => {
    const { transport, getByRole } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");
    const loop = getByRole("button", { name: "Loop" });
    const met = getByRole("button", { name: "Metronome" });
    const pressed = (el: HTMLElement) => el.getAttribute("aria-pressed");

    await waitFor(() => expect(pressed(loop)).toBe("false"));
    await waitFor(() => expect(pressed(met)).toBe("false"));

    fireEvent.click(loop);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_loop",
      args: { start: 0, end: 3840 },
    });
    await waitFor(() => expect(pressed(loop)).toBe("true"));

    fireEvent.click(loop);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_loop",
      args: { clear: true },
    });
    await waitFor(() => expect(pressed(loop)).toBe("false"));

    fireEvent.click(met);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_metronome",
      args: { enabled: true },
    });
    await waitFor(() => expect(pressed(met)).toBe("true"));

    fireEvent.click(met);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_metronome",
      args: { enabled: false },
    });
    await waitFor(() => expect(pressed(met)).toBe("false"));
  });

  it("toggles position display between bars and time (m:ss.d)", async () => {
    localStorage.removeItem("rdaw.position.mode");
    const { transport, getByRole, getByTestId } = renderApp();
    await waitFor(() =>
      expect(getByTestId("position").textContent).toBe("1.1.1"),
    );
    expect(getByTestId("position-unit").textContent).toBe("BAR");

    // 3840 ticks = 1 bar = 4 beats = 2.666 s at default 90 BPM → "0:02.6".
    await transport.dispatch({ cmd: "set_playhead", args: { ticks: 3840 } });
    fireEvent.click(getByRole("button", { name: "Play" }));
    await waitFor(() =>
      expect(getByTestId("position").textContent).toBe("2.1.1"),
    );
    fireEvent.click(getByRole("button", { name: "Stop" }));
    await waitFor(() => getByRole("button", { name: "Play" }));

    fireEvent.click(getByTestId("position-mode-toggle"));
    expect(getByTestId("position-unit").textContent).toBe("TIME");
    expect(getByTestId("position").textContent).toBe("0:02.6");

    fireEvent.click(getByTestId("position-mode-toggle"));
    expect(getByTestId("position-unit").textContent).toBe("BAR");
    expect(getByTestId("position").textContent).toBe("2.1.1");
    localStorage.removeItem("rdaw.position.mode");
  });

  it("scrubbing the transport playhead lane commits one set_playhead on release and supports keyboard seek", async () => {
    const { transport, getByTestId } = renderApp();
    await waitFor(() =>
      expect(getByTestId("position").textContent).toBe("1.1.1"),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const lane = getByTestId("playhead-lane");
    vi.spyOn(lane, "getBoundingClientRect").mockReturnValue({
      left: 0,
      right: 200,
      width: 200,
      top: 0,
      bottom: 12,
      height: 12,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    // Drag to 50% of default 4-bar (15360 ticks) timeline → 7680 ticks (bar 3.1.1).
    fireEvent.pointerDown(lane, { button: 0, clientX: 50 });
    fireEvent.pointerMove(window, { clientX: 100 });
    // Live preview updates readout before release without dispatching yet.
    expect(getByTestId("position").textContent).toBe("3.1.1");
    expect(dispatches(spy, "set_playhead")).toBe(0);

    fireEvent.pointerUp(window, { clientX: 100 });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_playhead",
      args: { ticks: 7680 },
    });
    expect(dispatches(spy, "set_playhead")).toBe(1);

    // Keyboard Home jumps back to 0.
    fireEvent.keyDown(lane, { key: "Home" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_playhead",
      args: { ticks: 0 },
    });
  });
});

describe("settings panel", () => {
  it("is a collapsed docked region toggled by the ⚙ button", async () => {
    const { getByRole, getByTestId } = renderApp();
    const panel = getByTestId("settings-panel");
    expect(panel.hasAttribute("data-collapsed")).toBe(true);

    fireEvent.click(getByRole("button", { name: "Settings" }));
    expect(panel.hasAttribute("data-collapsed")).toBe(false);

    fireEvent.click(getByRole("button", { name: "Settings" }));
    expect(panel.hasAttribute("data-collapsed")).toBe(true);
  });

  it("lists audio devices and dispatches set_audio_device", async () => {
    const { transport, getByRole, getByTestId, queryByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByRole("button", { name: "Settings" }));
    const select = getByTestId("audio-device-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(3));
    expect(select.options[0].textContent).toContain("System default");
    expect(queryByTestId("audio-devices-empty")).toBeNull();

    fireEvent.change(select, { target: { value: "usb-dac" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_audio_device",
      args: { id: "usb-dac" },
    });
    await waitFor(() => expect(select.value).toBe("usb-dac"));

    fireEvent.change(select, { target: { value: "" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_audio_device",
      args: { id: null },
    });
    await waitFor(() => expect(select.value).toBe(""));
  });

  it("shows “No devices reported” when the list is empty", async () => {
    const transport = new FakeTransport({ devices: [] });
    const { getByRole, getByTestId } = render(() => (
      <App transport={transport} />
    ));

    fireEvent.click(getByRole("button", { name: "Settings" }));
    const select = getByTestId("audio-device-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(1));
    await waitFor(() => expect(getByTestId("audio-devices-empty")));
  });
});
