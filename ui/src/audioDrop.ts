/**
 * OS file drop → audio clips. Real file paths only exist inside
 * Tauri (a browser's drop event never exposes them), so Playlist
 * wires this module to the webview's drag-drop events only there.
 *
 * Parity: every change is a dispatch — `import_audio` per file, one
 * `add_track` `kind:"audio"` when the drop did not land on an audio
 * lane, `add_audio_clip` per file — grouped in ONE
 * `begin_tx`…`end_tx` so a drop is one undo step. The UI holds no
 * drop state of its own. The Browser's Import audio button runs the
 * same import with `label` "Import audio" so History names the
 * gesture right.
 */
import { createSignal } from "solid-js";
import type { Command, Transport } from "./transport";
import { DispatchError } from "./uiError";

/** What an import is doing right now ("Importing kick.wav…"), or null
 * — the top bar shows it so a slow decode never looks like a hang. */
const [importStatus, setImportStatus] = createSignal<string | null>(null);
export { importStatus };
let importsRunning = 0;

/** Runs `work` (an `import_audio` of `path`) with the top-bar status shown. */
export async function withImportStatus<T>(path: string, work: () => Promise<T>): Promise<T> {
  importsRunning += 1;
  setImportStatus(`Importing ${path.split(/[\\/]/).pop() ?? path}…`);
  try {
    return await work();
  } finally {
    importsRunning -= 1;
    if (importsRunning === 0) setImportStatus(null);
  }
}

/** `import_audio` for `path` with the top-bar status shown meanwhile. */
async function importWithStatus(
  send: (cmd: Command) => Promise<unknown>,
  path: string,
): Promise<string> {
  const v = await withImportStatus(path, () =>
    send({ cmd: "import_audio", args: { path } }),
  );
  const audio = (v as { audio_id?: unknown }).audio_id;
  if (typeof audio !== "string") {
    throw new Error("import_audio returned no audio_id");
  }
  return audio;
}

/** File endings `import_audio` accepts, matched case-insensitively on
 * the path's end — the core probes content too, so a renamed file is
 * still caught there. */
const AUDIO_PATH = /\.(wav|mp3)$/i;

/** Drag payload prefix for a library file (Browser folder tree/hits):
 * `path:<absolute path>`. Kit samples drag as `kit:<name>`. UI-only —
 * a path never reaches the doc; the drop imports it first. */
export const PATH_REF = "path:";

/**
 * A library file dropped on a kit pad: `import_audio` then
 * `update_pad` with the returned `audio_id`, in ONE `begin_tx`…`end_tx`
 * (one undo step). Rejects like dropAudioFiles.
 */
export async function loadFileOnPad(
  transport: Transport,
  track: string,
  pad: string,
  path: string,
): Promise<void> {
  const send = async (cmd: Command): Promise<unknown> => {
    const r = await transport.dispatch(cmd);
    if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
    return r.value;
  };
  await send({ cmd: "begin_tx", args: { label: "Load sample on pad" } });
  try {
    const audio = await importWithStatus(send, path);
    await send({ cmd: "update_pad", args: { track, pad, sample: audio } });
  } finally {
    await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
  }
}

/**
 * A library file dropped on a kit's empty space: `import_audio` then
 * `add_pad` on `key` with the returned `audio_id`, in ONE
 * `begin_tx`…`end_tx` (one undo step). Rejects like dropAudioFiles.
 */
export async function addPadFromFile(
  transport: Transport,
  track: string,
  key: number,
  path: string,
): Promise<void> {
  const send = async (cmd: Command): Promise<unknown> => {
    const r = await transport.dispatch(cmd);
    if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
    return r.value;
  };
  await send({ cmd: "begin_tx", args: { label: "Add pad from file" } });
  try {
    const audio = await importWithStatus(send, path);
    await send({ cmd: "add_pad", args: { track, key, sample: audio } });
  } finally {
    await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
  }
}

/** Where a drop landed: `track` is the hovered lane's track id when
 * that lane is an AUDIO track (anything else — an instrument lane,
 * the ruler, empty space — leaves it undefined and one audio track is
 * created); `tick` is the snapped timeline position under the
 * pointer. */
export interface AudioDropTarget {
  track?: string;
  tick: number;
}

/**
 * Imports every `.wav`/`.mp3` in `paths` as an audio clip at
 * `target.tick` — one `add_audio_clip` per file, all on the same
 * track at the same start (a multi-file drop is not auto-arranged).
 *
 * Rejects with the failed dispatch's error message (or a
 * malformed-reply message) so the caller surfaces it through its
 * usual dispatch-error path. `end_tx` is always sent once `begin_tx`
 * succeeded — a half-applied drop still closes its undo group — and
 * its own result is ignored: the import error matters more. `label`
 * names the undo step (`"Drop audio"` for a real drop).
 */
export async function dropAudioFiles(
  transport: Transport,
  paths: string[],
  target: AudioDropTarget,
  label = "Drop audio",
): Promise<void> {
  const files = paths.filter((p) => AUDIO_PATH.test(p));
  if (files.length === 0) return;

  const send = async (cmd: Command): Promise<unknown> => {
    const r = await transport.dispatch(cmd);
    if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
    return r.value;
  };

  await send({ cmd: "begin_tx", args: { label } });
  try {
    let track = target.track;
    for (const path of files) {
      const audio = await importWithStatus(send, path);
      if (track === undefined) {
        const t = await send({ cmd: "add_track", args: { kind: "audio" } });
        const id = (t as { track_id?: unknown }).track_id;
        if (typeof id !== "string") {
          throw new Error("add_track returned no track_id");
        }
        track = id;
      }
      await send({
        cmd: "add_audio_clip",
        args: { track, audio, start: target.tick },
      });
    }
  } finally {
    await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
  }
}
