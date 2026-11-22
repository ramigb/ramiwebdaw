import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import Browser from "./Browser";
import { FakeTransport } from "./transport/fake";
import type { Transport } from "./transport/transport";

afterEach(cleanup);

const LIBRARY = {
  folders: ["/samples/drums"],
  files: ["/samples/drums/deep_kick_01.wav", "/samples/drums/notes.txt"],
};

describe("browser", () => {
  it("search dispatches search_samples mode name and renders kit results first", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    // The starter kit fills from broad search probes on mount.
    await waitFor(() => utils.getByTestId("kit-sample-kick"));

    const spy = vi.spyOn(transport, "query");
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });

    const results = await waitFor(() => utils.getByTestId("browser-results"));
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        query: "search_samples",
        args: expect.objectContaining({ query: "kick", mode: "name" }),
      }),
    );

    // Kit hits rank before folder hits; the kit row is draggable.
    const items = results.querySelectorAll("[data-source]");
    expect(items[0].getAttribute("data-source")).toBe("kit");
    expect(utils.getByTestId("result-kit-kick")).toBeTruthy();
    expect(utils.getByTestId("result-folder-deep_kick_01")).toBeTruthy();
    // Non-audio files are not indexed.
    expect(results.textContent).not.toContain("notes");
  });

  it("lists library folders and dispatches add_library_folder", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    await waitFor(() =>
      expect(utils.getByTestId("browser-folder-list").textContent).toContain(
        "/samples/drums",
      ),
    );

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.input(utils.getByTestId("browser-folder-input"), {
      target: { value: "/samples/new" },
    });
    fireEvent.click(utils.getByTestId("browser-add-folder"));

    expect(spy).toHaveBeenCalledWith({
      cmd: "add_library_folder",
      args: { path: "/samples/new" },
    });
    await waitFor(() =>
      expect(utils.getByTestId("browser-folder-list").textContent).toContain(
        "/samples/new",
      ),
    );
  });

  it("shows the core's error text when add_library_folder is rejected", async () => {
    const transport = new FakeTransport({
      library: { folders: [], dirs: [] },
    });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.input(utils.getByTestId("browser-folder-input"), {
      target: { value: "/missing" },
    });
    fireEvent.click(utils.getByTestId("browser-add-folder"));
    await waitFor(() =>
      expect(utils.getByTestId("browser-folder-error").textContent).toContain(
        "does not exist",
      ),
    );
  });

  it("folder results are listed but not draggable", async () => {
    const transport = new FakeTransport({ library: LIBRARY });
    const utils = render(() => <Browser transport={transport} />);
    fireEvent.input(utils.getByTestId("browser-search"), {
      target: { value: "kick" },
    });
    const item = await waitFor(() =>
      utils.getByTestId("result-folder-deep_kick_01"),
    );
    expect(item.getAttribute("draggable")).not.toBe("true");
    // A visible "+" adds it to the Playlist (the right-click menu's
    // "Add to the Playlist" is only a shortcut for it).
    expect(
      utils.getByTestId("result-folder-add-deep_kick_01").getAttribute(
        "aria-label",
      ),
    ).toBe("Add deep_kick_01 to the Playlist");

    // The kit hit on the same search IS draggable.
    const kitItem = utils.getByTestId("result-kit-kick");
    expect(kitItem.getAttribute("draggable")).toBe("true");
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
      expect(utils.getByTestId("browser-preview-error").textContent).toContain(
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
    const results = await waitFor(() => utils.getByTestId("browser-results"));
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        query: "search_samples",
        args: expect.objectContaining({ query: "kick", mode: "both" }),
      }),
    );
    expect(results.textContent).toContain("kick");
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
      expect(utils.getByTestId("browser-search-error").textContent).toContain(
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
