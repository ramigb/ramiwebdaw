/**
 * Hero prompt 6: "Turn my humming into a synth lead."
 *
 * Every trial writes the deterministic sung-melody WAV (fixture.ts)
 * into a fresh temp dir, seeds a Synth track (one slot, one empty
 * 5-bar pattern — long enough that any transcription fits) plus an
 * audio track with the fixture clip at tick 0, sets tempo 120 and key
 * C major, records the pre-turn `get_context` snapshot, runs one agent
 * turn, then checks the result (checkHero6) and that the whole turn
 * landed as a single "Agent:" undo step. `check` sees only the
 * post-turn context — it proves the Synth track's slot stack grew by
 * exactly one untouched-prefix alternative. The new variant's notes
 * need a `get_pattern` reply, so they are checked in `afterTurn`
 * (the eval's own slot diff names the pattern to read; the structural
 * failures `check` already reported are not duplicated).
 *
 * The command the agent will call is `hum_to_notes` (M13); the eval
 * itself never calls it — the agent does.
 */
import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkHero6, newAlternative } from "./check";
import { fixtureWavBytes, KEY, TEMPO } from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

/** The seeded pattern's length: 5 bars ≥ the 9 s fixture (17280 ticks). */
const SEED_LEN_TICKS = 19200;

/** The seeded Synth track's id — check()'s target. */
let synthTrackId: string | null = null;

/** The get_context snapshot this trial's turn must grow by one variant. */
let before: unknown = null;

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

const hero6: EvalDefinition = {
  id: "hero6",
  prompt: "Turn my humming into a synth lead.",
  plan: "hero6",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const dir = await mkdtemp(join(tmpdir(), "rdaw-hero6-"));
    const path = join(dir, "humming.wav");
    await writeFile(path, fixtureWavBytes());

    await must(transport, "new_project", {});
    await must(transport, "set_tempo", { bpm: TEMPO });
    await must(transport, "set_key", { root: KEY.root, scale: KEY.scale });
    // The lead's home: a Synth track with one empty alternative — the
    // slot hum_to_notes appends its transcription to.
    const added = await must(transport, "add_track", {
      kind: "instrument",
      instrument_preset: "synth_basic",
      name: "Lead",
    });
    synthTrackId = String(added.track_id);
    const created = await must(transport, "create_pattern", {
      track: synthTrackId,
      length_ticks: SEED_LEN_TICKS,
    });
    await must(transport, "add_pattern_clip", {
      track: synthTrackId,
      slot: created.slot_id,
      start: 0,
      len: SEED_LEN_TICKS,
    });
    // "My humming": the fixture on an audio track at tick 0.
    const audio = await must(transport, "add_track", {
      kind: "audio",
      name: "Humming",
    });
    const imported = await must(transport, "import_audio", { path });
    await must(transport, "add_audio_clip", {
      track: audio.track_id,
      audio: imported.audio_id,
      start: 0,
    });

    before = await transport.query({ query: "get_context", args: {} });
  },

  check: (context) =>
    checkHero6(context, {
      trackId: synthTrackId ?? undefined,
      before,
    }),

  async afterTurn(transport) {
    const failures: string[] = [];
    const context = await transport.query({
      query: "get_context",
      args: {},
    });

    // The note-level checks: fetch the grown alternative's pattern and
    // re-run the checker without ctx so the structural failures check()
    // already reported are not duplicated.
    const grown =
      synthTrackId === null
        ? null
        : newAlternative(before, context, synthTrackId);
    if (grown !== null) {
      try {
        const reply = await transport.query({
          query: "get_pattern",
          args: { pattern: grown },
        });
        failures.push(
          ...checkHero6(undefined, {
            trackId: synthTrackId ?? undefined,
            newVariant: grown,
            patterns: { [grown]: reply },
          }).failures,
        );
      } catch (e) {
        failures.push(`get_pattern on "${grown}" failed: ${err(e)}`);
      }
    }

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

export default hero6;
