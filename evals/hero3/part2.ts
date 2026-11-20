/**
 * Hero prompt 3, part 2: "Now add a bassline that follows these chords:
 * Am F C G, one bar each." Every trial resets to the default project,
 * sets the key to A minor so the project key exists before the turn,
 * runs one agent turn, then checks the bassline (checkHero3Part2) and
 * that the whole turn landed as a single "Agent:" undo step.
 */
import { checkHero3Part2 } from "./check";
import type { EvalDefinition } from "../types";

/** The prompt's chord list, one bar each — mirrored in `prompt`. */
const CHORDS = ["Am", "F", "C", "G"] as const;

const undo = (v: unknown): { label?: unknown }[] => {
  const h =
    typeof v === "object" && v !== null ? (v as { undo?: unknown }) : {};
  return Array.isArray(h.undo) ? (h.undo as { label?: unknown }[]) : [];
};

const hero3Part2: EvalDefinition = {
  id: "hero3-part2",
  prompt:
    "Now add a bassline that follows these chords: Am F C G, one bar each.",
  plan: "hero3-part2",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    const r = await transport.dispatch({ cmd: "new_project", args: {} });
    if (!r.ok) {
      throw new Error(`setup failed: new_project: ${r.error.message}`);
    }
    const k = await transport.dispatch({
      cmd: "set_key",
      args: { root: "A", scale: "minor" },
    });
    if (!k.ok) {
      throw new Error(`setup failed: set_key: ${k.error.message}`);
    }
  },

  check: (context, patterns) => checkHero3Part2(context, patterns, CHORDS),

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

export default hero3Part2;
