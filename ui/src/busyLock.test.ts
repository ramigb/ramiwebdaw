import { describe, expect, it } from "vitest";
import { busyLocks, withBusyLock } from "./busyLock";
import type { DispatchResult, Transport } from "./transport";

/** A transport whose dispatch/query replies the test hands out by hand. */
function stub(reply: DispatchResult, states: unknown[]) {
  const t: Transport = {
    dispatch: () => Promise.resolve(reply),
    query: () => {
      const s = states.shift();
      return s instanceof Error ? Promise.reject(s) : Promise.resolve(s);
    },
    onChange: () => () => {},
  };
  return withBusyLock(t, 1);
}
const tick = () => new Promise((r) => setTimeout(r, 10));

describe("withBusyLock", () => {
  it("locks during a heavy command and clears after its reply", async () => {
    const t = stub({ ok: true, value: {}, changed: true }, []);
    const p = t.dispatch({ cmd: "transcribe_audio", args: { track: "t", source: "a" } } as never);
    expect(busyLocks()[0]?.label).toBe("Transcribing to notes");
    await p;
    expect(busyLocks()).toEqual([]);
  });

  it("clears when the command fails", async () => {
    const t = stub({ ok: false, error: { code: "x", message: "no" } }, []);
    await t.dispatch({ cmd: "export_mix", args: {} } as never);
    expect(busyLocks()).toEqual([]);
  });

  it("does not lock light commands", async () => {
    const t = stub({ ok: true, value: {}, changed: true }, []);
    const p = t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    expect(busyLocks()).toEqual([]);
    await p;
  });

  it("holds a job lock until job_status leaves running, also on poll failure", async () => {
    const t = stub({ ok: true, value: { job_id: "stems-1" }, changed: false }, [
      { state: "running", progress: 0.5 },
      new Error("lost"),
    ]);
    await t.dispatch({ cmd: "split_stems", args: { audio: "a" } } as never);
    expect(busyLocks()[0]?.jobId).toBe("stems-1");
    await tick();
    await tick();
    expect(busyLocks()).toEqual([]);
  });
});
