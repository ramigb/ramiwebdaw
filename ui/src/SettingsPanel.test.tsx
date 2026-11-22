import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import SettingsPanel from "./SettingsPanel";
import { FakeTransport } from "./transport/fake";
import type { DispatchResult, Transport } from "./transport/transport";

afterEach(cleanup);

const open = () => true;

const renderPanel = (transport: Transport) => {
  const utils = render(() => (
    <SettingsPanel transport={transport} open={open} />
  ));
  const input = utils.getByTestId("latency-offset-input") as HTMLInputElement;
  return { transport, input, ...utils };
};

const listDevices = (transport: FakeTransport) =>
  transport.query({ query: "list_audio_devices", args: {} }) as Promise<{
    latency_offset_ms: number;
  }>;

/** A transport whose run_latency_calibration dispatch is steered by hand. */
const stubTransport = (
  dispatchResult: () => Promise<DispatchResult>,
): Transport => ({
  dispatch: dispatchResult,
  query: () =>
    Promise.resolve({ devices: [], current: null, latency_offset_ms: 0 }),
  onChange: () => () => {},
});

describe("settings latency offset", () => {
  it("shows the mirror's latency_offset_ms once the query lands", async () => {
    const transport = new FakeTransport();
    await transport.dispatch({
      cmd: "set_latency_offset",
      args: { ms: 12.5 },
    });
    const { input } = renderPanel(transport);
    await waitFor(() => expect(input.value).toBe("12.5"));
  });

  it("dispatches set_latency_offset once on Enter, never per keystroke", async () => {
    const transport = new FakeTransport();
    const { input } = renderPanel(transport);
    await waitFor(() => expect(input.value).toBe("0"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(input, { target: { value: "2" } });
    fireEvent.input(input, { target: { value: "25" } });
    expect(spy).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Enter" });
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_latency_offset",
      ),
    ).toEqual([[{ cmd: "set_latency_offset", args: { ms: 25 } }]]);

    // The field reads back the re-queried mirror, not the draft.
    await waitFor(() => expect(input.value).toBe("25"));
    expect((await listDevices(transport)).latency_offset_ms).toBe(25);
  });

  it("commits on blur too", async () => {
    const transport = new FakeTransport();
    const { input } = renderPanel(transport);
    await waitFor(() => expect(input.value).toBe("0"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(input, { target: { value: "7.5" } });
    fireEvent.focusOut(input);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_latency_offset",
      args: { ms: 7.5 },
    });
    await waitFor(() => expect(input.value).toBe("7.5"));
  });

  it("shows the command's error on an out-of-range offset", async () => {
    const transport = new FakeTransport();
    const { input, getByRole } = renderPanel(transport);
    await waitFor(() => expect(input.value).toBe("0"));

    fireEvent.input(input, { target: { value: "600" } });
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() =>
      expect(getByRole("alert").textContent).toContain("0.0 and 500.0"),
    );
    // The field reverts to the mirror — nothing was clamped or applied.
    await waitFor(() => expect(input.value).toBe("0"));
    expect((await listDevices(transport)).latency_offset_ms).toBe(0);
  });

  it("Calibrate reports the measured offset and the field follows the mirror", async () => {
    const transport = new FakeTransport();
    const { input, getByTestId } = renderPanel(transport);
    await waitFor(() => expect(input.value).toBe("0"));

    fireEvent.click(getByTestId("calibrate-latency"));

    await waitFor(() =>
      expect(getByTestId("latency-measured").textContent).toBe(
        "Measured 10 ms",
      ),
    );
    // The offset field updates from the re-queried list_audio_devices.
    await waitFor(() => expect(input.value).toBe("10"));
    expect((await listDevices(transport)).latency_offset_ms).toBe(10);
  });

  it("Calibrate is disabled with 'Calibrating…' while the dispatch is pending", async () => {
    let resolve: (r: DispatchResult) => void = () => {};
    const transport = stubTransport(
      () =>
        new Promise<DispatchResult>((res) => {
          resolve = res;
        }),
    );
    const { getByTestId } = renderPanel(transport);
    const button = getByTestId("calibrate-latency") as HTMLButtonElement;

    fireEvent.click(button);
    await waitFor(() => expect(button.disabled).toBe(true));
    expect(button.textContent).toBe("Calibrating…");

    resolve({
      ok: true,
      value: { offset_ms: 10, delay_frames: 480 },
      changed: false,
    });
    await waitFor(() => expect(button.disabled).toBe(false));
    expect(button.textContent).toBe("Calibrate");
  });

  it("shows the command's error when calibration fails", async () => {
    const message =
      "calibration heard no click — loop the output back into the input, or set the offset manually with set_latency_offset";
    const transport = stubTransport(() =>
      Promise.resolve({
        ok: false,
        error: { code: "engine_required", message },
      }),
    );
    const { getByTestId, getByRole, queryByTestId } = renderPanel(transport);

    fireEvent.click(getByTestId("calibrate-latency"));

    // The visible line is plain language; the raw hint stays on the
    // title tooltip.
    await waitFor(() =>
      expect(getByRole("alert").textContent).toContain(
        "Couldn't measure the latency.",
      ),
    );
    expect(getByRole("alert").title).toBe(message);
    expect(queryByTestId("latency-measured")).toBeNull();
  });
});

/** A transport whose `ml_status` reply is fixed by the test. */
const stubMl = (ml: unknown): Transport => ({
  dispatch: () => Promise.resolve({ ok: true, value: {}, changed: false }),
  query: (q) =>
    (q as { query?: string }).query === "ml_status"
      ? Promise.resolve(ml)
      : Promise.resolve({ devices: [], current: null, latency_offset_ms: 0 }),
  onChange: () => () => {},
});

describe("settings AI models", () => {
  it("Download AI models dispatches download_model once per missing model and every row turns Ready", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    const button = (await waitFor(() =>
      getByTestId("download-models"),
    )) as HTMLButtonElement;
    await waitFor(() =>
      expect(getByTestId("model-status-clap").textContent).toContain(
        "Not downloaded",
      ),
    );
    await waitFor(() =>
      expect(getByTestId("model-status-htdemucs").textContent).toContain(
        "Not downloaded",
      ),
    );
    expect(button.disabled).toBe(false);

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(button);

    await waitFor(() =>
      expect(getByTestId("model-status-clap").textContent).toContain("Ready"),
    );
    await waitFor(() =>
      expect(getByTestId("model-status-htdemucs").textContent).toContain(
        "Ready",
      ),
    );
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "download_model",
      ),
    ).toEqual([
      [{ cmd: "download_model", args: { name: "clap" } }],
      [{ cmd: "download_model", args: { name: "htdemucs" } }],
    ]);
    await waitFor(() => expect(button.disabled).toBe(true));
  });

  it("shows Downloading % and disables the button while a fetch is in flight", async () => {
    const transport = stubMl({
      runtime_available: true,
      models: [
        {
          name: "clap",
          ready: false,
          downloading: true,
          bytes_done: 34,
          bytes_total: 100,
        },
      ],
      indexing: [],
    });
    const { getByTestId } = renderPanel(transport);
    await waitFor(() =>
      expect(getByTestId("model-status-clap").textContent).toContain(
        "Downloading 34%",
      ),
    );
    expect((getByTestId("download-models") as HTMLButtonElement).disabled).toBe(
      true,
    );
  });

  it("model rows show plain names, not manifest ids; unknown ids fall back to the raw name", async () => {
    const transport = stubMl({
      runtime_available: true,
      models: [
        { name: "clap", ready: true, downloading: false },
        { name: "htdemucs", ready: false, downloading: false },
        { name: "basic-pitch", ready: false, downloading: false },
        { name: "future-model", ready: false, downloading: false },
      ],
      indexing: [],
    });
    const { getByTestId } = renderPanel(transport);

    await waitFor(() =>
      expect(getByTestId("model-status-clap").textContent).toBe(
        "Vibe search: Ready",
      ),
    );
    expect(getByTestId("model-status-htdemucs").textContent).toBe(
      "Stem splitting: Not downloaded",
    );
    expect(getByTestId("model-status-basic-pitch").textContent).toBe(
      "Hum to notes: Not downloaded",
    );
    expect(getByTestId("model-status-future-model").textContent).toBe(
      "future-model: Not downloaded",
    );
  });

  it("'No devices reported' sits right under the Audio device picker", async () => {
    const transport = stubMl({ runtime_available: true, models: [] });
    const { getByTestId } = renderPanel(transport);

    const note = await waitFor(() => getByTestId("audio-devices-empty"));
    expect(note.textContent).toBe("No devices reported");
    const field = getByTestId("audio-device-select").closest(".settings-field");
    expect(field).not.toBeNull();
    expect(field!.nextElementSibling).toBe(note);
  });

  it("shows the ONNX-missing hint and keeps the button disabled when runtime_available is false", async () => {
    const transport = stubMl({
      runtime_available: false,
      models: [
        {
          name: "clap",
          ready: false,
          downloading: false,
          bytes_done: 0,
          bytes_total: 100,
        },
      ],
      indexing: [],
    });
    const { getByTestId } = renderPanel(transport);
    await waitFor(() =>
      expect(getByTestId("ml-runtime-missing").textContent).toBe(
        "ONNX runtime missing: run scripts/fetch-models.sh",
      ),
    );
    expect((getByTestId("download-models") as HTMLButtonElement).disabled).toBe(
      true,
    );
  });
});
