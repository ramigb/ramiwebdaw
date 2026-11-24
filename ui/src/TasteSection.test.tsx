import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import SettingsPanel from "./SettingsPanel";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const open = () => true;

const renderPanel = (transport: FakeTransport) =>
  render(() => <SettingsPanel transport={transport} open={open} />);

const getTaste = (transport: FakeTransport) =>
  transport.query({ query: "get_taste", args: {} }) as Promise<{
    active: { id: string; notes: string[] };
    profiles: { id: string; name: string }[];
  }>;

/** A .taste file the fake's import can read — the same JSON shape
 * `export_taste` writes (crates/core/src/taste.rs). */
const SAM_TASTE = JSON.stringify({
  id: "tp-sam",
  name: "Sam's taste",
  stats: {
    tempo_hist: { "90": 2, "120": 5 },
    swing: { n: 3, mean: 0.65 },
    velocity: { drums: { n: 4, min: 60, max: 90, mean: 75 } },
    dice_kept: { rhythm: { n: 3, mean: 0.5 } },
    dice_discarded: { rhythm: { n: 1, mean: 0.8 } },
  },
  notes: ["soft kick"],
});

describe("settings taste section", () => {
  it("taste: add and remove a note dispatches and re-renders from get_taste", async () => {
    const transport = new FakeTransport();
    const { getByTestId, queryByText } = renderPanel(transport);
    const input = (await waitFor(() =>
      getByTestId("taste-note-input"),
    )) as HTMLInputElement;
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(input, { target: { value: "hats ~60% velocity" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "add_taste_note",
      args: { text: "hats ~60% velocity" },
    });

    await waitFor(() =>
      expect(queryByText("hats ~60% velocity")).not.toBeNull(),
    );

    fireEvent.click(getByTestId("taste-note-remove-0"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "remove_taste_note",
      args: { index: 0 },
    });
    await waitFor(() => expect(queryByText("hats ~60% velocity")).toBeNull());
    expect((await getTaste(transport)).active.notes).toEqual([]);
  });

  it("taste: editing a note inline dispatches edit_taste_note on Enter", async () => {
    const transport = new FakeTransport();
    await transport.dispatch({
      cmd: "add_taste_note",
      args: { text: "hats ~60% velocity" },
    });
    const { getByTestId, queryByTestId, queryByText } = renderPanel(transport);
    await waitFor(() => getByTestId("taste-note-edit-0"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("taste-note-edit-0"));
    const input = (await waitFor(() =>
      getByTestId("taste-note-edit-input-0"),
    )) as HTMLInputElement;
    expect(input.value).toBe("hats ~60% velocity");
    expect(document.activeElement).toBe(input);
    // The note text and its Edit/Remove buttons fold away while editing.
    expect(queryByTestId("taste-note-remove-0")).toBeNull();

    fireEvent.input(input, { target: { value: "likes swung 16ths" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "edit_taste_note",
      args: { index: 0, text: "likes swung 16ths" },
    });
    await waitFor(() =>
      expect(queryByTestId("taste-note-edit-input-0")).toBeNull(),
    );
    await waitFor(() =>
      expect(queryByText("likes swung 16ths")).not.toBeNull(),
    );
    expect((await getTaste(transport)).active.notes).toEqual([
      "likes swung 16ths",
    ]);
  });

  it("taste: Escape or Cancel discards the edit without dispatching", async () => {
    const transport = new FakeTransport();
    await transport.dispatch({
      cmd: "add_taste_note",
      args: { text: "soft kick" },
    });
    const { getByTestId, queryByTestId, queryByText } = renderPanel(transport);
    await waitFor(() => getByTestId("taste-note-edit-0"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("taste-note-edit-0"));
    const input = (await waitFor(() =>
      getByTestId("taste-note-edit-input-0"),
    )) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "changed" } });
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() =>
      expect(queryByTestId("taste-note-edit-input-0")).toBeNull(),
    );

    // Same for the Cancel button.
    fireEvent.click(getByTestId("taste-note-edit-0"));
    const input2 = (await waitFor(() =>
      getByTestId("taste-note-edit-input-0"),
    )) as HTMLInputElement;
    fireEvent.input(input2, { target: { value: "changed" } });
    fireEvent.click(getByTestId("taste-note-cancel-0"));
    await waitFor(() =>
      expect(queryByTestId("taste-note-edit-input-0")).toBeNull(),
    );

    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd: string }).cmd === "edit_taste_note",
      ),
    ).toEqual([]);
    expect(queryByText("soft kick")).not.toBeNull();
    expect((await getTaste(transport)).active.notes).toEqual(["soft kick"]);
  });

  it("taste: an empty edit disables Save; an unchanged one just closes", async () => {
    const transport = new FakeTransport();
    await transport.dispatch({
      cmd: "add_taste_note",
      args: { text: "soft kick" },
    });
    const { getByTestId, queryByTestId } = renderPanel(transport);
    await waitFor(() => getByTestId("taste-note-edit-0"));

    fireEvent.click(getByTestId("taste-note-edit-0"));
    const input = (await waitFor(() =>
      getByTestId("taste-note-edit-input-0"),
    )) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "   " } });
    expect(
      (getByTestId("taste-note-save-0") as HTMLButtonElement).disabled,
    ).toBe(true);

    // Back to the stored text: Save folds the field, no dispatch.
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.input(input, { target: { value: "soft kick" } });
    expect(
      (getByTestId("taste-note-save-0") as HTMLButtonElement).disabled,
    ).toBe(false);
    fireEvent.click(getByTestId("taste-note-save-0"));
    await waitFor(() =>
      expect(queryByTestId("taste-note-edit-input-0")).toBeNull(),
    );
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd: string }).cmd === "edit_taste_note",
      ),
    ).toEqual([]);
  });

  it("taste: an edit error reads like the other taste errors", async () => {
    const transport = new FakeTransport();
    await transport.dispatch({
      cmd: "add_taste_note",
      args: { text: "soft kick" },
    });
    const { getByTestId } = renderPanel(transport);
    await waitFor(() => getByTestId("taste-note-edit-0"));

    fireEvent.click(getByTestId("taste-note-edit-0"));
    const input = (await waitFor(() =>
      getByTestId("taste-note-edit-input-0"),
    )) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "x".repeat(281) } });
    fireEvent.click(getByTestId("taste-note-save-0"));

    await waitFor(() =>
      expect(getByTestId("taste-error").textContent).toContain(
        "Couldn't edit the note.",
      ),
    );
    // Plain language on screen; the agent-facing detail sits on title.
    expect(getByTestId("taste-error").textContent).not.toContain("{");
    expect(getByTestId("taste-error").title).toContain("1–280");
  });

  it("taste: picking a profile dispatches set_active_taste", async () => {
    const transport = new FakeTransport();
    transport.fakeTasteFiles.set("/tmp/sam.taste", SAM_TASTE);
    await transport.dispatch({
      cmd: "import_taste",
      args: { path: "/tmp/sam.taste" },
    });
    const { getByTestId } = renderPanel(transport);
    const select = (await waitFor(() =>
      getByTestId("taste-profile-select"),
    )) as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(2));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(select, { target: { value: "tp-sam" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_active_taste",
      args: { profile_id: "tp-sam" },
    });

    // The view re-queries get_taste: new selection plus the imported
    // profile's note replace the previous profile's state.
    await waitFor(() => expect(select.value).toBe("tp-sam"));
    await waitFor(() => expect(getByTestId("taste-note-remove-0")));
    expect((await getTaste(transport)).active.id).toBe("tp-sam");
  });

  it("taste: outside Tauri the inline path rows stay hidden until the Export…/Import… buttons open them", async () => {
    const transport = new FakeTransport();
    const { getByTestId, queryByTestId } = renderPanel(transport);
    await waitFor(() => getByTestId("taste-export-pick"));

    // No native dialog outside Tauri: both rows start folded away.
    expect(queryByTestId("taste-export-path")).toBeNull();
    expect(queryByTestId("taste-import-path")).toBeNull();

    fireEvent.click(getByTestId("taste-export-pick"));
    const exportPath = (await waitFor(() =>
      getByTestId("taste-export-path"),
    )) as HTMLInputElement;
    expect(queryByTestId("taste-import-path")).toBeNull();

    // The revealed row dispatches exactly like before.
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.input(exportPath, { target: { value: "/tmp/mine.taste" } });
    fireEvent.click(getByTestId("taste-export"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "export_taste",
      args: { path: "/tmp/mine.taste" },
    });
    await waitFor(() =>
      expect(getByTestId("taste-export-status").textContent).toBe("Exported"),
    );

    fireEvent.click(getByTestId("taste-import-pick"));
    const importPath = (await waitFor(() =>
      getByTestId("taste-import-path"),
    )) as HTMLInputElement;
    fireEvent.input(importPath, { target: { value: "/tmp/mine.taste" } });
    fireEvent.click(getByTestId("taste-import"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "import_taste",
      args: { path: "/tmp/mine.taste" },
    });
    await waitFor(() =>
      expect(getByTestId("taste-import-status").textContent).toContain(
        "Imported",
      ),
    );
  });

  it("taste: export then import shows the imported profile in the picker", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    fireEvent.click(await waitFor(() => getByTestId("taste-export-pick")));
    const exportPath = (await waitFor(() =>
      getByTestId("taste-export-path"),
    )) as HTMLInputElement;
    const select = getByTestId("taste-profile-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(1));

    fireEvent.input(exportPath, { target: { value: "/tmp/mine.taste" } });
    fireEvent.click(getByTestId("taste-export"));
    await waitFor(() =>
      expect(getByTestId("taste-export-status").textContent).toBe("Exported"),
    );

    fireEvent.click(getByTestId("taste-import-pick"));
    const importPath = (await waitFor(() =>
      getByTestId("taste-import-path"),
    )) as HTMLInputElement;
    fireEvent.input(importPath, { target: { value: "/tmp/mine.taste" } });
    fireEvent.click(getByTestId("taste-import"));

    await waitFor(() =>
      expect(getByTestId("taste-import-status").textContent).toBe(
        "Imported My taste",
      ),
    );
    // The imported profile lands in get_taste → profiles (not active).
    await waitFor(() => expect(select.options.length).toBe(2));
    expect((await getTaste(transport)).profiles).toHaveLength(2);
  });

  it("taste: an export error shows the core's message", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = renderPanel(transport);
    fireEvent.click(await waitFor(() => getByTestId("taste-export-pick")));
    const exportPath = (await waitFor(() =>
      getByTestId("taste-export-path"),
    )) as HTMLInputElement;

    fireEvent.input(exportPath, { target: { value: "/tmp/nope.txt" } });
    fireEvent.click(getByTestId("taste-export"));

    await waitFor(() =>
      // Plain language on screen; the core's raw message stays on the
      // title tooltip.
      expect(getByTestId("taste-export-status").textContent).toContain(
        "Couldn't export the taste profile.",
      ),
    );
    expect(getByTestId("taste-export-status").title).toContain(
      'path must end in .taste (got "/tmp/nope.txt")',
    );
  });

  it("taste: stats rows render from get_taste; an empty profile shows the hint", async () => {
    const transport = new FakeTransport();
    transport.fakeTasteFiles.set("/tmp/sam.taste", SAM_TASTE);
    await transport.dispatch({
      cmd: "import_taste",
      args: { path: "/tmp/sam.taste" },
    });
    const { getByTestId } = renderPanel(transport);

    // The seeded default profile learned nothing yet.
    await waitFor(() =>
      expect(getByTestId("taste-stats-empty").textContent).toBe(
        "No taste learned yet — keep some alternatives",
      ),
    );
    expect(getByTestId("taste-swing-mean").textContent).toBe("—");

    const select = getByTestId("taste-profile-select") as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(2));
    fireEvent.change(select, { target: { value: "tp-sam" } });

    await waitFor(() =>
      expect(getByTestId("taste-swing-mean").textContent).toBe("0.65 (n=3)"),
    );
    expect(getByTestId("taste-tempo").textContent).toBe("120 bpm");
    expect(getByTestId("taste-velocity-drums").textContent).toBe(
      "drums: mean 75.0, 60–90",
    );
    expect(getByTestId("taste-dice-rhythm").textContent).toBe(
      "rhythm: kept 3, discarded 1",
    );
  });
});
