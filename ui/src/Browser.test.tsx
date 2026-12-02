import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import Browser, { fuzzyScore } from "./Browser";
import { FakeTransport } from "./transport/fake";
import type { Transport } from "./transport/transport";
import type { DispatchResult } from "./transport";
import type { ProjectContext } from "./store";

afterEach(cleanup);

const LIBRARY = {
  folders: ["/samples/drums"],
  files: ["/samples/drums/deep_kick_01.wav", "/samples/drums/notes.txt"],
};

describe("browser", () => {
  it("search filters kit and folders in place without a separate results section", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    // The starter kit fills from broad search probes on mount.
    await waitFor(() => utils.getByTestId("kit-sample-kick"));

    const spy = vi.spyOn(transport, "query");
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });

    await waitFor(() => utils.getByTestId("result-folder-deep_kick_01"));
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        query: "search_samples",
        args: expect.objectContaining({ query: "kick", mode: "name" }),
      }),
    );

    // No separate Search results section — sections filter in place.
    expect(utils.queryByTestId("browser-results")).toBeNull();
    expect(utils.getByTestId("kit-sample-kick")).toBeTruthy();
    expect(utils.queryByTestId("kit-sample-snare")).toBeNull();
    expect(utils.getByTestId("result-folder-deep_kick_01")).toBeTruthy();
    // Non-audio files are not indexed.
    expect(utils.getByTestId("browser-folders").textContent).not.toContain(
      "notes",
    );
  });

  it("fuzzy search matches instruments, VST plugins, and kit samples; plugin filter separates instruments and effects", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const realQuery = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) => {
      if ((q as { query?: string }).query === "list_plugins") {
        return Promise.resolve({
          plugins: [
            { uid: "p1", name: "Serum", vendor: "Xfer", instrument: true },
            {
              uid: "p2",
              name: "Valhalla VintageVerb",
              vendor: "Valhalla",
              instrument: false,
            },
          ],
          scanning: false,
          scanned: 0,
          total: 0,
          failed: [],
        });
      }
      return realQuery(q);
    });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("browser-plugin-p1"));
    await waitFor(() => utils.getByTestId("browser-plugin-p2"));

    // Once plugins exist, the Browser hides the initial "Find my plugins" button.
    expect(utils.queryByTestId("browser-plugins-scan")).toBeNull();

    // Filter plugins: Instruments only, then Effects only, then All.
    fireEvent.click(utils.getByTestId("browser-plugin-filter-instruments"));
    expect(utils.queryByTestId("browser-plugin-p1")).toBeTruthy();
    expect(utils.queryByTestId("browser-plugin-p2")).toBeNull();

    fireEvent.click(utils.getByTestId("browser-plugin-filter-effects"));
    expect(utils.queryByTestId("browser-plugin-p1")).toBeNull();
    expect(utils.queryByTestId("browser-plugin-p2")).toBeTruthy();

    fireEvent.click(utils.getByTestId("browser-plugin-filter-all"));
    expect(utils.queryByTestId("browser-plugin-p1")).toBeTruthy();
    expect(utils.queryByTestId("browser-plugin-p2")).toBeTruthy();

    // Fuzzy search matches "srm" → "Serum" and hides non-matching plugins.
    expect(fuzzyScore("srm", "Serum")).not.toBeNull();
    expect(fuzzyScore("zzz", "Serum")).toBeNull();
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "srm" },
    });
    await waitFor(() => {
      expect(utils.queryByTestId("browser-plugin-p1")).toBeTruthy();
      expect(utils.queryByTestId("browser-plugin-p2")).toBeNull();
    });
  });

  it("clicking an effect plugin targets the selected mixer track, or master when none is selected", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const realQuery = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) => {
      if ((q as { query?: string }).query === "list_plugins") {
        return Promise.resolve({
          plugins: [
            {
              uid: "p2",
              name: "Valhalla VintageVerb",
              vendor: "Valhalla",
              instrument: false,
            },
          ],
          scanning: false,
          scanned: 0,
          total: 0,
          failed: [],
        });
      }
      return realQuery(q);
    });
    const added = await transport.dispatch({
      cmd: "add_track",
      args: { kind: "instrument", name: "Bass" },
    });
    if (!added.ok) throw new Error(added.error.message);
    const track = (added.value as { track_id: string }).track_id;
    await transport.dispatch({ cmd: "select", args: { entities: [track] } });
    const selectedCtx = (await transport.query({
      query: "get_context",
      args: {},
    })) as ProjectContext;
    const [ctx, setCtx] = createSignal<ProjectContext | undefined>(
      selectedCtx,
    );

    // The fake has no installed plugin binaries; the command-level
    // plugin behavior is covered in core, while this test checks the
    // Browser's target choice.
    const realDispatch = transport.dispatch.bind(transport);
    const dispatchSpy = vi
      .spyOn(transport, "dispatch")
      .mockImplementation((cmd, opts) => {
        if ((cmd as { cmd?: string }).cmd === "add_plugin_effect") {
          return Promise.resolve({
            ok: true,
            value: { effect_id: "fx1" },
            changed: true,
          });
        }
        return realDispatch(cmd, opts);
      });

    const utils = render(() => (
      <Browser transport={transport} context={ctx} />
    ));
    const item = await waitFor(() => utils.getByTestId("browser-plugin-p2"));

    fireEvent.click(item);
    await waitFor(() =>
      expect(dispatchSpy).toHaveBeenCalledWith({
        cmd: "add_plugin_effect",
        args: { track, plugin: "p2" },
      }),
    );
    await waitFor(() =>
      expect(dispatchSpy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "mixer" },
      }),
    );

    await transport.dispatch({ cmd: "select", args: { entities: [] } });
    setCtx(
      (await transport.query({
        query: "get_context",
        args: {},
      })) as ProjectContext,
    );
    fireEvent.click(item);
    await waitFor(() =>
      expect(dispatchSpy).toHaveBeenCalledWith({
        cmd: "add_plugin_effect",
        args: { track: "master", plugin: "p2" },
      }),
    );
  });

  it("groups General MIDI instruments in their own collapsible section", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const realQuery = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) => {
      if ((q as { query?: string }).query === "list_instruments_and_presets") {
        return Promise.resolve({
          instruments: [
            {
              kind: "synth",
              presets: [{ id: "synth_basic", name: "Basic Synth" }],
            },
            {
              kind: "gm",
              presets: [
                { id: "gm_000", name: "Acoustic Grand Piano", program: 0 },
                { id: "gm_040", name: "Violin", program: 40 },
              ],
            },
            {
              kind: "gm_percussion",
              presets: [
                {
                  id: "gm_percussion_standard",
                  name: "GM Standard Percussion",
                  percussion: true,
                },
              ],
            },
          ],
        });
      }
      return realQuery(q);
    });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("browser-instrument-gm_000"));

    const instruments = utils.getByTestId("browser-instruments");
    const gm = utils.getByTestId("browser-gm");
    expect(instruments.textContent).toContain("Basic Synth");
    expect(instruments.textContent).not.toContain("Acoustic Grand Piano");
    expect(gm.textContent).toContain("Acoustic Grand Piano");
    expect(gm.textContent).toContain("Violin");
    expect(gm.textContent).toContain("GM Standard Percussion");
    expect(gm.textContent).not.toContain("Basic Synth");
    expect(utils.getByTestId("browser-toggle-gm").textContent).toContain("3");

    const toggle = utils.getByTestId("browser-toggle-gm");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(utils.queryByTestId("browser-instrument-gm_040")).toBeNull();
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "violin" },
    });
    await waitFor(() => {
      expect(gm.textContent).toContain("Violin");
      expect(gm.textContent).not.toContain("Acoustic Grand Piano");
    });
  });

  it("browser sections are collapsible", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("kit-sample-kick"));

    const toggle = utils.getByTestId("browser-toggle-kit");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(utils.queryByTestId("kit-sample-kick")).toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(utils.getByTestId("kit-sample-kick")).toBeTruthy();
  });

  it("a library folder opens as a tree of its audio files", async () => {
    const transport = new FakeTransport({
      library: {
        folders: ["/samples"],
        files: ["/samples/drums/k.wav", "/samples/a.mp3", "/samples/x.txt"],
      },
    });
    const utils = render(() => <Browser transport={transport} />);
    const root = await waitFor(() => utils.getByTestId("folder-node-samples"));
    fireEvent.click(root);
    const sub = await waitFor(() => utils.getByTestId("folder-node-drums"));
    expect(utils.getByTestId("folder-file-a.mp3")).toBeTruthy();
    expect(utils.queryByTestId("folder-file-x.txt")).toBeNull();
    fireEvent.click(sub);
    const k = await waitFor(() => utils.getByTestId("folder-file-k.wav"));
    expect(k.hasAttribute("data-sample-drag")).toBe(true);
    fireEvent.click(sub);
    expect(utils.queryByTestId("folder-file-k.wav")).toBeNull();
  });

  it("Refresh folders shows files added to an open folder", async () => {
    const library = { folders: ["/samples"], files: ["/samples/a.mp3"] };
    const transport = new FakeTransport({ library });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.click(await waitFor(() => utils.getByTestId("folder-node-samples")));
    await waitFor(() => utils.getByTestId("folder-file-a.mp3"));
    // A file lands on disk after the folder was opened.
    (transport as unknown as { libraryFiles: string[] }).libraryFiles.push("/samples/new.wav");
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(utils.getByTestId("browser-refresh-folders"));
    await waitFor(() => utils.getByTestId("folder-file-new.wav"));
    // Re-adding each folder asks the host to rescan it for vibe search.
    expect(spy).toHaveBeenCalledWith({ cmd: "add_library_folder", args: { path: "/samples" } });
  });

  it("lists library folders and dispatches add_library_folder", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() =>
      expect(utils.getByTestId("browser-folder-list").textContent).toContain(
        "samples / drums",
      ),
    );

    const spy = vi.spyOn(transport, "dispatch");
    // Outside Tauri the Add folder button reveals the docked path
    // field instead of opening a native dialog.
    fireEvent.click(utils.getByTestId("browser-add-folder"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-folder-input"),
    );
    fireEvent.input(input, { target: { value: "/samples/new" } });
    fireEvent.click(utils.getByTestId("browser-folder-submit"));

    expect(spy).toHaveBeenCalledWith({
      cmd: "add_library_folder",
      args: { path: "/samples/new" },
    });
    await waitFor(() =>
      expect(utils.getByTestId("browser-folder-list").textContent).toContain(
        "samples / new",
      ),
    );
  });

  it("shows an actionable error when add_library_folder is rejected", async () => {
    const transport = new FakeTransport({
      library: { folders: [], dirs: [] },
    });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.click(utils.getByTestId("browser-add-folder"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-folder-input"),
    );
    fireEvent.input(input, { target: { value: "/missing" } });
    fireEvent.click(utils.getByTestId("browser-folder-submit"));

    const line = await waitFor(() => utils.getByTestId("browser-folder-error"));
    // The visible line is actionable; the core's raw message lives in
    // the title tooltip only.
    expect(line.textContent).toContain("Couldn't add that folder");
    expect(line.getAttribute("title")).toContain("does not exist");
  });

  it("folder results drag as a path: ref", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });
    const item = await waitFor(() =>
      utils.getByTestId("result-folder-deep_kick_01"),
    );
    expect(item.hasAttribute("data-sample-drag")).toBe(true);
    // A visible "+" adds it to the Playlist (the right-click menu's
    // "Add to the Playlist" is only a shortcut for it).
    expect(
      utils
        .getByTestId("result-folder-add-deep_kick_01")
        .getAttribute("aria-label"),
    ).toBe("Add deep_kick_01 to the Playlist");

    // The kit hit on the same search IS draggable.
    const kitItem = utils.getByTestId("kit-sample-kick");
    expect(kitItem.hasAttribute("data-sample-drag")).toBe(true);
  });

  it("Import audio reveals a docked path field outside Tauri and imports in one undo step", async () => {
    const transport = new FakeTransport();
    const audioId = transport.seedAudio({
      name: "loop.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    // The fake cannot read files: answer import_audio with the seeded
    // id like a real core would; every other command runs for real.
    const real = transport.dispatch.bind(transport);
    const spy = vi
      .spyOn(transport, "dispatch")
      .mockImplementation(
        (cmd: unknown, opts?: Parameters<FakeTransport["dispatch"]>[1]) =>
          (cmd as { cmd: string }).cmd === "import_audio"
            ? Promise.resolve<DispatchResult>({
                ok: true,
                value: { audio_id: audioId },
                changed: true,
              })
            : real(cmd, opts),
      );
    const utils = render(() => <Browser transport={transport} />);

    fireEvent.click(utils.getByTestId("browser-import-audio"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-import-input"),
    );
    fireEvent.input(input, { target: { value: "/music/loop.wav" } });
    fireEvent.click(utils.getByTestId("browser-import-submit"));

    await waitFor(() =>
      expect(utils.getByTestId("browser-import-status").textContent).toBe(
        "Imported loop.wav onto a new audio track. Click Slicer to chop it.",
      ),
    );
    const calls = spy.mock.calls.map(([c]) => c as { cmd: string });
    expect(calls.map((c) => c.cmd)).toEqual([
      "begin_tx",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
    ]);
    expect((spy.mock.calls[0][0] as { args: unknown }).args).toEqual({
      label: "Import audio",
    });
  });

  it("a rejected audio import shows an actionable error, not raw tool text", async () => {
    const transport = new FakeTransport();
    const utils = render(() => <Browser transport={transport} />);

    fireEvent.click(utils.getByTestId("browser-import-audio"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-import-input"),
    );
    fireEvent.input(input, { target: { value: "/gone.wav" } });
    fireEvent.click(utils.getByTestId("browser-import-submit"));

    const line = await waitFor(() => utils.getByTestId("browser-import-error"));
    expect(line.textContent).toContain("Couldn't import gone.wav");
    expect(line.textContent).toContain("only WAV and MP3 files work");
    // The raw dispatch error stays out of the visible line.
    expect(line.textContent).not.toContain("import_audio");
    expect(line.getAttribute("title")).toContain("import_audio");
  });

  it("a non-audio path reports the actionable error without dispatching", async () => {
    const transport = new FakeTransport();
    const spy = vi.spyOn(transport, "dispatch");
    const utils = render(() => <Browser transport={transport} />);

    fireEvent.click(utils.getByTestId("browser-import-audio"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-import-input"),
    );
    fireEvent.input(input, { target: { value: "/notes.txt" } });
    fireEvent.click(utils.getByTestId("browser-import-submit"));

    const line = await waitFor(() => utils.getByTestId("browser-import-error"));
    expect(line.textContent).toContain("Couldn't import notes.txt");
    await new Promise((r) => setTimeout(r, 0));
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "import_audio",
      ),
    ).toHaveLength(0);
  });

  it("clicking Slicer with no imported audio opens an inline import row, not an error", async () => {
    const transport = new FakeTransport();
    const ctx = (await transport.query({
      query: "get_context",
      args: {},
    })) as ProjectContext;
    const utils = render(() => (
      <Browser transport={transport} context={() => ctx} />
    ));
    await waitFor(() => utils.getByTestId("browser-instrument-slicer"));

    fireEvent.click(utils.getByTestId("browser-instrument-slicer"));

    // The calm "pick a file" step right under the Slicer entry — and
    // not a single error-styled element anywhere in the panel.
    const row = await waitFor(() => utils.getByTestId("browser-slicer-row"));
    expect(row.textContent).toContain("Pick one");
    expect(utils.container.querySelector(".field-error")).toBeNull();

    // Outside Tauri the row's Import… reveals the docked path field.
    fireEvent.click(utils.getByTestId("browser-slicer-import"));
    const input = await waitFor(() =>
      utils.getByTestId("browser-slicer-import-input"),
    );

    // The fake cannot read files: answer import_audio with a seeded
    // id like a real core would; the rest of the gesture runs for
    // real.
    const audioId = transport.seedAudio({
      name: "loop.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const real = transport.dispatch.bind(transport);
    const spy = vi
      .spyOn(transport, "dispatch")
      .mockImplementation(
        (cmd: unknown, opts?: Parameters<FakeTransport["dispatch"]>[1]) =>
          (cmd as { cmd: string }).cmd === "import_audio"
            ? Promise.resolve<DispatchResult>({
                ok: true,
                value: { audio_id: audioId },
                changed: true,
              })
            : real(cmd, opts),
      );

    fireEvent.input(input, { target: { value: "/music/loop.wav" } });
    fireEvent.click(utils.getByTestId("browser-slicer-import-submit"));

    // Success closes the row.
    await waitFor(() =>
      expect(utils.queryByTestId("browser-slicer-row")).toBeNull(),
    );

    // ONE undo step: import_audio → add_track → set_instrument
    // (slicer) → pattern + clip inside a single begin_tx…end_tx, and
    // never add_audio_clip — no raw audio clip on the playlist.
    const calls = spy.mock.calls.map(([c]) => (c as { cmd: string }).cmd);
    const begin = calls.indexOf("begin_tx");
    const end = calls.indexOf("end_tx", begin + 1);
    expect(begin).toBeGreaterThanOrEqual(0);
    expect(end).toBeGreaterThan(begin);
    expect(calls.slice(begin + 1, end)).toEqual([
      "import_audio",
      "add_track",
      "set_instrument",
      "create_pattern",
      "add_pattern_clip",
    ]);
    expect(calls).not.toContain("add_audio_clip");
    const setInstrument = spy.mock.calls.find(
      ([c]) => (c as { cmd: string }).cmd === "set_instrument",
    );
    expect((setInstrument![0] as { args: unknown }).args).toEqual(
      expect.objectContaining({ preset: "slicer", audio: audioId }),
    );
  });

  it("a bad path in the Slicer import row shows the friendly import error, no dispatch", async () => {
    const transport = new FakeTransport();
    const ctx = (await transport.query({
      query: "get_context",
      args: {},
    })) as ProjectContext;
    const utils = render(() => (
      <Browser transport={transport} context={() => ctx} />
    ));
    await waitFor(() => utils.getByTestId("browser-instrument-slicer"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(utils.getByTestId("browser-instrument-slicer"));
    fireEvent.click(
      await waitFor(() => utils.getByTestId("browser-slicer-import")),
    );
    const input = await waitFor(() =>
      utils.getByTestId("browser-slicer-import-input"),
    );
    fireEvent.input(input, { target: { value: "/notes.txt" } });
    fireEvent.click(utils.getByTestId("browser-slicer-import-submit"));

    const line = await waitFor(() => utils.getByTestId("browser-slicer-error"));
    expect(line.textContent).toContain("Couldn't import notes.txt");
    expect(line.textContent).toContain("only WAV and MP3 files work");
    await new Promise((r) => setTimeout(r, 0));
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "import_audio",
      ),
    ).toHaveLength(0);
    // The row stays open so a corrected path can be submitted.
    expect(utils.getByTestId("browser-slicer-row")).toBeTruthy();
  });

  it("Slicer chops the latest import by order, not map key order", async () => {
    const transport = new FakeTransport();
    // Seed so the LAST map key is the OLDER import — map order would
    // pick "older", order picks "newer".
    transport.seedAudio({
      id: "newer",
      name: "newer.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
      order: 2,
    });
    transport.seedAudio({
      id: "older",
      name: "older.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
      order: 1,
    });
    const ctx = (await transport.query({
      query: "get_context",
      args: {},
    })) as ProjectContext;
    const utils = render(() => (
      <Browser transport={transport} context={() => ctx} />
    ));
    await waitFor(() => utils.getByTestId("browser-instrument-slicer"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(utils.getByTestId("browser-instrument-slicer"));

    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({
          cmd: "set_instrument",
          args: expect.objectContaining({ preset: "slicer", audio: "newer" }),
        }),
      ),
    );
  });

  it("clicking a kit sample dispatches preview_sample with the kit ref", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("kit-sample-snare"));

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(utils.getByTestId("kit-sample-snare"));

    expect(spy).toHaveBeenCalledWith({
      cmd: "preview_sample",
      args: { sample: "kit:snare" },
    });
    await waitFor(() =>
      expect(utils.queryByTestId("browser-preview-error")).toBeNull(),
    );
  });

  it("clicking a folder result dispatches preview_sample with the path", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });
    const item = await waitFor(() =>
      utils.getByTestId("result-folder-deep_kick_01"),
    );

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(item);

    expect(spy).toHaveBeenCalledWith({
      cmd: "preview_sample",
      args: { path: "/samples/drums/deep_kick_01.wav" },
    });
  });

  it("shows the core's error inline when a preview is rejected", async () => {
    const transport = new FakeTransport({
      library: {
        folders: ["/samples/drums"],
        files: ["/samples/drums/bell.mp3"],
      },
    });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "bell" },
    });
    const item = await waitFor(() => utils.getByTestId("result-folder-bell"));

    fireEvent.click(item);
    await waitFor(() =>
      // Plain text on screen; the raw path detail stays on the title.
      expect(utils.getByTestId("browser-preview-error").title).toContain(
        ".wav",
      ),
    );
  });
});

/**
 * A stub transport for the indexing stories: `ml_status` flips between
 * indexing and ready under the test's control; `search_samples`
 * records its calls and reports the given vibe_status on vibe modes.
 */
const mlTransport = (opts: {
  isIndexing: () => boolean;
  searches?: { query: string; mode: unknown }[];
  vibeStatus?: () => string;
}): Transport => ({
  dispatch: () => Promise.resolve({ ok: true, value: {}, changed: false }),
  query: (q) => {
    const w = q as { query?: string; args?: Record<string, unknown> };
    if (w.query === "ml_status") {
      const indexing = opts.isIndexing();
      return Promise.resolve({
        runtime_available: true,
        models: [
          {
            name: "clap",
            ready: true,
            downloading: false,
            bytes_done: 100,
            bytes_total: 100,
          },
        ],
        indexing: [
          {
            folder: "/samples/my-samples",
            state: indexing ? "indexing" : "ready",
            done: indexing ? 120 : 800,
            total: 800,
            failed: 0,
          },
        ],
      });
    }
    if (w.query === "search_samples") {
      opts.searches?.push({
        query: String(w.args?.query),
        mode: w.args?.mode,
      });
      return Promise.resolve({
        results: [],
        total: 0,
        ...(w.args?.mode === "name"
          ? {}
          : { vibe_status: opts.vibeStatus?.() ?? "ready" }),
      });
    }
    if (w.query === "list_library_folders") {
      return Promise.resolve({ folders: [] });
    }
    if (w.query === "list_instruments_and_presets") {
      return Promise.resolve({ instruments: [] });
    }
    return Promise.reject(new Error(`unexpected query ${w.query}`));
  },
  onChange: () => () => {},
});

describe("browser search mode + indexing", () => {
  it("the search-mode switch sends mode to search_samples", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    await transport.dispatch({
      cmd: "download_model",
      args: { name: "clap" },
    });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("kit-sample-kick"));

    // The switch is a radio group named "Search mode", default Name.
    expect(utils.getByRole("radiogroup", { name: "Search mode" })).toBeTruthy();
    expect(
      (utils.getByRole("radio", { name: "Name" }) as HTMLInputElement).checked,
    ).toBe(true);

    const spy = vi.spyOn(transport, "query");
    fireEvent.click(utils.getByRole("radio", { name: "Both" }));
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({
          query: "search_samples",
          args: expect.objectContaining({ query: "kick", mode: "both" }),
        }),
      ),
    );
    expect(utils.getByTestId("browser-kit").textContent).toContain("kick");
  });

  it("shows the model-missing error inline for a vibe search", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() => utils.getByTestId("kit-sample-kick"));

    fireEvent.click(utils.getByRole("radio", { name: "Vibe" }));
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "punchy" },
    });
    await waitFor(() =>
      // Plain text on screen; the raw download_model hint stays on
      // the title tooltip.
      expect(utils.getByTestId("browser-search-error").title).toContain(
        'download_model {"name":"clap"}',
      ),
    );
  });

  it("shows indexing progress while ml_status reports indexing, then clears it", async () => {
    vi.useFakeTimers();
    let indexing = true;
    const transport = mlTransport({ isIndexing: () => indexing });
    const utils = render(() => <Browser transport={transport} />);
    try {
      const status = await vi.waitFor(() =>
        utils.getByRole("status", { name: "Indexing progress" }),
      );
      expect(status.textContent).toBe("Indexing 120/800 · my-samples");

      indexing = false;
      await vi.advanceTimersByTimeAsync(1100);
      await vi.waitFor(() =>
        expect(
          utils.queryByRole("status", { name: "Indexing progress" }),
        ).toBeNull(),
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-runs a vibe search once indexing finishes", async () => {
    vi.useFakeTimers();
    let indexing = true;
    const searches: { query: string; mode: unknown }[] = [];
    const transport = mlTransport({
      isIndexing: () => indexing,
      searches,
      vibeStatus: () => (indexing ? "indexing" : "ready"),
    });
    const utils = render(() => <Browser transport={transport} />);
    try {
      // The mount check finds indexing and starts the poll chain.
      await vi.waitFor(() =>
        utils.getByRole("status", { name: "Indexing progress" }),
      );

      fireEvent.click(utils.getByRole("radio", { name: "Vibe" }));
      fireEvent.input(utils.getByTestId("browser-search"), {
        target: { value: "punchy" },
      });
      const vibeSearches = () =>
        searches.filter((s) => s.mode === "vibe" && s.query === "punchy");
      await vi.waitFor(() => expect(vibeSearches()).toHaveLength(1));

      // The reply said vibe_status "indexing": when the poll sees the
      // folder finish, the same search runs again.
      indexing = false;
      await vi.advanceTimersByTimeAsync(1100);
      await vi.waitFor(() => expect(vibeSearches()).toHaveLength(2));
    } finally {
      vi.useRealTimers();
    }
  });
});
