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
 *
 * The same poll carries `recent_edits` — who last touched which entity
 * ids — which this store folds into `flashes`: entity id → a ~1.5 s
 * peer-colored ring+label every view renders (editFlash.tsx).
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

/** One `list_peers` row: an iroh node id, its handshake state, the
 * display name it announced (`set_display_name`, untrusted — coerced
 * on read) and — once connected or relayed — its live presence. */
export interface PeerRow {
  peer: string;
  /** The peer's `set_display_name` name — `null` when unset or
   * rejected by coercion. Never shown raw: `peerName` is the label. */
  name: string | null;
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
const [ownName, setOwnName] = createSignal<string | null>(null);

/** Every `list_peers` row so far — connected or not. */
export const peers = peerRows;
/** Your own `set_display_name` name as `list_peers` reports it back
 * (`null` until one is set). The Share panel's name field mirrors it. */
export const displayName = ownName;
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

/** `MAX_DISPLAY_NAME_CHARS` in crates/core — a name longer than this
 * on the wire is a bug or an attack; the row falls back to a Guest
 * label rather than showing it. */
const MAX_PEER_NAME_CHARS = 32;

/** Bidi override/isolate codepoints (U+202A–202E, U+2066–2069): they
 * reorder what a label draws, so they're stripped out of a name
 * rather than rejecting it outright. */
const BIDI_RE = /[\u202A-\u202E\u2066-\u2069]/g;
/** Unicode control characters — never allowed in a label. */
const CONTROL_RE = /\p{Cc}/u;

/** A peer's `name` is untrusted wire data: strip the bidi
 * codepoints, trim, then keep it only when nothing else is wrong —
 * no control characters and at most 32 code points, the same rules
 * `set_display_name` enforces. Anything else, or an empty result, is
 * `null` and the row falls back to a Guest label. */
const toName = (n: unknown): string | null => {
  if (typeof n !== "string") return null;
  const name = n.replace(BIDI_RE, "").trim();
  if (name === "" || CONTROL_RE.test(name)) return null;
  if ([...name].length > MAX_PEER_NAME_CHARS) return null;
  return name;
};

/** What a peer is called on screen: its `set_display_name` name, or
 * "Guest". When several unnamed peers share the session they number
 * off in peer-id sort order ("Guest 1", "Guest 2") so labels stay
 * stable and distinct — the node id itself never shows. */
export const peerName = (row: PeerRow): string => {
  if (row.name !== null) return row.name;
  const unnamed = peerRows()
    .filter((r) => r.name === null)
    .map((r) => r.peer)
    .sort();
  const i = unnamed.indexOf(row.peer);
  return unnamed.length > 1 && i !== -1 ? `Guest ${i + 1}` : "Guest";
};

/** The two-letter peer label, from the DISPLAY NAME — never the id:
 * the first letters of the first two words ("Sam Blue" → "SB"), or
 * the first two letters of a one-word name ("Sam" → "SA"), uppercased. */
export const initials = (label: string): string => {
  const words = label.split(/\s+/).filter((w) => w !== "");
  if (words.length >= 2) {
    const a = [...words[0]][0] ?? "";
    const b = [...words[1]][0] ?? "";
    return `${a}${b}`.toUpperCase();
  }
  return [...(words[0] ?? label)].slice(0, 2).join("").toUpperCase();
};

const isPeerRow = (p: unknown): p is { peer: string; connected: boolean } =>
  typeof p === "object" &&
  p !== null &&
  typeof (p as PeerRow).peer === "string" &&
  typeof (p as PeerRow).connected === "boolean";

/**
 * One coerced `recent_edits` row: a batch of entity ids one edit
 * touched, who made it (`peer` is the node id, `doc_peer` the loro
 * peer) and whether it was their agent. `seq` is strictly increasing
 * inside a session's edit ring and restarts from 1 after one ends.
 */
interface RecentEdit {
  seq: number;
  peer: string | null;
  docPeer: string;
  agent: boolean;
  entities: string[];
}

/** A live edit flash on one entity: what the ring draws (`color`),
 * what the name tag reads (`label` — "Sam" / "Sam's agent"; "Someone"
 * when the wire named no peer), and when it ends (`until`, epoch ms).
 * `key` dedupes tags and status lines to one per editing peer per
 * view; `seq` the row that last lit it — a re-edit replaces the row,
 * extends `until` and re-announces. */
export interface EditFlash {
  peer: string | null;
  key: string;
  color: string;
  label: string;
  until: number;
  seq: number;
}

/** How long a remote edit's ring+tag stays on screen (~1.5 s). */
export const EDIT_FLASH_MS = 1500;
/** Wire caps — `recent_edits` is untrusted like every remote row. */
const MAX_EDIT_ROWS = 32;
const MAX_EDIT_ENTITIES = 64;
/** A `peer: null` row flashes in a neutral token, not a track color. */
const NEUTRAL_FLASH = "var(--text-muted)";

const [flashMap, setFlashMap] = createSignal<ReadonlyMap<string, EditFlash>>(
  new Map(),
);
/** entity id → its active edit flash. Views read it through `flashFor`
 * and the editFlash.tsx helpers. */
export const flashes = flashMap;

/** The active flash on one entity, if any. */
export const flashFor = (id: string | undefined): EditFlash | undefined =>
  id === undefined ? undefined : flashMap().get(id);

/** Remote edits are untrusted: coerce every field, cap rows and
 * entities, drop a row whose `seq` isn't a finite number (nothing
 * orders it). A non-array `entities` coerces to none — the row still
 * counts for the seq baseline. */
const toRecentEdits = (v: unknown): RecentEdit[] => {
  if (!Array.isArray(v)) return [];
  const out: RecentEdit[] = [];
  for (const e of v.slice(0, MAX_EDIT_ROWS)) {
    if (typeof e !== "object" || e === null) continue;
    const r = e as Record<string, unknown>;
    if (typeof r.seq !== "number" || !Number.isFinite(r.seq)) continue;
    out.push({
      seq: r.seq,
      peer: typeof r.peer === "string" ? r.peer : null,
      docPeer: typeof r.doc_peer === "string" ? r.doc_peer : "",
      agent: r.agent === true,
      entities: Array.isArray(r.entities)
        ? r.entities
            .filter((s): s is string => typeof s === "string" && s !== "")
            .slice(0, MAX_EDIT_ENTITIES)
        : [],
    });
  }
  return out;
};

let flashTimer: ReturnType<typeof setTimeout> | undefined;
/** Highest seq consumed in the current ring — rows at or below it are
 * baseline or already shown. */
let editSeqSeen = 0;
/** Whether the session's baseline read happened yet (first read = no
 * flash — those edits predate the watch). */
let editSeqInit = false;

/** Sweep expired flashes and re-arm to the next `until`. */
const sweepFlashes = () => {
  flashTimer = undefined;
  const now = Date.now();
  let dirty = false;
  const next = new Map<string, EditFlash>();
  for (const [id, f] of flashMap()) {
    if (f.until > now) next.set(id, f);
    else dirty = true;
  }
  if (dirty) setFlashMap(next);
  armFlashTimer();
};

/** One shared timer, armed to the soonest expiry — never one per
 * flash. Re-arms itself inside `sweepFlashes`. */
const armFlashTimer = () => {
  if (flashTimer !== undefined) return;
  let soonest = Infinity;
  for (const f of flashMap().values()) soonest = Math.min(soonest, f.until);
  if (!Number.isFinite(soonest)) return;
  flashTimer = setTimeout(sweepFlashes, Math.max(0, soonest - Date.now()));
};

/** Who a `recent_edits` row flashes as: a real peer gets its hashed
 * color and display name ("…'s agent" when `agent`); `peer: null`
 * gets the neutral token and "Someone". A peer id missing from the
 * rows still colors by id but can't be named. */
const flashWho = (
  row: RecentEdit,
): Pick<EditFlash, "key" | "color" | "label"> => {
  if (row.peer === null) {
    return {
      key: `doc:${row.docPeer}`,
      color: NEUTRAL_FLASH,
      label: "Someone",
    };
  }
  const found = peerRows().find((r) => r.peer === row.peer);
  const base = found !== undefined ? peerName(found) : "Someone";
  return {
    key: row.peer,
    color: peerColor(row.peer),
    label: row.agent ? `${base}'s agent` : base,
  };
};

/** Fold one poll's `recent_edits` into the flash map. `wasIn`/`nowIn`
 * bracket the session transition: a session's first read sets the
 * baseline (no flash — those edits predate the watch); after that, a
 * max seq LOWER than the seen one means the ring restarted, so the
 * baseline resets and everything new flashes. A re-edit of an entity
 * already lit just extends `until`. */
const applyRecentEdits = (
  rows: RecentEdit[],
  nowIn: boolean,
  wasIn: boolean,
) => {
  if (nowIn && !wasIn) {
    editSeqInit = false;
    editSeqSeen = 0;
    if (flashTimer !== undefined) {
      clearTimeout(flashTimer);
      flashTimer = undefined;
    }
    if (flashMap().size > 0) setFlashMap(new Map());
  }
  if (!editSeqInit) {
    // The session's first read is the baseline: whatever it already
    // holds predates the watch — an empty read just baselines at 0.
    editSeqInit = true;
    editSeqSeen = rows.reduce((m, r) => Math.max(m, r.seq), 0);
    return;
  }
  if (rows.length === 0) return;
  const maxSeq = Math.max(...rows.map((r) => r.seq));
  if (maxSeq < editSeqSeen) editSeqSeen = 0;
  const now = Date.now();
  let next: Map<string, EditFlash> | null = null;
  for (const row of rows) {
    if (row.seq <= editSeqSeen) continue;
    const who = flashWho(row);
    next ??= new Map(flashMap());
    for (const id of row.entities) {
      next.set(id, {
        peer: row.peer,
        key: who.key,
        color: who.color,
        label: who.label,
        until: now + EDIT_FLASH_MS,
        seq: row.seq,
      });
    }
  }
  editSeqSeen = maxSeq;
  if (next !== null) {
    setFlashMap(next);
    armFlashTimer();
  }
};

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
        display_name?: unknown;
        hosting?: unknown;
        joined?: unknown;
        following?: unknown;
        recent_edits?: unknown;
      };
      const wasIn = inSession();
      const nowIn = r.hosting === true || r.joined === true;
      // Reuse the previous row object when nothing changed — the
      // views' <For> keys on identity, so a stable row keeps its DOM
      // (and a focused Follow button keeps its focus) across the 1 s
      // poll.
      const prev = new Map(peerRows().map((row) => [row.peer, row]));
      setPeerRows(
        (Array.isArray(r.peers) ? r.peers.filter(isPeerRow) : [])
          .map((p) => ({
            peer: p.peer,
            name: toName((p as { name?: unknown }).name),
            connected: p.connected,
            presence: toPresence((p as { presence?: unknown }).presence),
          }))
          .map((row) => {
            const old = prev.get(row.peer);
            return old !== undefined &&
              old.connected === row.connected &&
              old.name === row.name &&
              samePresence(old.presence, row.presence)
              ? old
              : row;
          }),
      );
      setOwnName(toName(r.display_name));
      setPeerSession({
        hosting: r.hosting === true,
        joined: r.joined === true,
        following: typeof r.following === "string" ? r.following : null,
      });
      // After setPeerRows — flash labels read the fresh rows' names.
      applyRecentEdits(toRecentEdits(r.recent_edits), nowIn, wasIn);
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
    if (flashTimer !== undefined) {
      clearTimeout(flashTimer);
      flashTimer = undefined;
    }
    editSeqInit = false;
    editSeqSeen = 0;
    setPeerRows([]);
    setPeerSession(EMPTY_SESSION);
    setOwnName(null);
    setFlashMap(new Map());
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
