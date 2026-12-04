/**
 * Pattern editor "Piano" view — a canvas piano roll over the same open
 * pattern the step sequencer edits (openPatternTarget). DOM is used only
 * for the toolbar and the frame; the grid, keyboard column, bar ruler
 * and velocity lane are canvases scroll-synced to the grid's one
 * scroll container.
 *
 * Every edit is a dispatch: clicking empty space writes `add_notes`,
 * note drags and resizes preview locally and commit ONE `update_notes`
 * on release (one undo step), Delete and Ctrl+D go through
 * `remove_notes`/`add_notes`. Selection is UI-local for M4.
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import {
  Eraser,
  FoldVertical,
  MousePointer2,
  Pencil,
  Sparkles,
  UnfoldVertical,
  ZoomIn,
  ZoomOut,
} from "lucide-solid";
import DiceBar, { slotOfPattern } from "./DiceBar";
import type { NotePerformance, Vibrato } from "./gen/types";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import {
  ghostPatternIds,
  openPatternTarget,
  parsePattern,
  patternPlayPos,
  patternSongTick,
  projectKey,
  type NoteView,
  type PatternView,
} from "./openPattern";
import { newPatternOnTrack } from "./trackActions";
import {
  initials,
  peerColor,
  peerName,
  peers,
  publishSelection,
  flashFor,
  type EditFlash,
  type PeerRow,
} from "./peers";
import {
  flashStatus,
  FlashRing,
  FlashStatus,
  type FlashHost,
} from "./editFlash";
import { actionForCmd, uiError, type UiError } from "./uiError";

const STEP_TICKS = 240; // 1/16 note at PPQ 960
const PPQ = 960;
const BAR_TICKS = 3840; // 4/4 bar
const KEY_COUNT = 128;
// Zoom: row height (vertical) and step width (horizontal). UI view
// settings, not project state.
const ROW_H_MIN = 8;
const ROW_H_MAX = 40;
const PX_PER_STEP_MIN = 10;
const PX_PER_STEP_MAX = 160;
const [rowH, setRowH] = createSignal(16);
const [pxPerStepRaw, setPxPerStep] = createSignal(40);
// shortcut: the grid is one canvas the size of the whole pattern, so zoom
// is capped to keep it under Chromium's canvas limits; a viewport-sized
// canvas would lift the cap.
const CANVAS_MAX_W = 32_000;
const CANVAS_MAX_AREA = 32_000_000;
const [stepCap, setStepCap] = createSignal(Infinity);
const pxPerStep = () => Math.min(pxPerStepRaw(), stepCap());
const pxPerTick = () => pxPerStep() / STEP_TICKS;
const gridH = () => KEY_COUNT * rowH();
const RESIZE_PX = 7;
const DRAG_PX = 4;
const VEL_H = 72;
const VEL_PAD = 4;
const VEL_BAR_MIN_W = 4;
const PERF_H = 108;
const PERF_BEND_H = 68;
const PERF_EXPR_TOP = 76;
const PERF_EXPR_H = 28;
const PERF_PAD = 4;
const PERF_POINT_HIT = 7;
const PERF_MAX_POINTS = 32;
const PERF_CURVE_MS_MAX = 12_000;
const PERF_BEND_CENTS_MAX = 2400;
const KEY_COL_W = 48;
const RULER_H = 20;

/** Snap choices in the toolbar; `ticks: 0` means snap off. */
const SNAPS = [
  { label: "1/4", ticks: 960 },
  { label: "1/8", ticks: 480 },
  { label: "1/16", ticks: 240 },
  { label: "1/32", ticks: 120 },
  { label: "Off", ticks: 0 },
];

// Flat colors mirror theme.css — canvas can't read CSS vars cheaply.
const C_WHITE_ROW = "#20242b";
const C_BLACK_ROW = "#1a1d23";
const C_C_LINE = "#3a3f4a";
const C_STEP_LINE = "#242832";
const C_BEAT_LINE = "#2a2e36";
const C_BAR_LINE = "#4a5160";
const C_NOTE = "#4f8cff";
const C_NOTE_SEL = "#8fb6ff";
/** `--accent-ai-bright`: marks notes the performance layer plays. */
const C_PERFORMED = "#c084fc";
const C_ACCENT = "#22d3ee";
const C_PERF_DIM = "rgba(192, 132, 252, 0.24)";
const C_NOTE_HOV_EDGE = "rgba(231, 233, 238, 0.45)";
const C_RESIZE_EDGE = "#e7e9ee";
const C_HOVER_CELL = "rgba(79, 140, 255, 0.14)";
const C_HOVER_CELL_EDGE = "rgba(79, 140, 255, 0.4)";
const C_MARQUEE = "rgba(79, 140, 255, 0.15)";
const C_MARQUEE_EDGE = "#4f8cff";
const C_GHOST_FILL = "rgba(79, 140, 255, 0.10)";
const C_GHOST_EDGE = "rgba(143, 182, 255, 0.4)";
const C_SCALE_ROW = "rgba(255, 255, 255, 0.05)";
const C_SCALE_ROOT = "rgba(255, 255, 255, 0.1)";
const C_VEL_BG = "#14161b";
const C_PAST_END = "#101114";
const C_END_LINE = "#6d7280";
const C_KEY_BG = "#101114";
/* White keys read light like a real keyboard (the --text-secondary
 * level) so black keys stand out clearly; their C labels take the dark
 * app background so they stay readable on the light key. */
const C_KEY_WHITE = "#a9aeba";
const C_KEY_BLACK = "#14161b";
const C_KEY_LABEL = "#101114";
const C_KEY_LABEL_HOV = "#e7e9ee";
const C_RULER_BG = "#17191e";
const C_RULER_TEXT = "#a9aeba";
const CANVAS_FONT = "12px 'Inter Variable', 'Segoe UI', system-ui, sans-serif";

const BLACK_KEYS = new Set([1, 3, 6, 8, 10]); // C# D# F# G# A# in an octave
const NOTE_NAMES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
];

/** "C4"-style note name: key 60 → "C4", so key 0 is "C-1". */
const noteName = (key: number) =>
  `${NOTE_NAMES[key % 12]}${Math.floor(key / 12) - 1}`;

/** The keyboard column's C labels (C-1 at key 0 … C9 at key 120). */
const C_LABELS = Array.from({ length: 11 }, (_, i) => {
  const key = i * 12;
  return { key, name: noteName(key) };
});

const yForKey = (key: number) => (127 - key) * rowH();
const keyAtY = (y: number) =>
  Math.max(0, Math.min(127, 127 - Math.floor(y / rowH())));

type NotePreview = {
  key?: number;
  start?: number;
  len?: number;
  vel?: number;
};
type PreviewMap = Record<string, NotePreview>;

type PianoTool = "select" | "pencil" | "erase";

interface DragBase {
  startX: number;
  startY: number;
  moved: boolean;
}
type Drag =
  | (DragBase & { kind: "empty"; shift: boolean; tool: "select" | "pencil" })
  | (DragBase & {
      kind: "move";
      orig: NoteView[];
      /** Shift-clicked already-selected note: deselect on click-release. */
      pendingDeselect: string | null;
    })
  | (DragBase & { kind: "resize"; orig: NoteView })
  | (DragBase & { kind: "vel"; orig: NoteView[] })
  | (DragBase & {
      kind: "erase";
      ids: Set<string>;
      lastX: number;
      lastY: number;
    });

/** Velocity 0–1 committed/drawn at millistep precision. */
const velFor = (v: number) =>
  Math.round(Math.max(0, Math.min(1, v)) * 1000) / 1000;

const clamp = (v: number, lo: number, hi: number) =>
  Math.min(hi, Math.max(lo, v));

const curveValue = (
  pts: [number, number][] | undefined,
  ms: number,
  fallback: number,
) => {
  if (pts === undefined || pts.length === 0) return fallback;
  const first = pts[0];
  if (ms <= first[0]) return first[1];
  for (let i = 0; i < pts.length - 1; i++) {
    const a = pts[i];
    const b = pts[i + 1];
    if (ms <= b[0]) {
      const k = b[0] > a[0] ? (ms - a[0]) / (b[0] - a[0]) : 1;
      return a[1] + (b[1] - a[1]) * k;
    }
  }
  return pts[pts.length - 1][1];
};

const vibratoCents = (v: Vibrato, ms: number, lenMs: number) => {
  const delay = v.delay_ms ?? 0;
  if (ms <= delay) return 0;
  const rate = v.rate_hz;
  const rateEnd = v.rate_end_hz ?? rate;
  const t = (ms - delay) / 1000;
  const span = Math.max((lenMs - delay) / 1000, 0.001);
  const slope = (rateEnd - rate) / span;
  const phase = 2 * Math.PI * (rate * t + 0.5 * slope * t * t);
  const ramp = v.ramp_ms ?? 0;
  const amp = ramp > 0 ? Math.min((ms - delay) / ramp, 1) : 1;
  return v.depth_cents * amp * Math.sin(phase);
};

const pitchCents = (p: NotePerformance, ms: number, lenMs: number) =>
  curveValue(p.bend, ms, 0) +
  (p.vibrato === undefined || p.vibrato === null
    ? 0
    : vibratoCents(p.vibrato, ms, lenMs));

const sortCurve = (pts: [number, number][]) =>
  [...pts].sort((a, b) => a[0] - b[0]);

const normalizePerformance = (p: NotePerformance): NotePerformance => {
  const out: NotePerformance = {};
  if (typeof p.shift_ms === "number" && p.shift_ms !== 0) {
    out.shift_ms = clamp(p.shift_ms, -2000, 2000);
  }
  if (typeof p.gate === "number") out.gate = clamp(p.gate, 0.05, 16);
  if (Array.isArray(p.bend) && p.bend.length > 0) {
    out.bend = sortCurve(
      p.bend.slice(0, PERF_MAX_POINTS).map(([ms, cents]) => [
        clamp(Math.round(ms), 0, PERF_CURVE_MS_MAX),
        clamp(Math.round(cents), -PERF_BEND_CENTS_MAX, PERF_BEND_CENTS_MAX),
      ]),
    );
  }
  if (p.vibrato != null) {
    out.vibrato = {
      rate_hz: clamp(p.vibrato.rate_hz, 0.5, 12),
      depth_cents: clamp(p.vibrato.depth_cents, 0, 200),
      delay_ms: clamp(p.vibrato.delay_ms ?? 0, 0, PERF_CURVE_MS_MAX),
      ramp_ms: clamp(p.vibrato.ramp_ms ?? 0, 0, PERF_CURVE_MS_MAX),
      ...(p.vibrato.rate_end_hz != null
        ? { rate_end_hz: clamp(p.vibrato.rate_end_hz, 0.5, 12) }
        : {}),
    };
  }
  if (Array.isArray(p.expr) && p.expr.length > 0) {
    out.expr = sortCurve(
      p.expr.slice(0, PERF_MAX_POINTS).map(([ms, value]) => [
        clamp(Math.round(ms), 0, PERF_CURVE_MS_MAX),
        clamp(Math.round(value * 1000) / 1000, 0, 1),
      ]),
    );
  }
  if (p.slur === true) out.slur = true;
  return out;
};

const stablePerformance = (p: NotePerformance | null | undefined) => {
  const q = p == null ? {} : normalizePerformance(p);
  return JSON.stringify({
    shift_ms: q.shift_ms ?? 0,
    gate: q.gate ?? null,
    bend: q.bend ?? [],
    vibrato: q.vibrato ?? null,
    expr: q.expr ?? [],
    slur: q.slur ?? false,
  });
};

const samePerformance = (
  a: NotePerformance | null | undefined,
  b: NotePerformance | null | undefined,
) => stablePerformance(a) === stablePerformance(b);

const upsertCurvePoint = (
  pts: [number, number][],
  point: [number, number],
): [number, number][] => {
  const rest = pts.filter((p) => p[0] !== point[0]);
  if (rest.length >= PERF_MAX_POINTS) return sortCurve(pts);
  return sortCurve([...rest, point]);
};

type PerfCurve = "bend" | "expr";
type PerfDrag = {
  noteId: string;
  curve: PerfCurve;
  index: number;
  orig: NotePerformance;
  moved: boolean;
};

export default function PianoRoll(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  /** Key-column pointer-down: the same auditionKey path the PC keys
   * use — one `audition_note` dispatch, no doc write. */
  onAudition?: (key: number) => void;
  /** MIDI keys held on the PC keyboard — lit on the key column. */
  heldKeys?: Accessor<ReadonlySet<number>>;
  /** Transport mirror: playing flag and song playhead (ticks). */
  playing?: Accessor<boolean>;
  playhead?: Accessor<number>;
  /** Move the playhead (`set_playhead`); a ruler click calls it. */
  seek?: (ticks: number) => void;
}) {
  const [pattern, setPattern] = createSignal<PatternView | null>(null);
  const [error, setError] = createSignal<UiError | null>(null);
  const [snapIdx, setSnapIdx] = createSignal(2); // 1/16
  // The active edit tool is view-local, like snap. Pencil keeps the
  // original piano-roll behavior (click empty space to draw); Select
  // never draws, and Erase removes notes with the left button too.
  const [tool, setTool] = createSignal<PianoTool>("pencil");
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  // Gesture previews: field overrides applied on top of the mirror while
  // a drag is in flight; committed once, on release.
  const [preview, setPreview] = createSignal<PreviewMap>({});
  const [perfPreview, setPerfPreview] = createSignal<
    Record<string, NotePerformance | null>
  >({});
  const [erasePreview, setErasePreview] = createSignal<ReadonlySet<string>>(
    new Set(),
  );
  const [marquee, setMarquee] = createSignal<{
    x: number;
    y: number;
    w: number;
    h: number;
  } | null>(null);
  // Ghost notes: notes of the other patterns on the same track, read
  // through get_pattern like the open pattern. UI-local toggle.
  const [ghosts, setGhosts] = createSignal<NoteView[]>([]);
  const [showGhosts, setShowGhosts] = createSignal(true);
  // Scale highlight: the project key's pitch classes from scale_notes.
  const [scalePcs, setScalePcs] = createSignal<number[]>([]);
  const [scaleRootPc, setScaleRootPc] = createSignal<number | null>(null);
  // The key under the pointer (grid or key column): its name shows in
  // the toolbar and highlights on the keyboard column.
  const [hoverKey, setHoverKey] = createSignal<number | null>(null);
  // Pointer hover feedback on the grid: hovered note body, hovered
  // resize handle, cursor mode, and snapped step cell for pen drawing.
  const [hoverNoteId, setHoverNoteId] = createSignal<string | null>(null);
  const [hoverResizeId, setHoverResizeId] = createSignal<string | null>(null);
  const [hoverDrawTick, setHoverDrawTick] = createSignal<number | null>(null);
  const [cursorMode, setCursorMode] = createSignal<
    "draw" | "select" | "erase" | "move" | "dragging" | "resize"
  >("draw");
  // The scroll viewport's width — the canvas always fills it, so the
  // grid never leaves dead space past the pattern's end.
  const [viewW, setViewW] = createSignal(0);
  const [scrollX, setScrollX] = createSignal(0);
  const [scrollY, setScrollY] = createSignal(0);

  let canvasEl: HTMLCanvasElement | undefined;
  let velCanvasEl: HTMLCanvasElement | undefined;
  let velWrapEl: HTMLDivElement | undefined;
  let perfCanvasEl: HTMLCanvasElement | undefined;
  let perfWrapEl: HTMLDivElement | undefined;
  // One docked lane under the grid (velocity or performance), so the grid keeps its height at 720p.
  const [lane, setLane] = createSignal<"vel" | "perf">("vel");
  let keysCanvasEl: HTMLCanvasElement | undefined;
  let keysWrapEl: HTMLDivElement | undefined;
  let rulerCanvasEl: HTMLCanvasElement | undefined;
  let rulerWrapEl: HTMLDivElement | undefined;
  let scrollEl: HTMLDivElement | undefined;
  /** Last tick a ruler press/drag sought to, so a drag seeks only when the step changes. */
  let lastScrubTick: number | null = null;
  const rulerSeek = (clientX: number) => {
    const rect = rulerCanvasEl?.getBoundingClientRect();
    const x = clientX - (rect?.left ?? 0);
    const step = Math.max(0, Math.floor(x / pxPerStep()));
    const tick = patternSongTick(props.context(), patternId(), step * STEP_TICKS);
    if (tick === null) {
      setError({
        text: "This pattern isn't playing anywhere in the Playlist yet. Place it there (or unmute its clip, or make it the active alternative), then a ruler click plays from that spot.",
      });
      return;
    }
    if (tick === lastScrubTick) return;
    lastScrubTick = tick;
    setError(null);
    props.seek?.(tick);
  };
  /** Middle-button drag pans the grid both ways (FL Studio style); view-only, no command. */
  const startMiddlePan = (el: HTMLDivElement, e: PointerEvent) => {
    if (e.button !== 1) return;
    e.preventDefault();
    e.stopPropagation();
    const sx = e.clientX;
    const sy = e.clientY;
    const left = el.scrollLeft;
    const top = el.scrollTop;
    el.setPointerCapture?.(e.pointerId);
    el.classList.add("panning");
    const move = (m: PointerEvent) => {
      el.scrollLeft = left - (m.clientX - sx);
      el.scrollTop = top - (m.clientY - sy);
    };
    const end = () => {
      el.classList.remove("panning");
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", end);
      el.removeEventListener("pointercancel", end);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", end);
    el.addEventListener("pointercancel", end);
  };
  let rootEl: HTMLDivElement | undefined;
  let drag: Drag | null = null;
  let perfDrag: PerfDrag | null = null;

  // Switching tools retires tool-specific hover feedback immediately;
  // the next pointer move over the grid rebuilds it for the new tool.
  createEffect(() => {
    const t = tool();
    if (t !== "pencil") setHoverDrawTick(null);
    if (t === "erase") setHoverResizeId(null);
    if (drag === null) {
      setCursorMode(t === "pencil" ? "draw" : t === "erase" ? "erase" : "select");
    }
  });

  const openTarget = createMemo(() => openPatternTarget(props.context()));
  const patternId = () => openTarget().patternId;
  /** Loop position the open pattern is sounding at, or null. */
  const playPos = () =>
    props.playing?.() === true
      ? patternPlayPos(props.context(), patternId(), props.playhead?.() ?? 0)
      : null;
  /** The focused instrument track when it has no pattern yet. */
  const emptyTrack = () =>
    props
      .context()
      ?.project.tracks?.find(
        (t) => t.id === openTarget().trackId && t.kind?.type === "instrument",
      );

  // A committed gesture keeps its overlay until the mirrored pattern
  // proves it landed. Clearing on pointerup instead re-renders the stale
  // mirror for one round-trip — the visible "bounce back" — so the
  // release position is held here and dropped only after get_pattern
  // returns the committed values (with a timeout as the failure fallback).
  let committedPreview: PreviewMap | null = null;
  let committedPreviewTimer: ReturnType<typeof setTimeout> | undefined;

  const clearCommittedPreview = () => {
    committedPreview = null;
    if (committedPreviewTimer !== undefined) {
      clearTimeout(committedPreviewTimer);
      committedPreviewTimer = undefined;
    }
  };

  const dropCommittedPreview = () => {
    clearCommittedPreview();
    setPreview({});
  };

  const supersedeCommittedPreview = () => {
    // A new drag starts from the overlay positions; once it moves, that
    // gesture owns the preview and the older commit no longer needs to
    // guard it.
    clearCommittedPreview();
  };

  const holdCommittedPreview = (
    updates: { id: string; key?: number; start?: number; len?: number; vel?: number }[],
  ): PreviewMap => {
    clearCommittedPreview();
    committedPreview = Object.fromEntries(
      updates.map((u) => {
        const { id, ...fields } = u;
        return [id, fields];
      }),
    );
    committedPreviewTimer = setTimeout(dropCommittedPreview, 1200);
    return committedPreview;
  };

  const reconcileCommittedPreview = (next: PatternView | null) => {
    const pending = committedPreview;
    if (pending === null) return;
    const matches = Object.entries(pending).every(([id, f]) => {
      const n = next?.notes.find((note) => note.id === id);
      if (n === undefined) return false;
      return (
        (f.key === undefined || n.key === f.key) &&
        (f.start === undefined || n.start === f.start) &&
        (f.len === undefined || n.len === f.len) &&
        (f.vel === undefined || n.vel === f.vel)
      );
    });
    if (matches) dropCommittedPreview();
  };

  let committedPerf: {
    id: string;
    gestures: NotePerformance | null;
  } | null = null;
  let committedPerfTimer: ReturnType<typeof setTimeout> | undefined;

  const removePerfOverride = (id: string) => {
    setPerfPreview((pv) => {
      if (!(id in pv)) return pv;
      const next = { ...pv };
      delete next[id];
      return next;
    });
  };

  const clearCommittedPerf = () => {
    committedPerf = null;
    if (committedPerfTimer !== undefined) {
      clearTimeout(committedPerfTimer);
      committedPerfTimer = undefined;
    }
  };

  const dropCommittedPerf = () => {
    const id = committedPerf?.id;
    clearCommittedPerf();
    if (id !== undefined) removePerfOverride(id);
  };

  const holdCommittedPerf = (
    id: string,
    gestures: NotePerformance | null,
  ) => {
    clearCommittedPerf();
    committedPerf = { id, gestures };
    setPerfPreview((pv) => ({ ...pv, [id]: gestures }));
    committedPerfTimer = setTimeout(dropCommittedPerf, 1200);
  };

  const reconcileCommittedPerf = (next: PatternView | null) => {
    const pending = committedPerf;
    if (pending === null) return;
    const actual = next?.performance[pending.id];
    const matches =
      pending.gestures === null
        ? actual === undefined
        : samePerformance(actual, pending.gestures);
    if (matches) dropCommittedPerf();
  };

  // The mirrored pattern, re-queried on mount, id changes, every
  // transport change event, and after each dispatch below.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    const pid = patternId();
    if (pid === undefined) {
      setPattern(null);
      setSelected(new Set<string>());
      return;
    }
    props.transport
      .query({ query: "get_pattern", args: { pattern: pid } })
      .then(
        (v) => {
          if (mine !== seq) return;
          const next = parsePattern(v);
          setPattern(next);
          reconcileCommittedPreview(next);
          reconcileCommittedPerf(next);
          // Notes removed elsewhere drop out of the UI-local selection.
          const live = new Set((next?.notes ?? []).map((n) => n.id));
          setSelected((s) => new Set([...s].filter((id) => live.has(id))));
          refreshGhosts();
        },
        () => {
          // Keep the last good pattern on transport failure.
        },
      );
  };

  createEffect(() => {
    patternId();
    refresh();
  });
  onCleanup(props.transport.onChange(refresh));

  /** Pattern ids whose notes show as ghosts (other slots' active
   * variants + the open slot's other variants, from the mirror). */
  const ghostIds = createMemo(() =>
    ghostPatternIds(props.context(), openTarget()),
  );

  // Ghost patterns are read with the same refresh discipline as the
  // open pattern: on every transport change (inside refresh) and
  // whenever the mirror's slot set changes.
  let ghostSeq = 0;
  const refreshGhosts = () => {
    const mine = ++ghostSeq;
    const ids = ghostIds();
    if (ids.length === 0) {
      setGhosts([]);
      return;
    }
    void Promise.all(
      ids.map((id) =>
        props.transport
          .query({ query: "get_pattern", args: { pattern: id } })
          .then(parsePattern, () => null),
      ),
    ).then((list) => {
      if (mine !== ghostSeq) return;
      setGhosts(list.flatMap((p) => p?.notes ?? []));
    });
  };
  createEffect(() => {
    ghostIds();
    refreshGhosts();
  });

  // The project key's pitch classes, from `scale_notes` — re-queried
  // whenever the mirror's project key changes. One octave is enough:
  // every scale repeats every 12 semitones.
  const keySig = createMemo(() => {
    const k = projectKey(props.context());
    return k === undefined ? "" : `${k.root}|${k.scale}`;
  });
  let scaleSeq = 0;
  const refreshScale = () => {
    const mine = ++scaleSeq;
    props.transport
      .query({ query: "scale_notes", args: { low: 60, high: 71 } })
      .then(
        (v) => {
          if (mine !== scaleSeq) return;
          const o = v as { root?: unknown; notes?: unknown };
          const list = Array.isArray(o.notes) ? o.notes : [];
          const pcs = new Set<number>();
          let rootPc: number | null = null;
          for (const n of list) {
            const key = (n as { key?: unknown }).key;
            if (typeof key !== "number" || !Number.isInteger(key)) {
              continue;
            }
            pcs.add(((key % 12) + 12) % 12);
            // The root row: the scale note whose spelling equals the
            // reply's root (e.g. "A4" for root "A").
            const name = (n as { name?: unknown }).name;
            if (
              typeof name === "string" &&
              typeof o.root === "string" &&
              name.replace(/-?\d+$/, "") === o.root
            ) {
              rootPc = ((key % 12) + 12) % 12;
            }
          }
          setScalePcs([...pcs].sort((a, b) => a - b));
          setScaleRootPc(rootPc);
        },
        () => {
          // Keep the last good key on transport failure.
        },
      );
  };
  createEffect(() => {
    if (keySig() !== "") refreshScale();
  });

  const patternLen = () => pattern()?.length_ticks ?? 0;
  const patternSteps = () => Math.max(1, Math.round(patternLen() / STEP_TICKS));
  const patternBarsLabel = () => {
    const bars = patternLen() / BAR_TICKS;
    if (!Number.isFinite(bars) || bars <= 0) return "";
    const rounded = Math.round(bars * 100) / 100;
    return `${rounded} ${rounded === 1 ? "bar" : "bars"}`;
  };

  /** Mirror notes with any in-flight gesture preview applied. */
  // Notes whose gestures sound now (performance on); drawn with a violet edge.
  const performedIds = createMemo(() => {
    const p = pattern();
    const ids = new Set(p?.perf_on ? p.performed : []);
    if (p?.perf_on === true) {
      for (const [id, g] of Object.entries(perfPreview())) {
        if (g === null) ids.delete(id);
        else ids.add(id);
      }
    }
    return ids;
  });
  const togglePerformance = () => {
    const p = pattern();
    if (!p) return;
    run({ cmd: "set_performance", args: { pattern: p.id, on: !p.perf_on } });
  };
  const notes = createMemo<NoteView[]>(() => {
    const p = pattern();
    if (p === null) return [];
    const pv = preview();
    const erased = erasePreview();
    return p.notes
      .filter((n) => !erased.has(n.id))
      .map((n) => ({ ...n, ...(pv[n.id] ?? {}) }));
  });

  const tempo = () => {
    const bpm = props.context()?.project.tempo_bpm;
    return typeof bpm === "number" && Number.isFinite(bpm) && bpm > 0 ? bpm : 90;
  };
  const msPerTick = () => 60000 / (tempo() * PPQ);
  const msToTicks = (ms: number) => ms / msPerTick();
  const ticksToMs = (ticks: number) => ticks * msPerTick();

  const gesturesFor = (id: string): NotePerformance => {
    const override = perfPreview()[id];
    if (override !== undefined) return override === null ? {} : override;
    return pattern()?.performance[id] ?? {};
  };

  const perfNote = createMemo<NoteView | null>(() => {
    const sel = selected();
    if (sel.size !== 1) return null;
    const id = [...sel][0];
    return notes().find((n) => n.id === id) ?? null;
  });

  const perfGestures = createMemo<NotePerformance>(() => {
    const n = perfNote();
    return n === null ? {} : gesturesFor(n.id);
  });

  const perfEntryExists = createMemo(() => {
    const n = perfNote();
    if (n === null) return false;
    return (
      pattern()?.performance[n.id] !== undefined || perfPreview()[n.id] != null
    );
  });

  const noteOnsetMs = (note: NoteView, g: NotePerformance) =>
    ticksToMs(note.start) + (g.shift_ms ?? 0);
  const noteSoundLenMs = (note: NoteView, g: NotePerformance) =>
    ticksToMs(note.len) * (g.gate ?? 1);
  const xAtPerfMs = (note: NoteView, g: NotePerformance, ms: number) =>
    (note.start + msToTicks((g.shift_ms ?? 0) + ms)) * pxPerTick();
  const perfMsAtX = (note: NoteView, g: NotePerformance, x: number) =>
    clamp(
      Math.round((x / pxPerTick()) * msPerTick() - noteOnsetMs(note, g)),
      0,
      PERF_CURVE_MS_MAX,
    );

  const bendRange = createMemo(() => {
    const g = perfGestures();
    let max = 120;
    for (const [, cents] of g.bend ?? []) {
      max = Math.max(max, Math.abs(cents) + (g.vibrato?.depth_cents ?? 0));
    }
    if ((g.bend ?? []).length === 0) {
      max = Math.max(max, g.vibrato?.depth_cents ?? 0);
    }
    return Math.min(2600, max * 1.15);
  });

  // Multiplayer presence (M15): note id → the connected peers holding
  // it in presence.selection. The overlay under `piano-scroll` draws a
  // 2 px ring per peer over the canvas (canvas can't read CSS vars
  // cheaply, so these are DOM), and the first note in start order per
  // peer carries its initials tag — the "cursor". Pure rendering off
  // the shared peers store; nothing here changes state.
  const peerSels = createMemo(() => {
    const m = new Map<string, PeerRow[]>();
    for (const p of peers()) {
      if (!p.connected || p.presence === null) continue;
      for (const id of p.presence.selection) {
        const list = m.get(id) ?? [];
        list.push(p);
        m.set(id, list);
      }
    }
    return m;
  });

  const peerMarks = createMemo(() => {
    const ordered = [...notes()].sort(
      (a, b) => a.start - b.start || a.key - b.key,
    );
    const seen = new Set<string>();
    const out: {
      noteId: string;
      peers: PeerRow[];
      tags: PeerRow[];
      x: number;
      y: number;
      w: number;
      rings: string;
    }[] = [];
    for (const n of ordered) {
      const list = peerSels().get(n.id);
      if (list === undefined || list.length === 0) continue;
      const tags = list.filter((p) => !seen.has(p.peer));
      for (const p of list) seen.add(p.peer);
      out.push({
        noteId: n.id,
        peers: list,
        tags,
        x: n.start * pxPerTick(),
        y: yForKey(n.key),
        w: Math.max(2, n.len * pxPerTick()),
        rings: list
          .map(
            (p, i) => `0 0 0 ${2 * (list.length - i)}px ${peerColor(p.peer)}`,
          )
          .join(", "),
      });
    }
    return out;
  });

  // M15 remote-edit flashes: a peer's (or their agent's) edit rings
  // the note's rect in their color for ~1.5 s — a second overlay like
  // peerMarks, since the grid is canvas — and the first flashed note
  // per peer carries the name tag. Pure rendering; no state changes.
  const flashMarks = createMemo(() => {
    const ordered = [...notes()].sort(
      (a, b) => a.start - b.start || a.key - b.key,
    );
    const seen = new Set<string>();
    const out: {
      noteId: string;
      flash: EditFlash;
      tag: boolean;
      x: number;
      y: number;
      w: number;
    }[] = [];
    for (const n of ordered) {
      const f = flashFor(n.id);
      if (f === undefined) continue;
      const tag = !seen.has(f.key);
      seen.add(f.key);
      out.push({
        noteId: n.id,
        flash: f,
        tag,
        x: n.start * pxPerTick(),
        y: yForKey(n.key),
        w: Math.max(2, n.len * pxPerTick()),
      });
    }
    return out;
  });

  /** Note ids in render order — the status lines' host list. Notes
   * have no mirror name, so flashes announce "… made an edit". */
  const flashHosts = createMemo<FlashHost[]>(() =>
    [...notes()]
      .sort((a, b) => a.start - b.start || a.key - b.key)
      .map((n) => ({ el: n.id, ids: [n.id] })),
  );
  const flashLines = flashStatus(flashHosts, () => undefined);

  // M15: in a session the note selection publishes to peers through
  // `select` — the host rebroadcasts it as our presence. Debounced
  // ~100 ms, deduped, and never mid-gesture: the marquee and note
  // moves update `selected` live, so the timer checks `drag` at fire
  // time and `finishGesture` re-arms it on release. `select` is view
  // state, not undoable — no history noise.
  let selTimer: ReturnType<typeof setTimeout> | undefined;
  let selSent: string | null = null;
  const publishSel = () => {
    const ids = [...selected()];
    clearTimeout(selTimer);
    selTimer = setTimeout(() => {
      if (drag !== null) return; // gesture in flight — release re-arms
      const key = ids.join(" ");
      if (key === selSent) return;
      // A mount-time empty selection has nothing to announce.
      if (selSent === null && ids.length === 0) {
        selSent = key;
        return;
      }
      selSent = key;
      publishSelection(props.transport, ids, setError);
    }, 100);
  };
  createEffect(() => {
    selected();
    publishSel();
  });
  onCleanup(() => clearTimeout(selTimer));

  /** Width of the pattern itself in pixels (≥ one step, so a zero-
   * length pattern still draws something). */
  // Keep the pattern-sized canvases under the browser's limits (see CANVAS_MAX_*).
  createEffect(() => {
    const steps = Math.max(1, Math.ceil(patternLen() / STEP_TICKS));
    setStepCap(
      Math.max(4, Math.min(CANVAS_MAX_W / steps, CANVAS_MAX_AREA / (steps * gridH()))),
    );
  });
  const patternW = () =>
    Math.max(pxPerStep(), Math.ceil(patternLen() * pxPerTick()));

  /** Canvas width: the pattern's width or the scroll viewport's,
   * whichever is bigger — the grid fills the whole view. */
  const gridW = () => Math.max(patternW(), viewW());

  /** Bar numbers the ruler draws across the whole canvas width. */
  const rulerBars = createMemo(() => {
    const count = Math.max(1, Math.ceil(gridW() / (BAR_TICKS * pxPerTick())));
    return Array.from({ length: count }, (_, i) => ({
      n: i + 1,
      tick: i * BAR_TICKS,
    }));
  });

  const snapTicks = () => SNAPS[snapIdx()].ticks;

  /** Snap a tick position/delta to the nearest grid line; Alt (`bypass`) skips it. */
  const snap = (ticks: number, bypass: boolean) => {
    const s = snapTicks();
    const v = bypass || s === 0 ? Math.round(ticks) : Math.round(ticks / s) * s;
    return v;
  };

  /** Snap a drawing click to the start of the step cell under the pointer. */
  const snapFloor = (ticks: number, bypass: boolean) => {
    const s = snapTicks();
    if (bypass || s === 0) return Math.round(ticks);
    return Math.floor(ticks / s) * s;
  };

  /** Whether grid-x `x` sits on a note's right-edge resize handle. */
  const onResizeEdge = (note: NoteView, x: number) =>
    (note.start + note.len) * pxPerTick() - x <= RESIZE_PX;

  /** Smallest note length under the current snap (1 tick when off). */
  const minLen = () => Math.max(1, snapTicks());

  const eventPos = (e: PointerEvent) => {
    const rect = canvasEl?.getBoundingClientRect();
    return {
      x: e.clientX - (rect?.left ?? 0),
      y: e.clientY - (rect?.top ?? 0),
    };
  };

  /** Topmost note under a grid point (later notes draw on top). */
  const hitNote = (x: number, y: number): NoteView | null => {
    const key = keyAtY(y);
    const tick = x / pxPerTick();
    const list = notes();
    for (let i = list.length - 1; i >= 0; i--) {
      const n = list[i];
      if (n.key !== key) continue;
      if (tick >= n.start && tick < n.start + n.len) return n;
    }
    return null;
  };

  const segmentIntersectsRect = (
    x0: number,
    y0: number,
    x1: number,
    y1: number,
    rx0: number,
    ry0: number,
    rx1: number,
    ry1: number,
  ) => {
    let tMin = 0;
    let tMax = 1;
    const dx = x1 - x0;
    if (dx === 0) {
      if (x0 < rx0 || x0 > rx1) return false;
    } else {
      let ta = (rx0 - x0) / dx;
      let tb = (rx1 - x0) / dx;
      if (ta > tb) [ta, tb] = [tb, ta];
      tMin = Math.max(tMin, ta);
      tMax = Math.min(tMax, tb);
      if (tMin > tMax) return false;
    }
    const dy = y1 - y0;
    if (dy === 0) {
      if (y0 < ry0 || y0 > ry1) return false;
    } else {
      let ta = (ry0 - y0) / dy;
      let tb = (ry1 - y0) / dy;
      if (ta > tb) [ta, tb] = [tb, ta];
      tMin = Math.max(tMin, ta);
      tMax = Math.min(tMax, tb);
      if (tMin > tMax) return false;
    }
    return true;
  };

  const collectEraseSegment = (
    d: Extract<Drag, { kind: "erase" }>,
    x: number,
    y: number,
  ) => {
    let changed = false;
    for (const n of notes()) {
      const rx0 = n.start * pxPerTick();
      const rx1 = (n.start + n.len) * pxPerTick();
      const ry0 = yForKey(n.key);
      const ry1 = ry0 + rowH();
      if (
        !segmentIntersectsRect(
          d.lastX,
          d.lastY,
          x,
          y,
          rx0,
          ry0,
          rx1,
          ry1,
        )
      ) {
        continue;
      }
      if (!d.ids.has(n.id)) {
        d.ids.add(n.id);
        changed = true;
      }
    }
    if (changed) setErasePreview(new Set(d.ids));
    d.lastX = x;
    d.lastY = y;
  };

  /** A ghost note covers a grid point — ghosts are not editable, so a
   * click that lands on one must not draw a real note. */
  const hitGhost = (x: number, y: number): boolean => {
    if (!showGhosts()) return false;
    const key = keyAtY(y);
    const tick = x / pxPerTick();
    return ghosts().some(
      (g) => g.key === key && tick >= g.start && tick < g.start + g.len,
    );
  };

  // While a history preview is active (get_context's `previewing`) the
  // roll is read-only: edit gestures dispatch nothing — the scrubber's
  // banner explains "Restore or go back to edit". Selection stays
  // UI-local; every write goes through `run`.
  const readOnly = () => props.context()?.previewing != null;

  const run = (
    cmd: Command,
    after?: (r: { ok: true; value: unknown }) => void,
    failed?: () => void,
  ) => {
    if (readOnly()) {
      failed?.();
      return;
    }
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          refresh();
          if (after) after(r);
        } else {
          setError(uiError(actionForCmd(cmd.cmd), r.error));
          failed?.();
        }
      },
      (e) => {
        setError(uiError(actionForCmd(cmd.cmd), e));
        failed?.();
      },
    );
  };

  const performanceEmpty = (g: NotePerformance) =>
    stablePerformance(g) === stablePerformance({});

  const commitPerformance = (
    id: string,
    gestures: NotePerformance | null,
  ) => {
    const pid = patternId();
    if (pid === undefined) return;
    const clean = gestures === null ? null : normalizePerformance(gestures);
    const outgoing = clean !== null && performanceEmpty(clean) ? null : clean;
    holdCommittedPerf(id, outgoing);
    run(
      {
        cmd: "set_performance",
        args: { pattern: pid, notes: [{ id, gestures: outgoing }] },
      },
      undefined,
      () => {
        if (committedPerf?.id === id) dropCommittedPerf();
      },
    );
  };

  // Phrase gestures on the selected notes (or the whole pattern): the core
  // splits phrases at rests and writes ordinary per-note gestures.
  const performPhrase = (gestures: Record<string, unknown>[], style?: string) => {
    const pid = patternId();
    if (pid === undefined) return;
    const ids = [...selected()];
    run(
      {
        cmd: "set_performance",
        args: {
          pattern: pid,
          phrase: { ...(ids.length > 0 ? { note_ids: ids } : {}), gestures, ...(style ? { style } : {}) },
        },
      },
      (r) => {
        if ((r.value as { warning?: string } | null)?.warning)
          setError({
            text: "This track plays samples, so only timing (Lay back, Push) changes its sound. Scoops, falls and slurs are saved but silent here.",
          });
      },
    );
  };

  const clearSelectedPerformance = () => {
    const n = perfNote();
    if (n !== null) commitPerformance(n.id, null);
  };

  const updateVibrato = (
    field: "rate_hz" | "depth_cents" | "delay_ms",
    raw: string,
  ) => {
    const n = perfNote();
    const value = Number(raw);
    if (n === null || !Number.isFinite(value)) return;
    const base = gesturesFor(n.id);
    if (field === "depth_cents" && value === 0) {
      const next = normalizePerformance({ ...base, vibrato: null });
      commitPerformance(n.id, performanceEmpty(next) ? null : next);
      return;
    }
    const old = base.vibrato ?? {
      rate_hz: 5.5,
      depth_cents: field === "depth_cents" ? 0 : 20,
      delay_ms: 0,
      ramp_ms: 0,
    };
    const vib: Vibrato = {
      ...old,
      [field]:
        field === "rate_hz"
          ? clamp(value, 0.5, 12)
          : field === "depth_cents"
            ? clamp(value, 0, 200)
            : clamp(Math.round(value), 0, PERF_CURVE_MS_MAX),
    };
    commitPerformance(n.id, { ...base, vibrato: vib });
  };

  const addNoteAt = (x: number, y: number, bypass: boolean) => {
    const pid = patternId();
    const len = patternLen();
    if (pid === undefined || len <= 0) return;
    // The shaded area past the pattern's end is not drawing space.
    if (x >= patternW()) return;
    let noteLen = snapTicks() || STEP_TICKS;
    const key = keyAtY(y);
    let start = snapFloor(x / pxPerTick(), bypass);
    start = Math.max(0, Math.min(start, len - 1));
    noteLen = Math.max(1, Math.min(noteLen, len - start));
    run(
      {
        cmd: "add_notes",
        args: {
          pattern: pid,
          notes: [{ key, start, len: noteLen, vel: 0.8 }],
        },
      },
      (r) => {
        const ids = (r.value as { note_ids?: unknown }).note_ids;
        if (Array.isArray(ids)) {
          setSelected(
            new Set(ids.filter((i): i is string => typeof i === "string")),
          );
        }
      },
    );
  };

  const commitUpdates = (
    updates: {
      id: string;
      key?: number;
      start?: number;
      len?: number;
      vel?: number;
    }[],
    failed?: () => void,
  ): boolean => {
    const pid = patternId();
    if (pid === undefined || updates.length === 0) return false;
    run(
      { cmd: "update_notes", args: { pattern: pid, updates } },
      undefined,
      failed,
    );
    return true;
  };

  const removeSelected = () => {
    const pid = patternId();
    const ids = [...selected()];
    if (pid === undefined || ids.length === 0) return;
    run({ cmd: "remove_notes", args: { pattern: pid, note_ids: ids } });
  };

  /** Ctrl+D: copy each selected note right after itself, select copies. */
  const duplicateSelected = () => {
    const pid = patternId();
    const len = patternLen();
    if (pid === undefined || len <= 0) return;
    const sel = selected();
    const copies = notes()
      .filter((n) => sel.has(n.id) && n.start + n.len < len)
      .map((n) => ({
        key: n.key,
        start: n.start + n.len,
        len: n.len,
        vel: n.vel,
        detune: n.detune,
      }));
    if (copies.length === 0) return;
    run({ cmd: "add_notes", args: { pattern: pid, notes: copies } }, (r) => {
      const ids = (r.value as { note_ids?: unknown }).note_ids;
      if (Array.isArray(ids)) {
        setSelected(
          new Set(ids.filter((i): i is string => typeof i === "string")),
        );
      }
    });
  };

  /** Notes whose rects intersect a marquee rect (in grid pixels). */
  const notesInRect = (r: { x: number; y: number; w: number; h: number }) => {
    const x0 = Math.min(r.x, r.x + r.w);
    const x1 = Math.max(r.x, r.x + r.w);
    const y0 = Math.min(r.y, r.y + r.h);
    const y1 = Math.max(r.y, r.y + r.h);
    return notes().filter((n) => {
      const nx0 = n.start * pxPerTick();
      const nx1 = (n.start + n.len) * pxPerTick();
      const ny0 = yForKey(n.key);
      const ny1 = ny0 + rowH();
      return nx0 < x1 && nx1 > x0 && ny0 < y1 && ny1 > y0;
    });
  };

  const onPointerDown = (e: PointerEvent) => {
    if ((e.button !== 0 && e.button !== 2) || pattern() === null) return;
    const erasePress = e.button === 2 || (e.button === 0 && tool() === "erase");
    if (erasePress && readOnly()) return;
    e.preventDefault();
    rootEl?.focus();
    // Pointer capture keeps move/up events flowing off-canvas; jsdom's
    // canvas lacks it — harmless to skip there.
    try {
      canvasEl?.setPointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    const { x, y } = eventPos(e);
    const note = hitNote(x, y);
    if (erasePress) {
      const ids = new Set(note === null ? [] : [note.id]);
      drag = {
        kind: "erase",
        ids,
        startX: x,
        startY: y,
        lastX: x,
        lastY: y,
        moved: false,
      };
      setErasePreview(new Set(ids));
      setHoverNoteId(null);
      setHoverResizeId(null);
      setHoverDrawTick(null);
      setCursorMode("erase");
      return;
    }
    if (note !== null) {
      if (onResizeEdge(note, x) && !e.shiftKey) {
        setHoverResizeId(note.id);
        setCursorMode("resize");
        drag = {
          kind: "resize",
          orig: { ...note },
          startX: x,
          startY: y,
          moved: false,
        };
        return;
      }
      setHoverResizeId(null);
      setCursorMode("dragging");
      const sel = new Set(selected());
      let pendingDeselect: string | null = null;
      if (e.shiftKey) {
        if (sel.has(note.id)) pendingDeselect = note.id;
        else {
          sel.add(note.id);
          setSelected(sel);
        }
      } else if (!sel.has(note.id)) {
        setSelected(new Set([note.id]));
      }
      const ids = e.shiftKey ? sel : selected();
      drag = {
        kind: "move",
        orig: notes()
          .filter((n) => ids.has(n.id))
          .map((n) => ({ ...n })),
        pendingDeselect,
        startX: x,
        startY: y,
        moved: false,
      };
      return;
    }
    drag = {
      kind: "empty",
      shift: e.shiftKey,
      tool: tool() === "select" ? "select" : "pencil",
      startX: x,
      startY: y,
      moved: false,
    };
  };

  const onPointerMove = (e: PointerEvent) => {
    const { x, y } = eventPos(e);
    setHoverKey(keyAtY(y));
    if (drag === null) {
      const note = hitNote(x, y);
      if (tool() === "erase") {
        setHoverNoteId(note?.id ?? null);
        setHoverResizeId(null);
        setHoverDrawTick(null);
        setCursorMode("erase");
        return;
      }
      if (note !== null) {
        const resizing = onResizeEdge(note, x) && !e.shiftKey;
        setHoverNoteId(note.id);
        setHoverResizeId(resizing ? note.id : null);
        setHoverDrawTick(null);
        setCursorMode(resizing ? "resize" : "move");
      } else {
        setHoverNoteId(null);
        setHoverResizeId(null);
        const pencil = tool() === "pencil";
        setCursorMode(pencil ? "draw" : "select");
        const len = patternLen();
        if (
          pencil &&
          x >= 0 &&
          x < patternW() &&
          len > 0 &&
          !hitGhost(x, y)
        ) {
          const t = snapFloor(x / pxPerTick(), e.altKey);
          setHoverDrawTick(Math.max(0, Math.min(t, len - 1)));
        } else {
          setHoverDrawTick(null);
        }
      }
      return;
    }
    if (drag.kind === "erase") {
      collectEraseSegment(drag, x, y);
      setHoverNoteId(null);
      setHoverResizeId(null);
      setHoverDrawTick(null);
      setCursorMode("erase");
      return;
    }
    setHoverDrawTick(null);
    const dx = x - drag.startX;
    const dy = y - drag.startY;
    if (!drag.moved && Math.abs(dx) < DRAG_PX && Math.abs(dy) < DRAG_PX) {
      return;
    }
    drag.moved = true;
    if (drag.kind === "empty") {
      const r = { x: drag.startX, y: drag.startY, w: dx, h: dy };
      setMarquee({
        x: Math.min(drag.startX, x),
        y: Math.min(drag.startY, y),
        w: Math.abs(dx),
        h: Math.abs(dy),
      });
      const hits = notesInRect(r).map((n) => n.id);
      setSelected(
        drag.shift ? new Set([...selected(), ...hits]) : new Set(hits),
      );
      return;
    }
    if (drag.kind === "move") {
      drag.pendingDeselect = null;
      const len = patternLen();
      const rawTicks = dx / pxPerTick();
      let dTicks = snap(rawTicks, e.altKey);
      let dKey = -Math.round(dy / rowH());
      // Group clamp: keep every moved note inside the pattern and 0–127.
      let loT = -Infinity;
      let hiT = Infinity;
      let loK = -Infinity;
      let hiK = Infinity;
      for (const o of drag.orig) {
        loT = Math.max(loT, -o.start);
        hiT = Math.min(hiT, len - (o.start + o.len));
        loK = Math.max(loK, -o.key);
        hiK = Math.min(hiK, 127 - o.key);
      }
      dTicks = Math.max(loT, Math.min(hiT, dTicks));
      dKey = Math.max(loK, Math.min(hiK, dKey));
      supersedeCommittedPreview();
      setPreview(
        Object.fromEntries(
          drag.orig.map((o) => [
            o.id,
            { start: o.start + dTicks, key: o.key + dKey },
          ]),
        ),
      );
      return;
    }
    // resize: only the grabbed note's length changes.
    if (drag.kind !== "resize") return;
    const o = drag.orig;
    const rawLen = o.len + dx / pxPerTick();
    let newLen = snap(rawLen, e.altKey);
    newLen = Math.max(minLen(), Math.min(newLen, patternLen() - o.start));
    supersedeCommittedPreview();
    setPreview({ [o.id]: { len: newLen } });
  };

  const finishGesture = (e: PointerEvent, commit: boolean) => {
    if (drag === null) return;
    const d = drag;
    drag = null;
    // The gesture swallowed any publish its selection updates armed —
    // re-arm so the settled selection reaches peers.
    publishSel();
    try {
      canvasEl?.releasePointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    if (d.kind === "erase") {
      const ids = [...d.ids];
      setErasePreview(new Set<string>());
      if (!commit || ids.length === 0) return;
      const pid = patternId();
      if (pid === undefined) return;
      run({ cmd: "remove_notes", args: { pattern: pid, note_ids: ids } });
      return;
    }
    if (d.kind === "empty") {
      const hadMarquee = d.moved;
      const shift = d.shift;
      const pos = eventPos(e);
      setMarquee(null);
      if (!commit) return;
      if (!hadMarquee) {
        if (d.tool === "pencil" && !hitGhost(pos.x, pos.y)) {
          addNoteAt(pos.x, pos.y, e.altKey);
        } else if (d.tool === "select" && !shift) {
          setSelected(new Set<string>());
        }
      } else if (!shift) {
        // Live marquee already replaced the selection during the drag.
      }
      return;
    }
    const pv = preview();
    if (!commit || !d.moved) {
      // A click inside the overlay of a just-released commit must not
      // clear that overlay early; once this gesture itself moved, the
      // pending commit was already superseded and this clears its own preview.
      if (committedPreview === null) setPreview({});
      if (d.kind === "move" && !d.moved && d.pendingDeselect !== null) {
        const sel = new Set(selected());
        sel.delete(d.pendingDeselect);
        setSelected(sel);
      }
      return;
    }
    const updates = Object.entries(pv).flatMap(([id, f]) => {
      const orig =
        d.kind === "move"
          ? d.orig.find((o) => o.id === id)
          : d.kind === "resize" && d.orig.id === id
            ? d.orig
            : undefined;
      if (orig === undefined) return [];
      const changed: {
        id: string;
        key?: number;
        start?: number;
        len?: number;
      } = { id };
      if (f.key !== undefined && f.key !== orig.key) changed.key = f.key;
      if (f.start !== undefined && f.start !== orig.start)
        changed.start = f.start;
      if (f.len !== undefined && f.len !== orig.len) changed.len = f.len;
      return changed.key !== undefined ||
        changed.start !== undefined ||
        changed.len !== undefined
        ? [changed]
        : [];
    });
    if (updates.length === 0) {
      if (committedPreview === null) setPreview({});
      return;
    }
    const held = holdCommittedPreview(updates);
    const sent = commitUpdates(updates, () => {
      if (committedPreview === held) dropCommittedPreview();
    });
    if (!sent && committedPreview === held) dropCommittedPreview();
  };

  const onPointerUp = (e: PointerEvent) => {
    finishGesture(e, true);
    onPointerMove(e);
  };
  const onPointerCancel = (e: PointerEvent) => {
    finishGesture(e, false);
    setHoverNoteId(null);
    setHoverResizeId(null);
    setHoverDrawTick(null);
    setCursorMode(
      tool() === "pencil" ? "draw" : tool() === "erase" ? "erase" : "select",
    );
  };

  /** Right-click erase gestures commit on pointerup; the native menu stays closed. */
  const onContextMenu = (e: MouseEvent) => {
    e.preventDefault();
  };

  // The keyboard column auditions through the same path the PC keys
  // use — one `audition_note`, no doc write; its rows share the grid's
  // y space, so the same keyAtY mapping applies.
  const keysPos = (e: PointerEvent) => {
    const rect = keysCanvasEl?.getBoundingClientRect();
    return {
      x: e.clientX - (rect?.left ?? 0),
      y: e.clientY - (rect?.top ?? 0),
    };
  };

  const onKeysPointerDown = (e: PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const { y } = keysPos(e);
    props.onAudition?.(keyAtY(y));
  };

  const onKeysPointerMove = (e: PointerEvent) => {
    setHoverKey(keyAtY(keysPos(e).y));
  };

  /** Note whose velocity bar column contains lane-x `x` (last wins). */
  const hitVelBar = (x: number): NoteView | null => {
    const list = notes();
    for (let i = list.length - 1; i >= 0; i--) {
      const n = list[i];
      const x0 = n.start * pxPerTick();
      const x1 = Math.max(x0 + VEL_BAR_MIN_W, (n.start + n.len) * pxPerTick());
      if (x >= x0 && x < x1) return n;
    }
    return null;
  };

  const velPos = (e: PointerEvent) => {
    const rect = velCanvasEl?.getBoundingClientRect();
    return {
      x: e.clientX - (rect?.left ?? 0),
      y: e.clientY - (rect?.top ?? 0),
    };
  };

  // Velocity lane: drag a bar vertically; the delta applies to every
  // selected note (clamped 0–1), previewed locally and committed as one
  // update_notes on release.
  const onVelPointerDown = (e: PointerEvent) => {
    if (e.button !== 0 || pattern() === null) return;
    e.preventDefault();
    rootEl?.focus();
    try {
      velCanvasEl?.setPointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    const { x, y } = velPos(e);
    const note = hitVelBar(x);
    if (note === null) return;
    if (!selected().has(note.id)) setSelected(new Set([note.id]));
    const sel = selected();
    drag = {
      kind: "vel",
      orig: notes()
        .filter((n) => sel.has(n.id))
        .map((n) => ({ ...n })),
      startX: x,
      startY: y,
      moved: false,
    };
  };

  const onVelPointerMove = (e: PointerEvent) => {
    if (drag === null || drag.kind !== "vel") return;
    const { y } = velPos(e);
    const dy = y - drag.startY;
    if (!drag.moved && Math.abs(dy) < DRAG_PX) return;
    drag.moved = true;
    const dVel = -dy / VEL_H;
    supersedeCommittedPreview();
    setPreview(
      Object.fromEntries(
        drag.orig.map((o) => [o.id, { vel: velFor(o.vel + dVel) }]),
      ),
    );
  };

  const finishVelGesture = (e: PointerEvent, commit: boolean) => {
    if (drag === null || drag.kind !== "vel") return;
    const d = drag;
    drag = null;
    try {
      velCanvasEl?.releasePointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    const pv = preview();
    if (!commit || !d.moved) {
      if (committedPreview === null) setPreview({});
      return;
    }
    const updates = d.orig.flatMap((o) => {
      const f = pv[o.id];
      return f?.vel !== undefined && f.vel !== o.vel
        ? [{ id: o.id, vel: f.vel }]
        : [];
    });
    if (updates.length === 0) {
      if (committedPreview === null) setPreview({});
      return;
    }
    const held = holdCommittedPreview(updates);
    const sent = commitUpdates(updates, () => {
      if (committedPreview === held) dropCommittedPreview();
    });
    if (!sent && committedPreview === held) dropCommittedPreview();
  };

  const onVelPointerUp = (e: PointerEvent) => finishVelGesture(e, true);
  const onVelPointerCancel = (e: PointerEvent) => finishVelGesture(e, false);

  const bendCenterY = PERF_PAD + (PERF_BEND_H - PERF_PAD * 2) / 2;
  const bendHalfH = (PERF_BEND_H - PERF_PAD * 2) / 2;
  const bendY = (cents: number) =>
    bendCenterY - (cents / bendRange()) * bendHalfH;
  const bendCentsAtY = (y: number) =>
    clamp(
      Math.round(((bendCenterY - y) / bendHalfH) * bendRange()),
      -PERF_BEND_CENTS_MAX,
      PERF_BEND_CENTS_MAX,
    );
  const exprY = (value: number) =>
    PERF_EXPR_TOP + PERF_EXPR_H - PERF_PAD - value * (PERF_EXPR_H - PERF_PAD * 2);
  const exprAtY = (y: number) =>
    clamp(
      Math.round(
        ((PERF_EXPR_TOP + PERF_EXPR_H - PERF_PAD - y) /
          (PERF_EXPR_H - PERF_PAD * 2)) *
          1000,
      ) / 1000,
      0,
      1,
    );

  const perfPos = (e: { clientX: number; clientY: number }) => {
    const rect = perfCanvasEl?.getBoundingClientRect();
    return {
      x: e.clientX - (rect?.left ?? 0),
      y: e.clientY - (rect?.top ?? 0),
    };
  };

  const perfCurvePoints = (g: NotePerformance, curve: PerfCurve) =>
    curve === "bend" ? (g.bend ?? []) : (g.expr ?? []);

  const perfPointPos = (
    note: NoteView,
    g: NotePerformance,
    curve: PerfCurve,
    index: number,
  ) => {
    const point = perfCurvePoints(g, curve)[index];
    if (point === undefined) return null;
    return {
      x: xAtPerfMs(note, g, point[0]),
      y: curve === "bend" ? bendY(point[1]) : exprY(point[1]),
      ms: point[0],
      value: point[1],
    };
  };

  const hitPerfPoint = (x: number, y: number) => {
    const note = perfNote();
    if (note === null) return null;
    const g = gesturesFor(note.id);
    for (const curve of ["expr", "bend"] as const) {
      const pts = perfCurvePoints(g, curve);
      for (let i = pts.length - 1; i >= 0; i--) {
        const p = perfPointPos(note, g, curve, i);
        if (
          p !== null &&
          Math.abs(p.x - x) <= PERF_POINT_HIT &&
          Math.abs(p.y - y) <= PERF_POINT_HIT
        ) {
          return { curve, index: i };
        }
      }
    }
    return null;
  };

  const perfPointAtEvent = (d: PerfDrag, e: { clientX: number; clientY: number }) => {
    const note = notes().find((n) => n.id === d.noteId);
    if (note === undefined) return null;
    const { x, y } = perfPos(e);
    const pts = perfCurvePoints(d.orig, d.curve);
    const prev = pts[d.index - 1];
    const next = pts[d.index + 1];
    const lo = prev === undefined ? 0 : Math.min(PERF_CURVE_MS_MAX, prev[0] + 1);
    const hi = next === undefined ? PERF_CURVE_MS_MAX : Math.max(0, next[0] - 1);
    const ms = clamp(perfMsAtX(note, d.orig, x), lo, hi);
    const value =
      d.curve === "bend" ? bendCentsAtY(y) : exprAtY(y);
    return [ms, value] as [number, number];
  };

  const updatePerfDrag = (d: PerfDrag, e: { clientX: number; clientY: number }) => {
    const point = perfPointAtEvent(d, e);
    if (point === null) return;
    d.moved = true;
    const pts = perfCurvePoints(d.orig, d.curve).map((p, i) =>
      i === d.index ? point : p,
    );
    const next = normalizePerformance({ ...d.orig, [d.curve]: pts });
    setPerfPreview((pv) => ({ ...pv, [d.noteId]: next }));
  };

  const finishPerfDrag = (
    d: PerfDrag,
    e: { clientX: number; clientY: number },
    commit: boolean,
  ) => {
    if (commit) updatePerfDrag(d, e);
    perfDrag = null;
    const next = perfPreview()[d.noteId];
    if (!commit || next == null || samePerformance(next, d.orig)) {
      if (committedPerf?.id !== d.noteId) removePerfOverride(d.noteId);
      return;
    }
    commitPerformance(d.noteId, next);
  };

  const trackPerfGesture = (d: PerfDrag) => {
    const move = (ev: PointerEvent) => updatePerfDrag(d, ev);
    const up = (ev: PointerEvent) => {
      end();
      finishPerfDrag(d, ev, true);
    };
    const cancel = (ev: PointerEvent) => {
      end();
      finishPerfDrag(d, ev, false);
    };
    const end = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
  };

  const commitCurvePoints = (
    noteId: string,
    base: NotePerformance,
    curve: PerfCurve,
    pts: [number, number][],
  ) => {
    const next = normalizePerformance({ ...base, [curve]: pts });
    commitPerformance(noteId, performanceEmpty(next) ? null : next);
  };

  const onPerfPointerDown = (e: PointerEvent) => {
    if ((e.button !== 0 && e.button !== 2) || readOnly()) return;
    const note = perfNote();
    if (note === null) return;
    e.preventDefault();
    rootEl?.focus();
    const { x, y } = perfPos(e);
    const hit = hitPerfPoint(x, y);
    if (hit === null) return;
    const base = gesturesFor(note.id);
    if (e.button === 2) {
      const pts = perfCurvePoints(base, hit.curve).filter((_, i) => i !== hit.index);
      commitCurvePoints(note.id, base, hit.curve, pts);
      return;
    }
    perfDrag = {
      noteId: note.id,
      curve: hit.curve,
      index: hit.index,
      orig: normalizePerformance(base),
      moved: false,
    };
    trackPerfGesture(perfDrag);
  };

  const onPerfDblClick = (e: MouseEvent) => {
    if (readOnly()) return;
    const note = perfNote();
    if (note === null) return;
    e.preventDefault();
    const { x, y } = perfPos(e);
    if (hitPerfPoint(x, y) !== null) return;
    const base = gesturesFor(note.id);
    const curve: PerfCurve = y < PERF_EXPR_TOP ? "bend" : "expr";
    const ms = perfMsAtX(note, base, x);
    const value = curve === "bend" ? bendCentsAtY(y) : exprAtY(y);
    const pts = upsertCurvePoint(perfCurvePoints(base, curve), [ms, value]);
    if (
      perfCurvePoints(base, curve).length >= PERF_MAX_POINTS &&
      !perfCurvePoints(base, curve).some((p) => p[0] === ms)
    ) {
      return;
    }
    commitCurvePoints(note.id, base, curve, pts);
  };

  const perfPointMarks = createMemo(() => {
    const note = perfNote();
    if (note === null) return [];
    const g = gesturesFor(note.id);
    return (["bend", "expr"] as const).flatMap((curve) =>
      perfCurvePoints(g, curve).flatMap((point, index) => {
        const pos = perfPointPos(note, g, curve, index);
        return pos === null
          ? []
          : [
              {
                noteId: note.id,
                curve,
                index,
                ms: point[0],
                value: point[1],
                x: pos.x,
                y: pos.y,
              },
            ];
      }),
    );
  });

  const onKeyDown = (e: KeyboardEvent) => {
    const typing =
      e.target instanceof HTMLElement &&
      e.target.closest("input, select, textarea, [contenteditable='true']") !== null;
    if (typing) return;
    if (!e.ctrlKey && !e.metaKey && !e.altKey) {
      const key = e.key.toLowerCase();
      if (key === "v") {
        e.preventDefault();
        setTool("select");
        return;
      }
      if (key === "p") {
        e.preventDefault();
        setTool("pencil");
        return;
      }
      if (key === "e") {
        e.preventDefault();
        setTool("erase");
        return;
      }
    }
    if (
      (e.key === "Delete" || e.key === "Backspace") &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      if (selected().size === 0) return;
      e.preventDefault();
      removeSelected();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "d") {
      e.preventDefault();
      duplicateSelected();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      setSelected(new Set(notes().map((n) => n.id)));
    }
  };

  /** Whole-grid draw; jsdom has no 2d context — skipped under vitest,
   * where tests assert on the hidden note list instead of pixels. The
   * canvas always covers the scroll viewport: the area past the
   * pattern's end (`pw` → `w`) stays dark behind a visible end line
   * so it's clear where the pattern ends. */
  const draw = () => {
    if (canvasEl === undefined || import.meta.env.MODE === "test") return;
    const g = canvasEl.getContext("2d");
    if (g === null) return;
    const w = gridW();
    const pw = patternW();
    const len = patternLen();
    const sel = selected();

    g.fillStyle = C_PAST_END;
    g.fillRect(0, 0, w, gridH());
    g.fillStyle = C_WHITE_ROW;
    g.fillRect(0, 0, pw, gridH());
    for (let key = 0; key < KEY_COUNT; key++) {
      if (!BLACK_KEYS.has(key % 12)) continue;
      g.fillStyle = C_BLACK_ROW;
      g.fillRect(0, yForKey(key), pw, rowH());
    }
    // Scale highlight: in-key rows lighter, root rows a bit stronger.
    const pcs = new Set(scalePcs());
    const rootPc = scaleRootPc();
    if (pcs.size > 0) {
      for (let key = 0; key < KEY_COUNT; key++) {
        const pc = key % 12;
        if (!pcs.has(pc)) continue;
        g.fillStyle = pc === rootPc ? C_SCALE_ROOT : C_SCALE_ROW;
        g.fillRect(0, yForKey(key), pw, rowH());
      }
    }
    // C row separators (top edge of each C row) + grid lines.
    g.fillStyle = C_C_LINE;
    for (let key = 0; key < KEY_COUNT; key += 12) {
      g.fillRect(0, yForKey(key), w, 1);
    }
    for (let t = 0; t <= len; t += STEP_TICKS) {
      const x = t * pxPerTick();
      g.fillStyle =
        t % BAR_TICKS === 0
          ? C_BAR_LINE
          : t % 960 === 0
            ? C_BEAT_LINE
            : C_STEP_LINE;
      g.fillRect(x, 0, 1, gridH());
    }
    // Where the pattern ends.
    g.fillStyle = C_END_LINE;
    g.fillRect(pw - 1, 0, 2, gridH());
    // Ghost notes: other patterns on this track, dim and outlined,
    // behind the real notes and never hit-tested.
    if (showGhosts()) {
      for (const n of ghosts()) {
        const x = n.start * pxPerTick();
        const y = yForKey(n.key);
        const nw = Math.max(2, n.len * pxPerTick());
        g.fillStyle = C_GHOST_FILL;
        g.fillRect(x, y + 1, nw, rowH() - 2);
        g.strokeStyle = C_GHOST_EDGE;
        g.strokeRect(x + 0.5, y + 1.5, nw - 1, rowH() - 3);
      }
    }
    // Subtle hover cell under the pen cursor so snapping is visually clear.
    const drawTick = hoverDrawTick();
    const hovKey = hoverKey();
    if (drawTick !== null && hovKey !== null && !readOnly()) {
      const cellLen = Math.min(snapTicks() || STEP_TICKS, len - drawTick);
      if (cellLen > 0) {
        const cx = drawTick * pxPerTick();
        const cy = yForKey(hovKey);
        const cw = Math.max(2, cellLen * pxPerTick());
        g.fillStyle = C_HOVER_CELL;
        g.fillRect(cx, cy + 1, cw, rowH() - 2);
        g.strokeStyle = C_HOVER_CELL_EDGE;
        g.strokeRect(cx + 0.5, cy + 1.5, cw - 1, rowH() - 3);
      }
    }
    const hovNote = hoverNoteId();
    const hovResize = hoverResizeId();
    const performed = performedIds();
    for (const n of notes()) {
      const x = n.start * pxPerTick();
      const y = yForKey(n.key);
      const nw = Math.max(2, n.len * pxPerTick());
      g.fillStyle = sel.has(n.id) ? C_NOTE_SEL : C_NOTE;
      g.fillRect(x, y + 1, nw, rowH() - 2);
      const perfG = pattern()?.perf_on === true ? gesturesFor(n.id) : undefined;
      if (
        perfG !== undefined &&
        ((perfG.bend ?? []).length > 0 || perfG.vibrato != null)
      ) {
        const lenMs = noteSoundLenMs(n, perfG);
        if (lenMs > 0) {
          const times = new Set<number>();
          const segments = Math.max(12, Math.min(96, Math.ceil(lenMs / 25)));
          for (let i = 0; i <= segments; i++) times.add((lenMs * i) / segments);
          for (const [ms] of perfG.bend ?? []) {
            if (ms >= 0 && ms <= lenMs) times.add(ms);
          }
          const sorted = [...times].sort((a, b) => a - b);
          g.beginPath();
          sorted.forEach((ms, i) => {
            const px = xAtPerfMs(n, perfG, ms);
            const cents = pitchCents(perfG, ms, lenMs);
            const py = y + rowH() / 2 - (cents / 100) * rowH();
            if (i === 0) g.moveTo(px, py);
            else g.lineTo(px, py);
          });
          g.strokeStyle = C_PERFORMED;
          g.lineWidth = 1.2;
          g.stroke();
          g.lineWidth = 1;
        }
      }
      if (performed.has(n.id)) {
        g.fillStyle = C_PERFORMED;
        g.fillRect(x, y + rowH() - 3, nw, 2);
      }
      if (n.id === hovResize) {
        g.strokeStyle = C_RESIZE_EDGE;
        g.strokeRect(x + 0.5, y + 1.5, Math.max(1, nw - 1), rowH() - 3);
        const handleW = Math.min(3, nw);
        g.fillStyle = C_RESIZE_EDGE;
        g.fillRect(x + nw - handleW, y + 1, handleW, rowH() - 2);
      } else if (n.id === hovNote) {
        g.strokeStyle = C_NOTE_HOV_EDGE;
        g.strokeRect(x + 0.5, y + 1.5, Math.max(1, nw - 1), rowH() - 3);
      }
    }
    const m = marquee();
    if (m !== null) {
      g.fillStyle = C_MARQUEE;
      g.fillRect(m.x, m.y, m.w, m.h);
      g.strokeStyle = C_MARQUEE_EDGE;
      g.strokeRect(m.x + 0.5, m.y + 0.5, m.w - 1, m.h - 1);
    }
  };

  /** Velocity lane draw: one bar per note at its start tick, bottom
   * anchored, height = vel. Same test-mode skip as the grid. */
  const drawVel = () => {
    if (velCanvasEl === undefined || import.meta.env.MODE === "test") {
      return;
    }
    const g = velCanvasEl.getContext("2d");
    if (g === null) return;
    const w = gridW();
    const pw = patternW();
    const len = patternLen();
    const sel = selected();
    g.fillStyle = C_PAST_END;
    g.fillRect(0, 0, w, VEL_H);
    g.fillStyle = C_VEL_BG;
    g.fillRect(0, 0, pw, VEL_H);
    for (let t = 0; t <= len; t += STEP_TICKS) {
      const x = t * pxPerTick();
      g.fillStyle =
        t % BAR_TICKS === 0
          ? C_BAR_LINE
          : t % 960 === 0
            ? C_BEAT_LINE
            : C_STEP_LINE;
      g.fillRect(x, 0, 1, VEL_H);
    }
    g.fillStyle = C_END_LINE;
    g.fillRect(pw - 1, 0, 2, VEL_H);
    for (const n of notes()) {
      const x = n.start * pxPerTick();
      const bw = Math.max(VEL_BAR_MIN_W, n.len * pxPerTick());
      const h = n.vel * (VEL_H - VEL_PAD * 2);
      g.fillStyle = sel.has(n.id) ? C_NOTE_SEL : C_NOTE;
      g.fillRect(x, VEL_H - VEL_PAD - h, bw, Math.max(1, h));
    }
  };

  const drawPerf = () => {
    if (perfCanvasEl === undefined || import.meta.env.MODE === "test") {
      return;
    }
    const g = perfCanvasEl.getContext("2d");
    if (g === null) return;
    const w = gridW();
    const pw = patternW();
    const len = patternLen();
    g.fillStyle = C_PAST_END;
    g.fillRect(0, 0, w, PERF_H);
    g.fillStyle = C_VEL_BG;
    g.fillRect(0, 0, pw, PERF_H);
    for (let t = 0; t <= len; t += STEP_TICKS) {
      const x = t * pxPerTick();
      g.fillStyle =
        t % BAR_TICKS === 0
          ? C_BAR_LINE
          : t % 960 === 0
            ? C_BEAT_LINE
            : C_STEP_LINE;
      g.fillRect(x, 0, 1, PERF_H);
    }
    g.fillStyle = C_END_LINE;
    g.fillRect(pw - 1, 0, 2, PERF_H);

    g.fillStyle = C_C_LINE;
    g.fillRect(0, PERF_BEND_H + 2, w, 1);
    g.fillStyle = C_RULER_TEXT;
    g.font = CANVAS_FONT;
    g.textAlign = "left";
    g.textBaseline = "middle";

    const note = perfNote();
    if (note === null) {
      g.fillText(
        selected().size === 0
          ? "Select a note to edit its performance"
          : "Select one note to edit its performance",
        8,
        PERF_H / 2,
      );
      return;
    }

    const perf = gesturesFor(note.id);
    const lenMs = noteSoundLenMs(note, perf);
    const x0 = xAtPerfMs(note, perf, 0);
    const x1 = xAtPerfMs(note, perf, Math.max(0, lenMs));
    if (x1 > x0) {
      g.fillStyle = "rgba(192, 132, 252, 0.07)";
      g.fillRect(x0, 0, x1 - x0, PERF_H);
    }

    g.fillText(`bend ±${Math.round(bendRange())}¢`, 6, 12);
    g.fillText("expr", 6, PERF_EXPR_TOP + PERF_EXPR_H / 2);
    g.strokeStyle = C_PERF_DIM;
    g.beginPath();
    g.moveTo(0, bendY(0));
    g.lineTo(w, bendY(0));
    g.stroke();
    g.strokeStyle = "rgba(34, 211, 238, 0.18)";
    g.beginPath();
    g.moveTo(0, exprY(1));
    g.lineTo(w, exprY(1));
    g.moveTo(0, exprY(0));
    g.lineTo(w, exprY(0));
    g.stroke();

    const drawLaneCurve = (
      pts: [number, number][] | undefined,
      fallback: number,
      yOf: (value: number) => number,
      color: string,
    ) => {
      if (lenMs <= 0) return;
      const times = new Set<number>([0, lenMs]);
      for (const [ms] of pts ?? []) {
        if (ms > 0 && ms < lenMs) times.add(ms);
      }
      const sorted = [...times].sort((a, b) => a - b);
      g.beginPath();
      sorted.forEach((ms, i) => {
        const x = xAtPerfMs(note, perf, ms);
        const y = yOf(curveValue(pts, ms, fallback));
        if (i === 0) g.moveTo(x, y);
        else g.lineTo(x, y);
      });
      g.strokeStyle = color;
      g.lineWidth = 1.4;
      g.stroke();
      g.lineWidth = 1;
    };
    drawLaneCurve(perf.bend, 0, bendY, C_PERFORMED);
    drawLaneCurve(perf.expr, 1, exprY, C_ACCENT);

    for (const mark of perfPointMarks()) {
      g.beginPath();
      g.arc(mark.x, mark.y, 4, 0, Math.PI * 2);
      g.fillStyle = mark.curve === "bend" ? C_PERFORMED : C_ACCENT;
      g.fill();
      g.strokeStyle = C_KEY_BG;
      g.stroke();
    }
  };

  /** Keyboard column: white/black key shading, a label on every C and
   * on the hovered key. Same test-mode skip as the grid. */
  const drawKeys = () => {
    if (keysCanvasEl === undefined || import.meta.env.MODE === "test") {
      return;
    }
    const g = keysCanvasEl.getContext("2d");
    if (g === null) return;
    const hov = hoverKey();
    const held = props.heldKeys?.() ?? new Set<number>();
    g.fillStyle = C_KEY_BG;
    g.fillRect(0, 0, KEY_COL_W, gridH());
    for (let key = 0; key < KEY_COUNT; key++) {
      const y = yForKey(key);
      const black = BLACK_KEYS.has(key % 12);
      const w = black ? KEY_COL_W - 16 : KEY_COL_W - 1;
      g.fillStyle = held.has(key)
        ? C_NOTE_SEL
        : key === hov
          ? C_NOTE
          : black
            ? C_KEY_BLACK
            : C_KEY_WHITE;
      g.fillRect(0, y, w, rowH() - 1);
      if (key % 12 === 0 || key === hov || held.has(key)) {
        g.fillStyle =
          key === hov || held.has(key) ? C_KEY_LABEL_HOV : C_KEY_LABEL;
        g.font = CANVAS_FONT;
        g.textAlign = "right";
        g.textBaseline = "middle";
        g.fillText(noteName(key), KEY_COL_W - 4, y + rowH() / 2 + 0.5);
      }
    }
  };

  /** Bar ruler: bar numbers at bar lines, faint beat ticks between.
   * Same test-mode skip as the grid. */
  const drawRuler = () => {
    if (rulerCanvasEl === undefined || import.meta.env.MODE === "test") {
      return;
    }
    const g = rulerCanvasEl.getContext("2d");
    if (g === null) return;
    const w = gridW();
    const pw = patternW();
    g.fillStyle = C_RULER_BG;
    g.fillRect(0, 0, w, RULER_H);
    g.fillStyle = C_PAST_END;
    g.fillRect(pw, 0, Math.max(0, w - pw), RULER_H);
    for (const bar of rulerBars()) {
      const x = bar.tick * pxPerTick();
      g.fillStyle = C_BAR_LINE;
      g.fillRect(x, 0, 1, RULER_H);
      g.fillStyle = C_RULER_TEXT;
      g.font = CANVAS_FONT;
      g.textAlign = "left";
      g.textBaseline = "middle";
      g.fillText(String(bar.n), x + 4, RULER_H / 2 + 0.5);
      for (let beat = 1; beat < 4; beat++) {
        const bx = x + beat * 960 * pxPerTick();
        if (bx >= w) break;
        g.fillStyle = C_C_LINE;
        g.fillRect(bx, RULER_H - 5, 1, 5);
      }
    }
    g.fillStyle = C_END_LINE;
    g.fillRect(pw - 1, 0, 2, RULER_H);
  };

  createEffect(() => {
    notes();
    marquee();
    selected();
    ghosts();
    showGhosts();
    scalePcs();
    scaleRootPc();
    hoverKey();
    props.heldKeys?.();
    hoverNoteId();
    hoverResizeId();
    hoverDrawTick();
    gridW();
    rowH();
    pxPerStep();
    tempo();
    perfPointMarks();
    bendRange();
    lane();
    draw();
    drawVel();
    drawPerf();
    drawKeys();
    drawRuler();
  });

  // Zoom keeps the tick/key under the pointer (or the view's top-left) still.
  const zoomX = (factor: number, clientX?: number) => {
    const el = scrollEl;
    const next = Math.round(
      Math.min(PX_PER_STEP_MAX, Math.max(PX_PER_STEP_MIN, pxPerStep() * factor)),
    );
    if (el === undefined) return void setPxPerStep(next);
    const off = clientX === undefined ? 0 : clientX - el.getBoundingClientRect().left;
    const tick = (el.scrollLeft + off) / pxPerTick();
    setPxPerStep(next);
    el.scrollLeft = Math.max(0, tick * pxPerTick() - off);
  };
  const zoomY = (factor: number, clientY?: number) => {
    const el = scrollEl;
    const next = Math.round(
      Math.min(ROW_H_MAX, Math.max(ROW_H_MIN, rowH() * factor)),
    );
    if (next === rowH()) return;
    if (el === undefined) return void setRowH(next);
    const off =
      clientY === undefined ? el.clientHeight / 2 : clientY - el.getBoundingClientRect().top;
    const rows = (el.scrollTop + off) / rowH();
    setRowH(next);
    el.scrollTop = Math.max(0, rows * next - off);
  };
  const onZoomWheel = (e: WheelEvent) => {
    if (!e.ctrlKey && !e.altKey) return;
    e.preventDefault(); // Ctrl+wheel would zoom the whole webview
    const up = (e.deltaY || e.deltaX) < 0;
    if (e.ctrlKey) zoomX(up ? 1.25 : 1 / 1.25, e.clientX);
    else zoomY(up ? 1.15 : 1 / 1.15, e.clientY);
  };

  // Follow the playhead: once it leaves the visible grid (or wraps to
  // the loop start), page the grid so the next notes are in view.
  createEffect(() => {
    const pos = playPos();
    const el = scrollEl;
    if (pos === null || el === undefined || drag !== null) return;
    const x = pos * pxPerTick();
    if (x < el.scrollLeft || x > el.scrollLeft + el.clientWidth - pxPerStep()) {
      el.scrollLeft = Math.max(0, x - pxPerStep());
    }
  });

  // Start the key axis scrolled to around C4 (middle of the C3–C5 band),
  // and keep the canvas covering the scroll viewport as it resizes.
  // Because `scrollEl` mounts only once `view() === "grid"`, run this
  // in an effect keyed on `view()` rather than only `onMount`.
  let scrolledToC4 = false;
  createEffect(() => {
    if (view() !== "grid") return;
    const el = scrollEl;
    if (el === undefined) return;
    const centerC4 = () => {
      if (scrolledToC4) return;
      const h = el.clientHeight;
      if (h <= 0) return;
      const top = Math.max(0, yForKey(60) - h / 2);
      el.scrollTop = top;
      setScrollY(top);
      if (keysWrapEl !== undefined) keysWrapEl.scrollTop = top;
      scrolledToC4 = true;
    };
    setViewW(el.clientWidth);
    centerC4();
    const raf =
      typeof requestAnimationFrame !== "undefined"
        ? requestAnimationFrame(centerC4)
        : undefined;
    let ro: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(() => {
        setViewW(el.clientWidth);
        centerC4();
      });
      ro.observe(el);
    }
    onCleanup(() => {
      if (raf !== undefined && typeof cancelAnimationFrame !== "undefined") {
        cancelAnimationFrame(raf);
      }
      ro?.disconnect();
    });
  });

  const view = createMemo<"loading" | "empty" | "grid">(() => {
    if (props.context() === undefined) return "loading";
    if (patternId() === undefined) return "empty";
    return pattern() === null ? "loading" : "grid";
  });

  return (
    <div
      ref={rootEl}
      class="piano-roll"
      data-testid="piano-roll"
      data-scale-pcs={
        scalePcs().length === 0 ? undefined : scalePcs().join(",")
      }
      data-scale-root={
        scaleRootPc() === null ? undefined : String(scaleRootPc())
      }
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <Show
        when={view() === "grid"}
        fallback={
          view() === "empty" ? (
            <div class="piano-empty" data-testid="piano-empty">
              <Show
                when={emptyTrack()}
                fallback={
                  <p>
                    No instrument track yet — click an instrument in the Browser
                    to add one.
                  </p>
                }
              >
                <p>{emptyTrack()!.name} has no pattern yet.</p>
                <button
                  type="button"
                  data-testid="piano-new-pattern"
                  title="Create a one-bar pattern on this track and place it at bar 1 of the Playlist (one undo step)."
                  onClick={() =>
                    newPatternOnTrack(props.transport, emptyTrack()!.id).then(
                      () => setError(null),
                      (e: unknown) =>
                        setError(uiError("create the pattern", e)),
                    )
                  }
                >
                  New pattern
                </button>
              </Show>
            </div>
          ) : (
            <p class="piano-empty">Loading…</p>
          )
        }
      >
        <div class="piano-toolbar">
          <span class="piano-title" data-testid="piano-pattern-name">
            {pattern()?.name}
          </span>
          <label class="piano-field">
            Steps
            <input
              data-testid="piano-pattern-length-input"
              type="number"
              min={1}
              max={1024}
              step={1}
              value={patternSteps()}
              title="Pattern length in 16th-note steps (1–1024; 16 is one bar)."
              onChange={(e) => {
                const pid = patternId();
                if (pid === undefined) return;
                const input = e.currentTarget;
                const revert = () => {
                  input.value = String(patternSteps());
                };
                const raw = Number(input.value);
                if (!Number.isFinite(raw)) {
                  revert();
                  return;
                }
                run(
                  {
                    cmd: "set_pattern_length",
                    args: {
                      pattern: pid,
                      length_ticks: Math.round(raw) * STEP_TICKS,
                      // Growing the pattern grows its playlist clips
                      // in the same commit, so the new steps sound.
                      resize_clips: true,
                    },
                  },
                  undefined,
                  revert,
                );
              }}
            />
            <span class="piano-value" data-testid="piano-pattern-bars">
              {patternBarsLabel()}
            </span>
          </label>
          <span class="piano-tools" role="group" aria-label="Piano tools">
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-tool-select"
              aria-label="Select notes"
              aria-pressed={tool() === "select"}
              title="Select tool (V): click notes to select them, drag empty space to marquee-select, drag notes to move them. Clicking empty space never draws."
              onClick={() => setTool("select")}
            >
              <MousePointer2 />
            </button>
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-tool-pencil"
              aria-label="Draw notes"
              aria-pressed={tool() === "pencil"}
              title="Pencil tool (P): click empty space to draw a note; drag empty space to marquee-select. Drag notes to move them and drag their right edge to resize."
              onClick={() => setTool("pencil")}
            >
              <Pencil />
            </button>
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-tool-erase"
              aria-label="Erase notes"
              aria-pressed={tool() === "erase"}
              title="Eraser tool (E): click a note to remove it, or drag across notes to erase them in one undo step. Right-click erases in every tool."
              onClick={() => setTool("erase")}
            >
              <Eraser />
            </button>
          </span>
          <Show when={(pattern()?.performed.length ?? 0) > 0}>
            <button
              type="button"
              class="piano-perf"
              data-testid="piano-performance"
              aria-pressed={pattern()?.perf_on === true}
              title="An agent performed these notes (bends, vibrato, swells, timing; the notes themselves are unchanged). Click to hear them flat, click again to hear the performance."
              onClick={togglePerformance}
            >
              <Sparkles />
              {pattern()?.perf_on ? "Performed" : "Flat"}
            </button>
          </Show>
          <label class="piano-field">
            Snap
            <select
              data-testid="piano-snap"
              value={String(snapIdx())}
              title="Grid snap for drawing, moving and resizing notes; hold Alt while dragging to bypass it."
              onChange={(e) => setSnapIdx(Number(e.currentTarget.value))}
            >
              <For each={SNAPS}>
                {(s, i) => <option value={String(i())}>{s.label}</option>}
              </For>
            </select>
          </label>
          <label
            class="piano-field"
            title="Show the notes of this track's other patterns dimmed behind the open pattern's notes."
          >
            <input
              type="checkbox"
              data-testid="piano-ghosts-toggle"
              checked={showGhosts()}
              onChange={(e) => setShowGhosts(e.currentTarget.checked)}
            />
            Ghosts
          </label>
          <span class="pl-zoom" role="group" aria-label="Zoom">
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-zoom-out"
              aria-label="Zoom out"
              disabled={pxPerStep() <= PX_PER_STEP_MIN}
              title="Zoom out: see more bars (Ctrl+mouse wheel)."
              onClick={() => zoomX(1 / 1.5)}
            >
              <ZoomOut />
            </button>
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-zoom-in"
              aria-label="Zoom in"
              disabled={pxPerStep() >= Math.min(PX_PER_STEP_MAX, stepCap())}
              title="Zoom in: wider steps for finer edits (Ctrl+mouse wheel)."
              onClick={() => zoomX(1.5)}
            >
              <ZoomIn />
            </button>
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-rows-shorter"
              aria-label="Shorter rows"
              disabled={rowH() <= ROW_H_MIN}
              title="Shorter key rows: see more octaves (Alt+mouse wheel)."
              onClick={() => zoomY(1 / 1.25)}
            >
              <FoldVertical />
            </button>
            <button
              type="button"
              class="icon-btn"
              data-testid="piano-rows-taller"
              aria-label="Taller rows"
              disabled={rowH() >= ROW_H_MAX}
              title="Taller key rows: bigger notes (Alt+mouse wheel)."
              onClick={() => zoomY(1.25)}
            >
              <UnfoldVertical />
            </button>
          </span>
          <button
            type="button"
            data-testid="piano-delete"
            disabled={selected().size === 0}
            title="Delete the selected notes (Delete key)."
            onClick={removeSelected}
          >
            Delete
          </button>
          <button
            type="button"
            data-testid="piano-duplicate"
            disabled={selected().size === 0}
            title="Duplicate the selected notes right after themselves (Ctrl+D)."
            onClick={duplicateSelected}
          >
            Duplicate
          </button>
          <span class="piano-value" data-testid="piano-count">
            {notes().length} note{notes().length === 1 ? "" : "s"}
          </span>
          <span
            class="piano-value piano-hover-key"
            data-testid="piano-hover-key"
            title="The note under the pointer."
          >
            {hoverKey() === null ? "" : noteName(hoverKey()!)}
          </span>
        </div>
        <DiceBar
          transport={props.transport}
          context={props.context}
          slotId={() => slotOfPattern(props.context(), patternId())}
          testid="piano"
          follow={{ view: "piano", patternId }}
          onError={setError}
        />
        <div class="piano-frame">
          <div class="piano-corner" aria-hidden="true" />
          <div
            ref={rulerWrapEl}
            class="piano-ruler-wrap"
            data-testid="piano-ruler"
            title="Bar ruler — click or drag to move the playhead, in the first place this pattern sits in the Playlist."
            onPointerDown={(e) => {
              if (e.button !== 0) return;
              (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
              lastScrubTick = null;
              rulerSeek(e.clientX);
            }}
            onPointerMove={(e) => {
              if ((e.buttons & 1) !== 0) rulerSeek(e.clientX);
            }}
          >
            <canvas
              ref={rulerCanvasEl}
              data-testid="piano-ruler-canvas"
              width={gridW()}
              height={RULER_H}
            />
          </div>
          <div
            ref={(el) => {
              keysWrapEl = el;
              // The key column hides its overflow and only follows the grid,
              // so a wheel here scrolls the grid (Ctrl/Alt still zoom).
              el.addEventListener(
                "wheel",
                (e) => {
                  onZoomWheel(e);
                  if (e.defaultPrevented || scrollEl === undefined) return;
                  e.preventDefault();
                  scrollEl.scrollTop += e.deltaY * (e.deltaMode === 1 ? rowH() : 1);
                },
                { passive: false },
              );
            }}
            class="piano-keys"
            data-testid="piano-keys"
            role="group"
            aria-label="Piano keys: click to hear a note"
            title="Piano keys: click to hear a note"
          >
            <canvas
              ref={keysCanvasEl}
              data-testid="piano-keys-canvas"
              width={KEY_COL_W}
              height={gridH()}
              onPointerDown={onKeysPointerDown}
              onPointerMove={onKeysPointerMove}
              onPointerLeave={() => setHoverKey(null)}
            />
          </div>
          <div
            ref={(el) => {
              scrollEl = el;
              el.addEventListener("wheel", onZoomWheel, { passive: false });
              el.addEventListener("pointerdown", (e) => startMiddlePan(el, e), {
                capture: true,
              });
              // Stops the browser's middle-click autoscroll/paste.
              el.addEventListener("mousedown", (e) => {
                if (e.button === 1) e.preventDefault();
              });
            }}
            class="piano-scroll"
            data-testid="piano-scroll"
            title="Use the toolbar tools: Select moves and marquee-selects without drawing, Pencil draws on empty-space clicks, Eraser removes notes. In Select and Pencil, drag a note to move it and its right edge to resize; right-click erases in every tool. Hold the middle mouse button and drag to pan. Delete removes, Ctrl+D duplicates."
            style={{ position: "relative" }}
            onScroll={() => {
              // The ruler and velocity lane track the grid's horizontal
              // scroll, the keyboard column its vertical scroll.
              if (scrollEl === undefined) return;
              setScrollX(scrollEl.scrollLeft);
              setScrollY(scrollEl.scrollTop);
              if (velWrapEl !== undefined) {
                velWrapEl.scrollLeft = scrollEl.scrollLeft;
              }
              if (perfWrapEl !== undefined) {
                perfWrapEl.scrollLeft = scrollEl.scrollLeft;
              }
              if (rulerWrapEl !== undefined) {
                rulerWrapEl.scrollLeft = scrollEl.scrollLeft;
              }
              if (keysWrapEl !== undefined) {
                keysWrapEl.scrollTop = scrollEl.scrollTop;
              }
            }}
          >
            <canvas
              ref={canvasEl}
              class={`cursor-${cursorMode()}`}
              data-testid="piano-canvas"
              data-tool={tool()}
              data-cursor={cursorMode()}
              width={gridW()}
              height={gridH()}
              data-row-h={rowH()}
              data-px-per-step={pxPerStep()}
              data-step-ticks={STEP_TICKS}
              data-key-col-w={KEY_COL_W}
              data-ruler-h={RULER_H}
              data-scroll-x={scrollX()}
              data-scroll-y={scrollY()}
              onPointerDown={onPointerDown}
              onPointerMove={onPointerMove}
              onPointerUp={onPointerUp}
              onPointerCancel={onPointerCancel}
              onContextMenu={onContextMenu}
              onPointerLeave={() => {
                setHoverKey(null);
                setHoverNoteId(null);
                setHoverResizeId(null);
                setHoverDrawTick(null);
                if (drag === null) {
                  setCursorMode(
                    tool() === "pencil"
                      ? "draw"
                      : tool() === "erase"
                        ? "erase"
                        : "select",
                  );
                }
              }}
            />
            <Show when={playPos() !== null}>
              <div
                class="pl-playhead"
                data-testid="piano-playhead"
                aria-hidden="true"
                style={{
                  left: `${(playPos() ?? 0) * pxPerTick()}px`,
                  height: `${gridH()}px`,
                  bottom: "auto",
                }}
              />
            </Show>
            {/* Peer selections: one ring per peer over each note they
             * hold, the first per peer carrying its initials tag. */}
            <Show when={peerMarks().length > 0}>
              <div
                data-testid="piano-peer-overlay"
                aria-hidden="true"
                style={{
                  position: "absolute",
                  top: "0px",
                  left: "0px",
                  width: `${gridW()}px`,
                  height: `${gridH()}px`,
                  "pointer-events": "none",
                }}
              >
                <For each={peerMarks()}>
                  {(m) => (
                    <div
                      data-testid={`piano-peer-note-${m.noteId}`}
                      data-peers={m.peers.map((p) => p.peer).join(" ")}
                      style={{
                        position: "absolute",
                        left: `${m.x}px`,
                        top: `${m.y + 1}px`,
                        width: `${m.w}px`,
                        height: `${rowH() - 2}px`,
                        "box-shadow": m.rings,
                      }}
                    >
                      <For each={m.tags}>
                        {(p, i) => (
                          <span
                            class="peer-tag"
                            data-testid={`piano-peer-tag-${m.noteId}`}
                            data-peer={p.peer}
                            title={`${peerName(p)}${p.presence?.view ? ` is in ${p.presence.view}` : ""} — this is their selection.`}
                            style={{
                              position: "absolute",
                              top: `${-15 - i() * 15}px`,
                              left: "0",
                              padding: "0 3px",
                              background: peerColor(p.peer),
                              color: "var(--text-primary)",
                              "font-size": "var(--text-xs)",
                              "line-height": "14px",
                              "border-radius": "var(--radius-1)",
                              "text-transform": "uppercase",
                              "white-space": "nowrap",
                            }}
                          >
                            {initials(peerName(p))}
                          </span>
                        )}
                      </For>
                    </div>
                  )}
                </For>
              </div>
            </Show>
            {/* Remote-edit flashes: one peer-colored ring per edited
             * note, the first per peer carrying the name tag. */}
            <Show when={flashMarks().length > 0}>
              <div
                data-testid="piano-flash-overlay"
                aria-hidden="true"
                style={{
                  position: "absolute",
                  top: "0px",
                  left: "0px",
                  width: `${gridW()}px`,
                  height: `${gridH()}px`,
                  "pointer-events": "none",
                }}
              >
                <For each={flashMarks()}>
                  {(m) => (
                    <FlashRing
                      flash={m.flash}
                      testid={`piano-flash-note-${m.noteId}`}
                      tag={m.tag}
                      tagTestid={`piano-flash-tag-${m.noteId}`}
                      style={{
                        inset: undefined,
                        left: `${m.x}px`,
                        top: `${m.y + 1}px`,
                        width: `${m.w}px`,
                        height: `${rowH() - 2}px`,
                      }}
                    />
                  )}
                </For>
              </div>
            </Show>
          </div>
          <button
            type="button"
            class="piano-lane-switch"
            data-testid="piano-lane-switch"
            aria-pressed={lane() === "perf"}
            title={
              lane() === "perf"
                ? "Performance lane: the selected note's pitch bend, expression and vibrato. Click to show Velocity."
                : "Velocity: how hard each note plays. Click to show the Performance lane (bends, vibrato, swells)."
            }
            onClick={() => setLane(lane() === "perf" ? "vel" : "perf")}
          >
            {lane() === "perf" ? "Performance" : "Velocity"}
          </button>
          <Show
            when={lane() === "perf"}
            fallback={
              <div
                ref={(el) => {
                  velWrapEl = el;
                  if (scrollEl !== undefined) el.scrollLeft = scrollEl.scrollLeft;
                }}
                class="piano-vel"
                title="Velocity lane — drag a bar up or down to set its note's velocity; dragging a selected bar moves every selected note by the same amount."
              >
                <canvas
                  ref={velCanvasEl}
                  data-testid="piano-vel-canvas"
                  width={gridW()}
                  height={VEL_H}
                  onPointerDown={onVelPointerDown}
                  onPointerMove={onVelPointerMove}
                  onPointerUp={onVelPointerUp}
                  onPointerCancel={onVelPointerCancel}
                />
              </div>
            }
          >
            <div class="piano-perf-slot">
              <span
                class="piano-perf-fields"
                data-testid="piano-vibrato-fields"
                title="Vibrato for the selected note. Depth 0 turns it off; rate and delay become editable once depth is above 0."
              >
                <span class="piano-value">Vibrato</span>
                <label class="piano-field">
                  rate
                  <input
                    type="number"
                    data-testid="piano-vibrato-rate"
                    min="0.5"
                    max="12"
                    step="0.1"
                    value={perfGestures().vibrato?.rate_hz ?? 5.5}
                    disabled={readOnly() || perfGestures().vibrato == null}
                    title="Vibrato rate in Hz (0.5–12) for the selected note."
                    onChange={(e) => updateVibrato("rate_hz", e.currentTarget.value)}
                  />
                </label>
                <label class="piano-field">
                  depth
                  <input
                    type="number"
                    data-testid="piano-vibrato-depth"
                    min="0"
                    max="200"
                    step="1"
                    value={perfGestures().vibrato?.depth_cents ?? 0}
                    disabled={readOnly() || perfNote() === null}
                    title="Vibrato depth in cents (0–200) for the selected note; 0 turns vibrato off."
                    onChange={(e) => updateVibrato("depth_cents", e.currentTarget.value)}
                  />
                </label>
                <label class="piano-field">
                  delay
                  <input
                    type="number"
                    data-testid="piano-vibrato-delay"
                    min="0"
                    max="12000"
                    step="10"
                    value={perfGestures().vibrato?.delay_ms ?? 0}
                    disabled={readOnly() || perfGestures().vibrato == null}
                    title="Vibrato delay in milliseconds after the note starts (0–12000)."
                    onChange={(e) => updateVibrato("delay_ms", e.currentTarget.value)}
                  />
                </label>
                <button
                  type="button"
                  data-testid="piano-performance-clear"
                  disabled={readOnly() || !perfEntryExists()}
                  title="Clear every performance gesture on the selected note (one undo step)."
                  onClick={clearSelectedPerformance}
                >
                  Clear
                </button>
                <span class="piano-value">Phrase</span>
                <For
                  each={[
                    ["scoop", "Scoop in", "Bend up into the first note of each phrase", { type: "scoop" }],
                    ["fall", "Fall off", "Drop the pitch off the last note of each phrase", { type: "fall" }],
                    ["layback", "Lay back", "Play every note 20 ms behind the beat", { type: "shift", ms: 20 }],
                    ["push", "Push", "Play every note 15 ms ahead of the beat", { type: "shift", ms: -15 }],
                    ["slur", "Slur", "Join the notes of each phrase: one breath, no new attack", { type: "slur" }],
                  ] as const}
                >
                  {([key, label, what, gesture]) => (
                    <button
                      type="button"
                      data-testid={`piano-phrase-${key}`}
                      disabled={readOnly() || notes().length === 0}
                      title={`${what} — on the selected notes, or the whole pattern when none are selected (one undo step).`}
                      onClick={() => performPhrase([gesture])}
                    >
                      {label}
                    </button>
                  )}
                </For>
                <select
                  data-testid="piano-phrase-style"
                  value=""
                  disabled={readOnly() || notes().length === 0}
                  title="Play like… — a player's habits (scoops, vibrato, slurs, falls) on the selected notes, or the whole pattern (one undo step)."
                  onChange={(e) => {
                    const style = e.currentTarget.value;
                    e.currentTarget.value = "";
                    if (style !== "") performPhrase([], style);
                  }}
                >
                  <option value="">Play like…</option>
                  <option value="singer">Singer</option>
                  <option value="balkan_clarinet">Balkan clarinet</option>
                  <option value="jazz_horn">Jazz horn</option>
                  <option value="strings">Strings</option>
                  <option value="guitar">Guitar</option>
                </select>
              </span>
              <div
                ref={(el) => {
                  perfWrapEl = el;
                  if (scrollEl !== undefined) el.scrollLeft = scrollEl.scrollLeft;
                }}
                class="piano-perf-lane"
                title="Performance lane — select one note, drag a bend or expression point, double-click empty lane space to add one, right-click a point to remove it. Times are milliseconds from the performed onset."
              >
                <canvas
                  ref={perfCanvasEl}
                  data-testid="piano-performance-canvas"
                  width={gridW()}
                  height={PERF_H}
                  data-bend-h={PERF_BEND_H}
                  data-expr-top={PERF_EXPR_TOP}
                  data-expr-h={PERF_EXPR_H}
                  data-bend-range={bendRange()}
                  data-note-id={perfNote()?.id ?? ""}
                  onPointerDown={onPerfPointerDown}
                  onDblClick={onPerfDblClick}
                  onContextMenu={(e) => e.preventDefault()}
                />
              </div>
            </div>
          </Show>
        </div>
        <ul data-testid="piano-key-labels" hidden>
          <For each={C_LABELS}>{(l) => <li data-key={l.key}>{l.name}</li>}</For>
        </ul>
        <ul data-testid="piano-ruler-bars" hidden>
          <For each={rulerBars()}>
            {(b) => (
              <li data-bar={b.n} data-tick={b.tick}>
                {b.n}
              </li>
            )}
          </For>
        </ul>
        <ul data-testid="piano-notes" hidden>
          <For each={notes()}>
            {(n) => (
              <li
                data-id={n.id}
                data-key={n.key}
                data-start={n.start}
                data-len={n.len}
                data-vel={n.vel}
                data-performed={performedIds().has(n.id) ? "" : undefined}
              />
            )}
          </For>
        </ul>
        <ul data-testid="piano-perf-points" hidden>
          <For each={perfPointMarks()}>
            {(p) => (
              <li
                data-note-id={p.noteId}
                data-curve={p.curve}
                data-index={p.index}
                data-ms={p.ms}
                data-value={p.value}
                data-x={p.x}
                data-y={p.y}
              />
            )}
          </For>
        </ul>
        <Show when={showGhosts()}>
          <ul data-testid="piano-ghosts" hidden>
            <For each={ghosts()}>
              {(n) => (
                <li data-key={n.key} data-start={n.start} data-len={n.len} />
              )}
            </For>
          </ul>
        </Show>
      </Show>
      <Show when={error() !== null}>
        <p
          class="field-error"
          data-testid="piano-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
      <FlashStatus lines={flashLines()} />
    </div>
  );
}
