import { afterEach, describe, expect, it, vi } from "vitest";
import { connectMidi, parseMidiNote } from "./midiInput";

describe("parseMidiNote", () => {
  it("reads note-on, note-off and velocity-0 note-on on any channel", () => {
    expect(parseMidiNote([0x93, 60, 127])).toEqual({
      on: true,
      key: 60,
      vel: 1,
    });
    expect(parseMidiNote([0x80, 60, 40])).toEqual({
      on: false,
      key: 60,
      vel: 0,
    });
    expect(parseMidiNote([0x90, 62, 0])).toEqual({
      on: false,
      key: 62,
      vel: 0,
    });
  });
  it("ignores clock, CC and short messages", () => {
    expect(parseMidiNote([0xf8])).toBeNull();
    expect(parseMidiNote([0xb0, 1, 64])).toBeNull();
    expect(parseMidiNote([0x90, 60])).toBeNull();
  });
});

describe("connectMidi", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("reports null without Web MIDI", () => {
    vi.stubGlobal("navigator", {});
    const devices = vi.fn();
    connectMidi(() => {}, devices);
    expect(devices).toHaveBeenCalledWith(null);
  });

  it("names inputs and forwards their notes", async () => {
    const input = {
      name: "Keys",
      onmidimessage: null as null | ((e: { data: Uint8Array }) => void),
    };
    const access = { inputs: new Map([["1", input]]), onstatechange: null };
    vi.stubGlobal("navigator", {
      requestMIDIAccess: () => Promise.resolve(access),
    });
    const notes = vi.fn();
    const devices = vi.fn();
    const stop = connectMidi(notes, devices);
    await Promise.resolve();
    await Promise.resolve();
    expect(devices).toHaveBeenLastCalledWith(["Keys"]);
    input.onmidimessage?.({ data: new Uint8Array([0x90, 64, 100]) });
    input.onmidimessage?.({ data: new Uint8Array([0xf8]) });
    expect(notes).toHaveBeenCalledTimes(1);
    expect(notes.mock.calls[0][0]).toMatchObject({ on: true, key: 64 });
    stop();
    expect(input.onmidimessage).toBeNull();
  });
});
