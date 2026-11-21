/**
 * Hero prompt 1: "Chop this loop into a playable kit."
 *
 * Every trial writes the deterministic noise-burst WAV (fixture.ts)
 * into a fresh temp dir, seeds a project — one audio track with the
 * loop at tick 0 — runs one agent turn, then checks the result
 * (checkHero1) and that the whole turn landed as a single "Agent:"
 * undo step. `check` sees only the context snapshot; `get_pattern`,
 * `render_and_analyze` and the source-bytes re-read need the transport,
 * so they run in `afterTurn`.
 */
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkHero1, resultInstrument, type Hero1Replies } from "./check";
import { fixtureWavBytes } from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

interface Fixture {
  path: string;
  digest: string;
  audioId: string;
}

/** The WAV + audio id this trial's turn must leave untouched. */
let fixture: Fixture | null = null;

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

const hero1: EvalDefinition = {
  id: "hero1",
  prompt: "Chop this loop into a playable kit.",
  plan: "hero1",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const dir = await mkdtemp(join(tmpdir(), "rdaw-hero1-"));
    const wav = fixtureWavBytes();
    const path = join(dir, "drum-loop.wav");
    await writeFile(path, wav);

    await must(transport, "new_project", {});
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
  },

  check: (context) => checkHero1({ audioId: fixture?.audioId, context }),

  async afterTurn(transport) {
    const failures: string[] = [];
    const audioId = fixture?.audioId;
    const context = await transport.query({
      query: "get_context",
      args: {},
    });
    const result =
      audioId === undefined ? null : resultInstrument(context, audioId);

    // The replies the pure checker can't reach: one get_pattern per
    // pattern on the result track, a render of that track alone, and
    // the source bytes before/after.
    const replies: Hero1Replies = {
      audioId,
      result,
    };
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
      try {
        replies.render = await transport.query({
          query: "render_and_analyze",
          args: {
            features: ["peak_db", "onsets", "duration"],
            tracks: [result.trackId],
          },
        });
      } catch (e) {
        failures.push(
          `render_and_analyze on track "${result.trackId}" failed: ${err(e)}`,
        );
      }
    }

    if (fixture === null) {
      failures.push(
        "setup never wrote the fixture WAV — can't prove the source is untouched",
      );
    } else {
      try {
        replies.source = {
          before: fixture.digest,
          after: sha256(await readFile(fixture.path)),
        };
      } catch (e) {
        failures.push(`could not re-read the fixture WAV: ${err(e)}`);
      }
    }
    // Context is left out so the structural failures check() already
    // reported are not duplicated here.
    failures.push(...checkHero1(replies).failures);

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

export default hero1;
