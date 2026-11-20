import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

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
