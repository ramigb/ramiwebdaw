/**
 * Playlist view — the arrangement home (F5). A bar ruler on top, one
 * lane per track in track order, and pattern clips as boxes placed at
 * `start`/`len` ticks. A clip outliving one pattern pass shows a
 * loop-repeat mark at every pattern restart (the clip's `offset`
 * shifts them); clips sharing a slot show a link mark and the slot's
 * active pattern name; muted clips render dimmed.
 *
 * Everything reads the get_context mirror; nothing is mutated locally.
 * Clip gestures preview through local signals and commit ONE command
 * on release: a body drag → `move_clips`, an edge drag → `trim_clip`,
 * Alt+click → `split_clip`, Ctrl+D → `duplicate_clips`, Del →
 * `delete_clips`, M → `set_clip_muted`; selection itself is view-local
 * (click, Shift+click, a drag on empty lane space, Ctrl+A).
 * A clip whose slot holds any alternatives shows a stack badge — the
 * count for more than one, a dice icon for a single one — and clicking
 * it docks the StackPopover under the clip, `[`/`]`
 * flip the selected clip's slot via `set_active_alternative`,
 * Ctrl+Shift+D copies the active alternative via `add_alternative`,
 * and Shift+D rolls a seeded variation via `dice` at the popover's
 * strength slider setting.
 * Dragging on the ruler previews the loop region and commits ONE
 * `set_loop` on release; the energy lane under the ruler draws the
 * project's 0–1 curve and commits ONE `set_energy_points` on release
 * (docs/product.md §6.14). Double-clicking an empty lane spot places a
 * pattern clip through `add_pattern_clip` (creating a pattern first
 * when the track has none); double-clicking a track header or clip opens
 * its pattern through `show` in Steps or Piano, whichever can usefully
 * show its notes. Audio clips draw the slice of the file's waveform
 * they play — peaks come from the `audio_peaks` query, fetched once
 * per audio id into a module-level view cache. Snap (bar/beat/step/off)
 * is a view-local setting applied to every gesture. Selecting exactly
 * one audio clip docks its gain (dB) and fade-in/out (ms) + curve
 * fields into the toolbar; each field commits ONE `set_clip_gain` /
 * `set_clip_fades` on change. A selected audio clip holding two or
 * more takes also docks a take picker committing ONE
 * `set_active_take`, and the clip box labels its take stack "take
 * k/n" — re-records over the same range pile up there. A selection
 * holding at least one audio
 * clip also docks the Normalize and Strip silence controls into the
 * toolbar: Normalize commits ONE `normalize_clips`, Strip silence ONE
 * `strip_silence` with its threshold/min-silence/pad/fade fields —
 * both act on the selected AUDIO clips only, and a strip's returned
 * new clip ids become the selection. Exactly one selected audio clip
 * (or a right-click on one, which selects it and docks a small clip
 * menu at the clip) offers "Split stems": ONE `split_stems` on the
 * clip's audio, then the toolbar docks a progress row polling
 * `job_status` ~500 ms until the job leaves `running` — Cancel sends
 * ONE `cancel_job`, a finished job's stem tracks arrive through the
 * mirror like any host change, and a model-missing error offers ONE
 * `download_model {"name":"htdemucs"}` whose `ml_status` progress the
 * row reports (docs/product.md §6.16).
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import { Portal } from "solid-js/web";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import { TICKS_PER_BAR, TICKS_PER_BEAT, TICKS_PER_STEP } from "./position";
import { BatchImportError, dropAudioFiles } from "./audioDrop";
import { pickPaths } from "./pickPath";
import {
  ChevronDown,
  ChevronUp,
  Activity,
  ClipboardCopy,
  ClipboardPaste,
  Copy,
  Dices,
  FoldVertical,
  Plus,
  Scissors,
  Trash2,
  UnfoldVertical,
  Unlink,
  VolumeX,
  ZoomIn,
  ZoomOut,
} from "lucide-solid";
import { openPatternTarget, patternEditorChoice } from "./openPattern";
import { focusTrack } from "./trackActions";
import {
  initials,
  peerColor,
  peerName,
  peers,
  publishSelection,
  type PeerRow,
} from "./peers";
import {
  flashStatus,
  flashTagAt,
  FlashRing,
  FlashStatus,
  hostFlash,
  type FlashHost,
} from "./editFlash";
import { actionForCmd, uiError, type UiError } from "./uiError";
import { flipIndex } from "./keyboard";
import StackPopover from "./StackPopover";
import { diceStrength } from "./DiceBar";
import ContextMenu, { type MenuState } from "./ContextMenu";
import AutomationLane from "./AutomationLane";

/** Timeline zoom: one bar renders pxPerBar() wide (96 by default). A UI
 * view setting, not project state. Lane height is the vertical zoom. */
const PX_PER_BAR_DEFAULT = 96;
const PX_PER_BAR_MIN = 24;
const PX_PER_BAR_MAX = 768;
const LANE_H_DEFAULT = 58;
const LANE_H_MIN = 30;
const LANE_H_MAX = 180;
const [pxPerBar, setPxPerBar] = createSignal(PX_PER_BAR_DEFAULT);
const [laneH, setLaneH] = createSignal(LANE_H_DEFAULT);
const ticksPerPx = () => TICKS_PER_BAR / pxPerBar();
/** Lane header width — the ruler and clip areas start past it. */
const LANE_HEAD_PX = 192;
/** Bars always visible ahead of the content. */
const TRAILING_BARS = 4;
const MIN_BARS = 8;
const TRACK_COLOR_COUNT = 12;
/** Pointer travel before a press counts as a drag, not a click. */
const DRAG_PX = 4;
/** `TrackRole::ALL` in the core — the role select's options, in order. */
const TRACK_ROLES = ["drums", "bass", "chords", "lead", "fx", "vocal", "other"];
/** Palette indexes 0–11 for the inline color row. */
const PALETTE = Array.from({ length: TRACK_COLOR_COUNT }, (_, i) => i);
/** `FADE_CURVES` in crates/core/src/model.rs — the fade curve select's
 * options, in order. */
const FADE_CURVES = ["linear", "equal_power", "exponential"];
/** `CLIP_GAIN_MIN_DB`/`CLIP_GAIN_MAX_DB` in model.rs — the gain
 * field's bounds. */
const CLIP_GAIN_MIN_DB = -60;
const CLIP_GAIN_MAX_DB = 24;
/** `NORMALIZE_TARGET_DB`/`NORMALIZE_TARGET_MIN_DB` in core.rs — the
 * normalize target field's default and bounds (−60..=0 dBFS). */
const NORMALIZE_TARGET_DB = -1;
const NORMALIZE_TARGET_MIN_DB = -60;
/** `STRIP_*` in core.rs + `DB_FLOOR` in analysis — the strip-silence
 * fields' defaults and bounds. */
const STRIP_THRESHOLD_DB = -50;
const STRIP_THRESHOLD_MIN_DB = -120;
const STRIP_MIN_SILENCE_MS = 200;
const STRIP_MIN_SILENCE_MAX_MS = 600000;
const STRIP_PAD_MS = 10;
const STRIP_PAD_MAX_MS = 10000;
const STRIP_FADE_MS = 5;
const STRIP_FADE_MAX_MS = 5000;
/** PPQ — ticks per beat, for the fade fields' ms↔ticks conversion. */
const PPQ = 960;
/** `PATTERN_LEN_MAX` in crates/core/src/model.rs: 64 bars — the most one
 * transcription can hold. */
const TRANSCRIBE_MAX_TICKS = 64 * 4 * PPQ;
/** `STRIP_*`/`SEND_*`/`STRIP_PAN_*` in model.rs — the volume/send dB
 * and pan ranges automation lanes map onto. */
const AUTO_DB_MIN = -120;
const AUTO_DB_MAX = 6;
const AUTO_PAN_MIN = -1;
const AUTO_PAN_MAX = 1;
/** `job_status` poll interval while a stem split runs. */
const STEM_JOB_POLL_MS = 500;
/** `ml_status` poll interval while the stem model downloads — the
 * same cadence Browser's indexing poll uses. */
const STEM_MODEL_POLL_MS = 1000;
/** The model `split_stems` needs — the name `download_model` takes. */
const STEM_MODEL_NAME = "htdemucs";

/** The docked stem-split toolbar row's one state at a time: a running
 * job, a failure that stays until dismissed (its text may point at
 * `download_model`), or a cancelled note — a finished job clears the
 * row entirely (the new stem tracks arrive through the mirror). */
type StemRow =
  | { kind: "running"; jobId: string; progress: number }
  | { kind: "error"; error: UiError }
  | { kind: "cancelled" };

/** `job_status` → the row's fields (untrusted: clamp progress to
 * 0–1, keep only the four known states). */
function parseJobStatus(
  reply: unknown,
): { state: string; progress: number; error: string | null } | null {
  const o = reply as {
    state?: unknown;
    progress?: unknown;
    error?: unknown;
  } | null;
  if (
    o === null ||
    typeof o.state !== "string" ||
    !["running", "done", "cancelled", "error"].includes(o.state)
  ) {
    return null;
  }
  return {
    state: o.state,
    progress:
      typeof o.progress === "number" && Number.isFinite(o.progress)
        ? Math.min(1, Math.max(0, o.progress))
        : 0,
    error: typeof o.error === "string" ? o.error : null,
  };
}

/** `ml_status` → the stem model's download readout (untrusted), or
 * null when the reply carries no htdemucs entry. */
function parseStemModel(reply: unknown): {
  downloading: boolean;
  ready: boolean;
  pct: number;
} | null {
  const models = (reply as { models?: unknown } | null)?.models;
  if (!Array.isArray(models)) return null;
  const m = models.find(
    (x) => (x as { name?: unknown } | null)?.name === STEM_MODEL_NAME,
  ) as
    | {
        downloading?: unknown;
        ready?: unknown;
        bytes_done?: unknown;
        bytes_total?: unknown;
      }
    | undefined;
  if (m === undefined) return null;
  const done = typeof m.bytes_done === "number" ? m.bytes_done : 0;
  const total = typeof m.bytes_total === "number" ? m.bytes_total : 0;
  return {
    downloading: m.downloading === true,
    ready: m.ready === true,
    pct: total > 0 ? Math.floor((done / total) * 100) : 0,
  };
}

type SnapMode = "bar" | "beat" | "step" | "off";
const SNAP_TICKS: Record<Exclude<SnapMode, "off">, number> = {
  bar: TICKS_PER_BAR,
  beat: TICKS_PER_BEAT,
  step: TICKS_PER_STEP,
};

/** A clip inside `tracks[].clips` (untrusted reply shape): a
 * `pattern_clip` playing a slot, or an `audio_clip` playing the
 * active take of an imported file. */
interface ClipView {
  id: string;
  kind: "pattern" | "audio";
  /** The slot the clip plays (pattern clips only). */
  slot?: string;
  /** The audio id the active take plays (audio clips only) — the
   * `audio` field `get_context` flattens onto the clip. */
  audio?: string;
  /** The active take's source offset into the file, in seconds
   * (audio clips only). */
  srcOffsetSec?: number;
  /** How many takes the clip's take stack holds (audio clips only) —
   * a re-record over the clip's range appends one. */
  takes?: number;
  /** Index into the take stack of the take that plays (audio clips
   * only) — `set_active_take` moves it. */
  activeTake?: number;
  start: number;
  len: number;
  /** Ticks into the pattern loop where playback begins (default 0). */
  offset: number;
  /** Clip gain in dB (audio clips only; −60..=24, default 0). */
  gainDb?: number;
  /** Fade lengths in ticks and the curve id (audio clips only). */
  fadeIn?: number;
  fadeOut?: number;
  fadeCurve?: string;
  muted: boolean;
}

/** A breakpoint inside `tracks[].automation[].points` (untrusted). A
 * `type`, not an interface, so it stays assignable to the gen
 * `AutomationPoint` (which carries an index signature). */
type LanePointView = { ticks: number; value: number };

/** An `AutomationTarget` wire shape (`model.rs`, serde `"kind"`-tagged). */
interface LaneTargetView {
  kind: "volume" | "pan" | "send" | "instrument_param" | "effect_param";
  return_id?: string;
  param?: string;
  effect?: string;
}

/** A `tracks[].automation[]` lane: id + target + sorted breakpoints. */
interface LaneView {
  id: string;
  target: LaneTargetView;
  points: LanePointView[];
}

/** A param descriptor id+range — the numeric rows of
 * `list_param_descriptors` / `list_effect_kinds` a lane maps y onto. */
interface ParamDescView {
  id: string;
  min: number;
  max: number;
}

/** The gen-typed `target` arg of `add_automation_lane` — what the
 * picker dispatches (stricter than LaneTargetView, which also parses
 * possibly-malformed mirror shapes). */
type AddLaneTarget = Extract<
  Command,
  { cmd: "add_automation_lane" }
>["args"]["target"];

/** A clip gesture preview: overrides on the mirror clip; `track` + `dy`
 * (px) while it is dragged onto another lane. */
interface ClipPreview {
  start?: number;
  len?: number;
  track?: string;
  dy?: number;
}

/** True once the mirror already shows what the preview promised. */
const landed = (c: { start: number; len: number }, trackId: string, p: ClipPreview) =>
  (p.start === undefined || p.start === c.start) &&
  (p.len === undefined || p.len === c.len) &&
  (p.track === undefined || p.track === trackId);

interface TrackView {
  id: string;
  name: string;
  color: number;
  role: string;
  instrument: boolean;
  audio: boolean;
  mute: boolean;
  solo: boolean;
  /** Record-arm / input-monitor flags (audio tracks only). */
  arm: boolean;
  monitor: boolean;
  clips: ClipView[];
  /** The track's automation lanes, in doc order. */
  lanes: LaneView[];
  /** The strip's insert chain — what effect-param targets resolve against. */
  fx: {
    id: string;
    kind: string;
    pandoraName?: string;
    pandoraParams?: ParamDescView[];
  }[];
  /** The instrument's automatable-param family — "synth" and "melodic"
   * have numeric params (`list_param_descriptors`); kit, slicer and
   * audio tracks have none. */
  instType: "synth" | "melodic" | null;
}

/** A `project.sections[]` entry: a named range on the ruler. */
interface SectionView {
  id: string;
  name: string;
  start: number;
  end: number;
}

/** `tracks[].clips` → validated clip views; malformed entries drop out. */
function parseClips(track: unknown): ClipView[] {
  const clips = (track as { clips?: unknown })?.clips;
  if (!Array.isArray(clips)) return [];
  return clips.flatMap((c): ClipView[] => {
    const o = c as Record<string, unknown> | null;
    if (
      o === null ||
      typeof o !== "object" ||
      typeof o.id !== "string" ||
      typeof o.start !== "number" ||
      !Number.isInteger(o.start) ||
      o.start < 0 ||
      typeof o.len !== "number" ||
      !Number.isInteger(o.len) ||
      o.len < 1
    ) {
      return [];
    }
    const base = {
      id: o.id,
      start: o.start,
      len: o.len,
      muted: o.muted === true,
    };
    if (o.type === "pattern_clip") {
      if (typeof o.slot !== "string") return [];
      const offset =
        typeof o.offset === "number" &&
        Number.isInteger(o.offset) &&
        o.offset >= 0
          ? o.offset
          : 0;
      return [{ ...base, kind: "pattern" as const, slot: o.slot, offset }];
    }
    if (o.type === "audio_clip") {
      // The active take's audio id and source offset — `get_context`
      // flattens them onto the clip; `takes[active]` is the fallback
      // when it didn't.
      const takes = Array.isArray(o.takes) ? o.takes : [];
      const active =
        typeof o.active === "number" && Number.isInteger(o.active)
          ? o.active
          : 0;
      const take = takes[active] ?? takes[0];
      const takeFields = take as {
        audio?: unknown;
        src_offset_sec?: unknown;
      } | null;
      let audio = typeof o.audio === "string" ? o.audio : undefined;
      if (audio === undefined) {
        const a = takeFields?.audio;
        audio = typeof a === "string" ? a : undefined;
      }
      const off = o.src_offset_sec ?? takeFields?.src_offset_sec;
      const srcOffsetSec =
        typeof off === "number" && Number.isFinite(off) && off >= 0 ? off : 0;
      const gainDb =
        typeof o.gain_db === "number" && Number.isFinite(o.gain_db)
          ? o.gain_db
          : 0;
      const fadeTicks = (v: unknown) =>
        typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : 0;
      const fadeCurve =
        typeof o.fade_curve === "string" && FADE_CURVES.includes(o.fade_curve)
          ? o.fade_curve
          : "linear";
      return [
        {
          ...base,
          kind: "audio" as const,
          audio,
          srcOffsetSec,
          takes: takes.length,
          // Materialize clamps an out-of-range `active` to 0; the view
          // mirrors that instead of trusting the index.
          activeTake:
            takes.length === 0
              ? 0
              : Math.min(Math.max(0, active), takes.length - 1),
          offset: 0,
          gainDb,
          fadeIn: fadeTicks(o.fade_in),
          fadeOut: fadeTicks(o.fade_out),
          fadeCurve,
        },
      ];
    }
    return [];
  });
}

/** `tracks[].automation[].target` → a validated lane target, or null
 * for a shape the commands would reject. */
function parseLaneTarget(raw: unknown): LaneTargetView | null {
  const o = raw as Record<string, unknown> | null;
  if (o === null || typeof o !== "object") return null;
  switch (o.kind) {
    case "volume":
      return { kind: "volume" };
    case "pan":
      return { kind: "pan" };
    case "send":
      return typeof o.return_id === "string"
        ? { kind: "send", return_id: o.return_id }
        : null;
    case "instrument_param":
      return typeof o.param === "string"
        ? { kind: "instrument_param", param: o.param }
        : null;
    case "effect_param":
      return typeof o.effect === "string" && typeof o.param === "string"
        ? { kind: "effect_param", effect: o.effect, param: o.param }
        : null;
    default:
      return null;
  }
}

/** `tracks[].automation` → validated lane views; malformed entries
 * drop out (materialize would too). Points sort by ticks. */
function parseLanes(track: unknown): LaneView[] {
  const list = (track as { automation?: unknown })?.automation;
  if (!Array.isArray(list)) return [];
  return list.flatMap((l): LaneView[] => {
    const o = l as Record<string, unknown> | null;
    if (o === null || typeof o !== "object" || typeof o.id !== "string") {
      return [];
    }
    const target = parseLaneTarget(o.target);
    if (target === null) return [];
    const points = Array.isArray(o.points)
      ? o.points.flatMap((p): LanePointView[] => {
          const q = p as Record<string, unknown> | null;
          const ticks = q?.ticks;
          const value = q?.value;
          if (
            typeof ticks !== "number" ||
            !Number.isInteger(ticks) ||
            ticks < 0 ||
            typeof value !== "number" ||
            !Number.isFinite(value)
          ) {
            return [];
          }
          return [{ ticks, value }];
        })
      : [];
    points.sort((a, b) => a.ticks - b.ticks);
    return [{ id: o.id, target, points }];
  });
}

/** `strip.fx` → the chain's `{id, kind}` pairs (untrusted). */
function parseFxList(track: unknown): {
  id: string;
  kind: string;
  pandoraName?: string;
  pandoraParams?: ParamDescView[];
}[] {
  const strip = (track as { strip?: unknown })?.strip;
  const fx = (strip as { fx?: unknown } | null | undefined)?.fx;
  if (!Array.isArray(fx)) return [];
  return fx.flatMap((e) => {
    const o = e as Record<string, unknown> | null;
    if (
      o === null ||
      typeof o !== "object" ||
      typeof o.id !== "string" ||
      typeof o.kind !== "string"
    ) {
      return [];
    }
    let pandoraName: string | undefined;
    let pandoraParams: ParamDescView[] | undefined;
    if (
      o.kind === "pandora" &&
      o.pandora !== null &&
      typeof o.pandora === "object"
    ) {
      const p = o.pandora as Record<string, unknown>;
      if (typeof p.name === "string" && p.name !== "") pandoraName = p.name;
      if (Array.isArray(p.params_schema)) {
        pandoraParams = p.params_schema.flatMap((d) => {
          const pd = d as Record<string, unknown> | null;
          return pd !== null &&
            typeof pd === "object" &&
            typeof pd.id === "string" &&
            typeof pd.min === "number" &&
            typeof pd.max === "number"
            ? [{ id: pd.id, min: pd.min, max: pd.max }]
            : [];
        });
      }
    }
    return [{ id: o.id, kind: o.kind, pandoraName, pandoraParams }];
  });
}

/** `list_param_descriptors` / `list_effect_kinds` param rows → the
 * numeric id+range list (the descriptor's `name` is the param id);
 * enum/string rows are not automatable and drop out. */
function parseParamDescs(raw: unknown): ParamDescView[] {
  const params = (raw as { params?: unknown } | undefined)?.params;
  if (!Array.isArray(params)) return [];
  return params.flatMap((p): ParamDescView[] => {
    const o = p as Record<string, unknown> | null;
    if (
      o === null ||
      typeof o !== "object" ||
      typeof o.name !== "string" ||
      (o.kind !== "float" && o.kind !== "int") ||
      typeof o.min !== "number" ||
      !Number.isFinite(o.min) ||
      typeof o.max !== "number" ||
      !Number.isFinite(o.max)
    ) {
      return [];
    }
    return [{ id: o.name, min: o.min, max: o.max }];
  });
}

/** `project.returns` → `id`/`name` in mixer order (untrusted) — what
 * send targets and their labels resolve against. */
function parseReturnRows(project: unknown): { id: string; name: string }[] {
  const list = (project as { returns?: unknown } | undefined)?.returns;
  if (!Array.isArray(list)) return [];
  return list.flatMap((r) => {
    const o = r as Record<string, unknown> | null;
    return o !== null && typeof o.id === "string"
      ? [{ id: o.id, name: typeof o.name === "string" ? o.name : o.id }]
      : [];
  });
}

/** Buckets the whole-file peak table is sliced into — one fetch
 * resolution for every clip of the same file. */
const PEAK_BUCKETS = 2048;

/** Flat color for the waveform — mirrors --text-secondary in
 * theme.css; canvas can't read CSS vars cheaply. */
const C_WAVE = "#a9aeba";

/** The validated `audio_peaks` reply: `buckets` `[min, max]` pairs in
 * −1..=1 covering the file's whole mono-mixdown waveform. */
interface PeaksView {
  buckets: number;
  peaks: [number, number][];
}

/** `audio_peaks` reply → PeaksView, or null on a malformed reply —
 * wire data is untrusted and never throws a render. */
function parsePeaksReply(value: unknown): PeaksView | null {
  const o = value as { buckets?: unknown; peaks?: unknown } | null;
  if (o === null || typeof o !== "object") return null;
  const { buckets, peaks } = o;
  if (
    typeof buckets !== "number" ||
    !Number.isInteger(buckets) ||
    buckets < 1 ||
    !Array.isArray(peaks) ||
    peaks.length !== buckets
  ) {
    return null;
  }
  const out: [number, number][] = [];
  for (const p of peaks) {
    if (
      !Array.isArray(p) ||
      typeof p[0] !== "number" ||
      !Number.isFinite(p[0]) ||
      typeof p[1] !== "number" ||
      !Number.isFinite(p[1])
    ) {
      return null;
    }
    out.push([
      Math.max(-1, Math.min(1, p[0])),
      Math.max(-1, Math.min(1, p[1])),
    ]);
  }
  return { buckets, peaks: out };
}

/**
 * Module-level view cache of `audio_peaks` replies: one promise per
 * `(audio id, content hash)` per transport. Keying by hash ensures
 * `replace_audio` (and undoing it) immediately fetches the new
 * waveform instead of serving stale peaks. An error reply (e.g. the
 * blob has not synced) resolves `null` and is evicted once settled,
 * so a later mount retries instead of refiring on every render.
 * This is a view cache, not project state: safe outside the store.
 */
const peaksCache = new WeakMap<
  Transport,
  Map<string, Promise<PeaksView | null>>
>();

function fetchPeaks(
  transport: Transport,
  audio: string,
  hash: string,
): Promise<PeaksView | null> {
  let byKey = peaksCache.get(transport);
  if (byKey === undefined) {
    byKey = new Map();
    peaksCache.set(transport, byKey);
  }
  const key = `${audio}:${hash}`;
  let p = byKey.get(key);
  if (p === undefined) {
    p = transport
      .query({ query: "audio_peaks", args: { audio, buckets: PEAK_BUCKETS } })
      .then(parsePeaksReply)
      .catch(() => null);
    byKey.set(key, p);
    // Failures are not immutable — evict them so the next mount retries
    // (e.g. once an unsynced blob arrives); successes cache per hash.
    const store = byKey;
    void p.then((v) => {
      if (v === null && store.get(key) === p) store.delete(key);
    });
  }
  return p;
}

export default function Playlist(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  /** Live playhead (ticks) from the app's transport mirror. */
  playhead?: Accessor<number>;
  /** Move the playhead (`set_playhead`); a ruler click calls it. */
  seek?: (ticks: number) => void;
}) {
  const [snap, setSnap] = createSignal<SnapMode>("bar");
  // Energy lane visibility is a UI layout preference (localStorage), not project state.
  const ENERGY_KEY = "rdaw.energy.shown";
  const [energyShown, setEnergyShown] = createSignal(
    (() => {
      try {
        return localStorage.getItem(ENERGY_KEY) === "1";
      } catch {
        return false;
      }
    })(),
  );
  const toggleEnergy = () => {
    const shown = !energyShown();
    setEnergyShown(shown);
    try {
      localStorage.setItem(ENERGY_KEY, shown ? "1" : "0");
    } catch {
      // Storage unavailable: the choice lasts for this session.
    }
  };
  /** The track the editors and instrument panel are showing. */
  const focusedTrack = () => openPatternTarget(props.context()).trackId;
  const [error, setError] = createSignal<UiError | null>(null);
  // Local gesture preview while the ruler is being dragged; committed
  // once, on release, via set_loop. Never written into the mirror.
  const [drag, setDrag] = createSignal<{ a: number; b: number } | null>(null);
  const [playheadScrub, setPlayheadScrub] = createSignal<number | null>(null);
  let rulerEl: HTMLDivElement | undefined;
  // View-local clip selection (like the piano roll's note selection).
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(
    new Set<string>(),
  );
  // Clip gesture previews: start/len overrides applied on top of the
  // mirror while a move or trim drag is in flight; committed once, on
  // release. Never written into the mirror.
  const [clipPreview, setClipPreview] = createSignal<
    Record<string, ClipPreview>
  >({});
  // Pattern length override while dragging a pattern clip's lower-right
  // corner: keeps loop marks and ClipNotes in sync before release.
  const [patternLenPreview, setPatternLenPreview] = createSignal<
    Record<string, number>
  >({});
  // A released gesture keeps its preview until the mirror shows the
  // commit: clearing it on release re-rendered the stale mirror for one
  // round-trip, so the clip bounced back. Timeout = failure fallback.
  let holding = false;
  let holdGen = 0;
  const dropClipPreview = () => {
    holding = false;
    holdGen++;
    setClipPreview({});
    setPatternLenPreview({});
  };
  const holdClipPreview = () => {
    holding = true;
    const gen = ++holdGen;
    setTimeout(() => gen === holdGen && dropClipPreview(), 1500);
  };
  // Copy / Cut keep clip ids (a cut moves on paste, so nothing is lost
  // if you never paste); paste lands on the last clicked track.
  const [clipboard, setClipboard] = createSignal<{
    ids: string[];
    cut: boolean;
  } | null>(null);
  const [pasteTrack, setPasteTrack] = createSignal<string | null>(null);
  let rootEl: HTMLDivElement | undefined;
  // Track-id of the header being renamed inline (from the header
  // context menu), the header whose color palette row is open, and the
  // header whose remove button is armed for its second click.
  const [renaming, setRenaming] = createSignal<string | null>(null);
  const [paletteFor, setPaletteFor] = createSignal<string | null>(null);
  const [confirmRemove, setConfirmRemove] = createSignal<string | null>(null);
  // Section id being renamed inline (double-click on the name).
  const [renamingSection, setRenamingSection] = createSignal<string | null>(
    null,
  );
  // The clip whose stack popover is open (anchored under the clip's
  // left edge); null = closed. A deleted clip un-renders it.
  const [stackFor, setStackFor] = createSignal<string | null>(null);
  // Dice strength 0.1–0.9 — the popover slider and Shift+D share it;
  // view-local, never project state.
  // The docked stem-split row's state (running job / dismissed-able
  // error or cancelled note); the job itself lives on the host — the
  // row only reflects what `job_status` reports.
  const [stemRow, setStemRow] = createSignal<StemRow | null>(null);
  // The audio clip whose right-click menu is open (anchored under the
  // clip's left edge, like the stack popover); null = closed. A
  // deleted clip un-renders it.
  const [clipMenuFor, setClipMenuFor] = createSignal<string | null>(null);
  // Docked inline path row for "Replace file…" when pickPaths returns
  // "no-dialog" (browser/headless outside Tauri).
  const [replaceAudioFor, setReplaceAudioFor] = createSignal<string | null>(
    null,
  );
  const [replacePath, setReplacePath] = createSignal("");
  // In-flight guard so the "Download stem model" click dispatches
  // `download_model` once; `stemModelDl` is the htdemucs entry's
  // ml_status readback while the fetch runs.
  const [stemDlPending, setStemDlPending] = createSignal(false);
  const [stemModelDl, setStemModelDl] = createSignal<{
    downloading: boolean;
    ready: boolean;
    pct: number;
  } | null>(null);
  // The track whose "+ Automation" target picker is docked open; null =
  // closed. Picking a target dispatches ONE add_automation_lane.
  const [lanePickerFor, setLanePickerFor] = createSignal<string | null>(null);
  // The `list_effect_kinds` table feeds effect-param lane targets and
  // their ranges — queried once, the registry is static (same pattern
  // as the Mixer).
  const [effectParams, setEffectParams] = createSignal<
    Record<string, ParamDescView[]>
  >({});
  // The `list_param_descriptors` numeric rows per instrument track,
  // keyed `trackId` → `{sig, params}`; `sig` follows the instrument
  // family so a set_instrument swap refetches. Synth/melodic tracks
  // only — kits, slicers and audio tracks have no automatable params.
  const [instParams, setInstParams] = createSignal<
    Record<string, { sig: string; params: ParamDescView[] }>
  >({});

  const tracks = createMemo<TrackView[]>(() => {
    const list = props.context()?.project.tracks;
    if (!Array.isArray(list)) return [];
    return list.flatMap((t) => {
      if (typeof t !== "object" || t === null || typeof t.id !== "string") {
        return [];
      }
      const raw = t as {
        name?: unknown;
        color?: unknown;
        role?: unknown;
        mute?: unknown;
        solo?: unknown;
      };
      const color =
        typeof raw.color === "number" && Number.isInteger(raw.color)
          ? ((raw.color % TRACK_COLOR_COUNT) + TRACK_COLOR_COUNT) %
            TRACK_COLOR_COUNT
          : 0;
      const role =
        typeof raw.role === "string" && TRACK_ROLES.includes(raw.role)
          ? raw.role
          : "other";
      const inst = t.kind?.instrument;
      const instType: TrackView["instType"] =
        inst?.type === "synth"
          ? "synth"
          : inst?.type === "sampler" && inst.mode?.type === "melodic"
            ? "melodic"
            : null;
      return [
        {
          id: t.id,
          name: typeof raw.name === "string" ? raw.name : t.id,
          color,
          role,
          instrument: t.kind?.type === "instrument",
          audio: t.kind?.type === "audio",
          mute: raw.mute === true,
          solo: raw.solo === true,
          arm: t.kind?.arm === true,
          monitor: t.kind?.monitor === true,
          clips: parseClips(t),
          lanes: parseLanes(t),
          fx: parseFxList(t),
          instType,
        },
      ];
    });
  });

  /** `project.sections[]` → validated views, sorted by start like
   * core materializes them. An entry whose id, name and range are
   * unchanged reuses its previous view object — `For` keys rows by
   * identity, so fresh objects would remount every section (and the
   * open rename input with it) on any unrelated context refresh. */
  const sections = createMemo<SectionView[]>((prev) => {
    const list = props.context()?.project.sections;
    if (!Array.isArray(list)) return [];
    const keep = new Map(prev.map((s) => [s.id, s]));
    const next = list
      .flatMap((s): SectionView[] => {
        const o = s as {
          id?: unknown;
          name?: unknown;
          start?: unknown;
          end?: unknown;
        } | null;
        if (
          o === null ||
          typeof o !== "object" ||
          typeof o.id !== "string" ||
          typeof o.name !== "string" ||
          typeof o.start !== "number" ||
          !Number.isInteger(o.start) ||
          o.start < 0 ||
          typeof o.end !== "number" ||
          !Number.isInteger(o.end) ||
          o.end <= o.start
        ) {
          return [];
        }
        const old = keep.get(o.id);
        return old !== undefined &&
          old.name === o.name &&
          old.start === o.start &&
          old.end === o.end
          ? [old]
          : [{ id: o.id, name: o.name, start: o.start, end: o.end }];
      })
      .sort(
        (a, b) =>
          a.start - b.start || a.end - b.end || a.id.localeCompare(b.id),
      );
    return next.length === prev.length && next.every((s, i) => s === prev[i])
      ? prev
      : next;
  }, []);

  /** `project.energy[]` → validated lane points (`tick` → the lane
   * editor's `ticks`): malformed or non-finite entries drop out,
   * values clamp to 0–1, the list sorts by tick and keeps the first
   * point on a shared tick — the mirror is untrusted. */
  const energyPoints = createMemo<LanePointView[]>(() => {
    const list = props.context()?.project.energy;
    if (!Array.isArray(list)) return [];
    const out = list
      .flatMap((p): LanePointView[] => {
        const o = p as { tick?: unknown; value?: unknown } | null;
        if (
          o === null ||
          typeof o !== "object" ||
          typeof o.tick !== "number" ||
          !Number.isInteger(o.tick) ||
          o.tick < 0 ||
          typeof o.value !== "number" ||
          !Number.isFinite(o.value)
        ) {
          return [];
        }
        return [{ ticks: o.tick, value: Math.min(1, Math.max(0, o.value)) }];
      })
      .sort((a, b) => a.ticks - b.ticks);
    return out.filter((p, i) => i === 0 || p.ticks !== out[i - 1].ticks);
  });

  const slots = () => props.context()?.project.slots ?? {};
  const patterns = () => props.context()?.project.patterns ?? {};
  const loopRegion = () => props.context()?.project.loop_region ?? null;
  /** Project tempo for clip-seconds math; a missing or bogus mirror
   * value falls back to 120. */
  const tempo = () => {
    const bpm = props.context()?.project.tempo_bpm;
    return typeof bpm === "number" && bpm > 0 ? bpm : 120;
  };
  /** An imported file's duration in seconds (frames / sample_rate) —
   * undefined when the entry is missing or malformed. */
  const audioSeconds = (audio: string | undefined) => {
    const f =
      audio !== undefined ? props.context()?.project.audio?.[audio] : undefined;
    const rate = f?.sample_rate;
    const frames = f?.frames;
    return typeof rate === "number" &&
      rate > 0 &&
      typeof frames === "number" &&
      frames > 0
      ? frames / rate
      : undefined;
  };
  /** Whether any track is soloed — non-solo lanes then render dimmed. */
  const anySolo = createMemo(() => tracks().some((t) => t.solo));

  props.transport
    .query({ query: "list_effect_kinds", args: {} })
    .then((v) => {
      const kinds = (v as { kinds?: unknown } | undefined)?.kinds;
      const table: Record<string, ParamDescView[]> = {};
      if (Array.isArray(kinds)) {
        for (const k of kinds) {
          const o = k as Record<string, unknown> | null;
          if (o !== null && typeof o.kind === "string") {
            table[o.kind] = parseParamDescs(o);
          }
        }
      }
      setEffectParams(table);
    })
    .catch(() => {});

  // Fetch each instrument track's param descriptors once per
  // instrument family — the same table lane targets and ranges read.
  createEffect(() => {
    for (const t of tracks()) {
      if (t.instType === null) continue;
      const cached = instParams()[t.id];
      if (cached !== undefined && cached.sig === t.instType) continue;
      const sig = t.instType;
      void props.transport
        .query({ query: "list_param_descriptors", args: { track: t.id } })
        .then((v) => {
          setInstParams((m) => ({
            ...m,
            [t.id]: { sig, params: parseParamDescs(v) },
          }));
        })
        .catch(() => {});
    }
  });

  /** `project.returns` — the buses send targets resolve against. */
  const returns = createMemo(() => parseReturnRows(props.context()?.project));

  /** The `[min, max]` a lane target takes on `track` — the same
   * resolution `automation_target_range` does in core (a dangling
   * target gives null and its lane hides, like materialize). */
  const laneRangeFor = (
    track: TrackView,
    target: LaneTargetView,
  ): readonly [number, number] | null => {
    switch (target.kind) {
      case "volume":
        return [AUTO_DB_MIN, AUTO_DB_MAX];
      case "pan":
        return [AUTO_PAN_MIN, AUTO_PAN_MAX];
      case "send":
        return returns().some((r) => r.id === target.return_id)
          ? [AUTO_DB_MIN, AUTO_DB_MAX]
          : null;
      case "instrument_param": {
        if (track.instType === null) return null;
        const d = instParams()[track.id]?.params.find(
          (p) => p.id === target.param,
        );
        return d === undefined ? null : [d.min, d.max];
      }
      case "effect_param": {
        const fx = track.fx.find((e) => e.id === target.effect);
        if (fx === undefined) return null;
        const list =
          fx.kind === "pandora"
            ? (fx.pandoraParams ?? [])
            : (effectParams()[fx.kind] ?? []);
        const d = list.find((p) => p.id === target.param);
        return d === undefined ? null : [d.min, d.max];
      }
    }
  };

  /** The lane-head label for a target — "Volume", "Send → Reverb",
   * "cutoff_hz", "reverb decay_ms". */
  const laneTargetLabel = (
    track: TrackView,
    target: LaneTargetView,
  ): string => {
    switch (target.kind) {
      case "volume":
        return "Volume";
      case "pan":
        return "Pan";
      case "send": {
        const name = returns().find((r) => r.id === target.return_id)?.name;
        return `Send → ${name ?? target.return_id}`;
      }
      case "instrument_param":
        return target.param ?? "param";
      case "effect_param": {
        const kind = track.fx.find((e) => e.id === target.effect)?.kind;
        return `${kind ?? target.effect} ${target.param}`;
      }
    }
  };

  /** One picker's worth of lane targets for `track` — the same list
   * `automation_targets_desc` builds in core: volume and pan, a send
   * per return bus, the instrument's numeric params, and every param
   * of each effect on the strip. Lanes already covering a target drop
   * out of the picker (one lane per target). */
  const lanePickerTargets = (track: TrackView) => {
    const out: {
      target: AddLaneTarget;
      label: string;
      testid: string;
      min: number;
      max: number;
    }[] = [
      {
        target: { kind: "volume" },
        label: "Volume",
        testid: "volume",
        min: AUTO_DB_MIN,
        max: AUTO_DB_MAX,
      },
      {
        target: { kind: "pan" },
        label: "Pan",
        testid: "pan",
        min: AUTO_PAN_MIN,
        max: AUTO_PAN_MAX,
      },
    ];
    for (const r of returns()) {
      out.push({
        target: { kind: "send", return_id: r.id },
        label: `Send → ${r.name}`,
        testid: `send-${r.id}`,
        min: AUTO_DB_MIN,
        max: AUTO_DB_MAX,
      });
    }
    for (const d of instParams()[track.id]?.params ?? []) {
      out.push({
        target: { kind: "instrument_param", param: d.id },
        label: d.id,
        testid: `iparam-${d.id}`,
        min: d.min,
        max: d.max,
      });
    }
    for (const fx of track.fx) {
      const list =
        fx.kind === "pandora"
          ? (fx.pandoraParams ?? [])
          : (effectParams()[fx.kind] ?? []);
      const fxLabel = fx.pandoraName ?? fx.kind;
      for (const d of list) {
        out.push({
          target: { kind: "effect_param", effect: fx.id, param: d.id },
          label: `${fxLabel} ${d.id}`,
          testid: `eparam-${fx.id}-${d.id}`,
          min: d.min,
          max: d.max,
        });
      }
    }
    const taken = new Set(track.lanes.map((l) => JSON.stringify(l.target)));
    return out.filter((t) => !taken.has(JSON.stringify(t.target)));
  };

  const allClips = createMemo(() => tracks().flatMap((t) => t.clips));

  // A clip that disappears from the mirror (deleted, undone) drops out
  // of the view-local selection.
  createEffect(() => {
    const live = new Set(allClips().map((c) => c.id));
    setSelected((s) =>
      [...s].every((id) => live.has(id))
        ? s
        : new Set([...s].filter((id) => live.has(id))),
    );
  });

  /** slot id → how many clips reference it; >1 means they are linked. */
  const slotUse = createMemo(() => {
    const use = new Map<string, number>();
    for (const c of allClips()) {
      if (c.slot !== undefined) use.set(c.slot, (use.get(c.slot) ?? 0) + 1);
    }
    return use;
  });
  const isLinked = (clip: ClipView) =>
    clip.slot !== undefined && (slotUse().get(clip.slot) ?? 0) > 1;

  /** How many alternatives the clip's slot holds — the stack badge
   * shows this when it is more than one. */
  const stackCount = (clip: ClipView): number => {
    if (clip.slot === undefined) return 0;
    const v = slots()[clip.slot]?.variants;
    return Array.isArray(v) ? v.length : 0;
  };

  const selClips = createMemo(() =>
    allClips().filter((c) => selected().has(c.id)),
  );

  // Multiplayer presence (M15): a connected peer's selection draws in
  // its avatar color — entity id → the peers holding it in
  // presence.selection — and the first rendered entity per peer
  // carries its initials tag, the "cursor". Pure rendering off the
  // shared peers store; nothing here changes state.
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

  /** The peers outlining a clip: selections travel as entity ids, and
   * a pattern clip's entity is the slot it plays (linked clips share
   * it, so they all light up). Audio clips have no entity. */
  const clipPeers = (clip: ClipView): PeerRow[] =>
    clip.slot === undefined ? [] : (peerSels().get(clip.slot) ?? []);

  /** entity id → the peers whose first rendered selected element it
   * is (track order; each track's clips by start). */
  const peerTagAt = createMemo(() => {
    const order: string[] = [];
    for (const t of tracks()) {
      order.push(t.id);
      for (const c of [...t.clips].sort((a, b) => a.start - b.start)) {
        if (c.slot !== undefined) order.push(c.slot);
      }
    }
    const m = new Map<string, PeerRow[]>();
    for (const p of peers()) {
      if (!p.connected || p.presence === null) continue;
      const sel = new Set(p.presence.selection);
      const first = order.find((id) => sel.has(id));
      if (first === undefined) continue;
      const list = m.get(first) ?? [];
      list.push(p);
      m.set(first, list);
    }
    return m;
  });

  /** Stacked 2 px rings in the peers' colors — inset shadows are the
   * only multi-color outline one element can carry. Outermost first. */
  const peerRings = (list: PeerRow[]): string =>
    list
      .map(
        (p, i) => `inset 0 0 0 ${2 * (list.length - i)}px ${peerColor(p.peer)}`,
      )
      .join(", ");

  // M15 remote-edit flashes: a peer's (or their agent's) edit rings the
  // element in their color for ~1.5 s — a clip for its clip/slot/
  // pattern entity, the lane head for the track entity — and the first
  // flashed element per peer carries the name tag; the status lines
  // announce "Sam edited Drums" once per burst. Pure rendering off the
  // shared peers store; nothing here changes state.

  /** Entity ids a clip renders as: itself, the slot it plays, and the
   * slot's pattern variants (a pattern edit flashes its clips). */
  const clipFlashIds = (clip: ClipView): (string | undefined)[] => [
    clip.id,
    clip.slot,
    ...(clip.slot !== undefined ? (slots()[clip.slot]?.variants ?? []) : []),
  ];

  /** Flash hosts in render order: the lane head, then the track's
   * clips by start — the first flashed one per peer gets the tag. */
  const flashHosts = createMemo<FlashHost[]>(() => {
    const out: FlashHost[] = [];
    for (const t of tracks()) {
      out.push({ el: `track-${t.id}`, ids: [t.id] });
      for (const c of [...t.clips].sort((a, b) => a.start - b.start)) {
        out.push({ el: `clip-${c.id}`, ids: clipFlashIds(c) });
      }
    }
    return out;
  });
  const flashTags = flashTagAt(flashHosts);

  /** The entity name a status line announces: track name, pattern
   * name, or the clip label of a clip/slot entity. */
  const flashName = (id: string): string | undefined => {
    const t = tracks().find((t) => t.id === id);
    if (t !== undefined) return t.name;
    const p = patterns()[id];
    if (p !== undefined) return p.name;
    const clip = allClips().find((c) => c.id === id || c.slot === id);
    return clip !== undefined ? clipName(clip) : undefined;
  };
  const flashLines = flashStatus(flashHosts, (id) => flashName(id));

  /** The tiny "cursor" tag: the peer's initials on its color, pinned
   * to the first element its selection draws on. `offset` stacks the
   * tag 15 px down when several peers share the element. */
  const peerTag = (
    p: PeerRow,
    testid: string,
    side: "l" | "r" = "l",
    offset = 0,
  ) => (
    <span
      class="peer-tag"
      data-testid={testid}
      data-peer={p.peer}
      title={`${peerName(p)}${p.presence?.view ? ` is in ${p.presence.view}` : ""} — this is their selection.`}
      style={{
        position: "absolute",
        top: `${offset * 15}px`,
        ...(side === "l" ? { left: "2px" } : { right: "2px" }),
        padding: "0 3px",
        background: peerColor(p.peer),
        color: "var(--text-primary)",
        "font-size": "var(--text-xs)",
        "line-height": "14px",
        "border-radius": "var(--radius-1)",
        "text-transform": "uppercase",
        "pointer-events": "none",
        "z-index": "4",
      }}
    >
      {initials(peerName(p))}
    </span>
  );

  // M15: in a session the clip selection publishes to peers through
  // `select` — the host rebroadcasts it as our presence, which is why
  // only entity ids (the clips' slots) go out. Debounced ~100 ms and
  // deduped; selection here commits on press/release, never mid-drag,
  // so a settled timer never fires inside a gesture. `select` is view
  // state, not undoable — no history noise.
  let selTimer: ReturnType<typeof setTimeout> | undefined;
  let selSent: string | null = null;
  createEffect(() => {
    const byId = new Map(allClips().map((c) => [c.id, c]));
    const ids = [
      ...new Set(
        [...selected()]
          .map((id) => byId.get(id)?.slot)
          .filter((s): s is string => s !== undefined),
      ),
    ];
    clearTimeout(selTimer);
    selTimer = setTimeout(() => {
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
  });
  onCleanup(() => clearTimeout(selTimer));

  /** What "Make unique" would fork: exactly one selected clip whose
   * slot another clip also references. */
  const makeUniqueClip = () => {
    const s = selClips();
    return s.length === 1 && isLinked(s[0]) ? s[0] : undefined;
  };

  /** The clip the toolbar's gain/fade controls edit: exactly one
   * selected clip, and only when it is an audio clip. */
  const selAudioClip = () => {
    const s = selClips();
    return s.length === 1 && s[0].kind === "audio" ? s[0] : undefined;
  };

  /** The selected AUDIO clips — what Normalize and Strip silence act
   * on. Pattern clips in the selection are ignored (the commands take
   * audio clips only), so the group shows whenever at least one is
   * audio. */
  const selAudioClips = () => selClips().filter((c) => c.kind === "audio");

  /** Fade ticks → whole milliseconds at the current tempo — what the
   * fade fields display. */
  const fadeTicksToMs = (ticks: number): number =>
    Math.round((ticks * 60000) / (PPQ * tempo()));

  /** Fade milliseconds → ticks at the current tempo, rounding up so a
   * sub-tick entry still counts as one tick. */
  const fadeMsToTicks = (ms: number): number =>
    Math.ceil((ms / 1000) * (tempo() / 60) * PPQ);

  // The clip fields commit ONE command on `change` (Enter, click-away,
  // or the field's commit — typing is a local preview, never a
  // dispatch), the same gesture rule the drag previews follow. A
  // commit that lands no real change snaps the field back to the
  // mirror and dispatches nothing; a failed dispatch reverts it too.
  const commitGain = (el: HTMLInputElement) => {
    const clip = selAudioClip();
    if (clip === undefined) return;
    const cur = clip.gainDb ?? 0;
    const db = Number(el.value);
    if (el.value.trim() === "" || !Number.isFinite(db) || db === cur) {
      el.value = String(cur);
      return;
    }
    run(
      { cmd: "set_clip_gain", args: { clip: clip.id, gain_db: db } },
      undefined,
      {
        input: el,
        mirror: () => String(selAudioClip()?.gainDb ?? 0),
      },
    );
  };

  const commitFade = (el: HTMLInputElement, field: "fade_in" | "fade_out") => {
    const clip = selAudioClip();
    if (clip === undefined) return;
    const curTicks = () =>
      field === "fade_in"
        ? (selAudioClip()?.fadeIn ?? 0)
        : (selAudioClip()?.fadeOut ?? 0);
    const shown = () => String(fadeTicksToMs(curTicks()));
    const ms = Number(el.value);
    if (el.value.trim() === "" || !Number.isFinite(ms) || ms < 0) {
      el.value = shown();
      return;
    }
    const ticks = fadeMsToTicks(ms);
    const cur = field === "fade_in" ? (clip.fadeIn ?? 0) : (clip.fadeOut ?? 0);
    if (ticks === cur) {
      el.value = shown();
      return;
    }
    const args =
      field === "fade_in"
        ? { clip: clip.id, fade_in: ticks }
        : { clip: clip.id, fade_out: ticks };
    run({ cmd: "set_clip_fades", args }, undefined, {
      input: el,
      mirror: shown,
    });
  };

  const commitFadeCurve = (el: HTMLSelectElement) => {
    const clip = selAudioClip();
    if (clip === undefined) return;
    const curve = el.value;
    if (curve === clip.fadeCurve) return;
    run({ cmd: "set_clip_fades", args: { clip: clip.id, curve } }, undefined, {
      input: el,
      mirror: () => selAudioClip()?.fadeCurve ?? "linear",
    });
  };

  // The take picker commits ONE set_active_take on change — picking
  // the already-active take dispatches nothing (the core would report
  // changed:false anyway).
  const commitTake = (el: HTMLSelectElement) => {
    const clip = selAudioClip();
    if (clip === undefined) return;
    const take = Number(el.value);
    if (
      !Number.isInteger(take) ||
      take < 0 ||
      take === (clip.activeTake ?? 0)
    ) {
      el.value = String(clip.activeTake ?? 0);
      return;
    }
    run({ cmd: "set_active_take", args: { clip: clip.id, take } }, undefined, {
      input: el,
      mirror: () => String(selAudioClip()?.activeTake ?? 0),
    });
  };

  // Normalize / Strip silence fields: uncontrolled inputs holding
  // action parameters (the defaults are the core's), read and
  // validated to the same bounds core enforces at click time — an
  // out-of-range value refuses the click with no dispatch and says
  // the range on the same playlist-error line failed dispatches use.
  let normalizeTargetEl: HTMLInputElement | undefined;
  let stripThresholdEl: HTMLInputElement | undefined;
  let stripMinSilenceEl: HTMLInputElement | undefined;
  let stripPadEl: HTMLInputElement | undefined;
  let stripFadeEl: HTMLInputElement | undefined;

  // Normalize: ONE normalize_clips over the selected audio clips.
  const normalizeSelection = () => {
    const ids = selAudioClips().map((c) => c.id);
    if (ids.length === 0) return;
    const raw = (normalizeTargetEl?.value ?? "").trim();
    const target = Number(raw);
    if (
      raw === "" ||
      !Number.isFinite(target) ||
      target < NORMALIZE_TARGET_MIN_DB ||
      target > 0
    ) {
      setError({
        text: `The target must be between ${NORMALIZE_TARGET_MIN_DB} and 0 dBFS (got "${raw}").`,
        detail: `target_db must be between ${NORMALIZE_TARGET_MIN_DB} and 0 dBFS (got "${raw}")`,
      });
      return;
    }
    run({ cmd: "normalize_clips", args: { ids, target_db: target } });
  };

  // Strip silence: ONE strip_silence over the selected audio clips;
  // the returned replacement clip ids become the (view-local)
  // selection.
  const stripSilenceSelection = () => {
    const ids = selAudioClips().map((c) => c.id);
    if (ids.length === 0) return;
    const readField = (
      el: HTMLInputElement | undefined,
      name: string,
      human: string,
      lo: number,
      hi: number,
      unit: string,
      hint = "",
    ): number | undefined => {
      const raw = (el?.value ?? "").trim();
      const v = Number(raw);
      if (raw === "" || !Number.isFinite(v) || v < lo || v > hi) {
        setError({
          text: `${human} must be between ${lo} and ${hi}${unit} (got "${raw}")${hint}.`,
          detail: `${name} must be between ${lo} and ${hi}${unit} (got "${raw}")${hint}`,
        });
        return undefined;
      }
      return v;
    };
    const threshold = readField(
      stripThresholdEl,
      "threshold_db",
      "The threshold",
      STRIP_THRESHOLD_MIN_DB,
      0,
      " dBFS",
    );
    if (threshold === undefined) return;
    const minSilence = readField(
      stripMinSilenceEl,
      "min_silence_ms",
      "The minimum silence",
      1,
      STRIP_MIN_SILENCE_MAX_MS,
      " ms",
    );
    if (minSilence === undefined) return;
    const pad = readField(
      stripPadEl,
      "pad_ms",
      "The pad",
      0,
      STRIP_PAD_MAX_MS,
      " ms",
    );
    if (pad === undefined) return;
    const fade = readField(
      stripFadeEl,
      "fade_ms",
      "The fade",
      STRIP_FADE_MS,
      STRIP_FADE_MAX_MS,
      " ms",
      ` — under ${STRIP_FADE_MS} ms a cut clicks`,
    );
    if (fade === undefined) return;
    run(
      {
        cmd: "strip_silence",
        args: {
          ids,
          threshold_db: threshold,
          min_silence_ms: minSilence,
          pad_ms: pad,
          fade_ms: fade,
        },
      },
      (r) => {
        const stripped = (r.value as { stripped?: unknown }).stripped;
        if (!Array.isArray(stripped)) return;
        const newIds = stripped.flatMap((s) => {
          const cids = (s as { clip_ids?: unknown } | null)?.clip_ids;
          return Array.isArray(cids)
            ? cids.filter((i): i is string => typeof i === "string")
            : [];
        });
        setSelected(new Set(newIds));
      },
    );
  };

  // Split stems (§6.16): ONE `split_stems` on the clip's active audio
  // id — the reply's job_id starts the `job_status` poll chain (~500
  // ms, only while the job reports `running`). Failures — the dispatch
  // (e.g. the htdemucs model is missing) and the job's own `error`
  // state alike — dock in the same toolbar row with a dismiss ×.
  let stemJobTimer: ReturnType<typeof setTimeout> | undefined;
  let stemMlTimer: ReturnType<typeof setTimeout> | undefined;
  let stemDisposed = false;

  const startStemSplit = (clip: ClipView) => {
    if (readOnly() || stemRow()?.kind === "running") return;
    if (clip.audio === undefined) return;
    props.transport
      // The clip id: core splits just the region it plays and lands the
      // stems right under it.
      .dispatch({ cmd: "split_stems", args: { audio: clip.id } })
      .then(
        (r) => {
          if (!r.ok) {
            setStemRow({
              kind: "error",
              error: uiError("split the stems", r.error),
            });
            return;
          }
          const v = r.value as { job_id?: unknown } | null;
          if (typeof v?.job_id !== "string") {
            setStemRow({
              kind: "error",
              error: {
                text: "Couldn't split the stems — the reply was empty. Try again.",
                detail: "split_stems returned no job_id",
              },
            });
            return;
          }
          setStemRow({ kind: "running", jobId: v.job_id, progress: 0 });
          pollStemJob(v.job_id);
        },
        (e) =>
          setStemRow({
            kind: "error",
            error: uiError("split the stems", e),
          }),
      );
  };

  // Transcribe to notes: ONE undo step (begin_tx…end_tx) that adds a
  // polyphonic GM piano track and lands `transcribe_audio` of the clip
  // on it — the new pattern clip sits right under the audio. A failed
  // transcription removes the track again; errors dock in the stems row.
  const [transcribing, setTranscribing] = createSignal(false);
  const [transcribeNote, setTranscribeNote] = createSignal<string | null>(null);
  const transcribeClip = async (clip: ClipView) => {
    if (readOnly() || transcribing() || clip.audio === undefined) return;
    const t = props.transport;
    // A clip longer than one pattern: transcribe its first 64 bars and
    // say so, instead of an error on the first click.
    const capped = clip.len > TRANSCRIBE_MAX_TICKS;
    setTranscribeNote(null);
    const fail = (e: unknown) =>
      setStemRow({ kind: "error", error: uiError("transcribe the clip", e) });
    setTranscribing(true);
    try {
      const begun = await t.dispatch({
        cmd: "begin_tx",
        args: { label: "Transcribe to notes" },
      });
      if (!begun.ok) return fail(begun.error);
      try {
        const added = await t.dispatch({
          cmd: "add_track",
          args: { kind: "instrument", instrument_preset: "gm_000" },
        });
        if (!added.ok) return fail(added.error);
        const track = (added.value as { track_id?: unknown } | null)?.track_id;
        if (typeof track !== "string") {
          return fail(new Error("add_track returned no track_id"));
        }
        const r = await t.dispatch({
          cmd: "transcribe_audio",
          args: {
            track,
            source: clip.id,
            ...(capped
              ? {
                  range: {
                    start_sec: 0,
                    end_sec: (TRANSCRIBE_MAX_TICKS * 60) / (PPQ * tempo()),
                  },
                }
              : {}),
          },
        });
        if (!r.ok) {
          await t.dispatch({ cmd: "remove_track", args: { track } });
          return fail(r.error);
        }
        const v = r.value as {
          source_bpm?: unknown;
          tempo_warning?: unknown;
        } | null;
        const notes: string[] = [];
        if (capped) {
          notes.push(
            "Transcribed the first 64 bars — split the clip to transcribe the rest.",
          );
        }
        if (
          typeof v?.tempo_warning === "string" &&
          typeof v.source_bpm === "number"
        ) {
          notes.push(
            `The recording plays at about ${v.source_bpm} BPM but the project is at ${tempo()} BPM, so the notes may drift. Set the tempo to ${v.source_bpm} and transcribe again.`,
          );
        }
        if (notes.length > 0) setTranscribeNote(notes.join(" "));
      } finally {
        await t.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
      }
    } catch (e) {
      fail(e);
    } finally {
      setTranscribing(false);
    }
  };

  // Resynthesize note: ONE `resynthesize_note` command on the clip id —
  // analyzes f0 + partials + band noise and lands a derived "Resynth: <name>"
  // audio track in one undo step without modifying the source.
  const [resynthesizing, setResynthesizing] = createSignal(false);
  const [resynthNote, setResynthNote] = createSignal<string | null>(null);
  const resynthesizeClip = async (clip: ClipView) => {
    if (readOnly() || resynthesizing() || clip.audio === undefined) return;
    setResynthNote(null);
    setResynthesizing(true);
    try {
      const r = await props.transport.dispatch({
        cmd: "resynthesize_note",
        args: { audio: clip.id },
      });
      if (!r.ok) {
        setStemRow({
          kind: "error",
          error: uiError("resynthesize the note", r.error),
        });
        return;
      }
      const v = r.value as { summary?: unknown } | null;
      if (typeof v?.summary === "string") {
        setResynthNote(v.summary);
      }
    } catch (e) {
      setStemRow({
        kind: "error",
        error: uiError("resynthesize the note", e),
      });
    } finally {
      setResynthesizing(false);
    }
  };

  // Play as instrument: ONE `resynth_instrument` command on the clip id —
  // builds a playable formant-preserving resynth instrument track with a
  // derived 30 ms attack splice in one undo step, then focuses the new track.
  const [buildingResynthInst, setBuildingResynthInst] = createSignal(false);
  const makeResynthInstrument = async (clip: ClipView) => {
    if (readOnly() || buildingResynthInst() || clip.audio === undefined) return;
    setResynthNote(null);
    setBuildingResynthInst(true);
    try {
      const r = await props.transport.dispatch({
        cmd: "resynth_instrument",
        args: { audio: clip.id },
      });
      if (!r.ok) {
        setStemRow({
          kind: "error",
          error: uiError("build a resynth instrument", r.error),
        });
        return;
      }
      const v = r.value as { track_id?: unknown; summary?: unknown } | null;
      if (typeof v?.summary === "string") setResynthNote(v.summary);
      if (typeof v?.track_id === "string") {
        await props.transport.dispatch({
          cmd: "show",
          args: { view: "playlist", target: v.track_id },
        });
      }
    } catch (e) {
      setStemRow({
        kind: "error",
        error: uiError("build a resynth instrument", e),
      });
    } finally {
      setBuildingResynthInst(false);
    }
  };

  // The poll chain's each reply decides: running → update the
  // progressbar and poll again in ~500 ms; done → the row disappears
  // (the stem tracks land through the host's doc change — the mirror
  // refetches on its own); cancelled/error → the row holds the note
  // until dismissed. A failed or malformed reply stops the chain
  // rather than guessing.
  const pollStemJob = (jobId: string) => {
    props.transport
      .query({ query: "job_status", args: { job_id: jobId } })
      .then(
        (v) => {
          if (stemDisposed) return;
          const st = parseJobStatus(v);
          if (st === null) {
            stemJobTimer = undefined;
            setStemRow({
              kind: "error",
              error: {
                text: "Couldn't check on the stem split — try again.",
                detail: "job_status returned an unreadable reply",
              },
            });
            return;
          }
          if (st.state === "running") {
            setStemRow({ kind: "running", jobId, progress: st.progress });
            stemJobTimer = setTimeout(
              () => pollStemJob(jobId),
              STEM_JOB_POLL_MS,
            );
            return;
          }
          stemJobTimer = undefined;
          if (st.state === "done") {
            setStemRow(null);
          } else if (st.state === "cancelled") {
            setStemRow({ kind: "cancelled" });
          } else {
            setStemRow({
              kind: "error",
              error: uiError(
                "split the stems",
                st.error ?? "stem split failed",
              ),
            });
          }
        },
        () => {
          if (stemDisposed) return;
          stemJobTimer = undefined;
          setStemRow({
            kind: "error",
            error: {
              text: "Lost contact with the stem split — it may still be running; check the tracks in a moment.",
              detail: "lost contact with the stem split job",
            },
          });
        },
      );
  };

  /** Cancel: ONE `cancel_job` — the poll chain reads the job's
   * cancelled state on its next tick and docks the note. */
  const cancelStemJob = () => {
    const row = stemRow();
    if (row?.kind !== "running") return;
    props.transport
      .dispatch({ cmd: "cancel_job", args: { job_id: row.jobId } })
      .then(
        (r) => {
          if (!r.ok) {
            setStemRow({
              kind: "error",
              error: uiError("cancel the stem split", r.error),
            });
          }
        },
        (e) =>
          setStemRow({
            kind: "error",
            error: uiError("cancel the stem split", e),
          }),
      );
  };

  // A model-missing error offers the fix itself: ONE
  // `download_model {"name":"htdemucs"}`, then `ml_status` polls
  // (~1 s, only while the entry reports downloading) report the
  // fetch's progress in the row — the user presses Split stems again
  // once it lands.
  const downloadStemModel = () => {
    if (stemDlPending()) return;
    setStemDlPending(true);
    props.transport
      .dispatch({ cmd: "download_model", args: { name: STEM_MODEL_NAME } })
      .then(
        (r) => {
          setStemDlPending(false);
          if (r.ok) {
            pollStemModel();
          } else {
            setStemRow({
              kind: "error",
              error: uiError("download the stem model", r.error),
            });
          }
        },
        (e) => {
          setStemDlPending(false);
          setStemRow({
            kind: "error",
            error: uiError("download the stem model", e),
          });
        },
      );
  };

  const pollStemModel = () => {
    props.transport.query({ query: "ml_status", args: {} }).then(
      (v) => {
        if (stemDisposed) return;
        const m = parseStemModel(v);
        setStemModelDl(m);
        if (m !== null && m.downloading) {
          stemMlTimer = setTimeout(pollStemModel, STEM_MODEL_POLL_MS);
        } else {
          stemMlTimer = undefined;
        }
      },
      () => {
        // A failed poll stops the chain; the row keeps its last value.
        stemMlTimer = undefined;
      },
    );
  };

  // Right-click an audio clip: select it and dock the clip menu at its
  // left edge (anchored like the stack popover — Escape or a click
  // outside closes it). Pattern clips keep the browser default.
  const onClipContextMenu = (e: MouseEvent, clip: ClipView) => {
    if (clip.kind !== "audio") return;
    e.preventDefault();
    e.stopPropagation();
    setSelected(new Set([clip.id]));
    setClipMenuFor(clip.id);
  };

  onCleanup(() => {
    stemDisposed = true;
    if (stemJobTimer !== undefined) clearTimeout(stemJobTimer);
    if (stemMlTimer !== undefined) clearTimeout(stemMlTimer);
  });

  const audioHash = (audioId: string | undefined): string => {
    if (audioId === undefined) return "";
    const h = props.context()?.project.audio?.[audioId]?.hash;
    return typeof h === "string" ? h : "";
  };

  const submitReplaceAudio = (audioId: string, path: string) => {
    const trimmed = path.trim();
    if (trimmed === "") return;
    run({ cmd: "replace_audio", args: { audio: audioId, path: trimmed } });
    setReplaceAudioFor(null);
    setReplacePath("");
  };

  const onReplaceAudioClick = (audioId: string | undefined) => {
    if (audioId === undefined || readOnly()) return;
    pickPaths("audio").then(
      (r) => {
        if (r === "no-dialog") {
          setReplaceAudioFor((cur) => (cur === audioId ? null : audioId));
          setReplacePath("");
          return;
        }
        if (r.length > 0) submitReplaceAudio(audioId, r[0]);
      },
      () => {
        setReplaceAudioFor(audioId);
        setReplacePath("");
      },
    );
  };

  /** The slot's active pattern id (what a linked clip plays). */
  const slotPattern = (slotId: string): string | undefined => {
    const s = slots()[slotId];
    if (s == null || !Array.isArray(s.variants)) return undefined;
    const active = typeof s.active === "number" ? s.active : 0;
    const pid = s.variants[active];
    return typeof pid === "string" ? pid : undefined;
  };

  /** Clip label: the active pattern's name for pattern clips, the
   * audio file's name for audio clips (core's `audio_name`). */
  const clipName = (clip: ClipView): string => {
    if (clip.kind === "audio") {
      const name =
        clip.audio !== undefined
          ? props.context()?.project.audio?.[clip.audio]?.name
          : undefined;
      return typeof name === "string" ? name : "audio";
    }
    const pid = clip.slot !== undefined ? slotPattern(clip.slot) : undefined;
    const name = pid !== undefined ? patterns()[pid]?.name : undefined;
    return typeof name === "string" ? name : "clip";
  };

  /** Tick offsets inside the clip where the pattern restarts — the
   * loop marks drawn when a clip outlives one pattern pass. The clip's
   * `offset` (where inside the loop playback begins) shifts them. */
  const loopMarks = (clip: ClipView): number[] => {
    if (clip.kind !== "pattern" || clip.slot === undefined) return [];
    const pid = slotPattern(clip.slot);
    const plen =
      pid !== undefined
        ? (patternLenPreview()[pid] ?? patterns()[pid]?.length_ticks)
        : undefined;
    if (typeof plen !== "number" || plen <= 0) {
      return [];
    }
    const phase = clip.offset % plen;
    const first = phase === 0 ? plen : plen - phase;
    const marks: number[] = [];
    for (let t = first; t < clip.len; t += plen) marks.push(t);
    return marks;
  };

  /** The timeline covers the content plus a few trailing bars. */
  const totalTicks = createMemo(() => {
    let end = MIN_BARS * TICKS_PER_BAR;
    for (const t of tracks()) {
      for (const c of t.clips) end = Math.max(end, c.start + c.len);
    }
    const loop = loopRegion();
    if (loop !== null) end = Math.max(end, loop.end);
    for (const s of sections()) end = Math.max(end, s.end);
    for (const p of energyPoints()) end = Math.max(end, p.ticks);
    return end + TRAILING_BARS * TICKS_PER_BAR;
  });

  const barIndexes = createMemo(() => {
    const n = Math.ceil(totalTicks() / TICKS_PER_BAR);
    return Array.from({ length: n }, (_, i) => i);
  });

  /** Snap a tick to the grid (edges round to the nearest line). */
  const snapTick = (ticks: number): number => {
    const t = Math.max(0, ticks);
    if (snap() === "off") return Math.round(t);
    const g = SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
    return Math.round(t / g) * g;
  };

  /** Snap a placement start down to the grid line under the pointer. */
  const snapStart = (ticks: number): number => {
    const t = Math.max(0, ticks);
    if (snap() === "off") return Math.round(t);
    const g = SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
    return Math.floor(t / g) * g;
  };

  /** Snap a signed distance to the grid (no clamp — deltas go
   * negative). */
  const snapDelta = (ticks: number): number => {
    if (snap() === "off") return Math.round(ticks);
    const g = SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
    return Math.round(ticks / g) * g;
  };

  /** Smallest clip length a trim gesture can produce under the current
   * snap (1 tick when snap is off). */
  const minClipLen = () =>
    snap() === "off" ? 1 : SNAP_TICKS[snap() as Exclude<SnapMode, "off">];

  const tickAt = (el: HTMLElement, clientX: number): number =>
    Math.max(0, (clientX - el.getBoundingClientRect().left) * ticksPerPx());

  // While a history preview is active (get_context's `previewing`) the
  // view is read-only: edit gestures dispatch nothing — the scrubber's
  // banner explains "Restore or go back to edit". View and transport
  // commands still go through: the core keeps the preview for them.
  const readOnly = () => props.context()?.previewing != null;
  const READONLY_OK = new Set(["show", "select", "set_loop"]);

  const run = (
    cmd: Command,
    after?: (r: { ok: true; value: unknown }) => void,
    revert?: {
      input: HTMLInputElement | HTMLSelectElement;
      mirror: () => string;
    },
    failed?: () => void,
  ) => {
    // A field edit while read-only snaps back to the mirror value.
    if (readOnly() && !READONLY_OK.has(cmd.cmd)) {
      if (revert) revert.input.value = revert.mirror();
      failed?.();
      return;
    }
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          if (after) after(r);
        } else {
          setError(uiError(actionForCmd(cmd.cmd), r.error));
          if (revert) revert.input.value = revert.mirror();
          failed?.();
        }
      },
      (e) => {
        setError(uiError(actionForCmd(cmd.cmd), e));
        if (revert) revert.input.value = revert.mirror();
        failed?.();
      },
    );
  };

  // Held previews drop entry by entry as their commit shows up.
  createEffect(() => {
    const prev = clipPreview();
    const ts = tracks();
    if (!holding) return;
    const left = Object.entries(prev).filter(([id, p]) => {
      const t = ts.find((t) => t.clips.some((c) => c.id === id));
      const c = t?.clips.find((c) => c.id === id);
      return c !== undefined && !landed(c, t!.id, p);
    });
    if (left.length === 0) dropClipPreview();
    else if (left.length < Object.keys(prev).length) {
      setClipPreview(Object.fromEntries(left));
    }
  });

  /** Why Fill from curve cannot run right now — null when it can;
   * the string doubles as the disabled button's tooltip. */
  const fillUnavailableReason = (): string | null => {
    if (readOnly()) {
      return "Fill from curve is unavailable while previewing history — press Restore or scrub back to live first.";
    }
    if (sections().length === 0) {
      return "Fill from curve needs at least one section — add one with + Section below.";
    }
    if (energyPoints().length === 0) {
      return "Fill from curve needs an energy curve — draw one in this lane first.";
    }
    return null;
  };

  // §6.14: ONE fill_from_curve — the new arrangement lands in a NEW
  // branch the core names, leaving the live one untouched — then ONE
  // switch_branch to it so the user hears the result. The fill goes
  // through `run`; the switch is dispatched directly so its failure can
  // name the branch it just created (the fill already landed — only
  // the jump failed) and point at the branch picker.
  const fillFromCurve = () => {
    if (fillUnavailableReason() !== null) return;
    run({ cmd: "fill_from_curve", args: {} }, (r) => {
      const v = r.value as { branch_id?: unknown; name?: unknown } | null;
      const branch = v?.branch_id;
      if (typeof branch !== "string") {
        setError({
          text: "Couldn't fill from the curve — the reply was empty. Try again.",
          detail: "fill_from_curve returned no branch id",
        });
        return;
      }
      const name = typeof v?.name === "string" ? v.name : branch;
      const switchFailed = (err: unknown) =>
        setError({
          text: `Created ${name}; switching to it failed — switch to it from the branch picker.`,
          detail: uiError("switch to the new branch", err).detail,
        });
      props.transport.dispatch({ cmd: "switch_branch", args: { branch } }).then(
        (r) => (r.ok ? setError(null) : switchFailed(r.error)),
        (e) => switchFailed(e),
      );
    });
  };

  // Inline rename: Enter/blur commits ONE rename_track (skipped when
  // the trimmed name is empty or unchanged — the core would no-op or
  // reject it anyway); Esc cancels with no dispatch. The `renaming`
  // guard keeps a commit from firing twice when Enter's unmount is
  // followed by a blur event.
  const commitRename = (track: TrackView, el: HTMLInputElement) => {
    if (renaming() !== track.id) return;
    setRenaming(null);
    const name = el.value.trim();
    if (name !== "" && name !== track.name) {
      run({ cmd: "rename_track", args: { track: track.id, name } });
    }
  };

  const cancelRename = (trackId: string) => {
    if (renaming() === trackId) setRenaming(null);
  };

  // Section rename: Enter/blur commits ONE update_section (skipped
  // when the trimmed name is empty or unchanged — core would reject
  // or no-op it); Esc cancels with no dispatch. The `renamingSection`
  // guard keeps a commit from firing twice when Enter's unmount is
  // followed by a blur event.
  const commitSectionRename = (section: SectionView, el: HTMLInputElement) => {
    if (renamingSection() !== section.id) return;
    setRenamingSection(null);
    const name = el.value.trim();
    if (name !== "" && name !== section.name) {
      run({ cmd: "update_section", args: { section: section.id, name } });
    }
  };

  const cancelSectionRename = (sectionId: string) => {
    if (renamingSection() === sectionId) setRenamingSection(null);
  };

  // OS file drop, Tauri only: the webview reports real file paths and
  // a physical-pixel position, which maps to the lane under it
  // (elementFromPoint needs CSS px — divide by devicePixelRatio) and a
  // snapped tick inside its clip area. Everything still goes through
  // dispatch inside one begin_tx…end_tx group (see audioDrop.ts);
  // failures surface on the same `playlist-error` line as every other
  // failed dispatch.
  const onAudioDrop = (paths: string[], position: { x: number; y: number }) => {
    if (readOnly()) return;
    const dpr = window.devicePixelRatio || 1;
    const x = position.x / dpr;
    const y = position.y / dpr;
    const el = document.elementFromPoint(x, y);
    if (el === null || rootEl === undefined || !rootEl.contains(el)) {
      return;
    }
    const lane = el.closest<HTMLElement>("[data-testid^='playlist-lane-']");
    const trackId = lane
      ?.getAttribute("data-testid")
      ?.slice("playlist-lane-".length);
    const track = tracks().find((t) => t.id === trackId);
    const clipArea = lane?.querySelector(".pl-lane-clips");
    const tick =
      clipArea instanceof HTMLElement
        ? snapStart((x - clipArea.getBoundingClientRect().left) * ticksPerPx())
        : 0;
    void dropAudioFiles(props.transport, paths, {
      track: track !== undefined && track.audio ? track.id : undefined,
      tick,
    }).then(
      () => setError(null),
      (e: unknown) => {
        if (e instanceof BatchImportError && e.imported > 0) {
          const failedNames = e.failed.map(
            (f) => f.path.split(/[\\/]/).pop() ?? f.path,
          );
          const sample =
            failedNames.length === 1
              ? failedNames[0]
              : `${failedNames[0]} and ${failedNames.length - 1} more`;
          setError({
            text: `Imported ${e.imported} ${e.imported === 1 ? "track" : "tracks"}, but couldn't import ${sample} — only WAV and MP3 files work.`,
            detail: uiError("import the dropped files", e).detail,
          });
          return;
        }
        setError(uiError("import the dropped files", e));
      },
    );
  };

  onMount(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/webview")
      .then((wv) =>
        wv.getCurrentWebview().onDragDropEvent((event) => {
          if (event.payload.type === "drop") {
            onAudioDrop(event.payload.paths, event.payload.position);
          }
        }),
      )
      .then((u) => {
        if (disposed) u();
        else unlisten = u;
      });
    onCleanup(() => {
      disposed = true;
      unlisten?.();
    });
  });

  // "+ Section": the new section covers the loop region when one is
  // set, else the bar under the playhead (1 bar long; the playhead is
  // runtime state — one get_transport query per click). The name is
  // the next free "Section N".
  const addSection = async () => {
    let range = loopRegion();
    if (range === null) {
      try {
        const v = await props.transport.query({
          query: "get_transport",
          args: {},
        });
        const ph = (v as { playhead_ticks?: unknown }).playhead_ticks;
        const bar =
          Math.floor(
            (typeof ph === "number" && ph >= 0 ? ph : 0) / TICKS_PER_BAR,
          ) * TICKS_PER_BAR;
        range = { start: bar, end: bar + TICKS_PER_BAR };
      } catch {
        range = { start: 0, end: TICKS_PER_BAR };
      }
    }
    const used = new Set(sections().map((s) => s.name));
    let n = 1;
    while (used.has(`Section ${n}`)) n++;
    run({
      cmd: "add_section",
      args: { name: `Section ${n}`, start: range.start, end: range.end },
    });
  };

  /** Two-click remove: the first click arms the button's confirm
   * state, the second dispatches ONE remove_track — no modal. */
  // Right-click a track header: the header's own actions in one menu.
  const [trackMenu, setTrackMenu] = createSignal<MenuState | null>(null);
  const onTrackContextMenu = (e: MouseEvent, track: TrackView, i: number) => {
    e.preventDefault();
    const last = tracks().length - 1;
    setTrackMenu({
      x: e.clientX,
      y: e.clientY,
      title: track.name,
      items: [
        { label: "Rename", run: () => setRenaming(track.id) },
        {
          label: track.mute ? "Unmute" : "Mute",
          run: () =>
            run({
              cmd: "set_track_mute",
              args: { track: track.id, mute: !track.mute },
            }),
        },
        {
          label: track.solo ? "Unsolo" : "Solo",
          run: () =>
            run({
              cmd: "set_track_solo",
              args: { track: track.id, solo: !track.solo },
            }),
        },
        {
          label: "Move up",
          disabled: i === 0 ? "Already the top track" : undefined,
          run: () =>
            run({ cmd: "move_track", args: { track: track.id, index: i - 1 } }),
        },
        {
          label: "Move down",
          disabled: i === last ? "Already the bottom track" : undefined,
          run: () =>
            run({ cmd: "move_track", args: { track: track.id, index: i + 1 } }),
        },
        {
          label: "Remove track",
          run: () => run({ cmd: "remove_track", args: { track: track.id } }),
        },
      ],
    });
  };

  const onRemoveClick = (track: TrackView) => {
    if (confirmRemove() === track.id) {
      setConfirmRemove(null);
      run({ cmd: "remove_track", args: { track: track.id } });
    } else {
      setConfirmRemove(track.id);
    }
  };

  // Ruler click → seek; ruler drag → one set_loop on release. The preview lives in `drag`
  // (local signal) and shows through the same loop element.
  const onRulerDown = (e: MouseEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    const a = tickAt(el, e.clientX);
    setDrag({ a, b: a });
    const move = (ev: MouseEvent) => {
      setDrag({ a, b: tickAt(el, ev.clientX) });
    };
    const up = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      const b = tickAt(el, ev.clientX);
      setDrag(null);
      const start = snapTick(Math.min(a, b));
      const end = snapTick(Math.max(a, b));
      if (end > start) {
        run({ cmd: "set_loop", args: { start, end } });
      } else {
        // A click: seek to the start of the snap cell under the pointer.
        const g =
          snap() === "off" ? 1 : SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
        props.seek?.(Math.floor(a / g) * g);
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  // Dragging the playhead handle on the ruler scrubs the playhead smoothly
  // without creating a loop region; commits one seek on release.
  const onPlayheadHandleDown = (e: MouseEvent) => {
    if (e.button !== 0 || !rulerEl) return;
    e.preventDefault();
    e.stopPropagation();
    const el = rulerEl;
    setPlayheadScrub(tickAt(el, e.clientX));
    const move = (ev: MouseEvent) => {
      setPlayheadScrub(tickAt(el, ev.clientX));
    };
    const up = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      const t = tickAt(el, ev.clientX);
      setPlayheadScrub(null);
      props.seek?.(t);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  /** The region the loop element shows: the snapped drag preview while
   * dragging, else the mirror's loop_region. */
  const loopShown = (): { start: number; end: number } | null => {
    const d = drag();
    if (d !== null) {
      const start = snapTick(Math.min(d.a, d.b));
      const end = snapTick(Math.max(d.a, d.b));
      return end > start ? { start, end } : null;
    }
    const loop = loopRegion();
    return loop !== null &&
      typeof loop.start === "number" &&
      typeof loop.end === "number" &&
      loop.end > loop.start
      ? loop
      : null;
  };

  /** The track's most recently created pattern: its slots' variants in
   * project.patterns insertion order, last wins. */
  const latestPattern = (trackId: string): string | undefined => {
    const owned = new Set(
      Object.values(slots())
        .filter((s) => s != null && s.track === trackId)
        .flatMap((s) => (Array.isArray(s.variants) ? s.variants : [])),
    );
    const ids = Object.keys(patterns()).filter((p) => owned.has(p));
    return ids[ids.length - 1];
  };

  /** Open the pattern editor that can usefully show this track: Steps
   * when its rows are populated/available, Piano otherwise. The target
   * is a pattern when one exists so both editors open the same content;
   * a patternless track keeps the track id as the focus target. */
  const showTrackEditor = (trackId: string, preferredPattern?: string) => {
    const choice = patternEditorChoice(
      props.context(),
      trackId,
      preferredPattern,
    );
    run({
      cmd: "show",
      args: {
        view: choice.view,
        target: choice.patternId ?? trackId,
      },
    });
  };

  // Double-click empty space on an instrument lane → place a pattern
  // clip at the snapped tick, creating a pattern first when the track
  // has none. Clip elements stopPropagation so this only fires on gaps.
  const onLaneDblClick = async (e: MouseEvent, track: TrackView) => {
    if (!track.instrument || readOnly()) return;
    const start = snapStart(tickAt(e.currentTarget as HTMLElement, e.clientX));
    let pattern = latestPattern(track.id);
    if (pattern === undefined) {
      const r = await props.transport.dispatch({
        cmd: "create_pattern",
        args: { track: track.id },
      });
      if (!r.ok) {
        setError(uiError("create the pattern", r.error));
        return;
      }
      const v = r.value as { pattern_id?: unknown };
      if (typeof v.pattern_id !== "string") {
        setError({
          text: "Couldn't create the pattern — the reply was empty. Try again.",
          detail: "create_pattern returned no pattern id",
        });
        return;
      }
      pattern = v.pattern_id;
    }
    run({
      cmd: "add_pattern_clip",
      args: { track: track.id, pattern, start },
    });
  };

  // Double-click a clip → open its slot's active pattern in the editor
  // that can usefully show it (Steps for populated pad/slice rows,
  // Piano for melodic or otherwise rowless notes).
  const onClipDblClick = (e: MouseEvent, clip: ClipView, track: TrackView) => {
    e.stopPropagation();
    // Audio clips have no pattern to edit.
    if (clip.kind !== "pattern" || clip.slot === undefined) return;
    showTrackEditor(track.id, slotPattern(clip.slot));
  };

  // Double-click a track header → open the useful pattern editor.
  // Rename lives on the header context menu so the gesture is
  // unambiguous; controls never count as header double-clicks.
  const onTrackHeaderDblClick = (e: MouseEvent, track: TrackView) => {
    if (!track.instrument) return;
    const target = e.target;
    if (
      target instanceof HTMLElement &&
      target.closest("button, input, select, textarea") !== null
    ) {
      return;
    }
    e.stopPropagation();
    showTrackEditor(track.id);
  };

  // Clip body press: Alt+click splits at the snapped tick and nothing
  // else; otherwise the press selects (Shift+click toggles, a
  // shift-clicked already-selected clip deselects on release) and
  // starts a move drag. The drag previews every selected clip at the
  // snapped offset and commits ONE move_clips on release — a drag
  // whose snapped delta comes back to zero commits nothing.
  const onClipMouseDown = (e: MouseEvent, clip: ClipView) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    rootEl?.focus();
    if (e.altKey) {
      const lane = (e.currentTarget as HTMLElement).parentElement;
      const at = snapTick(lane !== null ? tickAt(lane, e.clientX) : clip.start);
      if (at > clip.start && at < clip.start + clip.len) {
        run({ cmd: "split_clip", args: { clip: clip.id, at } });
      }
      return;
    }
    const sel = new Set(selected());
    let pendingDeselect: string | null = null;
    if (e.shiftKey) {
      if (sel.has(clip.id)) pendingDeselect = clip.id;
      else {
        sel.add(clip.id);
        setSelected(sel);
      }
    } else if (!sel.has(clip.id)) {
      setSelected(new Set([clip.id]));
    }
    const ids = e.shiftKey ? sel : selected();
    const orig = allClips()
      .filter((c) => ids.has(c.id))
      .map((c) => ({ ...c }));
    const startX = e.clientX;
    const startY = e.clientY;
    const minStart = orig.reduce((m, o) => Math.min(m, o.start), Infinity);
    // Dragging onto another lane moves the clips to that track — only
    // when they all sit on one track, onto a track of the same kind.
    const trackOf = (id: string) =>
      tracks().find((t) => t.clips.some((c) => c.id === id));
    const src = trackOf(clip.id);
    if (src !== undefined) setPasteTrack(src.id);
    const oneTrack = src !== undefined && orig.every((o) => trackOf(o.id) === src);
    const lanes = [
      ...(rootEl?.querySelectorAll<HTMLElement>(".pl-lane-clips[data-track-id]") ?? []),
    ];
    const srcTop =
      lanes.find((l) => l.dataset.trackId === src?.id)?.getBoundingClientRect().top ?? 0;
    let moved = false;
    let delta = 0;
    let dest: string | null = null;
    const move = (ev: MouseEvent) => {
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      if (!moved && Math.max(Math.abs(dx), Math.abs(dy)) < DRAG_PX) return;
      moved = true;
      holdGen++;
      holding = false;
      pendingDeselect = null;
      // Group clamp: no clip may start before tick 0.
      delta = Math.max(-minStart, snapDelta(dx * ticksPerPx()));
      dest = null;
      let lift = 0;
      const lane = oneTrack
        ? lanes.find((l) => {
            const r = l.getBoundingClientRect();
            return ev.clientY >= r.top && ev.clientY < r.bottom;
          })
        : undefined;
      const to = tracks().find((t) => t.id === lane?.dataset.trackId);
      if (lane && to && to.id !== src!.id && to.audio === src!.audio) {
        dest = to.id;
        lift = lane.getBoundingClientRect().top - srcTop;
      }
      setClipPreview(
        Object.fromEntries(
          orig.map((o) => [
            o.id,
            dest === null
              ? { start: o.start + delta }
              : { start: o.start + delta, track: dest, dy: lift },
          ]),
        ),
      );
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (!moved) {
        if (pendingDeselect !== null) {
          const s = new Set(selected());
          s.delete(pendingDeselect);
          setSelected(s);
        }
        return;
      }
      if (delta === 0 && dest === null) return dropClipPreview();
      holdClipPreview();
      run(
        {
          cmd: "move_clips",
          args: {
            clips: orig.map((o) => o.id),
            delta,
            ...(dest === null ? {} : { track: dest }),
          },
        },
        undefined,
        undefined,
        dropClipPreview,
      );
    };
    // Selection above still applies while previewing; the move drag is
    // an edit gesture and stays off.
    if (readOnly()) return;
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  // Edge handle press: previews the trim and commits ONE trim_clip on
  // release — the left edge moves `start` (the end is kept), the right
  // edge sets `len`. The dragged edge snaps to the grid.
  const onEdgeMouseDown = (e: MouseEvent, clip: ClipView, side: "l" | "r") => {
    if (e.button !== 0 || readOnly()) return;
    e.preventDefault();
    e.stopPropagation();
    rootEl?.focus();
    const orig = { ...clip };
    const origEnd = orig.start + orig.len;
    const startX = e.clientX;
    let moved = false;
    let next = { start: orig.start, len: orig.len };
    const move = (ev: MouseEvent) => {
      const dx = ev.clientX - startX;
      if (!moved && Math.abs(dx) < DRAG_PX) return;
      moved = true;
      const dxTicks = dx * ticksPerPx();
      if (side === "r") {
        const end = snapTick(origEnd + dxTicks);
        next = {
          start: orig.start,
          len: Math.max(minClipLen(), end - orig.start),
        };
      } else {
        const bound = Math.max(0, origEnd - minClipLen());
        const start = Math.max(
          0,
          Math.min(snapTick(orig.start + dxTicks), bound),
        );
        next = { start, len: origEnd - start };
      }
      holdGen++;
      holding = false;
      setClipPreview({ [orig.id]: next });
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (!moved) return;
      const args =
        side === "r"
          ? next.len !== orig.len && { clip: orig.id, len: next.len }
          : next.start !== orig.start && { clip: orig.id, start: next.start };
      if (!args) return dropClipPreview();
      holdClipPreview();
      run({ cmd: "trim_clip", args }, undefined, undefined, dropClipPreview);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  // Lower-right corner press on a pattern clip: previews expanding or
  // shrinking the pattern itself (and linked clips matching the old
  // pattern length), committing ONE `set_pattern_length` (with
  // `resize_clips: true`) on release.
  const PATTERN_LEN_MIN = TICKS_PER_STEP;
  const PATTERN_LEN_MAX = 1024 * TICKS_PER_STEP;
  const onPatternEdgeMouseDown = (e: MouseEvent, clip: ClipView) => {
    if (e.button !== 0 || readOnly()) return;
    if (clip.kind !== "pattern" || clip.slot === undefined) return;
    const pid = slotPattern(clip.slot);
    if (pid === undefined) return;
    const oldPatLen = patterns()[pid]?.length_ticks;
    if (typeof oldPatLen !== "number" || oldPatLen <= 0) return;
    e.preventDefault();
    e.stopPropagation();
    rootEl?.focus();
    const orig = { ...clip };
    const origEnd = orig.start + orig.len;
    const startX = e.clientX;
    const linkedSameLen: ClipView[] = [];
    for (const t of tracks()) {
      for (const c of t.clips) {
        if (
          c.id !== orig.id &&
          c.kind === "pattern" &&
          c.slot !== undefined &&
          slotPattern(c.slot) === pid &&
          c.len === oldPatLen
        ) {
          linkedSameLen.push({ ...c });
        }
      }
    }
    let moved = false;
    let nextLen = orig.len;
    const move = (ev: MouseEvent) => {
      const dx = ev.clientX - startX;
      if (!moved && Math.abs(dx) < DRAG_PX) return;
      moved = true;
      const dxTicks = dx * ticksPerPx();
      const targetEnd =
        snap() === "off" ? origEnd + dxTicks : snapTick(origEnd + dxTicks);
      const minLen = Math.max(
        PATTERN_LEN_MIN,
        snap() === "off" ? TICKS_PER_STEP : minClipLen(),
      );
      const rawLen = Math.max(minLen, targetEnd - orig.start);
      nextLen = Math.max(
        PATTERN_LEN_MIN,
        Math.min(
          PATTERN_LEN_MAX,
          Math.round(rawLen / TICKS_PER_STEP) * TICKS_PER_STEP,
        ),
      );
      holdGen++;
      holding = false;
      const previews: Record<string, ClipPreview> = {
        [orig.id]: { start: orig.start, len: nextLen },
      };
      for (const c of linkedSameLen) {
        previews[c.id] = { start: c.start, len: nextLen };
      }
      setClipPreview(previews);
      setPatternLenPreview({ [pid]: nextLen });
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (!moved) return;
      if (nextLen === oldPatLen && nextLen === orig.len) {
        return dropClipPreview();
      }
      holdClipPreview();
      if (orig.len === oldPatLen) {
        run(
          {
            cmd: "set_pattern_length",
            args: {
              pattern: pid,
              length_ticks: nextLen,
              resize_clips: true,
            },
          },
          undefined,
          undefined,
          dropClipPreview,
        );
      } else {
        const t = props.transport;
        void (async () => {
          let inTx = false;
          try {
            const tx = await t.dispatch({
              cmd: "begin_tx",
              args: { label: "Resize pattern" },
            });
            if (!tx.ok) {
              setError(uiError(actionForCmd("set_pattern_length"), tx.error));
              dropClipPreview();
              return;
            }
            inTx = true;
            if (nextLen !== oldPatLen) {
              const r1 = await t.dispatch({
                cmd: "set_pattern_length",
                args: {
                  pattern: pid,
                  length_ticks: nextLen,
                  resize_clips: true,
                },
              });
              if (!r1.ok) {
                setError(
                  uiError(actionForCmd("set_pattern_length"), r1.error),
                );
                dropClipPreview();
                return;
              }
            }
            if (nextLen !== orig.len) {
              const r2 = await t.dispatch({
                cmd: "trim_clip",
                args: { clip: orig.id, len: nextLen },
              });
              if (!r2.ok) {
                setError(uiError(actionForCmd("trim_clip"), r2.error));
                dropClipPreview();
                return;
              }
            }
            setError(null);
          } catch (err) {
            setError(uiError(actionForCmd("set_pattern_length"), err));
            dropClipPreview();
          } finally {
            if (inTx) {
              await t.dispatch({ cmd: "end_tx", args: {} }).catch(() => {});
            }
          }
        })();
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  /** The slot [ ] and Ctrl+Shift+D act on: the first selected pattern
   * clip's slot (timeline order). Audio clips have no slot; an empty
   * or audio-only selection gives undefined → no dispatch. */
  const selectedStackClip = () =>
    selClips().find((c) => c.kind === "pattern" && c.slot !== undefined);
  const selectedStackSlot = () => selectedStackClip()?.slot;

  /** [ / ]: flip the selected clip's slot to the previous / next
   * alternative, wrapping around; lands on the next bar while
   * playing. A single-alternative slot has nowhere to flip to. */
  const flipStack = (dir: -1 | 1) => {
    const slotId = selectedStackSlot();
    if (slotId === undefined) return;
    const s = slots()[slotId];
    const n = Array.isArray(s?.variants) ? s.variants.length : 0;
    const index = flipIndex(
      typeof s?.active === "number" ? s.active : 0,
      dir,
      n,
    );
    if (index === null) return;
    run({
      cmd: "set_active_alternative",
      args: { slot: slotId, index, quantize: "bar" },
    });
  };

  /** Ctrl+Shift+D: copy the slot's active alternative as a new one —
   * made active so it can be edited by hand right away. */
  const duplicateAsAlternative = () => {
    const slotId = selectedStackSlot();
    if (slotId === undefined) return;
    run({
      cmd: "add_alternative",
      args: { slot: slotId, from: "copy_active" },
    });
  };

  /** Shift+D: roll a seeded variation of the selected clip's slot —
   * the roll lands on top of the stack, made active; the popover's
   * strength slider sets how wild it is. */
  const diceStack = () => {
    const clip = selectedStackClip();
    if (clip?.slot === undefined) return;
    run({
      cmd: "dice",
      args: {
        slot: clip.slot,
        clip: clip.id,
        strength: diceStrength(),
        move: "surprise",
      },
    });
  };

  /** Ctrl+D: copies land right after the selection (default delta)
   * and stay linked to the same slots; the copies become selected. */
  const duplicateSelection = () => {
    const ids = selClips().map((c) => c.id);
    if (ids.length === 0) return;
    run({ cmd: "duplicate_clips", args: { clips: ids } }, (r) => {
      const newIds = (r.value as { clip_ids?: unknown }).clip_ids;
      if (Array.isArray(newIds)) {
        setSelected(
          new Set(newIds.filter((i): i is string => typeof i === "string")),
        );
      }
    });
  };

  const copySelection = (cut: boolean) => {
    const ids = selClips().map((c) => c.id);
    if (ids.length > 0) setClipboard({ ids, cut });
  };

  // Paste: the copied (or cut) clips land at the snapped playhead on the
  // last clicked track — a copy is a duplicate_clips, a cut a move_clips.
  const pasteClips = async () => {
    const cb = clipboard();
    if (cb === null) return;
    const clips = allClips().filter((c) => cb.ids.includes(c.id));
    if (clips.length === 0) {
      setClipboard(null);
      setError({
        text: "The copied clips are gone — select clips and copy them again.",
        detail: "none of the clipboard's clip ids exist any more",
      });
      return;
    }
    // A selection spread over tracks pastes onto those same tracks.
    const srcIds = new Set(
      clips.map((c) => tracks().find((t) => t.clips.some((x) => x.id === c.id))?.id),
    );
    const to =
      srcIds.size === 1 ? tracks().find((t) => t.id === pasteTrack()) : undefined;
    if (to !== undefined && clips.some((c) => (c.kind === "audio") !== to.audio)) {
      setError({
        text: to.audio
          ? "Only audio clips go on an audio track — click an instrument track's lane first."
          : "Audio clips only go on audio tracks — click an audio track's lane first.",
        detail: `paste target "${to.name}" does not take these clips`,
      });
      return;
    }
    let ph = 0;
    try {
      const v = await props.transport.query({ query: "get_transport", args: {} });
      const p = (v as { playhead_ticks?: unknown }).playhead_ticks;
      if (typeof p === "number") ph = p;
    } catch (e) {
      setError(uiError("paste the clips", e));
      return;
    }
    const delta = snapTick(ph) - Math.min(...clips.map((c) => c.start));
    const onSelf = to === undefined || srcIds.has(to.id);
    const args = {
      clips: clips.map((c) => c.id),
      // A copy right on top of its original would hide (and double the
      // notes): it lands right after the selection instead, like Duplicate.
      ...(delta === 0 && onSelf && !cb.cut ? {} : { delta }),
      ...(to === undefined ? {} : { track: to.id }),
    };
    if (cb.cut) {
      run({ cmd: "move_clips", args: { ...args, delta } }, () => setClipboard(null));
      return;
    }
    run({ cmd: "duplicate_clips", args }, (r) => {
      const newIds = (r.value as { clip_ids?: unknown }).clip_ids;
      if (Array.isArray(newIds)) {
        setSelected(new Set(newIds.filter((i): i is string => typeof i === "string")));
      }
    });
  };

  const deleteSelection = () => {
    const ids = selClips().map((c) => c.id);
    if (ids.length === 0) return;
    run({ cmd: "delete_clips", args: { clips: ids } });
  };

  /** M / the Mute button: mute every selected clip unless they are all
   * muted already, in which case unmute them. */
  const toggleMuteSelection = () => {
    const clips = selClips();
    if (clips.length === 0) return;
    run({
      cmd: "set_clip_muted",
      args: {
        clips: clips.map((c) => c.id),
        muted: clips.some((c) => !c.muted),
      },
    });
  };

  // The toolbar Split button splits every selected clip at the snapped
  // playhead (Alt+click on a clip splits where you click instead). The
  // playhead is runtime state — one get_transport query per click.
  const splitAtPlayhead = async () => {
    const clips = selClips();
    if (clips.length === 0) return;
    try {
      const v = await props.transport.query({
        query: "get_transport",
        args: {},
      });
      const ph = (v as { playhead_ticks?: unknown }).playhead_ticks;
      const at = snapTick(typeof ph === "number" ? ph : 0);
      const targets = clips.filter((c) => at > c.start && at < c.start + c.len);
      if (targets.length === 0) {
        setError({
          text: "The playhead isn't inside any selected clip — move it first, or Alt+click where you want the split.",
          detail: `the playhead (${snap()}-snapped to tick ${at}) is not inside any selected clip`,
        });
        return;
      }
      for (const c of targets) {
        run({ cmd: "split_clip", args: { clip: c.id, at } });
      }
    } catch (e) {
      setError(uiError("split the clips", e));
    }
  };

  // Ctrl+A with nothing focused yet (app just opened, or after a view
  // switch) selects every clip too; a focused panel keeps its own.
  const onWindowSelectAll = (e: KeyboardEvent) => {
    if (
      !(e.ctrlKey || e.metaKey) ||
      e.shiftKey ||
      e.key.toLowerCase() !== "a"
    ) {
      return;
    }
    const a = document.activeElement;
    if (a !== null && a !== document.body) return;
    e.preventDefault();
    setSelected(new Set(allClips().map((c) => c.id)));
  };
  window.addEventListener("keydown", onWindowSelectAll);
  onCleanup(() => window.removeEventListener("keydown", onWindowSelectAll));

  /** Drag-select (marquee) preview: the rectangle and the clips it
   * covers. View-local; the selection itself commits on release. */
  const [marquee, setMarquee] = createSignal<{
    x: number;
    y: number;
    w: number;
    h: number;
  } | null>(null);
  const [marqueeSel, setMarqueeSel] = createSignal<ReadonlySet<string>>(
    new Set<string>(),
  );

  /** Click on empty lane space clears the clip selection (Shift keeps
   * it); dragging from there draws a marquee that selects every clip it
   * touches, across lanes — Shift adds to the selection. */
  const onLaneMouseDown = (e: MouseEvent) => {
    if (e.button !== 0) return;
    rootEl?.focus();
    setPasteTrack((e.currentTarget as HTMLElement).dataset.trackId ?? null);
    const base = e.shiftKey ? new Set(selected()) : new Set<string>();
    if (!e.shiftKey && selected().size > 0) setSelected(new Set<string>());
    const x0 = e.clientX;
    const y0 = e.clientY;
    let active = false;
    const covered = (ev: MouseEvent) => {
      const l = Math.min(x0, ev.clientX);
      const r = Math.max(x0, ev.clientX);
      const t = Math.min(y0, ev.clientY);
      const b = Math.max(y0, ev.clientY);
      const ids = new Set(base);
      rootEl?.querySelectorAll<HTMLElement>("[data-clip-id]").forEach((el) => {
        const box = el.getBoundingClientRect();
        if (box.left < r && box.right > l && box.top < b && box.bottom > t) {
          ids.add(el.dataset.clipId!);
        }
      });
      return { ids, rect: { x: l, y: t, w: r - l, h: b - t } };
    };
    const move = (ev: MouseEvent) => {
      if (
        !active &&
        Math.max(Math.abs(ev.clientX - x0), Math.abs(ev.clientY - y0)) < DRAG_PX
      ) {
        return;
      }
      active = true;
      ev.preventDefault();
      const c = covered(ev);
      setMarquee(c.rect);
      setMarqueeSel(c.ids);
    };
    const up = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (!active) return;
      setSelected(covered(ev).ids);
      setMarquee(null);
      setMarqueeSel(new Set<string>());
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const editableTarget = (t: EventTarget | null) =>
    t instanceof HTMLElement &&
    (t instanceof HTMLInputElement ||
      t instanceof HTMLTextAreaElement ||
      t instanceof HTMLSelectElement ||
      t.isContentEditable);

  // Clip keys live on the playlist root so they don't fight the app's
  // global keys: handled keys stop here (M is a piano note up top).
  const onKeyDown = (e: KeyboardEvent) => {
    if (editableTarget(e.target)) return;
    if (
      (e.ctrlKey || e.metaKey) &&
      !e.shiftKey &&
      e.key.toLowerCase() === "a"
    ) {
      e.preventDefault();
      e.stopPropagation();
      setSelected(new Set(allClips().map((c) => c.id)));
      return;
    }
    if (
      (e.key === "Delete" || e.key === "Backspace") &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      if (selected().size === 0) return;
      e.preventDefault();
      e.stopPropagation();
      deleteSelection();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey) {
      const k = e.key.toLowerCase();
      if ((k === "c" || k === "x") && selected().size > 0) {
        e.preventDefault();
        e.stopPropagation();
        copySelection(k === "x");
        return;
      }
      if (k === "v" && clipboard() !== null) {
        e.preventDefault();
        e.stopPropagation();
        void pasteClips();
        return;
      }
    }
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "d") {
      if (selectedStackSlot() === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      duplicateAsAlternative();
      return;
    }
    if (
      e.shiftKey &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey &&
      e.key.toLowerCase() === "d"
    ) {
      if (selectedStackSlot() === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      diceStack();
      return;
    }
    if (
      (e.ctrlKey || e.metaKey) &&
      !e.shiftKey &&
      e.key.toLowerCase() === "d"
    ) {
      e.preventDefault();
      e.stopPropagation();
      duplicateSelection();
      return;
    }
    if (
      (e.key === "[" || e.key === "]") &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      if (selectedStackSlot() === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      flipStack(e.key === "]" ? 1 : -1);
      return;
    }
    if (
      (e.key === "m" || e.key === "M") &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      if (selected().size === 0) return;
      e.preventDefault();
      e.stopPropagation();
      toggleMuteSelection();
    }
  };

  const px = (ticks: number) => `${ticks / ticksPerPx()}px`;

  // Zoom keeps the point under the pointer (or the view's left edge) in place.
  let scrollEl: HTMLDivElement | undefined;
  const zoomX = (factor: number, clientX?: number) => {
    const el = scrollEl;
    const next = Math.min(
      PX_PER_BAR_MAX,
      Math.max(PX_PER_BAR_MIN, pxPerBar() * factor),
    );
    if (el === undefined) return void setPxPerBar(next);
    const offset =
      clientX === undefined
        ? LANE_HEAD_PX
        : Math.max(LANE_HEAD_PX, clientX - el.getBoundingClientRect().left);
    const tick = (el.scrollLeft + offset - LANE_HEAD_PX) * ticksPerPx();
    setPxPerBar(next);
    el.scrollLeft = tick / ticksPerPx() + LANE_HEAD_PX - offset;
  };
  const zoomY = (factor: number) =>
    setLaneH((h) =>
      Math.round(Math.min(LANE_H_MAX, Math.max(LANE_H_MIN, h * factor))),
    );
  onMount(() => {
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.altKey) return;
      e.preventDefault(); // Ctrl+wheel would zoom the whole webview
      const up = (e.deltaY || e.deltaX) < 0;
      if (e.ctrlKey) zoomX(up ? 1.25 : 1 / 1.25, e.clientX);
      else zoomY(up ? 1.15 : 1 / 1.15);
    };
    scrollEl?.addEventListener("wheel", onWheel, { passive: false });
    onCleanup(() => scrollEl?.removeEventListener("wheel", onWheel));
  });

  return (
    <div
      ref={rootEl}
      class="playlist"
      data-testid="playlist"
      data-ticks-per-px={ticksPerPx()}
      style={{
        "--pl-lane-h": `${laneH()}px`,
        "--pl-bar-px": `${pxPerBar()}px`,
      }}
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <div class="pl-toolbar">
        <label class="pl-field">
          Snap
          <select
            data-testid="playlist-snap"
            value={snap()}
            title="Snap grid for ruler drags, clip moves, trims, splits and placement: bar, beat, step, or off."
            onChange={(e) => setSnap(e.currentTarget.value as SnapMode)}
          >
            <option value="bar">Bar</option>
            <option value="beat">Beat</option>
            <option value="step">Step</option>
            <option value="off">Off</option>
          </select>
        </label>
        <span class="pl-zoom" role="group" aria-label="Zoom">
          <button
            type="button"
            class="icon-btn"
            data-testid="playlist-zoom-out"
            aria-label="Zoom out"
            disabled={pxPerBar() <= PX_PER_BAR_MIN}
            title="Zoom out: see more bars (Ctrl+mouse wheel)."
            onClick={() => zoomX(1 / 1.5)}
          >
            <ZoomOut />
          </button>
          <button
            type="button"
            class="icon-btn"
            data-testid="playlist-zoom-in"
            aria-label="Zoom in"
            disabled={pxPerBar() >= PX_PER_BAR_MAX}
            title="Zoom in: wider bars for finer edits (Ctrl+mouse wheel)."
            onClick={() => zoomX(1.5)}
          >
            <ZoomIn />
          </button>
          <button
            type="button"
            class="icon-btn"
            data-testid="playlist-rows-shorter"
            aria-label="Shorter tracks"
            disabled={laneH() <= LANE_H_MIN}
            title="Shorter tracks: fit more on screen (Alt+mouse wheel)."
            onClick={() => zoomY(1 / 1.25)}
          >
            <FoldVertical />
          </button>
          <button
            type="button"
            class="icon-btn"
            data-testid="playlist-rows-taller"
            aria-label="Taller tracks"
            disabled={laneH() >= LANE_H_MAX}
            title="Taller tracks: bigger waveforms and clips (Alt+mouse wheel)."
            onClick={() => zoomY(1.25)}
          >
            <UnfoldVertical />
          </button>
        </span>
        <button
          type="button"
          data-testid="playlist-energy-toggle"
          aria-pressed={energyShown()}
          title="Show or hide the energy lane: draw how intense the song should be, then Fill builds an arranged branch from it."
          onClick={toggleEnergy}
        >
          <Activity />
          Energy
        </button>
        <span class="pl-actions" data-testid="playlist-clip-actions">
          <button
            type="button"
            data-testid="clip-split"
            disabled={selClips().length === 0}
            title="Split the selected clips at the playhead (Alt+click a clip to split where you click)."
            onClick={() => void splitAtPlayhead()}
          >
            <Scissors />
            Split
          </button>
          <button
            type="button"
            data-testid="clip-mute"
            disabled={selClips().length === 0}
            aria-pressed={
              selClips().length > 0 && selClips().every((c) => c.muted)
            }
            title="Mute or unmute the selected clips (M)."
            onClick={toggleMuteSelection}
          >
            <VolumeX />
            Mute
          </button>
          <button
            type="button"
            data-testid="clip-duplicate"
            disabled={selClips().length === 0}
            title="Duplicate the selected clips right after themselves (Ctrl+D); copies stay linked to the same pattern stack."
            onClick={duplicateSelection}
          >
            <Copy />
            Duplicate
          </button>
          <button
            type="button"
            data-testid="clip-copy"
            aria-label="Copy"
            disabled={selClips().length === 0}
            title="Copy the selected clips (Ctrl+C; Ctrl+X cuts them so Paste moves them), then click a track's lane and Paste. To move clips to another track, you can also drag them onto its lane."
            onClick={() => copySelection(false)}
          >
            <ClipboardCopy />
          </button>
          <button
            type="button"
            data-testid="clip-paste"
            aria-label="Paste"
            disabled={clipboard() === null}
            title={`Paste at the playhead on ${
              tracks().find((t) => t.id === pasteTrack())?.name ??
              "the clips' own track"
            } (Ctrl+V). Click a track's lane first to choose where.`}
            onClick={() => void pasteClips()}
          >
            <ClipboardPaste />
          </button>
          <button
            type="button"
            data-testid="clip-delete"
            disabled={selClips().length === 0}
            title="Delete the selected clips (Del)."
            onClick={deleteSelection}
          >
            <Trash2 />
            Delete
          </button>
          <button
            type="button"
            data-testid="clip-make-unique"
            disabled={makeUniqueClip() === undefined}
            title="Give this clip its own copy of the pattern stack — editing it no longer changes the clips it was linked to."
            onClick={() => {
              const c = makeUniqueClip();
              if (c !== undefined) {
                run({ cmd: "make_slot_unique", args: { clip: c.id } });
              }
            }}
          >
            <Unlink />
            Make unique
          </button>
        </span>
        <Show when={loopRegion() !== null}>
          <button
            type="button"
            data-testid="duplicate-loop-range"
            disabled={readOnly()}
            title="Copy every clip inside the loop region right after it (linked to the same pattern stacks)."
            onClick={() => {
              const loop = loopRegion();
              if (loop !== null) {
                run({
                  cmd: "duplicate_range",
                  args: { start: loop.start, end: loop.end, to: loop.end },
                });
              }
            }}
          >
            <Copy />
            Duplicate loop range
          </button>
        </Show>
      </div>
      <Show when={marquee()} keyed>
        {(m) => (
          <div
            class="pl-marquee"
            data-testid="playlist-marquee"
            style={{
              left: `${m.x}px`,
              top: `${m.y}px`,
              width: `${m.w}px`,
              height: `${m.h}px`,
            }}
          />
        )}
      </Show>
      <div class="pl-scroll" ref={scrollEl}>
        <div
          class="pl-timeline"
          style={{ width: `${LANE_HEAD_PX + totalTicks() / ticksPerPx()}px` }}
        >
          <div class="pl-ruler-row">
            <div class="pl-ruler-corner" />
            <div
              class="pl-ruler"
              ref={rulerEl}
              data-testid="playlist-ruler"
              title="Bar ruler — click to move the playhead (Stop returns there), drag to set the loop region, or drag the playhead handle to scrub."
              onMouseDown={onRulerDown}
            >
              <For each={barIndexes()}>
                {(bar) => (
                  <span
                    class="pl-ruler-bar"
                    classList={{ "bar-1": bar % 4 === 0 }}
                    style={{ left: px(bar * TICKS_PER_BAR) }}
                  >
                    {bar + 1}
                  </span>
                )}
              </For>
              <Show when={loopShown() !== null}>
                <div
                  class="pl-loop"
                  data-testid="playlist-loop"
                  data-preview={drag() !== null ? "" : undefined}
                  style={{
                    left: px(loopShown()!.start),
                    width: px(loopShown()!.end - loopShown()!.start),
                  }}
                  title="Transport loop region."
                />
              </Show>
            </div>
          </div>
          <Show when={props.playhead}>
            <div
              class="pl-playhead"
              data-testid="playlist-playhead"
              style={{
                left: `${LANE_HEAD_PX + (playheadScrub() ?? props.playhead!()) / ticksPerPx()}px`,
              }}
            >
              <div
                class="pl-playhead-handle"
                data-testid="playlist-playhead-handle"
                title="Drag to scrub the playhead."
                onMouseDown={onPlayheadHandleDown}
              />
            </div>
          </Show>
          <Show when={energyShown()}>
            <div class="pl-auto-row pl-energy" data-testid="energy-lane">
              <div class="pl-auto-head">
                <span
                  class="pl-auto-name pl-energy-name"
                  title="Energy curve 0–1: draw where the song should be intense. Used by Fill from curve."
                >
                  <span class="pl-energy-dot" aria-hidden="true" />
                  energy
                </span>
                <button
                  type="button"
                  class="pl-auto-fill pl-energy-fill-btn"
                  data-testid="energy-fill"
                  disabled={fillUnavailableReason() !== null}
                  title={
                    fillUnavailableReason() ??
                    "Fill from curve: builds a NEW branch where high-energy sections get more tracks (drums → bass → chords → lead → fx). Your current arrangement is untouched."
                  }
                  onClick={fillFromCurve}
                >
                  + Fill Branch
                </button>
              </div>
              <div class="pl-auto-area">
                <Show when={energyPoints().length === 0}>
                  <span class="pl-energy-empty" data-testid="energy-empty-hint">
                    Draw the song's intensity here — Fill turns it into a new
                    arranged branch.
                  </span>
                </Show>
                <AutomationLane
                  transport={props.transport}
                  laneId="energy"
                  points={energyPoints}
                  min={0}
                  max={1}
                  label="energy"
                  widthTicks={totalTicks}
                  ticksPerPx={ticksPerPx()}
                  snapTick={snapTick}
                  readOnly={readOnly}
                  onError={setError}
                  onCommit={(pts) =>
                    run({
                      cmd: "set_energy_points",
                      args: {
                        points: pts.map((p) => ({
                          tick: p.ticks,
                          value: p.value,
                        })),
                      },
                    })
                  }
                />
              </div>
            </div>
          </Show>
          <div class="pl-sections" data-testid="playlist-sections">
            <div class="pl-lane-head pl-sections-head">
              <button
                type="button"
                class="pl-add-section"
                data-testid="playlist-add-section"
                title="Add a section label over the timeline — covers the loop region when one is set, else the bar under the playhead (1 bar)."
                onClick={() => void addSection()}
              >
                <Plus />
                Section
              </button>
            </div>
            <div class="pl-sections-strip">
              <For each={sections()}>
                {(section) => (
                  <div
                    class="pl-section"
                    data-testid={`playlist-section-${section.id}`}
                    data-start={section.start}
                    data-end={section.end}
                    style={{
                      left: px(section.start),
                      width: px(section.end - section.start),
                    }}
                    title={`Section "${section.name}" — click to loop this range; double-click the name to rename it.`}
                    onClick={() =>
                      run({
                        cmd: "set_loop",
                        args: { start: section.start, end: section.end },
                      })
                    }
                  >
                    <Show
                      when={renamingSection() === section.id}
                      fallback={
                        <span
                          class="pl-section-name"
                          onDblClick={(e) => {
                            e.stopPropagation();
                            setRenamingSection(section.id);
                          }}
                        >
                          {section.name}
                        </span>
                      }
                    >
                      <input
                        type="text"
                        class="pl-section-input"
                        data-testid={`playlist-section-${section.id}-rename`}
                        value={section.name}
                        title="Type the new section name — Enter commits it, Esc cancels."
                        // The ref runs before the Show inserts the
                        // input — focus on a detached element is a
                        // no-op, so it waits a microtask.
                        ref={(el) => {
                          queueMicrotask(() => {
                            el.focus();
                            el.select();
                          });
                        }}
                        onClick={(e) => e.stopPropagation()}
                        onMouseDown={(e) => e.stopPropagation()}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            commitSectionRename(section, e.currentTarget);
                          } else if (e.key === "Escape") {
                            cancelSectionRename(section.id);
                          }
                        }}
                        onBlur={(e) =>
                          commitSectionRename(section, e.currentTarget)
                        }
                      />
                    </Show>
                    <button
                      type="button"
                      class="pl-section-remove"
                      data-testid={`playlist-section-${section.id}-remove`}
                      title={`Remove section "${section.name}".`}
                      onClick={(e) => {
                        e.stopPropagation();
                        run({
                          cmd: "remove_section",
                          args: { section: section.id },
                        });
                      }}
                    >
                      ×
                    </button>
                  </div>
                )}
              </For>
            </div>
          </div>
          <ContextMenu menu={trackMenu} onClose={() => setTrackMenu(null)} />
          <For each={tracks()}>
            {(track, index) => (
              <div class="pl-track" data-testid={`playlist-track-${track.id}`}>
                <div
                  class="pl-lane"
                  classList={{
                    dimmed: track.mute || (anySolo() && !track.solo),
                  }}
                  data-testid={`playlist-lane-${track.id}`}
                >
                  <div
                    class="pl-lane-head"
                    data-testid={`track-header-${track.id}`}
                    data-selected={focusedTrack() === track.id ? "" : undefined}
                    title="Click to select this track: the Instrument panel, Steps and Piano follow it. Double-click to open its pattern in Steps or Piano — whichever can show its notes."
                    style={{
                      "--track-accent": `var(--track-${track.color + 1})`,
                      "box-shadow":
                        (peerSels().get(track.id) ?? []).length > 0
                          ? [
                              focusedTrack() === track.id
                                ? `inset 3px 0 0 var(--track-${track.color + 1})`
                                : undefined,
                              peerRings(peerSels().get(track.id) ?? []),
                            ]
                              .filter((s): s is string => s !== undefined)
                              .join(", ")
                          : undefined,
                    }}
                    onContextMenu={(e) =>
                      renaming() !== track.id &&
                      onTrackContextMenu(e, track, index())
                    }
                    onDblClick={(e) => onTrackHeaderDblClick(e, track)}
                    onClick={() =>
                      focusedTrack() !== track.id &&
                      void focusTrack(
                        props.transport,
                        props.context(),
                        track.id,
                      )
                    }
                  >
                    <For each={peerTagAt().get(track.id) ?? []}>
                      {(p, i) =>
                        peerTag(
                          p,
                          `playlist-peer-tag-track-${track.id}`,
                          "r",
                          i(),
                        )
                      }
                    </For>
                    <Show when={hostFlash([track.id])} keyed>
                      {(f) => (
                        <FlashRing
                          flash={f}
                          testid={`playlist-flash-track-${track.id}`}
                          tag={flashTags().has(`track-${track.id}`)}
                          tagTestid={`playlist-flash-tag-track-${track.id}`}
                          // Bottom-right: the header's name and role
                          // text sit top and bottom-left; this corner
                          // holds only icon buttons.
                          tagStyle={{
                            top: "auto",
                            left: "auto",
                            bottom: "0",
                            right: "0",
                          }}
                        />
                      )}
                    </Show>
                    <div class="pl-head-row">
                      <button
                        type="button"
                        class="pl-swatch"
                        data-testid={`track-color-${track.id}`}
                        data-color={track.color}
                        style={{
                          background: `var(--track-${track.color + 1})`,
                        }}
                        aria-expanded={paletteFor() === track.id}
                        aria-label={`${track.name} color`}
                        title="Track color — click to open the palette row, then pick a color."
                        onClick={() =>
                          setPaletteFor(
                            paletteFor() === track.id ? null : track.id,
                          )
                        }
                      />
                      <Show
                        when={renaming() === track.id}
                        fallback={
                          <span
                            class="pl-lane-name"
                            data-testid={`track-name-${track.id}`}
                            title={`Track ${track.name} — double-click to open Steps or Piano. To rename, right-click the track header and choose Rename.`}
                            onDblClick={(e) => {
                              e.stopPropagation();
                              showTrackEditor(track.id);
                            }}
                          >
                            {track.name}
                          </span>
                        }
                      >
                        <input
                          type="text"
                          class="pl-name-input"
                          data-testid={`track-name-${track.id}`}
                          value={track.name}
                          title="Type the new track name — Enter commits it, Esc cancels."
                          // The ref runs before the Show inserts the
                          // input — focus on a detached element is a
                          // no-op, so it waits a microtask.
                          ref={(el) => {
                            queueMicrotask(() => {
                              el.focus();
                              el.select();
                            });
                          }}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") {
                              commitRename(track, e.currentTarget);
                            } else if (e.key === "Escape") {
                              cancelRename(track.id);
                            }
                          }}
                          onBlur={(e) => commitRename(track, e.currentTarget)}
                        />
                      </Show>
                      <button
                        type="button"
                        class="pl-flag"
                        data-testid={`track-mute-${track.id}`}
                        aria-pressed={track.mute}
                        title="Mute this track — it stays silent until unmuted."
                        onClick={() =>
                          run({
                            cmd: "set_track_mute",
                            args: { track: track.id, mute: !track.mute },
                          })
                        }
                      >
                        M
                      </button>
                      <button
                        type="button"
                        class="pl-flag"
                        data-testid={`track-solo-${track.id}`}
                        aria-pressed={track.solo}
                        title="Solo this track — while any track is soloed, only soloed tracks are heard."
                        onClick={() =>
                          run({
                            cmd: "set_track_solo",
                            args: { track: track.id, solo: !track.solo },
                          })
                        }
                      >
                        S
                      </button>
                      <Show when={track.audio}>
                        <button
                          type="button"
                          class="pl-flag pl-arm"
                          data-testid={`track-arm-${track.id}`}
                          aria-label={`Arm ${track.name}`}
                          aria-pressed={track.arm}
                          title="Arm this track for recording — Rec or R then records onto it."
                          onClick={() =>
                            run({
                              cmd: "set_track_arm",
                              args: { track: track.id, arm: !track.arm },
                            })
                          }
                        >
                          ●
                        </button>
                        <button
                          type="button"
                          class="pl-flag"
                          data-testid={`track-monitor-${track.id}`}
                          aria-label={`Monitor ${track.name}`}
                          aria-pressed={track.monitor}
                          title="Monitor this track's input — hear the armed source while recording."
                          onClick={() =>
                            run({
                              cmd: "set_track_monitor",
                              args: {
                                track: track.id,
                                monitor: !track.monitor,
                              },
                            })
                          }
                        >
                          I
                        </button>
                      </Show>
                    </div>
                    <div class="pl-head-row">
                      <select
                        class="pl-role"
                        data-testid={`track-role-${track.id}`}
                        value={track.role}
                        title="Track role — arrange helpers and taste use it (drums, bass, chords, lead, fx, vocal, other)."
                        onChange={(e) =>
                          run({
                            cmd: "set_track_role",
                            args: {
                              track: track.id,
                              role: e.currentTarget.value,
                            },
                          })
                        }
                      >
                        <For each={TRACK_ROLES}>
                          {(r) => <option value={r}>{r}</option>}
                        </For>
                      </select>
                      <span class="pl-move">
                        <button
                          type="button"
                          class="pl-head-btn"
                          data-testid={`track-up-${track.id}`}
                          disabled={index() === 0}
                          aria-label={`Move ${track.name} up`}
                          title="Move this track up one lane."
                          onClick={() =>
                            run({
                              cmd: "move_track",
                              args: { track: track.id, index: index() - 1 },
                            })
                          }
                        >
                          <ChevronUp />
                        </button>
                        <button
                          type="button"
                          class="pl-head-btn"
                          data-testid={`track-down-${track.id}`}
                          disabled={index() === tracks().length - 1}
                          aria-label={`Move ${track.name} down`}
                          title="Move this track down one lane."
                          onClick={() =>
                            run({
                              cmd: "move_track",
                              args: { track: track.id, index: index() + 1 },
                            })
                          }
                        >
                          <ChevronDown />
                        </button>
                      </span>
                      <button
                        type="button"
                        class="pl-remove"
                        classList={{ confirm: confirmRemove() === track.id }}
                        data-testid={`track-remove-${track.id}`}
                        title={
                          confirmRemove() === track.id
                            ? "Click again to remove this track and its clips (one undo step)."
                            : "Remove this track — asks for a second click before removing."
                        }
                        aria-label={
                          confirmRemove() === track.id
                            ? "Sure?"
                            : `Remove ${track.name}`
                        }
                        onClick={() => onRemoveClick(track)}
                      >
                        {confirmRemove() === track.id ? "Sure?" : <Trash2 />}
                      </button>
                      <button
                        type="button"
                        class="pl-add-lane"
                        data-testid={`track-add-lane-${track.id}`}
                        aria-label="Add Automation lane"
                        aria-expanded={lanePickerFor() === track.id}
                        title="Add an automation lane to this track — pick which parameter it drives."
                        onClick={() =>
                          setLanePickerFor(
                            lanePickerFor() === track.id ? null : track.id,
                          )
                        }
                      >
                        <Plus />
                      </button>
                    </div>
                    <Show when={lanePickerFor() === track.id}>
                      <div
                        class="pl-lane-picker"
                        data-testid={`track-lane-picker-${track.id}`}
                      >
                        <For each={lanePickerTargets(track)}>
                          {(t) => (
                            <button
                              type="button"
                              class="pl-lane-target"
                              data-testid={`lane-target-${track.id}-${t.testid}`}
                              title={`Automate ${t.label} (${t.min} to ${t.max}) — adds a lane under the track.`}
                              onClick={() => {
                                setLanePickerFor(null);
                                run({
                                  cmd: "add_automation_lane",
                                  args: { track: track.id, target: t.target },
                                });
                              }}
                            >
                              {t.label}
                            </button>
                          )}
                        </For>
                        <Show when={lanePickerTargets(track).length === 0}>
                          <span class="pl-lane-picker-empty">
                            Every automatable target already has a lane.
                          </span>
                        </Show>
                      </div>
                    </Show>
                    <Show when={paletteFor() === track.id}>
                      <div
                        class="pl-palette"
                        data-testid={`track-palette-${track.id}`}
                      >
                        <For each={PALETTE}>
                          {(c) => (
                            <button
                              type="button"
                              class="pl-swatch"
                              data-testid={`track-palette-${track.id}-${c}`}
                              style={{ background: `var(--track-${c + 1})` }}
                              aria-pressed={track.color === c}
                              aria-label={`Palette color ${c + 1}`}
                              title={`Set the track's color to palette color ${c + 1}.`}
                              onClick={() => {
                                setPaletteFor(null);
                                run({
                                  cmd: "set_track_color",
                                  args: { track: track.id, color: c },
                                });
                              }}
                            />
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                  <div
                    class="pl-lane-clips"
                    data-track-id={track.id}
                    title={
                      track.instrument
                        ? "Double-click to place the track's latest pattern as a clip; click a clip to select it, drag it to move (onto another track's lane to move it there), drag an edge to trim. Drag on empty space to select several clips; Ctrl+A selects all."
                        : undefined
                    }
                    onMouseDown={onLaneMouseDown}
                    onDblClick={(e) => onLaneDblClick(e, track)}
                  >
                    <For each={track.clips}>
                      {(clip) => {
                        // The mirror clip with any in-flight gesture
                        // preview applied — the box the pointer is
                        // dragging, not committed state.
                        const pv = () => {
                          const p = clipPreview()[clip.id];
                          return p && !landed(clip, track.id, p) ? p : undefined;
                        };
                        const shown = () => ({ ...clip, ...pv() });
                        return (
                          <div
                            class="pl-clip"
                            classList={{
                              muted: clip.muted,
                              cut:
                                clipboard()?.cut === true &&
                                clipboard()!.ids.includes(clip.id),
                              selected:
                                selected().has(clip.id) ||
                                marqueeSel().has(clip.id),
                            }}
                            data-testid={`playlist-clip-${clip.id}`}
                            data-clip-id={clip.id}
                            data-start={clip.start}
                            data-len={clip.len}
                            data-kind={clip.kind}
                            data-slot={clip.slot}
                            data-preview={pv() !== undefined ? "" : undefined}
                            aria-selected={selected().has(clip.id)}
                            style={{
                              "--clip-color": `var(--track-${track.color + 1})`,
                              left: px(shown().start),
                              width: px(shown().len),
                              transform: pv()?.dy
                                ? `translateY(${pv()!.dy}px)`
                                : undefined,
                              "box-shadow":
                                clipPeers(clip).length > 0
                                  ? peerRings(clipPeers(clip))
                                  : undefined,
                            }}
                            title={
                              clip.kind === "audio"
                                ? `${clipName(clip)} — audio clip: click to select, drag to move (also onto another audio track), drag an edge to trim, Alt+click to split.`
                                : `${clipName(clip)} — click to select, drag to move (also onto another track), drag upper-right to loop/trim, lower-right to resize pattern, Alt+click to split, double-click to edit in Steps or Piano.`
                            }
                            onMouseDown={(e) => onClipMouseDown(e, clip)}
                            onDblClick={(e) => onClipDblClick(e, clip, track)}
                            onContextMenu={(e) => onClipContextMenu(e, clip)}
                          >
                            <span class="pl-clip-name">{clipName(clip)}</span>
                            <Show when={hostFlash(clipFlashIds(clip))} keyed>
                              {(f) => (
                                <FlashRing
                                  flash={f}
                                  testid={`playlist-flash-clip-${clip.id}`}
                                  tag={flashTags().has(`clip-${clip.id}`)}
                                  tagTestid={`playlist-flash-tag-${clip.id}`}
                                  // Bottom edge: the clip name sits on
                                  // top, so the tag goes below it.
                                  tagStyle={{
                                    top: "auto",
                                    bottom: "0",
                                  }}
                                />
                              )}
                            </Show>
                            <For
                              each={
                                clip.slot !== undefined
                                  ? (peerTagAt().get(clip.slot) ?? [])
                                  : []
                              }
                            >
                              {(p, i) =>
                                peerTag(
                                  p,
                                  `playlist-peer-tag-${clip.id}`,
                                  "l",
                                  i(),
                                )
                              }
                            </For>
                            <Show
                              when={
                                clip.kind === "pattern" &&
                                clip.slot !== undefined
                              }
                            >
                              <ClipNotes
                                context={props.context}
                                slotId={clip.slot ?? ""}
                                lenTicks={() => shown().len}
                                offsetTicks={clip.offset ?? 0}
                                patternLenOverride={() => {
                                  const pid =
                                    clip.slot !== undefined
                                      ? slotPattern(clip.slot)
                                      : undefined;
                                  return pid !== undefined
                                    ? patternLenPreview()[pid]
                                    : undefined;
                                }}
                              />
                            </Show>
                            <Show
                              when={
                                clip.kind === "audio" &&
                                clip.audio !== undefined
                              }
                            >
                              <ClipWave
                                transport={props.transport}
                                clipId={clip.id}
                                audio={clip.audio ?? ""}
                                audioHash={() => audioHash(clip.audio)}
                                srcOffsetSec={clip.srcOffsetSec ?? 0}
                                lenTicks={() => shown().len}
                                tempoBpm={tempo}
                                fileSeconds={() => audioSeconds(clip.audio)}
                              />
                            </Show>
                            <Show when={isLinked(clip)}>
                              <span
                                class="pl-clip-link"
                                data-testid={`playlist-clip-${clip.id}-link`}
                                title="Linked — this clip shares its pattern stack with other clips; Make unique forks it."
                              >
                                ⇄
                              </span>
                            </Show>
                            <Show when={stackCount(clip) >= 1}>
                              <button
                                type="button"
                                class="pl-clip-stack"
                                classList={{
                                  "above-take": (clip.takes ?? 0) >= 2,
                                }}
                                data-stack-badge
                                data-testid={`playlist-clip-${clip.id}-stack`}
                                title={
                                  stackCount(clip) > 1
                                    ? `${stackCount(clip)} alternatives — click to list them; flip with [ and ].`
                                    : "1 alternative — click to roll the dice or list alternatives (Shift+D rolls one)."
                                }
                                aria-label={
                                  stackCount(clip) > 1
                                    ? undefined
                                    : "1 alternative — roll the dice or list alternatives"
                                }
                                onMouseDown={(e) => {
                                  e.stopPropagation();
                                  rootEl?.focus();
                                  setSelected(new Set([clip.id]));
                                }}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setStackFor(
                                    stackFor() === clip.id ? null : clip.id,
                                  );
                                }}
                              >
                                {stackCount(clip) > 1 ? (
                                  stackCount(clip)
                                ) : (
                                  <Dices />
                                )}
                              </button>
                            </Show>
                            <Show
                              when={
                                clip.kind === "audio" && (clip.takes ?? 0) >= 2
                              }
                            >
                              <span
                                class="pl-clip-take"
                                data-testid={`playlist-clip-${clip.id}-take`}
                                title={`${clip.takes} takes stacked — take ${(clip.activeTake ?? 0) + 1} of ${clip.takes} plays; pick another in the toolbar.`}
                              >
                                take {(clip.activeTake ?? 0) + 1}/{clip.takes}
                              </span>
                            </Show>
                            <For each={loopMarks(shown())}>
                              {(mark) => (
                                <span
                                  class="pl-loop-mark"
                                  style={{ left: px(mark) }}
                                />
                              )}
                            </For>
                            <span
                              class="pl-clip-edge edge-l"
                              data-testid={`playlist-clip-${clip.id}-edge-l`}
                              title="Trim the clip's left edge — drag to move the start; kept notes keep their timing."
                              onMouseDown={(e) => onEdgeMouseDown(e, clip, "l")}
                            />
                            <Show
                              when={
                                clip.kind === "pattern" &&
                                clip.slot !== undefined
                              }
                              fallback={
                                <span
                                  class="pl-clip-edge edge-r"
                                  data-testid={`playlist-clip-${clip.id}-edge-r`}
                                  title="Trim the clip's right edge — drag to change the length."
                                  onMouseDown={(e) =>
                                    onEdgeMouseDown(e, clip, "r")
                                  }
                                />
                              }
                            >
                              <span
                                class="pl-clip-edge edge-r edge-r-upper"
                                data-testid={`playlist-clip-${clip.id}-edge-r`}
                                title="Loop / trim clip (upper-right) — drag to change clip length; the pattern loops past its end."
                                onMouseDown={(e) =>
                                  onEdgeMouseDown(e, clip, "r")
                                }
                              />
                              <span
                                class="pl-clip-edge edge-r-pattern"
                                data-testid={`playlist-clip-${clip.id}-edge-r-pattern`}
                                title="Resize pattern length (lower-right) — drag to expand or shrink the pattern itself (and its linked clips)."
                                onMouseDown={(e) =>
                                  onPatternEdgeMouseDown(e, clip)
                                }
                              />
                            </Show>
                          </div>
                        );
                      }}
                    </For>
                    <Show
                      when={track.clips.find(
                        (c) =>
                          c.id === stackFor() &&
                          c.kind === "pattern" &&
                          c.slot !== undefined,
                      )}
                    >
                      {(clip) => (
                        <StackPopover
                          transport={props.transport}
                          context={props.context}
                          slotId={clip().slot ?? ""}
                          clipId={clip().id}
                          leftPx={clip().start / ticksPerPx()}
                          onClose={() => setStackFor(null)}
                          onError={setError}
                        />
                      )}
                    </Show>
                    <Show
                      when={track.clips.find(
                        (c) => c.id === clipMenuFor() && c.kind === "audio",
                      )}
                    >
                      {(clip) => (
                        <ClipMenu
                          clipId={clip().id}
                          onSplitStems={() => {
                            // Grab the clip BEFORE closing — the Show's
                            // render-prop accessor goes stale once its
                            // `when` clears.
                            const c = clip();
                            setClipMenuFor(null);
                            startStemSplit(c);
                          }}
                          onTranscribe={() => {
                            const c = clip();
                            setClipMenuFor(null);
                            void transcribeClip(c);
                          }}
                          onResynthesize={() => {
                            const c = clip();
                            setClipMenuFor(null);
                            void resynthesizeClip(c);
                          }}
                          onResynthInstrument={() => {
                            const c = clip();
                            setClipMenuFor(null);
                            void makeResynthInstrument(c);
                          }}
                          onReplaceFile={() => {
                            const aid = clip().audio;
                            setClipMenuFor(null);
                            onReplaceAudioClick(aid);
                          }}
                          onClose={() => setClipMenuFor(null)}
                        />
                      )}
                    </Show>
                  </div>
                </div>
                <For each={track.lanes}>
                  {(lane) => {
                    // The target's value range resolves once its
                    // param table lands; a dangling target (removed
                    // effect/return/instrument) hides the lane.
                    const range = () => laneRangeFor(track, lane.target);
                    const label = () => laneTargetLabel(track, lane.target);
                    return (
                      <Show when={range() !== null}>
                        <div class="pl-auto-row">
                          <div class="pl-auto-head">
                            <span
                              class="pl-auto-name"
                              title={`${label()} automation — values ${range()![0]} to ${range()![1]}.`}
                            >
                              {label()}
                            </span>
                            <button
                              type="button"
                              class="pl-auto-remove"
                              data-testid={`lane-remove-${lane.id}`}
                              title={`Remove the ${label()} automation lane and its points (one undo step).`}
                              onClick={() =>
                                run({
                                  cmd: "remove_automation_lane",
                                  args: { track: track.id, lane: lane.id },
                                })
                              }
                            >
                              ×
                            </button>
                          </div>
                          <div class="pl-auto-area">
                            <AutomationLane
                              transport={props.transport}
                              trackId={track.id}
                              laneId={lane.id}
                              points={() => lane.points}
                              min={range()![0]}
                              max={range()![1]}
                              label={label()}
                              widthTicks={totalTicks}
                              ticksPerPx={ticksPerPx()}
                              snapTick={snapTick}
                              readOnly={readOnly}
                              onError={setError}
                            />
                          </div>
                        </div>
                      </Show>
                    );
                  }}
                </For>
              </div>
            )}
          </For>
          <Show when={tracks().length === 0}>
            <p class="pl-empty" data-testid="playlist-empty">
              No tracks in this project yet.
            </p>
          </Show>
        </div>
      </div>
      <div class="pl-clipbar" data-testid="clip-bar">
        <Show when={selAudioClip()}>
          {(clip) => (
            <span class="pl-clip-props" data-testid="clip-props">
              <label class="pl-field">
                Gain
                <input
                  type="number"
                  data-testid="clip-gain"
                  min={CLIP_GAIN_MIN_DB}
                  max={CLIP_GAIN_MAX_DB}
                  step={0.5}
                  value={clip().gainDb ?? 0}
                  title="Clip gain in dB (−60 to +24; 0 is unity) — Enter or click away to apply."
                  onChange={(e) => commitGain(e.currentTarget)}
                />
                dB
              </label>
              <label class="pl-field">
                Fade in
                <input
                  type="number"
                  data-testid="clip-fade-in"
                  min={0}
                  step={1}
                  value={fadeTicksToMs(clip().fadeIn ?? 0)}
                  title="Fade-in length in milliseconds, from the clip start — Enter or click away to apply."
                  onChange={(e) => commitFade(e.currentTarget, "fade_in")}
                />
                ms
              </label>
              <label class="pl-field">
                out
                <input
                  type="number"
                  data-testid="clip-fade-out"
                  min={0}
                  step={1}
                  value={fadeTicksToMs(clip().fadeOut ?? 0)}
                  title="Fade-out length in milliseconds, ending at the clip end — Enter or click away to apply."
                  onChange={(e) => commitFade(e.currentTarget, "fade_out")}
                />
                ms
              </label>
              <label class="pl-field">
                Curve
                <select
                  data-testid="clip-fade-curve"
                  value={clip().fadeCurve ?? "linear"}
                  title="The shape both fades follow: linear, equal power, or exponential."
                  onChange={(e) => commitFadeCurve(e.currentTarget)}
                >
                  <For each={FADE_CURVES}>
                    {(c) => <option value={c}>{c.replace("_", " ")}</option>}
                  </For>
                </select>
              </label>
              <Show when={(clip().takes ?? 0) >= 2}>
                <label class="pl-field">
                  Take
                  <select
                    data-testid="clip-take"
                    aria-label="Active take"
                    value={String(clip().activeTake ?? 0)}
                    title="Which take of this clip plays — recording over the same range stacks a new take here."
                    onChange={(e) => commitTake(e.currentTarget)}
                  >
                    <For
                      each={Array.from(
                        { length: clip().takes ?? 0 },
                        (_, i) => i,
                      )}
                    >
                      {(i) => <option value={i}>Take {i + 1}</option>}
                    </For>
                  </select>
                </label>
              </Show>
            </span>
          )}
        </Show>
        <Show when={selAudioClips().length > 0}>
          <span class="pl-clip-audio" data-testid="clip-audio-actions">
            <button
              type="button"
              data-testid="clip-normalize"
              title="Normalize the selected audio clips — sets each clip's gain so its peak hits the target."
              onClick={normalizeSelection}
            >
              Normalize
            </button>
            <label class="pl-field">
              to
              <input
                type="number"
                data-testid="clip-normalize-target"
                ref={normalizeTargetEl}
                min={NORMALIZE_TARGET_MIN_DB}
                max={0}
                step={0.5}
                value={NORMALIZE_TARGET_DB}
                title="Normalize target peak in dBFS (−60 to 0; default −1)."
              />
              dB
            </label>
            <button
              type="button"
              data-testid="clip-strip-silence"
              title="Strip silence from the selected audio clips — removes the silent spans and splits the rest into new clips."
              onClick={stripSilenceSelection}
            >
              Strip silence
            </button>
            <label class="pl-field">
              below
              <input
                type="number"
                data-testid="strip-threshold"
                ref={stripThresholdEl}
                min={STRIP_THRESHOLD_MIN_DB}
                max={0}
                step={1}
                value={STRIP_THRESHOLD_DB}
                title="Silence threshold in dBFS (−120 to 0) — audio quieter than this counts as silence."
              />
              dB
            </label>
            <label class="pl-field">
              min
              <input
                type="number"
                data-testid="strip-min-silence"
                ref={stripMinSilenceEl}
                min={1}
                max={STRIP_MIN_SILENCE_MAX_MS}
                step={10}
                value={STRIP_MIN_SILENCE_MS}
                title="Minimum silence length in ms — quiet spans shorter than this are kept."
              />
              ms
            </label>
            <label class="pl-field">
              pad
              <input
                type="number"
                data-testid="strip-pad"
                ref={stripPadEl}
                min={0}
                max={STRIP_PAD_MAX_MS}
                step={1}
                value={STRIP_PAD_MS}
                title="Padding kept around each non-silent span in ms — keeps the edges from cutting into sound."
              />
              ms
            </label>
            <label class="pl-field">
              fade
              <input
                type="number"
                data-testid="strip-fade"
                ref={stripFadeEl}
                min={STRIP_FADE_MS}
                max={STRIP_FADE_MAX_MS}
                step={1}
                value={STRIP_FADE_MS}
                title="Fade-in/out length on each new clip in ms (5 to 5000) — under 5 ms a cut clicks."
              />
              ms
            </label>
            <Show when={selAudioClip()}>
              {(clip) => (
                <>
                  <button
                    type="button"
                    data-testid="clip-split-stems"
                    disabled={
                      clip().audio === undefined ||
                      stemRow()?.kind === "running"
                    }
                    title="Split this clip's audio into drums, bass, vocals and other as new linked audio tracks — runs in the background with progress here."
                    onClick={() => startStemSplit(clip())}
                  >
                    Split stems
                  </button>
                  <button
                    type="button"
                    data-testid="clip-transcribe"
                    disabled={
                      clip().audio === undefined || readOnly() || transcribing()
                    }
                    aria-busy={transcribing()}
                    title="Turn this clip's audio into notes on a new piano track, right under the clip — hears chords too. One undo step. Tip: split stems first for cleaner parts."
                    onClick={() => void transcribeClip(clip())}
                  >
                    {transcribing() ? "Transcribing…" : "Transcribe to notes"}
                  </button>
                  <button
                    type="button"
                    data-testid="clip-resynth"
                    disabled={
                      clip().audio === undefined ||
                      readOnly() ||
                      resynthesizing()
                    }
                    aria-busy={resynthesizing()}
                    title="Rebuild this note from additive sine partials + shaped band noise on a new Resynth track (pure DSP, one undo step)."
                    onClick={() => void resynthesizeClip(clip())}
                  >
                    {resynthesizing() ? "Resynthesizing…" : "Resynthesize note"}
                  </button>
                  <button
                    type="button"
                    data-testid="clip-resynth-instrument"
                    disabled={
                      clip().audio === undefined ||
                      readOnly() ||
                      buildingResynthInst()
                    }
                    aria-busy={buildingResynthInst()}
                    title="Turn this note into a playable resynth instrument on a new track — play it on any key with formants preserved and real 30 ms attack spliced in."
                    onClick={() => void makeResynthInstrument(clip())}
                  >
                    {buildingResynthInst()
                      ? "Building instrument…"
                      : "Play as instrument"}
                  </button>
                  <Show when={resynthNote()}>
                    {(note) => (
                      <span
                        class="pl-stems-dl"
                        role="status"
                        data-testid="clip-resynth-note"
                      >
                        {note()}
                      </span>
                    )}
                  </Show>
                  <Show when={transcribeNote()}>
                    {(note) => (
                      <span
                        class="pl-stems-dl"
                        role="status"
                        data-testid="clip-transcribe-note"
                      >
                        {note()}
                      </span>
                    )}
                  </Show>
                  <button
                    type="button"
                    data-testid="clip-replace-audio"
                    disabled={clip().audio === undefined || readOnly()}
                    title="Replace this clip's audio file with another WAV or MP3 — keeps every clip, position, take and fade."
                    onClick={() => onReplaceAudioClick(clip().audio)}
                  >
                    Replace file…
                  </button>
                  <Show
                    when={
                      clip().audio !== undefined &&
                      replaceAudioFor() === clip().audio
                    }
                  >
                    <span class="pl-field" data-testid="clip-replace-row">
                      <input
                        type="text"
                        data-testid="clip-replace-input"
                        placeholder="/path/to/replacement.wav"
                        title="Full path to the replacement WAV or MP3 file."
                        value={replacePath()}
                        onInput={(e) => setReplacePath(e.currentTarget.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && clip().audio !== undefined) {
                            submitReplaceAudio(clip().audio!, replacePath());
                          } else if (e.key === "Escape") {
                            setReplaceAudioFor(null);
                          }
                        }}
                      />
                      <button
                        type="button"
                        data-testid="clip-replace-submit"
                        title="Replace the audio file now."
                        onClick={() => {
                          if (clip().audio !== undefined) {
                            submitReplaceAudio(clip().audio!, replacePath());
                          }
                        }}
                      >
                        Replace
                      </button>
                    </span>
                  </Show>
                </>
              )}
            </Show>
          </span>
        </Show>
        <Show when={stemRow() !== null}>
          <span class="pl-stems" data-testid="stem-split-row">
            <Show when={stemRow()?.kind === "running"}>
              <span
                role="progressbar"
                aria-label="Stem split progress"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(
                  (stemRow() as { progress: number }).progress * 100,
                )}
                data-testid="stem-split-progress"
              >
                Splitting stems…{" "}
                {Math.round((stemRow() as { progress: number }).progress * 100)}
                %
              </span>
              <button
                type="button"
                data-testid="stem-split-cancel"
                title="Cancel the running stem split."
                onClick={cancelStemJob}
              >
                Cancel
              </button>
            </Show>
            <Show when={stemRow()?.kind === "error"}>
              <span
                class="field-error"
                role="alert"
                data-testid="stem-split-error"
                title={(stemRow() as { error: UiError }).error.detail}
              >
                {(stemRow() as { error: UiError }).error.text}
              </span>
              <Show
                when={
                  (stemRow() as { error: UiError }).error.detail?.includes(
                    "htdemucs",
                  ) === true
                }
              >
                <button
                  type="button"
                  data-testid="stem-download-model"
                  disabled={
                    stemDlPending() || stemModelDl()?.downloading === true
                  }
                  title="Download the local HT-Demucs model stem splitting needs, then press Split stems again."
                  onClick={downloadStemModel}
                >
                  Download stem model
                </button>
                <Show
                  when={
                    stemModelDl() !== null &&
                    (stemModelDl()!.downloading || stemModelDl()!.ready)
                  }
                >
                  <span
                    class="pl-stems-dl"
                    role="status"
                    data-testid="stem-model-progress"
                  >
                    {stemModelDl()!.downloading
                      ? `Downloading stem model… ${stemModelDl()!.pct}%`
                      : "Stem model ready — press Split stems again"}
                  </span>
                </Show>
              </Show>
              <button
                type="button"
                data-testid="stem-split-dismiss"
                aria-label="Dismiss stem split error"
                title="Dismiss the stem split error."
                onClick={() => {
                  setStemRow(null);
                  setStemModelDl(null);
                }}
              >
                ×
              </button>
            </Show>
            <Show when={stemRow()?.kind === "cancelled"}>
              <span class="pl-stems-note" data-testid="stem-split-cancelled">
                Stem split cancelled
              </span>
              <button
                type="button"
                data-testid="stem-split-dismiss"
                aria-label="Dismiss stem split note"
                title="Dismiss the stem split note."
                onClick={() => setStemRow(null)}
              >
                ×
              </button>
            </Show>
          </span>
        </Show>
        <Show when={error() !== null}>
          <p
            class="field-error"
            data-testid="playlist-error"
            role="alert"
            title={error()!.detail}
          >
            {error()!.text}
          </p>
        </Show>
        <Show
          when={
            selAudioClips().length === 0 &&
            stemRow() === null &&
            error() === null
          }
        >
          <span class="pl-clipbar-hint" data-testid="clip-bar-hint">
            Select an audio clip to set its gain and fades, normalize it, strip
            silence, split stems or transcribe it to notes.
          </span>
        </Show>
      </div>
      <FlashStatus lines={flashLines()} />
    </div>
  );
}

/**
 * The clip context menu — one action column docked under the audio
 * clip a right-click opened it on (portaled, `position: fixed` at the
 * clip's left edge): not a floating window, no drag, Escape or a click
 * outside closes it. Its items fire the same commands the clip bar's
 * buttons do, on the clip the menu opened on — the right-click already
 * selected it.
 */
function ClipMenu(props: {
  /** The clip the menu docks under (its `playlist-clip-<id>` block). */
  clipId: string;
  onSplitStems(): void;
  onTranscribe(): void;
  onResynthesize(): void;
  onResynthInstrument(): void;
  onReplaceFile(): void;
  onClose(): void;
}) {
  let rootEl: HTMLDivElement | undefined;

  onMount(() => {
    // Portal + position: fixed (no panel clips it, no clip handle
    // covers it): dock under the clip's left edge, kept on screen and
    // flipped above the clip when it would overflow the bottom.
    const anchor = document
      .querySelector(`[data-testid="playlist-clip-${props.clipId}"]`)
      ?.getBoundingClientRect();
    if (rootEl !== undefined && anchor !== undefined) {
      const r = rootEl.getBoundingClientRect();
      const left = Math.min(
        Math.max(8, anchor.left),
        Math.max(8, window.innerWidth - r.width - 8),
      );
      const below = anchor.bottom - 2;
      const top =
        below + r.height > window.innerHeight - 8
          ? Math.max(8, anchor.top - r.height)
          : below;
      rootEl.style.left = `${left}px`;
      rootEl.style.top = `${top}px`;
    }
    // Escape closes; a mousedown outside the menu closes — another
    // clip's contextmenu then re-opens it on that clip. Capture phase:
    // clip handlers stopPropagation before bubble.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        props.onClose();
      }
    };
    const onDown = (e: MouseEvent) => {
      const t = e.target;
      if (!(t instanceof Node) || rootEl?.contains(t)) return;
      props.onClose();
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
    });
  });

  return (
    <Portal>
      <div
        ref={rootEl}
        class="clip-menu"
        data-testid="clip-menu"
        role="menu"
        aria-label="Clip actions"
        onMouseDown={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.preventDefault()}
      >
        <button
          type="button"
          role="menuitem"
          class="clip-menu-item"
          data-testid="clip-menu-split-stems"
          title="Split this clip's audio into drums, bass, vocals and other as new linked audio tracks — runs in the background."
          onClick={() => props.onSplitStems()}
        >
          Split stems
        </button>
        <button
          type="button"
          role="menuitem"
          class="clip-menu-item"
          data-testid="clip-menu-transcribe"
          title="Turn this clip's audio into notes on a new piano track, right under the clip — hears chords too."
          onClick={() => props.onTranscribe()}
        >
          Transcribe to notes
        </button>
        <button
          type="button"
          role="menuitem"
          class="clip-menu-item"
          data-testid="clip-menu-resynth"
          title="Rebuild this note from additive sine partials + shaped band noise on a new Resynth track (pure DSP, one undo step)."
          onClick={() => props.onResynthesize()}
        >
          Resynthesize note
        </button>
        <button
          type="button"
          role="menuitem"
          class="clip-menu-item"
          data-testid="clip-menu-resynth-instrument"
          title="Turn this note into a playable resynth instrument on a new track — play it on any key with formants preserved."
          onClick={() => props.onResynthInstrument()}
        >
          Play as instrument
        </button>
        <button
          type="button"
          role="menuitem"
          class="clip-menu-item"
          data-testid="clip-menu-replace-audio"
          title="Replace this clip's audio file with another WAV or MP3 — keeps every clip, position, take and fade."
          onClick={() => props.onReplaceFile()}
        >
          Replace file…
        </button>
      </div>
    </Portal>
  );
}

/**
 * The waveform one audio clip draws: the slice of the file's whole-file
 * peak table the clip plays — the seconds window [src_offset_sec,
 * src_offset_sec + clip length in seconds at the current tempo],
 * stretched across the clip's width. The part of the window past the
 * file end draws flat. Peaks come from `fetchPeaks` (one query per
 * audio id); an error reply draws no waveform — the clip block itself
 * still renders. No canvas in jsdom: getContext returns null and the
 * draw bails, leaving only the data attributes tests assert on.
 */
/** Lightweight mini piano-roll preview drawn inside a pattern clip. */
function ClipNotes(props: {
  context: Accessor<ProjectContext | undefined>;
  slotId: string;
  lenTicks: Accessor<number>;
  offsetTicks: number;
  patternLenOverride?: Accessor<number | undefined>;
}) {
  const rects = createMemo(() => {
    const proj = props.context()?.project;
    const slot = proj?.slots?.[props.slotId];
    const pid = slot?.variants?.[slot.active ?? 0];
    const pat = pid ? proj?.patterns?.[pid] : undefined;
    const notes = pat?.notes;
    const patLen = props.patternLenOverride?.() ?? pat?.length_ticks ?? 0;
    const clipLen = props.lenTicks();
    if (!notes || notes.length === 0 || patLen <= 0 || clipLen <= 0) {
      return [];
    }
    let minKey = 127;
    let maxKey = 0;
    for (const n of notes) {
      if (n.key < minKey) minKey = n.key;
      if (n.key > maxKey) maxKey = n.key;
    }
    const span = Math.max(6, maxKey - minKey + 1);
    const out: Array<{ x: number; y: number; w: number; h: number }> = [];
    const offset = ((props.offsetTicks % patLen) + patLen) % patLen;
    for (
      let pass = 0;
      pass * patLen - offset < clipLen && out.length < 180;
      pass++
    ) {
      const base = pass * patLen - offset;
      for (const n of notes) {
        const s = base + n.start;
        const e = Math.min(clipLen, s + Math.max(120, n.len));
        if (e <= 0 || s >= clipLen) continue;
        const x = (Math.max(0, s) / clipLen) * 100;
        const w = Math.max(1.2, ((e - Math.max(0, s)) / clipLen) * 100);
        const y = 8 + ((maxKey - n.key) / span) * 76;
        const h = Math.max(5, Math.min(12, 72 / span));
        out.push({ x, y, w, h });
      }
    }
    return out;
  });

  return (
    <Show when={rects().length > 0}>
      <svg
        class="pl-clip-notes"
        viewBox="0 0 100 100"
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        <For each={rects()}>
          {(r) => <rect x={r.x} y={r.y} width={r.w} height={r.h} rx="1.5" />}
        </For>
      </svg>
    </Show>
  );
}

function ClipWave(props: {
  transport: Transport;
  clipId: string;
  audio: string;
  /** Content hash of the audio file — changes when `replace_audio` swaps it. */
  audioHash: Accessor<string>;
  /** The active take's source offset into the file, in seconds. */
  srcOffsetSec: number;
  /** Live accessor for the clip's length in ticks (follows trims). */
  lenTicks: Accessor<number>;
  /** Live accessor for the project tempo in bpm. */
  tempoBpm: Accessor<number>;
  /** Live accessor for the file's duration in seconds (undefined when
   * the file entry is missing or malformed). */
  fileSeconds: Accessor<number | undefined>;
}) {
  const [reply, setReply] = createSignal<PeaksView | null>(null);
  let canvas: HTMLCanvasElement | undefined;

  createEffect(() => {
    const aid = props.audio;
    const hash = props.audioHash();
    let live = true;
    void fetchPeaks(props.transport, aid, hash).then((v) => {
      if (live) setReply(v);
    });
    onCleanup(() => {
      live = false;
    });
  });

  /** The clip's length in file seconds at the current tempo (PPQ 960). */
  const clipSeconds = () =>
    (props.lenTicks() / TICKS_PER_BEAT) * (60 / props.tempoBpm());

  /** The whole-file bucket range the clip's source window maps onto,
   * clamped to the file — the tail past the file end draws flat. */
  const bucketRange = createMemo(() => {
    const r = reply();
    const fileSec = props.fileSeconds();
    if (r === null || fileSec === undefined || fileSec <= 0) return null;
    const spb = fileSec / r.buckets;
    const start = Math.min(
      r.buckets,
      Math.max(0, Math.floor(props.srcOffsetSec / spb)),
    );
    const end = Math.min(
      r.buckets,
      Math.max(0, Math.ceil((props.srcOffsetSec + clipSeconds()) / spb)),
    );
    return { start, end: Math.max(start, end) };
  });

  /** Whole-window draw: one column per canvas pixel, a min..max bar for
   * the bucket the column's source time lands in, a flat center line
   * where the window runs outside the file. */
  const draw = () => {
    const r = reply();
    const rng = bucketRange();
    const fileSec = props.fileSeconds();
    if (
      canvas === undefined ||
      r === null ||
      rng === null ||
      fileSec === undefined ||
      fileSec <= 0 ||
      import.meta.env.MODE === "test"
    ) {
      return;
    }
    const g = canvas.getContext("2d");
    if (g === null) return;
    // Capped buffer: CSS stretches it to the clip; huge widths draw blank.
    const w = Math.min(
      16_384,
      Math.max(1, Math.round(props.lenTicks() / ticksPerPx())),
    );
    laneH(); // vertical zoom: redraw at the new height
    const h = canvas.clientHeight || 40;
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    const mid = h / 2;
    const amp = h / 2 - 1;
    const spb = fileSec / r.buckets;
    const clipSec = clipSeconds();
    g.fillStyle = C_WAVE;
    for (let x = 0; x < w; x++) {
      const b = Math.floor((props.srcOffsetSec + (x / w) * clipSec) / spb);
      if (b < 0 || b >= r.buckets) {
        g.fillRect(x, mid, 1, 1);
        continue;
      }
      const [mn, mx] = r.peaks[b];
      g.fillRect(x, mid - mx * amp, 1, Math.max(1, (mx - mn) * amp));
    }
  };

  // Redraw whenever the peaks, the mapped window, the tempo or the
  // clip width changes (a trim or a zoom).
  createEffect(() => {
    draw();
  });

  return (
    <Show when={bucketRange()}>
      {(rng) => (
        <canvas
          ref={(el) => {
            canvas = el;
            draw();
          }}
          class="pl-clip-wave"
          data-testid={`playlist-wave-${props.clipId}`}
          data-bucket-start={rng().start}
          data-bucket-end={rng().end}
          data-buckets-drawn={rng().end - rng().start}
        />
      )}
    </Show>
  );
}
