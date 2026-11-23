/**
 * Hero prompt 3, part 1: "Give me a dusty boom-bap drum pattern at 90 BPM
 * with swing." Every trial resets to the default project, sets a non-90
 * tempo (so the checked 90 BPM can only come from the turn, never from
 * state a previous trial left behind), records the undo depth, runs one
 * agent turn, then checks the grid (checkHero3Part1) and that the turn
 * added EXACTLY one "Agent:" undo step.
 */
import { checkHero3Part1 } from "./check";
import type { EvalDefinition, EvalTransport } from "../types";

const undo = (v: unknown): { label?: unknown }[] => {
  const h =
    typeof v === "object" && v !== null ? (v as { undo?: unknown }) : {};
  return Array.isArray(h.undo) ? (h.undo as { label?: unknown }[]) : [];
};

/**
 * `undo_history` at the max limit — the whole undo stack newest-first,
 * so its length is the real depth (a `limit:1` reply can't measure it).
 */
const undoLabels = (transport: EvalTransport) =>
  transport.query({ query: "undo_history", args: { limit: 200 } }).then(undo);

/** Undo depth at the end of setup — afterTurn expects exactly +1. */
let undoDepthAtSetup = 0;

const hero3Part1: EvalDefinition = {
  id: "hero3-part1",
  prompt: "Give me a dusty boom-bap drum pattern at 90 BPM with swing.",
  plan: "hero3",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const r = await transport.dispatch({ cmd: "new_project", args: {} });
    if (!r.ok) {
      throw new Error(`setup failed: new_project: ${r.error.message}`);
    }
    // The project starts away from 90 BPM: leftover state can't pass
    // the tempo check — the turn itself must set it.
    const t = await transport.dispatch({
      cmd: "set_tempo",
      args: { bpm: 124 },
    });
    if (!t.ok) {
      throw new Error(`setup failed: set_tempo: ${t.error.message}`);
    }
    undoDepthAtSetup = (await undoLabels(transport)).length;
  },

  check: checkHero3Part1,

  async afterTurn(transport) {
    const labels = await undoLabels(transport);
    const failures: string[] = [];
    const added = labels.length - undoDepthAtSetup;
    if (added !== 1) {
      failures.push(
        `turn added ${added} undo entries, expected exactly 1 ` +
          `(undo stack: ${JSON.stringify(labels.map((e) => e.label))})`,
      );
    }
    const label = labels[0]?.label;
    if (typeof label !== "string" || !label.startsWith("Agent:")) {
      failures.push(
        `newest undo label is ${JSON.stringify(label)}, expected one starting with "Agent:" — the whole turn must land as a single undo step`,
      );
    }
    return failures;
  },
};

export default hero3Part1;
