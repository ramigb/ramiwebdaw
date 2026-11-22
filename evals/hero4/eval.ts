/**
 * Hero prompt 4: "Take the drums from this song and make me a kit."
 *
 * Every trial writes the deterministic song WAV (fixture.ts) into a
 * fresh temp dir, saves the project into the same dir — so the media
 * dir is the known `<dir>/audio` — seeds one audio track with the
 * song at tick 0, runs one agent turn, then checks the result
 * (checkHero4) and that the whole turn landed as a single "Agent:"
 * undo step. `check` sees only the context snapshot; the drums stem's
 * samples (read from the media-dir blob after a second `save_project`
 * into a fresh dir — the file lands at `<dir>/audio/<blake3 hash>`,
 * no extension), the `get_pattern` replies, and the re-read of the
 * fixture WAV + stored source blob need the transport, so they run
 * in `afterTurn`.
 */
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { resultInstrument } from "../hero1/check";
import { checkHero4, stemAudio, type Hero4Replies } from "./check";
import {
  decodeWavMono,
  fixtureWavBytes,
  resampleLinear,
  SAMPLE_RATE,
} from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

interface Fixture {
  path: string;
  digest: string;
  audioId: string;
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

const obj = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;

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

/** `get_context` → `project.audio[audioId].hash` — the blob's file name. */
const audioHash = (context: unknown, audioId: string): string | null => {
  const audio = obj(obj(obj(context)?.project)?.audio);
  const hash = obj(audio?.[audioId])?.hash;
  return typeof hash === "string" && hash.length > 0 ? hash : null;
};

/**
 * The media-dir blob `import_audio` stored for `audioId`
 * (`<projectDir>/audio/<hash>`). `null` when the entry or the file
 * can't be found; `afterTurn` reports that as a failure — a missing
 * blob is not a skip.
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
    const hash =
      typeof audioId === "string" ? audioHash(context, audioId) : null;
    if (hash === null) return null;
    const path = join(projectDir, "audio", hash);
    return { path, digest: sha256(await readFile(path)) };
  } catch {
    return null;
  }
}

const hero4: EvalDefinition = {
  id: "hero4",
  prompt: "Take the drums from this song and make me a kit.",
  plan: "hero4",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const dir = await mkdtemp(join(tmpdir(), "rdaw-hero4-"));
    const wav = fixtureWavBytes();
    const path = join(dir, "song.wav");
    blob = null;
    await writeFile(path, wav);

    await must(transport, "new_project", {});
    // Saving first pins the media dir to `<dir>/audio` — an unsaved
    // project keeps blobs in a hidden temp dir, so the file the engine
    // plays couldn't be found and re-hashed after the turn.
    await must(transport, "save_project", { path: dir });
    const added = await must(transport, "add_track", { kind: "audio" });
    const imported = await must(transport, "import_audio", { path });
    await must(transport, "add_audio_clip", {
      track: added.track_id,
      audio: imported.audio_id,
      start: 0,
    });
    fixture = {
      path,
      digest: sha256(wav),
      audioId: String(imported.audio_id),
    };
    blob = await findBlob(transport, dir, imported.audio_id);
  },

  check: (context) => checkHero4({ audioId: fixture?.audioId, context }),

  async afterTurn(transport) {
    const failures: string[] = [];
    const audioId = fixture?.audioId;
    const context = await transport.query({
      query: "get_context",
      args: {},
    });
    const stem = audioId === undefined ? null : stemAudio(context, audioId);
    const result =
      stem === null ? null : resultInstrument(context, stem.audioId);

    // The replies the pure checker can't reach: the decoded stem
    // samples, one get_pattern per pattern on the result track, and
    // the source bytes before/after.
    const replies: Hero4Replies = {
      audioId,
      stem,
      result,
    };

    // The stem's samples come from its media-dir blob. save_project
    // into a fresh dir copies every blob to `<dir>/audio/<hash>` — the
    // media dir moves with the project, so the saved copy is the same
    // file the engine plays.
    const stemHash =
      stem === null ? null : audioHash(context, stem.audioId);
    if (stem !== null && stemHash === null) {
      failures.push(
        `the drums stem audio "${stem.audioId}" has no hash — its ` +
          "blob can't be located to measure the split",
      );
    }
    if (stemHash !== null) {
      try {
        const saveDir = await mkdtemp(join(tmpdir(), "rdaw-hero4-stem-"));
        const saved = await transport.dispatch({
          cmd: "save_project",
          args: { path: saveDir },
        });
        if (!saved.ok) {
          failures.push(
            `save_project failed while fetching the stem blob: ${saved.error.message}`,
          );
        } else {
          const wav = await readFile(join(saveDir, "audio", stemHash));
          const decoded = decodeWavMono(wav);
          if (decoded === null) {
            failures.push(
              `the stem blob "audio/${stemHash}" isn't a WAV the eval ` +
                "can read (expected 16-bit PCM or 32-bit float)",
            );
          } else {
            replies.stemMono = resampleLinear(
              decoded.samples,
              decoded.sampleRate,
              SAMPLE_RATE,
            );
          }
        }
      } catch (e) {
        failures.push(`could not read the drums stem blob: ${err(e)}`);
      }
    }

    if (result !== null) {
      const patterns: Record<string, unknown> = {};
      for (const pid of result.patternIds) {
        try {
          patterns[pid] = await transport.query({
            query: "get_pattern",
            args: { pattern: pid },
          });
        } catch (e) {
          failures.push(`get_pattern on "${pid}" failed: ${err(e)}`);
        }
      }
      replies.patterns = patterns;
    }

    let source: Hero4Replies["source"];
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
    replies.source = source;
    // Context is left out so the structural failures check() already
    // reported are not duplicated here.
    failures.push(...checkHero4(replies).failures);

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

export default hero4;
