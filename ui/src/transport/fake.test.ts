import { describe, expect, it } from "vitest";
import { FakeTransport } from "./fake";

interface Context {
  project: { name: string; tempo_bpm: number; schema_version: number };
  can_undo: boolean;
  can_redo: boolean;
}

const getContext = (t: FakeTransport) =>
  t.query({ query: "get_context", args: {} }) as Promise<Context>;

describe("FakeTransport", () => {
  it("applies set_tempo, fires onChange, and get_context reflects it", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    expect(r).toEqual({ ok: true, value: { tempo_bpm: 90 }, changed: true });
    expect(fired).toBe(1);

    const ctx = await getContext(t);
    expect(ctx.project.tempo_bpm).toBe(90);
    expect(ctx.can_undo).toBe(true);
  });

  it("rejects an out-of-range bpm and names the range in the message", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 400 } });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("40");
      expect(r.error.message).toContain("300");
    }
    expect(fired).toBe(0);
    expect((await getContext(t)).project.tempo_bpm).toBe(90);
  });

  it("undoes and redoes a tempo change", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    await t.dispatch({ cmd: "set_tempo", args: { bpm: 150 } });

    const u = await t.dispatch({ cmd: "undo", args: {} });
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    expect((await getContext(t)).project.tempo_bpm).toBe(90);

    const r = await t.dispatch({ cmd: "redo", args: {} });
    expect(r).toEqual({ ok: true, value: { redone: true }, changed: true });
    expect((await getContext(t)).project.tempo_bpm).toBe(150);
  });

  it("reports {undone:false} when there is nothing to undo", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const u = await t.dispatch({ cmd: "undo", args: {} });
    expect(u).toEqual({ ok: true, value: { undone: false }, changed: false });
    expect(fired).toBe(0);
  });

  it("renames the project", async () => {
    const t = new FakeTransport();
    const r = await t.dispatch({
      cmd: "rename_project",
      args: { name: "  Boom bap  " },
    });
    expect(r).toEqual({ ok: true, value: { name: "Boom bap" }, changed: true });
    expect((await getContext(t)).project.name).toBe("Boom bap");

    const bad = await t.dispatch({
      cmd: "rename_project",
      args: { name: "   " },
    });
    expect(bad.ok).toBe(false);
  });
});
