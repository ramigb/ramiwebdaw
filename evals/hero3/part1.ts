/**
 * Hero prompt 3, part 1: "Give me a dusty boom-bap drum pattern at 90 BPM
 * with swing." Every trial resets to the default project, runs one agent
 * turn, then checks the grid (checkHero3Part1) and that the whole turn
 * landed as a single "Agent:" undo step.
 */
import { checkHero3Part1 } from "./check";
import type { EvalDefinition } from "../types";

const undo = (v: unknown): { label?: unknown }[] => {
  const h =
    typeof v === "object" && v !== null ? (v as { undo?: unknown }) : {};
  return Array.isArray(h.undo) ? (h.undo as { label?: unknown }[]) : [];
};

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
  },

  check: checkHero3Part1,

  async afterTurn(transport) {
    const history = await transport.query({
      query: "undo_history",
      args: { limit: 1 },
    });
    const label = undo(history)[0]?.label;
    if (typeof label === "string" && label.startsWith("Agent:")) return [];
    return [
      `newest undo label is ${JSON.stringify(label)}, expected one starting with "Agent:" — the whole turn must land as a single undo step`,
    ];
  },
};

export default hero3Part1;
