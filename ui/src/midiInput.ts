/**
 * MIDI controllers through Web MIDI. Like the PC keyboard (keyboard.ts)
 * this only reads input: App turns notes into `audition_note` /
 * `add_notes` dispatches, so command parity holds.
 *
 * shortcut: Web MIDI exists in WebView2 (Windows) and Chromium, not in
 * macOS WebKit; a native (midir) input in the host would cover the Mac.
 */

export type MidiNote = { on: boolean; key: number; vel: number };

/** One raw MIDI message → a note, or null for everything else (clock,
 * CC, sysex…). A note-on with velocity 0 is a note-off. */
export function parseMidiNote(data: ArrayLike<number>): MidiNote | null {
  if (data.length < 3) return null;
  const type = data[0] & 0xf0;
  const key = data[1] & 0x7f;
  if (type === 0x90 && data[2] > 0)
    return { on: true, key, vel: (data[2] & 0x7f) / 127 };
  if (type === 0x80 || type === 0x90) return { on: false, key, vel: 0 };
  return null;
}

type Input = {
  name?: string | null;
  onmidimessage: ((e: { data: Uint8Array }) => void) | null;
};
type Access = {
  inputs: { forEach(cb: (i: Input) => void): void };
  onstatechange: (() => void) | null;
};

/**
 * Listens to every connected MIDI input (and ones plugged in later).
 * `onDevices` gets the input names, or null when this window has no
 * Web MIDI or access was refused. Returns a stop function.
 */
export function connectMidi(
  onNote: (n: MidiNote) => void,
  onDevices: (names: string[] | null) => void,
): () => void {
  const request = (navigator as { requestMIDIAccess?: () => Promise<Access> })
    .requestMIDIAccess;
  if (typeof request !== "function") {
    onDevices(null);
    return () => {};
  }
  let access: Access | null = null;
  let stopped = false;
  const bind = () => {
    if (access === null) return;
    const names: string[] = [];
    access.inputs.forEach((input) => {
      names.push(input.name || "MIDI input");
      input.onmidimessage = (e) => {
        const n = parseMidiNote(e.data);
        if (n !== null) onNote(n);
      };
    });
    onDevices(names);
  };
  request.call(navigator).then(
    (a) => {
      if (stopped) return;
      access = a;
      a.onstatechange = bind;
      bind();
    },
    () => onDevices(null),
  );
  return () => {
    stopped = true;
    if (access === null) return;
    access.onstatechange = null;
    access.inputs.forEach((i) => (i.onmidimessage = null));
  };
}
