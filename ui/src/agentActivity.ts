/**
 * What the agent is doing right now, for the agent buddy (Rami,
 * 2026-11-28: "something cute that shows an agent is editing"). Two
 * sources feed it: the built-in agent panel (its running turn and each
 * tool call) and agent-origin commits from anywhere else, such as an
 * MCP client, which AgentBuddy reads from `list_history`. UI state
 * only: nothing here touches the project.
 */
import { createSignal } from "solid-js";

/** One thing the agent did: a short human line and the entity ids it touched. */
export interface AgentBeat {
  seq: number;
  text: string;
  ids: string[];
  at: number;
}

const [busy, setBusy] = createSignal(false);
const [beat, setBeat] = createSignal<AgentBeat | null>(null);
let seq = 0;

/** True while the built-in agent runs a turn. */
export const agentBusy = busy;
export const setAgentBusy = setBusy;
/** The newest agent action. */
export const agentBeat = beat;

export function agentDid(text: string, ids: string[] = []): void {
  setBeat({ seq: ++seq, text, ids, at: Date.now() });
}

/** Entity ids look like "10r2c9yw49fbf-1": a peer prefix, a dash, a counter. */
const ID_RE = /^[0-9a-z]{6,}-[0-9a-z]+$/;

/** Entity ids found in a tool call's args (tracks, clips, patterns, slots). */
export function idsIn(v: unknown, out: string[] = [], depth = 0): string[] {
  if (depth > 4 || out.length >= 16) return out;
  if (typeof v === "string") {
    if (ID_RE.test(v)) out.push(v);
  } else if (Array.isArray(v)) {
    for (const x of v) idsIn(x, out, depth + 1);
  } else if (v !== null && typeof v === "object") {
    for (const x of Object.values(v)) idsIn(x, out, depth + 1);
  }
  return out;
}

/** "add_notes" → "Add notes"; long commit messages are cut short. */
export function humanLine(message: string): string {
  const s = /^[a-z_]+$/.test(message)
    ? message.charAt(0).toUpperCase() + message.slice(1).replace(/_/g, " ")
    : message;
  return s.length > 64 ? `${s.slice(0, 61)}…` : s;
}
