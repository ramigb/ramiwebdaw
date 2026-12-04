/**
 * OS file drop → audio clips. Real file paths only exist inside
 * Tauri (a browser's drop event never exposes them), so Playlist
 * wires this module to the webview's drag-drop events only there.
 *
 * Parity: every change is a dispatch — `import_audio` per file, one
 * `add_track` `kind:"audio"` per new track (named after the file),
 * `add_audio_clip` per file — grouped in ONE `begin_tx`…`end_tx` so
 * a batch drop/import is one undo step. Concurrent drops/imports on
 * the same transport serialize through a per-transport queue so they
 * never collide on `begin_tx` (`tx_open`). The UI holds no drop state
 * of its own. The Browser's Import audio button runs the same import
 * with `label` "Import audio" so History names the gesture right.
 */
import { createSignal } from "solid-js";
import type { Command, Transport } from "./transport";
import { DispatchError } from "./uiError";

/** What an import is doing right now ("Importing kick.wav…"), or null
 * — the top bar shows it so a slow decode never looks like a hang. */
const [importStatus, setImportStatus] = createSignal<string | null>(null);
export { importStatus };
let importsRunning = 0;

/** Per-transport queue so overlapping drops/imports wait for the active
 * `begin_tx`…`end_tx` group to finish instead of failing with `tx_open`. */
const txQueues = new WeakMap<Transport, Promise<void>>();

function enqueueTx<T>(
  transport: Transport,
  work: () => Promise<T>,
): Promise<T> {
  const prev = txQueues.get(transport);
  const result = prev ? prev.then(work, work) : work();
  const tail = result.then(
    () => undefined,
    () => undefined,
  );
  txQueues.set(transport, tail);
  void tail.then(() => {
    if (txQueues.get(transport) === tail) txQueues.delete(transport);
  });
  return result;
}

/** Filename portion of a POSIX or Windows path. */
function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** Track display name derived from an audio file path (filename without
 * extension, trimmed and capped to core's 100-char track-name limit).
 * Returns `undefined` when empty so core falls back to `"Audio"`. */
function trackNameFromPath(path: string): string | undefined {
  const stem = fileName(path).replace(/\.[^.]+$/, "").trim();
  const capped = stem.slice(0, 100).trim();
  return capped.length > 0 ? capped : undefined;
}

/** One file in a multi-file batch that failed to import. */
export interface BatchImportFailure {
  path: string;
  error: unknown;
}

/**
 * Thrown by `dropAudioFiles` when one or more files in a multi-file
 * batch fail while any valid files in the batch still import. Extends
 * `DispatchError` with the first failure's wire code so `uiError`
 * still maps the right next step.
 */
export class BatchImportError extends DispatchError {
  constructor(
    code: string,
    message: string,
    readonly imported: number,
    readonly failed: BatchImportFailure[],
  ) {
    super(code, message);
    this.name = "BatchImportError";
  }
}

/** Runs `work` (an `import_audio` of `path`) with the top-bar status shown. */
export async function withImportStatus<T>(
  path: string,
  work: () => Promise<T>,
): Promise<T> {
  importsRunning += 1;
  setImportStatus(`Importing ${fileName(path)}…`);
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
export function loadFileOnPad(
  transport: Transport,
  track: string,
  pad: string,
  path: string,
): Promise<void> {
  return enqueueTx(transport, async () => {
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
  });
}

/**
 * A library file dropped on a kit's empty space: `import_audio` then
 * `add_pad` on `key` with the returned `audio_id`, in ONE
 * `begin_tx`…`end_tx` (one undo step). Rejects like dropAudioFiles.
 */
export function addPadFromFile(
  transport: Transport,
  track: string,
  key: number,
  path: string,
): Promise<void> {
  return enqueueTx(transport, async () => {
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
  });
}

/** Where a drop landed: `track` is the hovered lane's track id when
 * that lane is an AUDIO track (anything else — an instrument lane,
 * the ruler, empty space — leaves it undefined and each file gets its
 * own new audio track); `tick` is the snapped timeline position under
 * the pointer. */
export interface AudioDropTarget {
  track?: string;
  tick: number;
}

/**
 * Imports every `.wav`/`.mp3` in `paths` as an audio clip at
 * `target.tick`, one audio track per file (named after the file), inside
 * ONE `begin_tx`…`end_tx` undo step. When `target.track` is set (a drop
 * onto an existing audio lane), the first imported file lands on that
 * track and any additional files in the batch each get their own new
 * audio track.
 *
 * In a multi-file batch, a single bad file does not abort the rest:
 * every valid file still imports, and the promise rejects with a
 * `BatchImportError` listing the failed files (for a 1-file import the
 * original `DispatchError` is thrown directly). `end_tx` is always sent
 * once `begin_tx` succeeded, and concurrent calls on the same transport
 * queue cleanly instead of colliding on `begin_tx`.
 */
export function dropAudioFiles(
  transport: Transport,
  paths: string[],
  target: AudioDropTarget,
  label = "Drop audio",
): Promise<void> {
  const files = paths.filter((p) => AUDIO_PATH.test(p));
  if (files.length === 0) return Promise.resolve();

  return enqueueTx(transport, async () => {
    const send = async (cmd: Command): Promise<unknown> => {
      const r = await transport.dispatch(cmd);
      if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
      return r.value;
    };

    await send({ cmd: "begin_tx", args: { label } });
    importsRunning += 1;
    try {
      let targetTrack = target.track;
      let imported = 0;
      const failed: BatchImportFailure[] = [];

      for (let i = 0; i < files.length; i += 1) {
        const path = files[i];
        setImportStatus(
          files.length === 1
            ? `Importing ${fileName(path)}…`
            : `Importing ${i + 1}/${files.length}: ${fileName(path)}…`,
        );
        try {
          const v = await send({ cmd: "import_audio", args: { path } });
          const audio = (v as { audio_id?: unknown }).audio_id;
          if (typeof audio !== "string") {
            throw new Error("import_audio returned no audio_id");
          }

          let track: string;
          if (targetTrack !== undefined) {
            track = targetTrack;
            targetTrack = undefined;
          } else {
            const name = trackNameFromPath(path);
            const t = await send({
              cmd: "add_track",
              args: name !== undefined ? { kind: "audio", name } : { kind: "audio" },
            });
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
          imported += 1;
        } catch (error) {
          if (files.length === 1) throw error;
          failed.push({ path, error });
        }
      }

      if (failed.length > 0) {
        const first = failed[0].error;
        const code = first instanceof DispatchError ? first.code : "invalid_args";
        const names = failed.map((f) => fileName(f.path)).join(", ");
        throw new BatchImportError(
          code,
          `Failed to import ${failed.length} of ${files.length} files: ${names}`,
          imported,
          failed,
        );
      }
    } finally {
      importsRunning -= 1;
      if (importsRunning === 0) setImportStatus(null);
      await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
    }
  });
}
