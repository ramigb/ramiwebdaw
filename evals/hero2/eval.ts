/**
 * Hero prompt 2: "Cut the silence and normalize my vocal take."
 *
 * Every trial writes the deterministic tone-burst WAV (fixture.ts)
 * into a fresh temp dir, seeds a project — one audio track with the
 * take at tick 0 — runs one agent turn, then checks the result
 * (checkHero2) and that the whole turn landed as a single "Agent:"
 * undo step. `check` sees only the context snapshot; `analyze_audio`
 * and the source-bytes re-read need the transport, so they run in
 * `afterTurn`.
 */
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { audioClips, checkHero2 } from "./check";
import { fixtureWavBytes } from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

interface Fixture {
  path: string;
  digest: string;
}

/** The WAV this trial's turn must leave untouched. */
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
    await writeFile(fixture.path, wav);

    await must(transport, "new_project", {});
    const added = await must(transport, "add_track", { kind: "audio" });
    const imported = await must(transport, "import_audio", {
      path: fixture.path,
    });
    await must(transport, "add_audio_clip", {
      track: added.track_id,
      audio: imported.audio_id,
      start: 0,
    });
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

    let source: { before: string; after: string } | undefined;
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
