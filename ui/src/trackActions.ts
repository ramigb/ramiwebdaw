/**
 * Track gestures several panels share, each built only from dispatches
 * (parity): focusing a track, adding an instrument track that is ready
 * to play, and giving a track its first pattern. Multi-command gestures
 * run inside one `begin_tx`…`end_tx` so they are one undo step.
 */
import type { ProjectContext } from "./store";
import type { Command, Transport } from "./transport";
import { viewState } from "./openPattern";

/** Send one command; a rejected one throws its (LLM-shaped) message. */
const sender = (transport: Transport) => async (cmd: Command) => {
  const r = await transport.dispatch(cmd);
  if (!r.ok) throw new Error(r.error.message);
  return r.value as Record<string, unknown>;
};

/** Point the editors and the instrument panel at `track`, keeping the
 * current view (`show` needs one). */
export function focusTrack(
  transport: Transport,
  context: ProjectContext | undefined,
  track: string,
) {
  return transport.dispatch({
    cmd: "show",
    args: { view: viewState(context)?.view ?? "playlist", target: track },
  });
}

/** Give `track` a one-bar pattern and its clip at bar 1 so it plays
 * right away (a pattern alone is silent until a clip uses it). */
async function addPatternWithClip(
  send: ReturnType<typeof sender>,
  track: string,
) {
  const p = await send({ cmd: "create_pattern", args: { track } });
  if (typeof p.pattern_id !== "string") {
    throw new Error("create_pattern returned no pattern_id");
  }
  await send({
    cmd: "add_pattern_clip",
    args: { track, pattern: p.pattern_id, start: 0 },
  });
}

async function inTx<T>(
  transport: Transport,
  label: string,
  body: (send: ReturnType<typeof sender>) => Promise<T>,
): Promise<T> {
  const send = sender(transport);
  await send({ cmd: "begin_tx", args: { label } });
  try {
    return await body(send);
  } finally {
    await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
  }
}

/** New pattern (+ clip at bar 1) on an existing track: one undo step. */
export function newPatternOnTrack(transport: Transport, track: string) {
  return inTx(transport, "New pattern", (send) =>
    addPatternWithClip(send, track),
  );
}

/**
 * Add an instrument track with `preset` (null = the default kit), a
 * pattern and its clip — one undo step — and return the new track id.
 */
export function addInstrumentTrack(
  transport: Transport,
  preset: string | null,
  label: string,
): Promise<string> {
  return inTx(transport, `Add ${label}`, async (send) => {
    const t = await send({
      cmd: "add_track",
      args:
        preset === null
          ? { kind: "instrument" }
          : { kind: "instrument", instrument_preset: preset },
    });
    if (typeof t.track_id !== "string") {
      throw new Error("add_track returned no track_id");
    }
    await addPatternWithClip(send, t.track_id);
    return t.track_id;
  });
}

/** A Slicer track chopping `audio` (an imported audio id), with a
 * pattern and its clip — one undo step. `add_track` can't load a slicer
 * (it needs the file), so the track is added plain, then switched. */
export function addSlicerTrack(
  transport: Transport,
  audio: string,
): Promise<string> {
  return inTx(transport, "Add Slicer", async (send) => {
    const t = await send({
      cmd: "add_track",
      args: { kind: "instrument", name: "Slicer" },
    });
    if (typeof t.track_id !== "string") {
      throw new Error("add_track returned no track_id");
    }
    await send({
      cmd: "set_instrument",
      args: { track: t.track_id, preset: "slicer", audio },
    });
    await addPatternWithClip(send, t.track_id);
    return t.track_id;
  });
}
