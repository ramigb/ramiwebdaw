import { describe, expect, it } from "vitest";
import {
  addPadFromFile,
  BatchImportError,
  dropAudioFiles,
  importStatus,
} from "./audioDrop";
import type { Command, DispatchResult, Transport } from "./transport";

interface Call {
  cmd: string;
  args: Record<string, unknown>;
}

/** A transport stub: records every dispatched command in order and
 * answers through `respond` — no filesystem, no state, just the wire. */
function stubTransport(respond: (call: Call) => DispatchResult): {
  transport: Transport;
  calls: Call[];
} {
  const calls: Call[] = [];
  return {
    calls,
    transport: {
      dispatch: (cmd: Command) => {
        const call = { cmd: cmd.cmd, args: cmd.args };
        calls.push(call);
        return Promise.resolve(respond(call));
      },
      query: () => Promise.resolve({}),
      onChange: () => () => {},
    },
  };
}

const ok = (value: unknown): DispatchResult => ({
  ok: true,
  value,
  changed: true,
});
const fail = (message: string): DispatchResult => ({
  ok: false,
  error: { code: "invalid_args", message },
});
const names = (calls: Call[]) => calls.map((c) => c.cmd);

describe("dropAudioFiles", () => {
  it("imports a .wav onto the hovered audio track inside one tx", async () => {
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") return ok({ audio_id: "a1" });
      if (call.cmd === "add_audio_clip") return ok({ clip_id: "c1" });
      return ok({});
    });

    await dropAudioFiles(transport, ["/music/Kick.WAV"], {
      track: "t1",
      tick: 3840,
    });

    expect(names(calls)).toEqual([
      "begin_tx",
      "import_audio",
      "add_audio_clip",
      "end_tx",
    ]);
    expect(calls[0].args).toEqual({ label: "Drop audio" });
    expect(calls[1].args).toEqual({ path: "/music/Kick.WAV" });
    expect(calls[2].args).toEqual({ track: "t1", audio: "a1", start: 3840 });
  });

  it("creates one named audio track per file when the drop has no audio track target", async () => {
    let nextTrack = 1;
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") {
        return ok({ audio_id: call.args.path === "/a.wav" ? "a1" : "a2" });
      }
      if (call.cmd === "add_track") return ok({ track_id: `t${nextTrack++}` });
      if (call.cmd === "add_audio_clip") return ok({ clip_id: "cx" });
      return ok({});
    });

    await dropAudioFiles(transport, ["/a.wav", "/b.mp3"], { tick: 7680 });

    expect(names(calls)).toEqual([
      "begin_tx",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
    ]);
    expect(calls[2].args).toEqual({ kind: "audio", name: "a" });
    expect(calls[3].args).toEqual({ track: "t1", audio: "a1", start: 7680 });
    expect(calls[5].args).toEqual({ kind: "audio", name: "b" });
    expect(calls[6].args).toEqual({ track: "t2", audio: "a2", start: 7680 });
  });

  it("puts the first file on the hovered audio track and creates new tracks for the rest", async () => {
    let nextTrack = 2;
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") {
        return ok({
          audio_id: call.args.path === "/drums.wav" ? "a1" : "a2",
        });
      }
      if (call.cmd === "add_track") return ok({ track_id: `t${nextTrack++}` });
      if (call.cmd === "add_audio_clip") return ok({ clip_id: "cx" });
      return ok({});
    });

    await dropAudioFiles(transport, ["/drums.wav", "/bass.mp3"], {
      track: "t1",
      tick: 3840,
    });

    expect(names(calls)).toEqual([
      "begin_tx",
      "import_audio",
      "add_audio_clip",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
    ]);
    expect(calls[2].args).toEqual({ track: "t1", audio: "a1", start: 3840 });
    expect(calls[4].args).toEqual({ kind: "audio", name: "bass" });
    expect(calls[5].args).toEqual({ track: "t2", audio: "a2", start: 3840 });
  });

  it("keeps importing valid files in a batch when one file fails, then reports the failure", async () => {
    let nextTrack = 1;
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") {
        if (call.args.path === "/bad.wav") {
          return fail('cannot import "/bad.wav": corrupt file');
        }
        return ok({ audio_id: call.args.path === "/a.wav" ? "a1" : "a3" });
      }
      if (call.cmd === "add_track") return ok({ track_id: `t${nextTrack++}` });
      if (call.cmd === "add_audio_clip") return ok({ clip_id: "cx" });
      return ok({});
    });

    let caught: unknown;
    try {
      await dropAudioFiles(
        transport,
        ["/a.wav", "/bad.wav", "/c.mp3"],
        { tick: 0 },
      );
    } catch (e) {
      caught = e;
    }

    expect(caught).toBeInstanceOf(BatchImportError);
    const err = caught as BatchImportError;
    expect(err.imported).toBe(2);
    expect(err.failed).toHaveLength(1);
    expect(err.failed[0].path).toBe("/bad.wav");
    expect(importStatus()).toBeNull();
    expect(names(calls)).toEqual([
      "begin_tx",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "import_audio",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
    ]);
  });

  it("serializes overlapping drops on the same transport instead of colliding on begin_tx", async () => {
    let releaseFirst: (r: DispatchResult) => void = () => {};
    let txOpen = false;
    const order: string[] = [];
    const transport: Transport = {
      dispatch: (cmd: Command) => {
        order.push(cmd.cmd);
        if (cmd.cmd === "begin_tx") {
          if (txOpen) {
            return Promise.resolve({
              ok: false,
              error: { code: "tx_open", message: "a transaction is already open" },
            });
          }
          txOpen = true;
          return Promise.resolve(ok({}));
        }
        if (cmd.cmd === "end_tx") {
          txOpen = false;
          return Promise.resolve(ok({}));
        }
        if (cmd.cmd === "import_audio" && cmd.args.path === "/first.wav") {
          return new Promise((r) => (releaseFirst = r));
        }
        if (cmd.cmd === "import_audio") return Promise.resolve(ok({ audio_id: "a2" }));
        if (cmd.cmd === "add_track") return Promise.resolve(ok({ track_id: "t1" }));
        return Promise.resolve(ok({ clip_id: "c1" }));
      },
      query: () => Promise.resolve({}),
      onChange: () => () => {},
    };

    const p1 = dropAudioFiles(transport, ["/first.wav"], { tick: 0 });
    const p2 = dropAudioFiles(transport, ["/second.wav"], { tick: 0 });
    await Promise.resolve();
    await Promise.resolve();
    releaseFirst(ok({ audio_id: "a1" }));
    await Promise.all([p1, p2]);

    expect(order).toEqual([
      "begin_tx",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
      "begin_tx",
      "import_audio",
      "add_track",
      "add_audio_clip",
      "end_tx",
    ]);
  });

  it("shows 1/N progress in the top bar without flickering during a batch import", async () => {
    const seen: (string | null)[] = [];
    let nextTrack = 1;
    const transport: Transport = {
      dispatch: (cmd: Command) => {
        if (cmd.cmd === "import_audio" || cmd.cmd === "add_track") {
          seen.push(importStatus());
        }
        if (cmd.cmd === "import_audio") return Promise.resolve(ok({ audio_id: "a1" }));
        if (cmd.cmd === "add_track") return Promise.resolve(ok({ track_id: `t${nextTrack++}` }));
        return Promise.resolve(ok({ clip_id: "c1" }));
      },
      query: () => Promise.resolve({}),
      onChange: () => () => {},
    };

    await dropAudioFiles(transport, ["C:\\Stems\\Kick.wav", "C:\\Stems\\Snare.mp3"], {
      tick: 0,
    });

    expect(seen).toEqual([
      "Importing 1/2: Kick.wav…",
      "Importing 1/2: Kick.wav…",
      "Importing 2/2: Snare.mp3…",
      "Importing 2/2: Snare.mp3…",
    ]);
    expect(importStatus()).toBeNull();
  });

  it("names the undo step with the caller's label", async () => {
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") return ok({ audio_id: "a1" });
      if (call.cmd === "add_track") return ok({ track_id: "t9" });
      return ok({});
    });

    await dropAudioFiles(transport, ["/a.wav"], { tick: 0 }, "Import audio");

    expect(calls[0].args).toEqual({ label: "Import audio" });
  });

  it("ignores non-audio files without opening a transaction", async () => {
    const { transport, calls } = stubTransport(() => ok({}));

    await dropAudioFiles(transport, ["/notes.txt", "/pic.png"], {
      track: "t1",
      tick: 0,
    });

    expect(calls).toEqual([]);
  });

  it("still sends end_tx and propagates the error when import_audio fails", async () => {
    const { transport, calls } = stubTransport((call) =>
      call.cmd === "import_audio"
        ? fail('cannot import "/gone.wav": not an existing file')
        : ok({}),
    );

    await expect(
      dropAudioFiles(transport, ["/gone.wav"], { track: "t1", tick: 0 }),
    ).rejects.toThrow('cannot import "/gone.wav"');

    expect(names(calls)).toEqual(["begin_tx", "import_audio", "end_tx"]);
  });
});

describe("addPadFromFile", () => {
  it("imports then adds a pad with the audio id, as one undo step", async () => {
    const { transport, calls } = stubTransport((c) =>
      c.cmd === "import_audio" ? ok({ audio_id: "a1" }) : ok({}),
    );
    await addPadFromFile(transport, "t1", 40, "/lib/Snares/Tight Snare.wav");
    expect(names(calls)).toEqual(["begin_tx", "import_audio", "add_pad", "end_tx"]);
    expect(calls[2].args).toEqual({ track: "t1", key: 40, sample: "a1" });
  });

  it("shows what it imports in the top bar while the import runs", async () => {
    let release: (r: DispatchResult) => void = () => {};
    const seen: (string | null)[] = [];
    const transport: Transport = {
      dispatch: (cmd: Command) => {
        if (cmd.cmd !== "import_audio") return Promise.resolve(ok({}));
        seen.push(importStatus());
        return new Promise((r) => (release = r));
      },
      query: () => Promise.resolve({}),
      onChange: () => () => {},
    };
    const done = addPadFromFile(transport, "t1", 40, "C:\\Samples\\Kick.wav");
    await Promise.resolve();
    await Promise.resolve();
    expect(importStatus()).toBe("Importing Kick.wav…");
    release(ok({ audio_id: "a1" }));
    await done;
    expect(importStatus()).toBeNull();
    expect(seen).toEqual(["Importing Kick.wav…"]);
  });
});
