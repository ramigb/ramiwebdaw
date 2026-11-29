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

  it("free SoundFonts in the manifest are not listed or fetched as AI models", async () => {
    const transport = stubMl({
      runtime_available: true,
      models: [
        { name: "clap", ready: true, downloading: false },
        { name: "musescore_general", kind: "soundfont", ready: false, downloading: false },
      ],
      indexing: [],
    });
    const { getByTestId, queryByTestId } = renderPanel(transport);
    await waitFor(() =>
      expect(getByTestId("model-status-clap").textContent).toContain("Ready"),
    );
    expect(queryByTestId("model-status-musescore_general")).toBeNull();
    // Nothing left to fetch: the only AI model is ready.
    expect((getByTestId("download-models") as HTMLButtonElement).disabled).toBe(true);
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
      "Hum + transcribe to notes: Not downloaded",
    );
    expect(getByTestId("model-status-future-model").textContent).toBe(
      "future-model: Not downloaded",
    );
  });

  it("'No output devices reported' sits right under the Output device picker", async () => {
    const transport = stubMl({ runtime_available: true, models: [] });
    const { getByTestId } = renderPanel(transport);

    const note = await waitFor(() => getByTestId("audio-devices-empty"));
    expect(note.textContent).toBe("No output devices reported");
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

describe("settings output + input devices", () => {
  it("the output picker dispatches set_audio_device and the label reads Output device", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    const select = getByTestId("audio-device-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBeGreaterThan(1));
    expect(select.closest("label")!.textContent).toContain("Output device");

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(select, { target: { value: "usb-dac" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_audio_device",
        args: { id: "usb-dac" },
      }),
    );
    await waitFor(() => expect(select.value).toBe("usb-dac"));

    // "System default" dispatches null, not a made-up id.
    fireEvent.change(select, { target: { value: "" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_audio_device",
        args: { id: null },
      }),
    );
  });

  it("input device select dispatches set_input_device", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    const select = getByTestId("input-device-select") as HTMLSelectElement;
    // The fake reports one input ("Built-in microphone") + System default.
    await waitFor(() => expect(select.options.length).toBe(2));
    expect(select.value).toBe("");

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(select, { target: { value: "builtin-mic" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_input_device",
        args: { id: "builtin-mic" },
      }),
    );
    await waitFor(() => expect(select.value).toBe("builtin-mic"));
    expect(
      (
        (await transport.query({
          query: "list_audio_devices",
          args: {},
        })) as { current_input: string | null }
      ).current_input,
    ).toBe("builtin-mic");

    fireEvent.change(select, { target: { value: "" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_input_device",
        args: { id: null },
      }),
    );
  });

  it("an empty inputs list shows 'No input devices reported'", async () => {
    const transport = new FakeTransport({ inputs: [] });
    const { getByTestId } = renderPanel(transport);
    const note = await waitFor(() => getByTestId("input-devices-empty"));
    expect(note.textContent).toBe("No input devices reported");
    const select = getByTestId("input-device-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(1));
    expect(select.options[0].textContent).toBe("System default");
  });
});

describe("settings audio config", () => {
  it("sample rate and buffer size dispatch set_audio_config with only the changed field", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    const rate = getByTestId("sample-rate-select") as HTMLSelectElement;
    const buffer = getByTestId("buffer-size-select") as HTMLSelectElement;
    await waitFor(() => expect(rate.value).toBe("48000"));
    await waitFor(() => expect(buffer.value).toBe("256"));

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(rate, { target: { value: "96000" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_audio_config",
        args: { sample_rate: 96000 },
      }),
    );
    // Only the changed field went out — the core leaves buffer_size alone.
    expect(spy.mock.calls.at(-1)![0]).toEqual({
      cmd: "set_audio_config",
      args: { sample_rate: 96000 },
    });
    await waitFor(() => expect(rate.value).toBe("96000"));

    fireEvent.change(buffer, { target: { value: "512" } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_audio_config",
        args: { buffer_size: 512 },
      }),
    );
    expect(spy.mock.calls.at(-1)![0]).toEqual({
      cmd: "set_audio_config",
      args: { buffer_size: 512 },
    });
    await waitFor(() => expect(buffer.value).toBe("512"));

    // applied:false (the fake has no live output) → the calm note, not
    // an error; and the buffer options re-read at the new rate.
    await waitFor(() =>
      expect(getByTestId("audio-config-saved").textContent).toBe(
        "Saved — applies when an audio output is running",
      ),
    );
    const opt = [...buffer.options].find((o) => o.value === "512");
    expect(opt?.textContent).toBe("512 frames (5.3 ms)");
  });
});

describe("settings sample folders", () => {
  it("sample folders add and remove", async () => {
    const transport = new FakeTransport();
    const { getByTestId, getByRole, queryByRole } = renderPanel(transport);
    // Empty to start: the placeholder note, no rows.
    await waitFor(() => getByTestId("sample-folders-empty"));

    const input = getByTestId("sample-folder-input") as HTMLInputElement;
    fireEvent.input(input, { target: { value: "/home/me/Samples" } });
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("sample-folder-add"));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "add_library_folder",
        args: { path: "/home/me/Samples" },
      }),
    );

    // The row lands from the re-queried list — the draft clears.
    const remove = await waitFor(() =>
      getByRole("button", { name: "Remove folder /home/me/Samples" }),
    );
    await waitFor(() => expect(input.value).toBe(""));

    fireEvent.click(remove);
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "remove_library_folder",
        args: { path: "/home/me/Samples" },
      }),
    );
    await waitFor(() =>
      expect(
        queryByRole("button", { name: "Remove folder /home/me/Samples" }),
      ).toBeNull(),
    );
    await waitFor(() => getByTestId("sample-folders-empty"));
  });

  it("a refused folder add shows the plain error, never raw JSON", async () => {
    const transport = new FakeTransport({
      library: { dirs: ["/real/samples"] },
    });
    const { getByTestId, getByRole } = renderPanel(transport);
    await waitFor(() => getByTestId("sample-folders-empty"));

    fireEvent.input(getByTestId("sample-folder-input"), {
      target: { value: "/not/here" },
    });
    fireEvent.click(getByTestId("sample-folder-add"));

    await waitFor(() =>
      expect(getByRole("alert").textContent).toContain(
        "Couldn't add that folder.",
      ),
    );
    // The raw wire message (ids, JSON) stays on the title tooltip only.
    expect(getByRole("alert").textContent).not.toContain("{");
    expect(getByRole("alert").textContent).not.toContain("invalid_args");
  });
});

describe("settings MCP server", () => {
  it("mcp toggle shows url and copyable token", async () => {
    const transport = new FakeTransport();
    const { getByTestId, getByRole } = renderPanel(transport);
    // get_mcp_server lands: off by default.
    await waitFor(() =>
      expect(getByTestId("mcp-off").textContent).toContain("Off — turn on"),
    );

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("mcp-toggle"));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_mcp_server",
        args: { enabled: true },
      }),
    );

    const url = (await waitFor(() =>
      getByTestId("mcp-url"),
    )) as HTMLInputElement;
    await waitFor(() => expect(url.value).toContain("http://127.0.0.1:"));
    const token = getByTestId("mcp-token") as HTMLInputElement;
    // Masked by default — the real token never renders until Show.
    expect(token.value).not.toContain("ffff");
    fireEvent.click(getByTestId("mcp-token-visibility"));
    await waitFor(() => expect(token.value).toBe("f".repeat(64)));

    // Copy puts the value on the clipboard and confirms for 1.5 s.
    fireEvent.click(getByRole("button", { name: "Copy MCP url" }));
    await waitFor(() => getByTestId("mcp-copied"));

    // Back off: the toggle flips and the off note returns.
    fireEvent.click(getByTestId("mcp-toggle"));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_mcp_server",
        args: { enabled: false },
      }),
    );
    await waitFor(() => getByTestId("mcp-off"));
  });

  it("the revealed MCP fields carry visible labels", async () => {
    const transport = new FakeTransport();
    const { getByTestId, getByText } = renderPanel(transport);
    await waitFor(() => getByTestId("mcp-off"));

    fireEvent.click(getByTestId("mcp-toggle"));
    const url = (await waitFor(() =>
      getByTestId("mcp-url"),
    )) as HTMLInputElement;
    const token = getByTestId("mcp-token") as HTMLInputElement;
    // Small visible labels sit above the revealed fields, tied to them
    // by for/id — the inputs keep their own aria-labels for tests and
    // assistive tech.
    expect(getByText("Server URL").getAttribute("for")).toBe(url.id);
    expect(getByText("Access token").getAttribute("for")).toBe(token.id);
  });

  it("a host without MCP shows 'Not available in this build'", async () => {
    const transport: Transport = {
      dispatch: (cmd) =>
        (cmd as { cmd?: string }).cmd === "set_mcp_server"
          ? Promise.resolve({
              ok: false,
              error: {
                code: "unavailable",
                message: "this host has no MCP dispatch handle",
              },
            })
          : Promise.resolve({ ok: true, value: {}, changed: false }),
      query: (q) =>
        (q as { query?: string }).query === "get_mcp_server"
          ? Promise.reject(new Error("engine_required"))
          : Promise.resolve({
              devices: [],
              current: null,
              latency_offset_ms: 0,
            }),
      onChange: () => () => {},
    };
    const { getByTestId, queryByTestId } = renderPanel(transport);
    await waitFor(() =>
      expect(getByTestId("mcp-unavailable").textContent).toBe(
        "Not available in this build",
      ),
    );
    expect(queryByTestId("mcp-toggle")).toBeNull();
  });
});
