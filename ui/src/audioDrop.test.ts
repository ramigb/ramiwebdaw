import { describe, expect, it } from "vitest";
import { addPadFromFile, dropAudioFiles, importStatus } from "./audioDrop";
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

  it("creates one audio track when the drop has no audio track target", async () => {
    const { transport, calls } = stubTransport((call) => {
      if (call.cmd === "import_audio") {
        return ok({ audio_id: call.args.path === "/a.wav" ? "a1" : "a2" });
      }
      if (call.cmd === "add_track") return ok({ track_id: "t9" });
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
      "add_audio_clip",
      "end_tx",
    ]);
    expect(calls[2].args).toEqual({ kind: "audio" });
    // Both files land on the created track at the drop tick.
    expect(calls[3].args).toEqual({ track: "t9", audio: "a1", start: 7680 });
    expect(calls[5].args).toEqual({ track: "t9", audio: "a2", start: 7680 });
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
