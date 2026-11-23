/**
 * Shared multiplayer presence store — the `list_peers` poll SharePanel
 * used to own, lifted so the Playlist, the Piano roll and the avatar
 * strip all read the same rows. One transport binds the store (the
 * transport bar's SharePanel does it on mount); the first poll runs on
 * bind, then once a second while `hosting || joined` and stops when the
 * session ends — so with no session there is no polling at all.
 *
 * A peer's `presence` is ephemeral (never document state): which view
 * it shows, the entity ids it has selected, whether it is playing, and
 * whether its agent is editing. Remote rows are untrusted — every field
 * is coerced on read. The local selection reaches peers only through
 * the `select` command (view state, not undoable): `publishSelection`
 * sends it, debounced by the callers, only while a session runs.
 */
import { createSignal } from "solid-js";
import type { Transport } from "./transport";
import { actionForCmd, uiError, type UiError } from "./uiError";

/** A peer's ephemeral `presence` block in a `list_peers` row. */
export interface PeerPresence {
  view: string | null;
  target: string | null;
  /** Entity ids the peer has selected (tracks, patterns, slots, notes). */
  selection: string[];
  playing: boolean;
  /** The peer's agent is inside an editing transaction. */
  agent_busy: boolean;
}

/** One `list_peers` row: an iroh node id, its handshake state and —
 * once connected or relayed — its live presence. */
export interface PeerRow {
  peer: string;
  connected: boolean;
  presence: PeerPresence | null;
}

/** The session flags `list_peers` reports plus the `follow_peer` pick. */
export interface PeerSession {
  hosting: boolean;
  joined: boolean;
  following: string | null;
}

const EMPTY_SESSION: PeerSession = {
  hosting: false,
  joined: false,
  following: null,
};

const [peerRows, setPeerRows] = createSignal<PeerRow[]>([]);
const [peerSession, setPeerSession] = createSignal<PeerSession>(EMPTY_SESSION);

/** Every `list_peers` row so far — connected or not. */
export const peers = peerRows;
/** The session flags: `hosting || joined` means a session is running. */
export const session = peerSession;
/** Whether a multiplayer session is running — gates the poll and
 * every `select` publish. */
export const inSession = () => peerSession().hosting || peerSession().joined;

/** The number of `--track-*` tokens in theme.css the peer color hashes onto. */
const TRACK_TOKENS = 12;

/** Deterministic peer color: hash the peer id onto a track token, so
 * the same peer keeps the same color across views and sessions. */
export const peerColor = (id: string): string => {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) | 0;
  return `var(--track-${(Math.abs(h) % TRACK_TOKENS) + 1})`;
};

/** The two-letter peer label: the peer id's first two characters. */
export const initials = (id: string): string => [...id].slice(0, 2).join("");

const isPeerRow = (p: unknown): p is { peer: string; connected: boolean } =>
  typeof p === "object" &&
  p !== null &&
  typeof (p as PeerRow).peer === "string" &&
  typeof (p as PeerRow).connected === "boolean";

/** Field-equal presence — the poll rebuilds rows every second, so a
 * value compare decides whether the old row object can stay. */
const samePresence = (a: PeerPresence | null, b: PeerPresence | null) =>
  a === b ||
  (a !== null &&
    b !== null &&
    a.view === b.view &&
    a.target === b.target &&
    a.playing === b.playing &&
    a.agent_busy === b.agent_busy &&
    a.selection.length === b.selection.length &&
    a.selection.every((s, i) => s === b.selection[i]));

/** Remote presence is untrusted: coerce each field, never throw. A
 * non-object presence is just absent (`null`). */
const toPresence = (p: unknown): PeerPresence | null => {
  if (typeof p !== "object" || p === null) return null;
  const r = p as Record<string, unknown>;
  return {
    view: typeof r.view === "string" ? r.view : null,
    target: typeof r.target === "string" ? r.target : null,
    selection: Array.isArray(r.selection)
      ? r.selection.filter((s): s is string => typeof s === "string")
      : [],
    playing: r.playing === true,
    agent_busy: r.agent_busy === true,
  };
};

let bound: Transport | null = null;
let seq = 0;
let timer: ReturnType<typeof setInterval> | undefined;

/** Arm or stop the 1 s poll: it runs only while a session is up. */
const armTimer = () => {
  if (inSession() && timer === undefined && bound !== null) {
    timer = setInterval(pollPeers, 1000);
  } else if (!inSession() && timer !== undefined) {
    clearInterval(timer);
    timer = undefined;
  }
};

/** The one `list_peers` read — on bind, once a second while a session
 * runs, and right after every session-changing command (SharePanel
 * calls it). A failed poll stays silent: the last list keeps showing
 * and the next tick retries. */
export function pollPeers() {
  const t = bound;
  if (t === null) return;
  const mine = ++seq;
  t.query({ query: "list_peers", args: {} }).then(
    (v) => {
      if (mine !== seq || bound !== t) return;
      const r = v as {
        peers?: unknown;
        hosting?: unknown;
        joined?: unknown;
        following?: unknown;
      };
      // Reuse the previous row object when nothing changed — the
      // views' <For> keys on identity, so a stable row keeps its DOM
      // (and a focused Follow button keeps its focus) across the 1 s
      // poll.
      const prev = new Map(peerRows().map((row) => [row.peer, row]));
      setPeerRows(
        (Array.isArray(r.peers) ? r.peers.filter(isPeerRow) : [])
          .map((p) => ({
            peer: p.peer,
            connected: p.connected,
            presence: toPresence((p as { presence?: unknown }).presence),
          }))
          .map((row) => {
            const old = prev.get(row.peer);
            return old !== undefined &&
              old.connected === row.connected &&
              samePresence(old.presence, row.presence)
              ? old
              : row;
          }),
      );
      setPeerSession({
        hosting: r.hosting === true,
        joined: r.joined === true,
        following: typeof r.following === "string" ? r.following : null,
      });
      armTimer();
    },
    () => {},
  );
}

/** Point the store at a transport and take the first read. Rebinding
 * to a different transport clears the rows it left (each transport is
 * its own session world); `null` unbinds and stops the poll — the
 * offline state every zero-peer view relies on. */
export function bindPeers(transport: Transport | null) {
  if (bound !== transport) {
    bound = transport;
    seq++;
    if (timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
    setPeerRows([]);
    setPeerSession(EMPTY_SESSION);
  }
  if (bound !== null) pollPeers();
}

/** Publish the local selection to peers: one `select` dispatch with
 * entity ids (track, pattern, slot or note ids — clip ids are not
 * entities; callers map clips to their slots). View state only — not
 * undoable, so no history noise. No-ops outside a session; a rejection
 * or transport failure lands on the caller's uiError path. */
export function publishSelection(
  transport: Transport,
  entities: string[],
  onError: (e: UiError) => void,
) {
  if (!inSession()) return;
  void transport.dispatch({ cmd: "select", args: { entities } }).then(
    (r) => {
      if (!r.ok) onError(uiError(actionForCmd("select"), r.error));
    },
    (e: unknown) => onError(uiError(actionForCmd("select"), e)),
  );
}
