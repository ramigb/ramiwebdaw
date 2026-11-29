/**
 * Track gestures several panels share, each built only from dispatches
 * (parity): focusing a track, adding an instrument track that is ready
 * to play, and giving a track its first pattern. Multi-command gestures
 * run inside one `begin_tx`…`end_tx` so they are one undo step.
 */
import type { ContextTrack, ProjectContext } from "./store";
import { withImportStatus } from "./audioDrop";
import type { Command, Transport } from "./transport";
import { viewState } from "./openPattern";
import { DispatchError } from "./uiError";

export type InstrumentKind =
  | "kit"
  | "synth"
  | "melodic"
  | "gm"
  | "gm_percussion"
  | "soundfont"
  | "slicer"
  | "plugin"
  | "resynth"
  | "none";

/** What a track's instrument is, from the (untrusted) mirror. */
export const kindOf = (track: ContextTrack | undefined): InstrumentKind => {
  const i = track?.kind?.instrument;
  if (i?.type === "synth") return "synth";
  if (i?.type === "sampler" && i.mode?.type === "melodic") return "melodic";
  if (i?.type === "sampler" && i.mode?.type === "kit") return "kit";
  if (i?.type === "slicer") return "slicer";
  if (i?.type === "soundfont") return "soundfont";
  if (i?.type === "gm") {
    return (i as { percussion?: unknown }).percussion === true
      ? "gm_percussion"
      : "gm";
  }
  if (i?.type === "plugin") return "plugin";
  if (i?.type === "resynth") return "resynth";
  return "none";
};

/** The lowest MIDI key ≥ 36 no pad on this kit uses, or null when full. */
export function freePadKey(track: ContextTrack | undefined): number | null {
  const pads = track?.kind?.instrument?.mode?.pads ?? [];
  const used = new Set(
    pads.flatMap((p) => {
      const k = (p as { key?: unknown } | null)?.key;
      return typeof k === "number" ? [k] : [];
    }),
  );
  for (let k = 36; k <= 127; k++) if (!used.has(k)) return k;
  return null;
}

/** Send one command; a rejected one throws a DispatchError — code
 * and message survive so a catching uiError maps the next step. */
const sender = (transport: Transport) => async (cmd: Command) => {
  const r = await transport.dispatch(cmd);
  if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
  return r.value as Record<string, unknown>;
};
type Send = ReturnType<typeof sender>;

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
  send: Send,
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
  body: (send: Send) => Promise<T>,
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
  /** Extra commands on the new track, inside the same undo step. */
  setup?: (send: Send, track: string) => Promise<unknown>,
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
    await setup?.(send, t.track_id);
    await addPatternWithClip(send, t.track_id);
    return t.track_id;
  });
}

/** A track playing the `.sf2` at `path` (its first preset), with a
 * pattern and its clip — one undo step. The font is read first, so a bad
 * file errors before any track is added. */
export async function addSoundfontTrack(
  transport: Transport,
  path: string,
): Promise<string> {
  const q = await transport.query({
    query: "list_soundfont_presets",
    args: { path },
  });
  const name =
    ((q as { name?: unknown } | null)?.name as string | undefined)
      ?.replace(/\.sf2$/i, "")
      .slice(0, 100) || "SoundFont";
  return inTx(transport, `Add ${name}`, async (send) => {
    const t = await send({
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: "synth_basic", name },
    });
    if (typeof t.track_id !== "string") {
      throw new Error("add_track returned no track_id");
    }
    await send({ cmd: "set_soundfont", args: { track: t.track_id, path } });
    await addPatternWithClip(send, t.track_id);
    return t.track_id;
  });
}

/** A Slicer track chopping an imported audio id (or a file `path`,
 * imported first), with a pattern and its clip — one undo step.
 * `add_track` can't load a slicer (it needs the file), so the track is
 * added plain, then switched. */
export function addSlicerTrack(
  transport: Transport,
  source: { audio: string } | { path: string },
): Promise<string> {
  return inTx(transport, "Add Slicer", async (send) => {
    let audio = "audio" in source ? source.audio : undefined;
    if (audio === undefined) {
      const path = (source as { path: string }).path;
      const v = await withImportStatus(path, () =>
        send({ cmd: "import_audio", args: { path } }),
      );
      if (typeof v.audio_id !== "string") {
        throw new Error("import_audio returned no audio_id");
      }
      audio = v.audio_id;
    }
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

/** An instrument track playing a VST plugin, ready to play: one undo
 * step. */
export function addPluginTrack(
  transport: Transport,
  plugin: { uid: string; name: string },
): Promise<string> {
  return inTx(transport, `Add ${plugin.name}`, async (send) => {
    const t = await send({
      cmd: "add_track",
      args: { kind: "instrument", name: plugin.name },
    });
    if (typeof t.track_id !== "string") {
      throw new Error("add_track returned no track_id");
    }
    await send({
      cmd: "set_plugin_instrument",
      args: { track: t.track_id, plugin: plugin.uid },
    });
    await send({
      cmd: "set_track_role",
      args: { track: t.track_id, role: "lead" },
    });
    await addPatternWithClip(send, t.track_id);
    return t.track_id;
  });
}
