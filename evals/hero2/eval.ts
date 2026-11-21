/**
 * Hero prompt 2: "Cut the silence and normalize my vocal take."
 *
 * Every trial writes the deterministic tone-burst WAV (fixture.ts)
 * into a fresh temp dir, saves the project into the same dir — so the
 * media dir is the known `<dir>/audio` — seeds one audio track with
 * the take at tick 0, runs one agent turn, then checks the result
 * (checkHero2) and that the whole turn landed as a single "Agent:"
 * undo step. `check` sees only the context snapshot; `analyze_audio`
 * and the re-read of both the fixture WAV and the stored media-dir
 * blob (the file the engine plays) need the transport + filesystem,
 * so they run in `afterTurn`.
 */
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { audioClips, checkHero2, type Hero2Replies } from "./check";
import { fixtureWavBytes } from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

interface Fixture {
  path: string;
  digest: string;
}

/** The blob `import_audio` stored — the file the engine plays. */
interface StoredBlob {
  /** `<project_dir>/audio/<content hash>` — no extension. */
  path: string;
  /** sha256 recorded right after the import. */
  digest: string;
}

/** The WAV this trial's turn must leave untouched. */
let fixture: Fixture | null = null;

/** The stored blob this trial's turn must leave byte-identical. */
let blob: StoredBlob | null = null;

const sha256 = (b: Uint8Array): string =>
  createHash("sha256").update(b).digest("hex");

const undo = (v: unknown): { label?: unknown }[] => {
  const h =
    typeof v === "object" && v !== null ? (v as { undo?: unknown }) : {};
  return Array.isArray(h.undo) ? (h.undo as { label?: unknown }[]) : [];
};

const err = (e: unknown): string =>
  e instanceof Error ? e.message : String(e);

/** A setup dispatch that must succeed — failure aborts the trial. */
async function must(
  transport: EvalTransport,
  cmd: string,
  args: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const r = await transport.dispatch({ cmd, args });
  if (!r.ok) throw new Error(`setup failed: ${cmd}: ${r.error.message}`);
  return typeof r.value === "object" && r.value !== null
    ? (r.value as Record<string, unknown>)
    : {};
}

/**
 * The media-dir blob `import_audio` stored for `audioId` —
 * `get_context` → `project.audio`'s `hash` is its file name inside
 * `<projectDir>/audio`. `null` when the entry or the file can't be
 * found; `afterTurn` reports that as a failure — a missing blob is
 * not a skip.
 */
async function findBlob(
  transport: EvalTransport,
  projectDir: string,
  audioId: unknown,
): Promise<StoredBlob | null> {
  try {
    const context = await transport.query({
      query: "get_context",
      args: {},
    });
    const project = (
      context as { project?: { audio?: Record<string, unknown> } }
    ).project;
    const entry =
      typeof audioId === "string" ? project?.audio?.[audioId] : undefined;
    const hash =
      typeof entry === "object" && entry !== null
        ? (entry as { hash?: unknown }).hash
        : undefined;
    if (typeof hash !== "string" || hash.length === 0) return null;
    const path = join(projectDir, "audio", hash);
    return { path, digest: sha256(await readFile(path)) };
  } catch {
    return null;
  }
}

const hero2: EvalDefinition = {
  id: "hero2",
  prompt: "Cut the silence and normalize my vocal take.",
  plan: "hero2",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const dir = await mkdtemp(join(tmpdir(), "rdaw-hero2-"));
    const wav = fixtureWavBytes();
    fixture = {
      path: join(dir, "vocal-take.wav"),
      digest: sha256(wav),
    };
    blob = null;
    await writeFile(fixture.path, wav);

    await must(transport, "new_project", {});
    // Saving first pins the media dir to `<dir>/audio` — an unsaved
    // project keeps blobs in a hidden temp dir, so the file the engine
    // plays couldn't be found and re-hashed after the turn.
    await must(transport, "save_project", { path: dir });
    const added = await must(transport, "add_track", { kind: "audio" });
    const imported = await must(transport, "import_audio", {
      path: fixture.path,
    });
    await must(transport, "add_audio_clip", {
      track: added.track_id,
      audio: imported.audio_id,
      start: 0,
    });
    blob = await findBlob(transport, dir, imported.audio_id);
  },

  check: (context) => checkHero2({ context }),

  async afterTurn(transport) {
    const failures: string[] = [];
    const context = await transport.query({
      query: "get_context",
      args: {},
    });

    // One analyze_audio reply per clip — it measures the clip's played
    // region with gain_db applied, i.e. the post-normalize peak.
    const analyses: Record<string, unknown> = {};
    for (const clip of audioClips(context)) {
      try {
        analyses[clip.id] = await transport.query({
          query: "analyze_audio",
          args: { source: clip.id, features: ["peak_db"] },
        });
      } catch (e) {
        failures.push(`analyze_audio on clip "${clip.id}" failed: ${err(e)}`);
      }
    }

    let source: Hero2Replies["source"];
    if (fixture === null) {
      failures.push(
        "setup never wrote the fixture WAV — can't prove the source is untouched",
      );
    } else {
      try {
        source = {
          before: fixture.digest,
          after: sha256(await readFile(fixture.path)),
        };
      } catch (e) {
        failures.push(`could not re-read the fixture WAV: ${err(e)}`);
      }
    }
    if (blob === null) {
      failures.push(
        "setup found no media-dir blob for the imported audio — can't " +
          "prove the file the engine plays is untouched",
      );
    } else {
      try {
        source = {
          ...(source ?? { before: null, after: null }),
          blobBefore: blob.digest,
          blobAfter: sha256(await readFile(blob.path)),
          blobPath: blob.path,
        };
      } catch (e) {
        failures.push(
          `the media-dir blob "${blob.path}" the engine plays is missing ` +
            `or unreadable after the turn: ${err(e)} — a missing blob ` +
            "counts as modified",
        );
      }
    }
    // Context is left out so the structural failures check() already
    // reported are not duplicated here.
    failures.push(...checkHero2({ analyses, source }).failures);

    const history = await transport.query({
      query: "undo_history",
      args: { limit: 1 },
    });
    const label = undo(history)[0]?.label;
    if (typeof label !== "string" || !label.startsWith("Agent:")) {
      failures.push(
        `newest undo label is ${JSON.stringify(label)}, expected one starting with "Agent:" — the whole turn must land as a single undo step`,
      );
    }
    return failures;
  },
};

export default hero2;
