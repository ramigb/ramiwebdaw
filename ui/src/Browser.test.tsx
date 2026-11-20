import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import Browser from "./Browser";
import { FakeTransport } from "./transport/fake";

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
    expect(item.textContent).toContain("preview only");

    // The kit hit on the same search IS draggable.
    const kitItem = utils.getByTestId("result-kit-kick");
    expect(kitItem.getAttribute("draggable")).toBe("true");
  });
});
