/**
 * Which pattern the pattern editors (Steps, Piano) show — resolved from
 * the `get_context` mirror only, never from local state.
 *
 * `show`'s `view.target` wins when it names a real pattern; otherwise
 * the first instrument track's active slot variant. The same file holds
 * `parsePattern`, the `get_pattern` reply → mirror-view parser shared by
 * both editors.
 */
import type { NotePerformance, Vibrato } from "./gen/types";
import type { ProjectContext } from "./store";

/**
 * `get_context` → `view`: the runtime view state `show`/`select` set in
 * core (crates/core/src/core.rs `ViewState`). Declared on
 * `ProjectContext`; the fields are still validated defensively because
 * every reply is untrusted data.
 */
export interface ViewState {
  /** Focused view: "playlist" (default), "steps", "piano" or "mixer". */
  view: string;
  /** Pattern or track id the view shows, if any. */
  target: string | null;
  /** Visible tick range `{start,end}`, if set. */
  range: { start: number; end: number } | null;
  /** Entity ids selected via `select`. */
  selection: string[];
}

export function viewState(
  context: ProjectContext | undefined,
): ViewState | undefined {
  const o = context?.view;
  if (o === null || o === undefined || typeof o !== "object") {
    return undefined;
  }
  const range = o.range;
  return {
    view: typeof o.view === "string" ? o.view : "playlist",
    target: typeof o.target === "string" ? o.target : null,
    range:
      range != null &&
      typeof range === "object" &&
      typeof range.start === "number" &&
      typeof range.end === "number"
        ? { start: range.start, end: range.end }
        : null,
    selection: Array.isArray(o.selection)
      ? o.selection.filter((s): s is string => typeof s === "string")
      : [],
  };
}

export interface OpenPatternTarget {
  /**
   * The track whose instrument rows the open pattern belongs to: the
   * slot owner of `view.target` when set, else the first instrument
   * track (used for the kit pads query and pattern creation).
   */
  trackId: string | undefined;
  /** The open pattern's id, or undefined when the project has none. */
  patternId: string | undefined;
}

export function openPatternTarget(
  context: ProjectContext | undefined,
): OpenPatternTarget {
  const project = context?.project;
  const tracks = Array.isArray(project?.tracks) ? project.tracks : [];
  const firstInstrument = tracks.find(
    (t) =>
      typeof t === "object" &&
      t !== null &&
      typeof t.id === "string" &&
      t.kind?.type === "instrument",
  )?.id;
  const slots = project?.slots != null ? Object.values(project.slots) : [];
  const patterns = project?.patterns;

  /** A track's first slot's active pattern (what its clips play). */
  const activePatternOf = (trackId: string): string | undefined => {
    for (const slot of slots) {
      if (slot == null || slot.track !== trackId) continue;
      const active = typeof slot.active === "number" ? slot.active : 0;
      const pid = Array.isArray(slot.variants)
        ? slot.variants[active]
        : undefined;
      if (typeof pid !== "string") continue;
      if (patterns == null || pid in patterns) return pid;
    }
    return undefined;
  };

  // `show {target:"<pattern id>"}` focuses a pattern explicitly — even
  // one on another track (its slot owns the rows then).
  const target = viewState(context)?.target;
  if (typeof target === "string" && (patterns == null || target in patterns)) {
    const owner = slots.find(
      (s) =>
        s != null && Array.isArray(s.variants) && s.variants.includes(target),
    )?.track;
    return {
      trackId: typeof owner === "string" ? owner : firstInstrument,
      patternId: target,
    };
  }

  // `show {target:"<track id>"}` focuses a track: an instrument track
  // shows its own slot's active pattern; an audio track has no
  // patterns — the editors show their empty state rather than an
  // unrelated track's pattern.
  if (typeof target === "string") {
    const t = tracks.find((x) => x != null && x.id === target);
    if (t !== undefined) {
      return {
        trackId: t.id,
        patternId:
          t.kind?.type === "instrument" ? activePatternOf(t.id) : undefined,
      };
    }
  }

  // Otherwise the first instrument track's first slot's active pattern.
  const id = firstInstrument;
  return {
    trackId: id,
    patternId: id === undefined ? undefined : activePatternOf(id),
  };
}

export type PatternEditorView = "steps" | "piano";

export interface PatternEditorChoice {
  view: PatternEditorView;
  /** The active pattern to open, when the track has one. */
  patternId: string | undefined;
}

const midiKey = (v: unknown): number | null =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 127
    ? v
    : null;

/** Row keys Steps can actually show for `track` (kit pads or slicer
 * slices). An instrument with zero rows is treated as unavailable for
 * Steps: sending the user there would only show the "no pads/markers"
 * empty note. */
function stepRowKeys(
  context: ProjectContext | undefined,
  trackId: string,
): Set<number> {
  const track = context?.project.tracks?.find((t) => t?.id === trackId);
  const inst = track?.kind?.instrument;
  const keys = new Set<number>();
  if (inst?.type === "slicer") {
    const root = midiKey(inst.root_key) ?? 36;
    const markers = Array.isArray(inst.markers_sec) ? inst.markers_sec : [];
    markers.forEach((m, i) => {
      if (typeof m === "number" && Number.isFinite(m) && root + i <= 127) {
        keys.add(root + i);
      }
    });
    return keys;
  }
  if (inst?.type === "sampler" && inst.mode?.type === "kit") {
    const pads = Array.isArray(inst.mode.pads) ? inst.mode.pads : [];
    for (const p of pads) {
      const key = midiKey((p as { key?: unknown } | null)?.key);
      if (key !== null) keys.add(key);
    }
  }
  return keys;
}

/** Active pattern ids of every slot owned by `trackId`, in slot order. */
function activePatternsOfTrack(
  context: ProjectContext | undefined,
  trackId: string,
): string[] {
  const project = context?.project;
  const patterns = project?.patterns;
  const out: string[] = [];
  for (const slot of Object.values(project?.slots ?? {})) {
    if (slot == null || slot.track !== trackId || !Array.isArray(slot.variants)) {
      continue;
    }
    const active = typeof slot.active === "number" ? slot.active : 0;
    const pid = slot.variants[active] ?? slot.variants[0];
    if (
      typeof pid === "string" &&
      (patterns == null || pid in patterns) &&
      !out.includes(pid)
    ) {
      out.push(pid);
    }
  }
  return out;
}

/** The track's most recently created pattern, like the Playlist lane's
 * double-click fallback: variants in `project.patterns` insertion order,
 * last wins. */
function latestPatternOfTrack(
  context: ProjectContext | undefined,
  trackId: string,
): string | undefined {
  const project = context?.project;
  const patterns = project?.patterns;
  if (patterns == null) return undefined;
  const owned = new Set(
    Object.values(project?.slots ?? {})
      .filter((s) => s != null && s.track === trackId)
      .flatMap((s) => (Array.isArray(s.variants) ? s.variants : [])),
  );
  const ids = Object.keys(patterns).filter((p) => owned.has(p));
  return ids[ids.length - 1];
}

/**
 * Pick the editor that can usefully show a track's pattern content.
 *
 * Steps wins whenever an active pattern has notes on rows Steps can
 * show (kit pads or slicer slices); when both editors are populated this
 * is the requested Steps-first tie-break. A pattern with notes but no
 * matching step rows goes to Piano. Empty patterns fall back to the
 * instrument's available editor: Steps when it has rows, Piano otherwise.
 * `preferredPattern` (a clip's own active pattern) is considered first,
 * but other active patterns of the track still count — a linked empty
 * clip should not hide the populated editor another clip uses.
 */
export function patternEditorChoice(
  context: ProjectContext | undefined,
  trackId: string,
  preferredPattern?: string,
): PatternEditorChoice {
  const project = context?.project;
  const patterns = project?.patterns;
  const rowKeys = stepRowKeys(context, trackId);
  const candidates: string[] = [];
  const push = (pid: string | undefined) => {
    if (
      pid !== undefined &&
      (patterns == null || pid in patterns) &&
      !candidates.includes(pid)
    ) {
      candidates.push(pid);
    }
  };
  push(preferredPattern);
  for (const pid of activePatternsOfTrack(context, trackId)) push(pid);
  if (candidates.length === 0) push(latestPatternOfTrack(context, trackId));

  let firstSteps: string | undefined;
  let firstPiano: string | undefined;
  for (const pid of candidates) {
    const notes = patterns?.[pid]?.notes;
    if (!Array.isArray(notes)) continue;
    const validNotes = notes.filter((n) => midiKey(n?.key) !== null);
    if (validNotes.length > 0) firstPiano ??= pid;
    if (validNotes.some((n) => rowKeys.has(n.key))) {
      firstSteps ??= pid;
    }
  }
  if (firstSteps !== undefined) {
    return { view: "steps", patternId: firstSteps };
  }
  if (firstPiano !== undefined) {
    return { view: "piano", patternId: firstPiano };
  }
  return {
    view: rowKeys.size > 0 ? "steps" : "piano",
    patternId: candidates[0],
  };
}

/**
 * `get_context` → `project.key`: the project key `set_key` writes and
 * `scale_notes` defaults to. Not yet declared on `ProjectContext`, so
 * the field is read through a narrow cast like `viewState` above.
 */
export function projectKey(
  context: ProjectContext | undefined,
): { root: string; scale: string } | undefined {
  const k = (context?.project as { key?: unknown } | undefined)?.key;
  if (k === null || typeof k !== "object") return undefined;
  const o = k as Record<string, unknown>;
  return typeof o.root === "string" && typeof o.scale === "string"
    ? { root: o.root, scale: o.scale }
    : undefined;
}

/**
 * Pattern ids the pattern editors draw as ghosts: the other variants of
 * the open slot plus the active variant of every other slot on the same
 * track. `target` comes from `openPatternTarget`.
 */
export function ghostPatternIds(
  context: ProjectContext | undefined,
  target: OpenPatternTarget,
): string[] {
  const { trackId, patternId } = target;
  if (trackId === undefined || patternId === undefined) return [];
  const slots = context?.project.slots;
  if (slots == null) return [];
  const ids: string[] = [];
  for (const slot of Object.values(slots)) {
    if (
      slot == null ||
      slot.track !== trackId ||
      !Array.isArray(slot.variants)
    ) {
      continue;
    }
    if (slot.variants.includes(patternId)) {
      for (const v of slot.variants) {
        if (typeof v === "string" && v !== patternId) ids.push(v);
      }
    } else {
      const active = typeof slot.active === "number" ? slot.active : 0;
      const v = slot.variants[active];
      if (typeof v === "string" && v !== patternId) ids.push(v);
    }
  }
  return [...new Set(ids)];
}

export interface NoteView {
  id: string;
  key: number;
  start: number;
  len: number;
  vel: number;
  detune: number;
}

export interface PatternView {
  id: string;
  name: string;
  length_ticks: number;
  swing: number;
  row_lengths: Record<string, number>;
  notes: NoteView[];
  /** The performance layer (`set_performance`): on = gestures play. */
  perf_on: boolean;
  /** Ids of notes that carry gestures. */
  performed: string[];
  /** Full gestures by note id, validated defensively from the reply. */
  performance: Record<string, NotePerformance>;
}

/** `get_pattern` reply → the mirrored pattern, or null when malformed. */
export function parsePattern(reply: unknown): PatternView | null {
  const p = (reply as { pattern?: Record<string, unknown> })?.pattern;
  if (
    !p ||
    typeof p.id !== "string" ||
    typeof p.length_ticks !== "number" ||
    !Number.isFinite(p.length_ticks)
  ) {
    return null;
  }
  const notes = Array.isArray(p.notes)
    ? p.notes.flatMap((n) => {
        const v = n as Record<string, unknown> | null;
        if (
          v === null ||
          typeof v.id !== "string" ||
          typeof v.key !== "number" ||
          typeof v.start !== "number" ||
          typeof v.len !== "number"
        ) {
          return [];
        }
        return [
          {
            id: v.id,
            key: v.key,
            start: v.start,
            len: v.len,
            vel: typeof v.vel === "number" ? v.vel : 0.8,
            detune: typeof v.detune === "number" ? v.detune : 0,
          },
        ];
      })
    : [];
  const row_lengths: Record<string, number> = {};
  if (p.row_lengths !== null && typeof p.row_lengths === "object") {
    for (const [k, v] of Object.entries(
      p.row_lengths as Record<string, unknown>,
    )) {
      if (typeof v === "number" && Number.isInteger(v) && v > 0) {
        row_lengths[k] = v;
      }
    }
  }
  return {
    id: p.id,
    name: typeof p.name === "string" ? p.name : "Pattern",
    length_ticks: p.length_ticks,
    swing:
      typeof p.swing === "number" && Number.isFinite(p.swing) ? p.swing : 0,
    row_lengths,
    notes,
    ...parsePerformance(p.performance),
  };
}

const finiteIn = (v: unknown, lo: number, hi: number): v is number =>
  typeof v === "number" && Number.isFinite(v) && v >= lo && v <= hi;

const parseCurve = (
  raw: unknown,
  lo: number,
  hi: number,
): [number, number][] | undefined => {
  if (!Array.isArray(raw)) return undefined;
  const pts: [number, number][] = [];
  for (const point of raw) {
    if (pts.length >= 32) break;
    if (!Array.isArray(point)) continue;
    const [ms, value] = point;
    if (finiteIn(ms, 0, 12_000) && finiteIn(value, lo, hi)) {
      pts.push([ms, value]);
    }
  }
  pts.sort((a, b) => a[0] - b[0]);
  return pts;
};

const parseVibrato = (raw: unknown): Vibrato | undefined => {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
    return undefined;
  }
  const v = raw as Record<string, unknown>;
  if (!finiteIn(v.rate_hz, 0.5, 12) || !finiteIn(v.depth_cents, 0, 200)) {
    return undefined;
  }
  const out: Vibrato = {
    rate_hz: v.rate_hz,
    depth_cents: v.depth_cents,
  };
  if (finiteIn(v.delay_ms, 0, 12_000)) out.delay_ms = v.delay_ms;
  if (finiteIn(v.ramp_ms, 0, 12_000)) out.ramp_ms = v.ramp_ms;
  if (finiteIn(v.rate_end_hz, 0.5, 12)) out.rate_end_hz = v.rate_end_hz;
  return out;
};

export function parseNotePerformance(raw: unknown): NotePerformance | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
    return null;
  }
  const p = raw as Record<string, unknown>;
  const out: NotePerformance = {};
  if (finiteIn(p.shift_ms, -2000, 2000)) out.shift_ms = p.shift_ms;
  if (finiteIn(p.gate, 0.05, 16)) out.gate = p.gate;
  const bend = parseCurve(p.bend, -2400, 2400);
  if (bend !== undefined) out.bend = bend;
  const expr = parseCurve(p.expr, 0, 1);
  if (expr !== undefined) out.expr = expr;
  const vibrato = parseVibrato(p.vibrato);
  if (vibrato !== undefined) out.vibrato = vibrato;
  return out;
}

function parsePerformance(perf: unknown): {
  perf_on: boolean;
  performed: string[];
  performance: Record<string, NotePerformance>;
} {
  const p = perf as { on?: unknown; notes?: unknown } | null;
  const performance: Record<string, NotePerformance> = {};
  if (p !== null && typeof p?.notes === "object" && !Array.isArray(p.notes)) {
    for (const [id, raw] of Object.entries(p.notes as Record<string, unknown>)) {
      const parsed = parseNotePerformance(raw);
      if (parsed !== null) performance[id] = parsed;
    }
  }
  return {
    perf_on: p?.on !== false,
    performed: Object.keys(performance),
    performance,
  };
}

/**
 * The song tick where pattern `pid` plays loop position `pos` — the
 * inverse of {@link patternPlayPos}, on the EARLIEST unmuted pattern
 * clip whose slot's active variant is `pid` (FL-style: clicking a
 * step number plays from the pattern's first use in the Playlist).
 * A position the clip never reaches lands on the clip's start.
 * `null` when no clip plays the pattern.
 */
export function patternSongTick(
  context: ProjectContext | undefined,
  pid: string | undefined,
  pos: number,
): number | null {
  const project = context?.project;
  const len =
    pid === undefined ? undefined : project?.patterns?.[pid]?.length_ticks;
  if (typeof len !== "number" || len <= 0) return null;
  const slots = project?.slots ?? {};
  let best: number | null = null;
  for (const t of Array.isArray(project?.tracks) ? project.tracks : []) {
    for (const c of Array.isArray(t?.clips) ? t.clips : []) {
      if (c?.type !== "pattern_clip" || c.muted === true) continue;
      if (typeof c.start !== "number" || typeof c.len !== "number") continue;
      const slot = slots[c.slot];
      const active = typeof slot?.active === "number" ? slot.active : 0;
      if (!Array.isArray(slot?.variants) || slot.variants[active] !== pid) {
        continue;
      }
      const offset = typeof c.offset === "number" ? c.offset : 0;
      const into = (((pos - offset) % len) + len) % len;
      const tick = into < c.len ? c.start + into : c.start;
      if (best === null || c.start < best) best = tick;
    }
  }
  return best;
}

/**
 * Where inside pattern `pid` the song is playing at `playhead` ticks:
 * the loop position (0 ≤ pos < length) of the first unmuted pattern
 * clip under the playhead whose slot's active variant is `pid`, using
 * the engine's mapping (compile.rs: `start + pos − offset`). `null`
 * when no such clip is under the playhead — the pattern isn't sounding.
 */
export function patternPlayPos(
  context: ProjectContext | undefined,
  pid: string | undefined,
  playhead: number,
): number | null {
  const project = context?.project;
  const len =
    pid === undefined ? undefined : project?.patterns?.[pid]?.length_ticks;
  if (typeof len !== "number" || len <= 0) return null;
  const slots = project?.slots ?? {};
  for (const t of Array.isArray(project?.tracks) ? project.tracks : []) {
    for (const c of Array.isArray(t?.clips) ? t.clips : []) {
      if (c?.type !== "pattern_clip" || c.muted === true) continue;
      if (typeof c.start !== "number" || typeof c.len !== "number") continue;
      if (playhead < c.start || playhead >= c.start + c.len) continue;
      const slot = slots[c.slot];
      const active = typeof slot?.active === "number" ? slot.active : 0;
      if (!Array.isArray(slot?.variants) || slot.variants[active] !== pid) {
        continue;
      }
      const offset = typeof c.offset === "number" ? c.offset : 0;
      return (playhead - c.start + offset) % len;
    }
  }
  return null;
}
