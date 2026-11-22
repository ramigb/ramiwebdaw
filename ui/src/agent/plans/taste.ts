/**
 * Scripted plan for the M14-7 taste turn (docs/product.md §6.17: "the
 * agent and Dice both use the active profile as a default"). One step,
 * one call: `get_taste` — the agent reads the active profile the loop
 * already injected as the `<taste>` block. Replayed by the scripted
 * provider so evals/turns.mjs can prove the tool returns the imported,
 * activated profile with no LLM.
 */
import type { ScriptedPlan } from "../scripted";

export const tastePlan: ScriptedPlan = [
  { toolCalls: [{ name: "get_taste", args: {} }] },
];
