import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import ProjectMenu, { type ProjectMenuApi } from "./ProjectMenu";
import { createMirror, type ContextMirror } from "./store";
import { FakeTransport } from "./transport/fake";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

// The mirror is created ONCE inside the render callback — passing
// `context={createMirror(t)}` inlines the call into the prop getter and
// every props.context read would build a fresh mirror (a get_context
// storm). Same discipline as ExportPanel.test.tsx's panel().
const menu = (
  t: FakeTransport,
  api?: { current?: ProjectMenuApi },
  holder?: { context?: ContextMirror },
) =>
  render(() => {
    const context = createMirror(t);
    if (holder !== undefined) holder.context = context;
    return (
      <ProjectMenu
        transport={t}
        context={context}
        register={(a) => {
          if (api !== undefined) api.current = a;
        }}
      />
    );
  });

const openMenu = async () => {
  fireEvent.click(screen.getByRole("button", { name: "Project menu" }));
  await screen.findByTestId("project-menu");
};

const calls = (
  dispatch: { mock: { calls: unknown[][] } },
  cmd: string,
) =>
  dispatch.mock.calls.filter(
    ([c]) => (c as { cmd?: string }).cmd === cmd,
  );

interface Ctx {
  project_path: string | null;
  can_undo: boolean;
  project: { name: string; tracks: { name: string }[] };
}

const getContext = async (t: FakeTransport): Promise<Ctx> =>
  (await t.query({ query: "get_context", args: {} })) as Ctx;

describe("ProjectMenu", () => {
  it("opens_from_the_top_bar_button_and_closes_on_escape", async () => {
    const t = new FakeTransport();
    menu(t);
    await openMenu();
    // The four commands, as menuitems — and the saved-state line.
    expect(
      screen.getByRole("menuitem", { name: "Save project" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("menuitem", { name: "Save project as" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("menuitem", { name: "Open project" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("menuitem", { name: "New project" }),
    ).toBeTruthy();
    await waitFor(() =>
      expect(screen.getByTestId("project-saved-in").textContent).toBe(
        "Not saved yet",
      ),
    );
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("project-menu")).toBeNull(),
    );
  });

  it("save_on_an_unsaved_project_shows_the_inline_folder_field", async () => {
    const t = new FakeTransport();
    menu(t);
    await openMenu();
    // No project_path yet and no native dialog in jsdom → "Save"
    // falls through to the docked "Project folder" field.
    fireEvent.click(screen.getByRole("menuitem", { name: "Save project" }));
    await screen.findByRole("textbox", { name: "Project folder" });
    expect(screen.getByTestId("project-menu")).toBeTruthy();
  });

  it("typing_a_folder_and_save_dispatches_save_project_then_footer_shows_it", async () => {
    const t = new FakeTransport();
    const dispatch = vi.spyOn(t, "dispatch");
    menu(t);
    await openMenu();
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Save project as" }),
    );
    fireEvent.input(
      await screen.findByRole("textbox", { name: "Project folder" }),
      { target: { value: "/tmp/proj-a" } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));
    await waitFor(() =>
      expect(calls(dispatch, "save_project")).toHaveLength(1),
    );
    expect(calls(dispatch, "save_project")[0][0]).toEqual({
      cmd: "save_project",
      args: { path: "/tmp/proj-a" },
    });
    // Success closes the menu and announces the status.
    await waitFor(() =>
      expect(screen.queryByTestId("project-menu")).toBeNull(),
    );
    await waitFor(() =>
      expect(screen.getByTestId("project-status").textContent).toBe(
        "Saved",
      ),
    );
    // Reopened, the footer names the saved folder.
    await openMenu();
    await waitFor(() =>
      expect(screen.getByTestId("project-saved-in").textContent).toBe(
        "Saved in /tmp/proj-a",
      ),
    );
  });

  it("ctrl_s_saves_again_with_no_path_once_the_project_is_saved", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "save_project", args: { path: "/tmp/proj-b" } });
    const dispatch = vi.spyOn(t, "dispatch");
    const api: { current?: ProjectMenuApi } = {};
    menu(t, api);
    // The mirror must see project_path first — the footer proves it.
    await openMenu();
    await waitFor(() =>
      expect(screen.getByTestId("project-saved-in").textContent).toBe(
        "Saved in /tmp/proj-b",
      ),
    );
    // App's Ctrl+S handler calls the registered api — same Save as the
    // menuitem, so it reuses the saved dir and sends no path.
    api.current?.save();
    await waitFor(() =>
      expect(calls(dispatch, "save_project")).toHaveLength(1),
    );
    expect(calls(dispatch, "save_project")[0][0]).toEqual({
      cmd: "save_project",
      args: {},
    });
    await waitFor(() =>
      expect(screen.getByTestId("project-status").textContent).toBe(
        "Saved",
      ),
    );
  });

  it("new_project_over_unsaved_changes_asks_then_resets_the_tracks", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "add_track", args: { kind: "instrument" } });
    const dispatch = vi.spyOn(t, "dispatch");
    const holder: { context?: ContextMirror } = {};
    menu(t, undefined, holder);
    // Wait for the mirror itself to see the added track (can_undo
    // true) — that's what the New-project confirm reads.
    await openMenu();
    await waitFor(() =>
      expect(holder.context?.()?.can_undo).toBe(true),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "New project" }));
    // Inline confirm — never a confirm() dialog.
    const confirm = await screen.findByTestId("project-confirm");
    expect(confirm.textContent).toContain(
      "Start a new project? Unsaved changes are lost.",
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Start new project" }),
    );
    await waitFor(() =>
      expect(calls(dispatch, "new_project")).toHaveLength(1),
    );
    await waitFor(async () =>
      expect(
        (await getContext(t)).project.tracks.map((tr) => tr.name),
      ).toEqual([]),
    );
    await waitFor(() =>
      expect(screen.getByTestId("project-status").textContent).toBe(
        "New project",
      ),
    );
  });

  it("open_with_the_saved_path_brings_the_tracks_back", async () => {
    const t = new FakeTransport();
    await t.dispatch({
      cmd: "add_track",
      args: { kind: "instrument", name: "Bass" },
    });
    await t.dispatch({ cmd: "save_project", args: { path: "/tmp/proj-c" } });
    await t.dispatch({ cmd: "new_project", args: {} });
    menu(t);
    await openMenu();
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Open project" }),
    );
    fireEvent.input(
      await screen.findByRole("textbox", { name: "Project folder" }),
      { target: { value: "/tmp/proj-c" } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Open project" }));
    // The fresh project is unsaved → the inline confirm first.
    await screen.findByTestId("project-confirm");
    fireEvent.click(
      screen.getByRole("button", { name: "Open project anyway" }),
    );
    await waitFor(async () =>
      expect(
        (await getContext(t)).project.tracks.map((tr) => tr.name),
      ).toContain("Bass"),
    );
    await waitFor(() =>
      expect(screen.getByTestId("project-status").textContent).toBe(
        "Opened Untitled",
      ),
    );
    await openMenu();
    await waitFor(() =>
      expect(screen.getByTestId("project-saved-in").textContent).toBe(
        "Saved in /tmp/proj-c",
      ),
    );
  });

  it("an_unknown_folder_shows_a_plain_sentence_not_the_wire_error", async () => {
    const t = new FakeTransport();
    menu(t);
    await openMenu();
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Open project" }),
    );
    fireEvent.input(
      await screen.findByRole("textbox", { name: "Project folder" }),
      { target: { value: "/tmp/never-saved" } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Open project" }));
    // Unsaved → confirm first, then the dispatch runs and fails.
    await screen.findByTestId("project-confirm");
    fireEvent.click(
      screen.getByRole("button", { name: "Open project anyway" }),
    );
    const err = await screen.findByTestId("project-error");
    expect(err.textContent).toContain("Couldn't open the project.");
    // The raw io message (path, project.loro name, code) stays on the
    // title — never rendered.
    expect(err.textContent).not.toMatch(
      /[{}"]|invalid_args|no_project_path|project\.loro/,
    );
    expect(err.title).toContain("project.loro");
  });

  it("a_transaction_open_maps_to_finish_the_current_edit_first", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "begin_tx", args: { label: "agent run" } });
    menu(t);
    await openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: "New project" }));
    await screen.findByTestId("project-confirm");
    fireEvent.click(
      screen.getByRole("button", { name: "Start new project" }),
    );
    const err = await screen.findByTestId("project-error");
    expect(err.textContent).toBe(
      "Finish the current edit first, then try again.",
    );
    await t.dispatch({ cmd: "end_tx", args: {} });
  });
});
