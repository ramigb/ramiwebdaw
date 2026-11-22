import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import BranchPicker from "./BranchPicker";
import { createMirror, type ContextMirror } from "./store";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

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

interface FakeNote {
  id: string;
  key: number;
  start: number;
  len: number;
}

const getContext = async (transport: FakeTransport) =>
  (await transport.query({ query: "get_context", args: {} })) as {
    previewing?: string | null;
    branch?: { id: string; name: string | null };
    conflicts?: { id: string; entity: string; entity_id: string }[];
    project: {
      tempo_bpm: number;
      tracks: { id: string }[];
      patterns: Record<string, { notes: FakeNote[] }>;
    };
  };

const getNotes = async (transport: FakeTransport, patternId: string) => {
  const ctx = await getContext(transport);
  return ctx.project.patterns[patternId]?.notes ?? [];
};

/** Track + one-bar pattern, like the rdaw-headless starter project. */
const seedPattern = async (transport: FakeTransport) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  if (typeof track_id !== "string" || typeof pattern_id !== "string") {
    throw new Error("seed failed");
  }
  return { trackId: track_id, patternId: pattern_id };
};

/** Renders just the picker with a captured context mirror — lets tests
 * re-query context after changed:false replies (preview, create). */
const renderPicker = (transport: FakeTransport) => {
  let mirror: ContextMirror | undefined;
  const Harness = () => {
    const context = createMirror(transport);
    mirror = context;
    return <BranchPicker transport={transport} context={context} />;
  };
  const utils = render(() => <Harness />);
  const context = () => {
    if (mirror === undefined) throw new Error("mirror not captured");
    return mirror;
  };
  return { context, ...utils };
};

describe("fake branches", () => {
  it("create → switch → edit → switch back → merge → union in get_context", async () => {
    const t = new FakeTransport();
    const { patternId } = await seedPattern(t);

    const { branch_id } = await dispatch(t, {
      cmd: "create_branch",
      args: { name: "idea" },
    });
    expect(typeof branch_id).toBe("string");
    // create_branch is not undoable and writes no history entry.
    expect((await getContext(t)).branch?.id).toBe("main");

    await dispatch(t, { cmd: "switch_branch", args: { branch: "idea" } });
    expect((await getContext(t)).branch?.name).toBe("idea");
    await dispatch(t, {
      cmd: "add_notes",
      args: { pattern: patternId, notes: [{ key: 36, start: 0, len: 240 }] },
    });

    await dispatch(t, { cmd: "switch_branch", args: { branch: "main" } });
    expect(await getNotes(t, patternId)).toHaveLength(0);
    await dispatch(t, {
      cmd: "add_notes",
      args: { pattern: patternId, notes: [{ key: 38, start: 480, len: 240 }] },
    });

    const merged = await dispatch(t, {
      cmd: "merge_branch",
      args: { from: "idea" },
    });
    expect(merged.merged).toBe(true);
    expect(merged.conflicts).toEqual([]);

    const notes = await getNotes(t, patternId);
    expect(notes.map((n) => n.key).sort()).toEqual([36, 38]);
    const lb = await dispatch(t, { cmd: "list_branches", args: {} });
    const branches = (lb.branches ?? []) as { id: string; name: string }[];
    expect(branches.map((b) => b.name).sort()).toEqual(["idea", "main"]);
    expect(lb.current).toBe("main");
    // The merge wrote one moment on the merge target.
    const hist = await dispatch(t, {
      cmd: "list_history",
      args: { limit: 1 },
    });
    expect(
      (hist.entries as { message: string }[])[0]?.message,
    ).toBe("Merge idea into main");
    // A merge into the live branch is one undoable commit.
    await dispatch(t, { cmd: "undo", args: {} });
    expect((await getNotes(t, patternId)).map((n) => n.key)).toEqual([38]);
    await dispatch(t, { cmd: "redo", args: {} });
    expect((await getNotes(t, patternId)).map((n) => n.key).sort()).toEqual([
      36, 38,
    ]);
  });

  it("get_context returns the moment's snapshot while previewing", async () => {
    const t = new FakeTransport();
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 140 } });

    await dispatch(t, { cmd: "preview_moment", args: { moment: "0@fake" } });
    const ctx = await getContext(t);
    expect(ctx.previewing).toBe("0@fake");
    expect(ctx.project.tempo_bpm).toBe(120);

    // Back to live: the project is the live one again.
    await dispatch(t, { cmd: "preview_moment", args: { moment: null } });
    const live = await getContext(t);
    expect(live.previewing ?? null).toBeNull();
    expect(live.project.tempo_bpm).toBe(140);
  });

  it("create_branch from_moment forks the moment's snapshot", async () => {
    const t = new FakeTransport();
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 140 } });

    await dispatch(t, {
      cmd: "create_branch",
      args: { name: "old", from_moment: "0@fake" },
    });
    await dispatch(t, { cmd: "switch_branch", args: { branch: "old" } });
    expect((await getContext(t)).project.tempo_bpm).toBe(120);
    expect((await getContext(t)).branch?.name).toBe("old");

    // An unknown moment errors and lists the newest valid ids of the
    // live branch's history ("old" only holds the pre-fork moment).
    const bad = await t.dispatch({
      cmd: "create_branch",
      args: { name: "nope", from_moment: "99@fake" },
    } as Parameters<FakeTransport["dispatch"]>[0]);
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.message).toContain("list_history");
      expect(bad.error.message).toContain("0@fake");
    }
  });

  it("a both-sides note move reports one conflict; Keep theirs wins", async () => {
    const t = new FakeTransport();
    const { patternId } = await seedPattern(t);
    const { note_ids } = await dispatch(t, {
      cmd: "add_notes",
      args: { pattern: patternId, notes: [{ key: 36, start: 0, len: 240 }] },
    });
    const noteId = (note_ids as string[])[0];

    await dispatch(t, { cmd: "create_branch", args: { name: "b" } });
    await dispatch(t, { cmd: "switch_branch", args: { branch: "b" } });
    await dispatch(t, {
      cmd: "update_notes",
      args: { pattern: patternId, updates: [{ id: noteId, start: 480 }] },
    });
    await dispatch(t, { cmd: "switch_branch", args: { branch: "main" } });
    await dispatch(t, {
      cmd: "update_notes",
      args: { pattern: patternId, updates: [{ id: noteId, start: 960 }] },
    });

    const merged = await dispatch(t, {
      cmd: "merge_branch",
      args: { from: "b" },
    });
    const conflicts = merged.conflicts as {
      id: string;
      entity: string;
      entity_id: string;
      fields: string[];
    }[];
    expect(conflicts).toHaveLength(1);
    expect(conflicts[0].entity).toBe("note");
    expect(conflicts[0].entity_id).toBe(noteId);
    expect(conflicts[0].fields).toEqual(["start"]);
    // Merged = ours: the note sits where main moved it.
    expect((await getNotes(t, patternId))[0]?.start).toBe(960);
    expect((await getContext(t)).conflicts).toHaveLength(1);

    const resolved = await dispatch(t, {
      cmd: "resolve_conflict",
      args: { conflict_id: conflicts[0].id, pick: "theirs" },
    });
    expect(resolved.open_conflicts).toBe(0);
    expect((await getContext(t)).conflicts).toHaveLength(0);
    expect((await getNotes(t, patternId))[0]?.start).toBe(480);
    // One undoable history entry.
    const hist = await dispatch(t, { cmd: "list_history", args: { limit: 1 } });
    expect((hist.entries as { message: string }[])[0]?.message).toBe(
      `Resolve conflict: note ${noteId}`,
    );
    await dispatch(t, { cmd: "undo", args: {} });
    expect((await getNotes(t, patternId))[0]?.start).toBe(960);
  });

  it("switch_branch refuses while a transaction is open", async () => {
    const t = new FakeTransport();
    await dispatch(t, { cmd: "create_branch", args: { name: "b" } });
    await dispatch(t, { cmd: "begin_tx", args: { label: "edit" } });
    const r = await t.dispatch({
      cmd: "switch_branch",
      args: { branch: "b" },
    } as Parameters<FakeTransport["dispatch"]>[0]);
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("tx_open");
      expect(r.error.message).toContain("end_tx");
    }
    expect((await getContext(t)).branch?.id).toBe("main");
  });

  it("create_branch validates names and lists existing ones", async () => {
    const t = new FakeTransport();
    for (const name of ["", "x".repeat(65), "a/b", ".."]) {
      const r = await t.dispatch({
        cmd: "create_branch",
        args: { name },
      } as Parameters<FakeTransport["dispatch"]>[0]);
      expect(r.ok).toBe(false);
    }
    await dispatch(t, { cmd: "create_branch", args: { name: "idea" } });
    const dup = await t.dispatch({
      cmd: "create_branch",
      args: { name: "idea" },
    } as Parameters<FakeTransport["dispatch"]>[0]);
    expect(dup.ok).toBe(false);
    if (!dup.ok) {
      expect(dup.error.message).toContain("idea");
      expect(dup.error.message).toContain("main");
    }
    const unknown = await t.dispatch({
      cmd: "switch_branch",
      args: { branch: "nope" },
    } as Parameters<FakeTransport["dispatch"]>[0]);
    expect(unknown.ok).toBe(false);
    if (!unknown.ok) {
      expect(unknown.error.message).toContain("list_branches");
      expect(unknown.error.message).toContain("idea");
    }
  });
});

describe("branch picker", () => {
  it("lists branches, marks current, creates and switches", async () => {
    const t = new FakeTransport();
    const { getByTestId } = renderPicker(t);
    await waitFor(() => getByTestId("branch-name"));

    fireEvent.click(getByTestId("branch-toggle"));
    await waitFor(() => getByTestId("branch-panel"));
    expect(getByTestId("branch-row-main").hasAttribute("data-current")).toBe(
      true,
    );

    fireEvent.input(getByTestId("branch-new-name"), {
      target: { value: "idea" },
    });
    fireEvent.click(getByTestId("branch-create"));
    await waitFor(() => getByTestId("branch-panel"));
    const rows = await waitFor(() => {
      const list = getByTestId("branch-list");
      const items = [...list.querySelectorAll("li")];
      expect(items).toHaveLength(2);
      return items;
    });
    const ideaRow = rows.find(
      (r) => r.getAttribute("data-testid") !== "branch-row-main",
    );
    expect(ideaRow?.textContent).toContain("idea");

    const ideaId = ideaRow
      ?.getAttribute("data-testid")
      ?.slice("branch-row-".length);
    fireEvent.click(getByTestId(`branch-switch-${ideaId}`));
    await waitFor(() =>
      expect(getByTestId("branch-name").textContent).toBe("idea"),
    );
    expect((await getContext(t)).branch?.name).toBe("idea");
  });

  it("offers 'From this moment' only while previewing", async () => {
    const t = new FakeTransport();
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(t, { cmd: "set_tempo", args: { bpm: 140 } });
    const { context, getByTestId, queryByTestId } = renderPicker(t);
    await waitFor(() => getByTestId("branch-name"));

    fireEvent.click(getByTestId("branch-toggle"));
    await waitFor(() => getByTestId("branch-panel"));
    expect(queryByTestId("branch-create-moment")).toBeNull();

    // Preview the oldest moment (changed:false → manual mirror refresh).
    await dispatch(t, { cmd: "preview_moment", args: { moment: "0@fake" } });
    context().refresh();
    await waitFor(() => getByTestId("branch-create-moment"));

    fireEvent.input(getByTestId("branch-new-name"), {
      target: { value: "old" },
    });
    fireEvent.click(getByTestId("branch-create-moment"));
    await waitFor(() => getByTestId("branch-panel"));
    // The new branch starts at the previewed moment's snapshot.
    await dispatch(t, { cmd: "switch_branch", args: { branch: "old" } });
    context().refresh();
    expect((await getContext(t)).project.tempo_bpm).toBe(120);
  });

  it("shows conflicts with Keep ours/theirs and resolves the pick", async () => {
    const t = new FakeTransport();
    const { patternId } = await seedPattern(t);
    const { note_ids } = await dispatch(t, {
      cmd: "add_notes",
      args: { pattern: patternId, notes: [{ key: 36, start: 0, len: 240 }] },
    });
    const noteId = (note_ids as string[])[0];
    await dispatch(t, { cmd: "create_branch", args: { name: "b" } });
    await dispatch(t, { cmd: "switch_branch", args: { branch: "b" } });
    await dispatch(t, {
      cmd: "update_notes",
      args: { pattern: patternId, updates: [{ id: noteId, start: 480 }] },
    });
    await dispatch(t, { cmd: "switch_branch", args: { branch: "main" } });
    await dispatch(t, {
      cmd: "update_notes",
      args: { pattern: patternId, updates: [{ id: noteId, start: 960 }] },
    });
    await dispatch(t, { cmd: "merge_branch", args: { from: "b" } });

    const { getByTestId, queryByTestId } = renderPicker(t);
    await waitFor(() => getByTestId("branch-conflict-badge"));
    expect(getByTestId("branch-conflict-badge").textContent).toBe("1");

    fireEvent.click(getByTestId("branch-toggle"));
    await waitFor(() => getByTestId("branch-conflicts"));
    expect(getByTestId("conflict-cf1").textContent).toContain("note");

    fireEvent.click(getByTestId("conflict-theirs-cf1"));
    await waitFor(() =>
      expect(queryByTestId("branch-conflict-badge")).toBeNull(),
    );
    expect((await getNotes(t, patternId))[0]?.start).toBe(480);
  });

  it("shows the switch refusal error while a transaction is open", async () => {
    const t = new FakeTransport();
    await dispatch(t, { cmd: "create_branch", args: { name: "b" } });
    await dispatch(t, { cmd: "begin_tx", args: { label: "edit" } });
    const { getByTestId, container } = render(
      () => <App transport={t} />,
    );
    await waitFor(() => getByTestId("branch-toggle"));

    fireEvent.click(getByTestId("branch-toggle"));
    await waitFor(() => getByTestId("branch-panel"));
    const row = container.querySelector('[data-testid^="branch-row-"]:not([data-testid="branch-row-main"])');
    const id = row?.getAttribute("data-testid")?.slice("branch-row-".length);
    fireEvent.click(getByTestId(`branch-switch-${id}`));

    await waitFor(() => getByTestId("branch-error"));
    // Plain-language next step; the raw tx_open detail (end_tx hint)
    // stays on the title tooltip.
    expect(getByTestId("branch-error").textContent).toContain(
      "wait a moment",
    );
    expect(getByTestId("branch-error").title).toContain(
      "cannot run while transaction",
    );
    expect(getByTestId("branch-error").title).toContain("end_tx");
    expect((await getContext(t)).branch?.id).toBe("main");
  });
});
