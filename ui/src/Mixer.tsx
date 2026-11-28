/**
 * Mixer main view (F9) — one docked strip per track, then each return
 * bus, then master (docs/product.md §6.6). DOM, not canvas.
 *
 * Parity: strips are a read-only render of `get_context` →
 * `project.tracks[].strip`, `project.returns[]` and `project.master`.
 * Volume faders, pan sliders and send knobs preview locally while
 * dragging and dispatch ONE command on release (`set_track_volume`,
 * `set_track_pan`, `set_send`); mute/solo buttons dispatch
 * `set_track_mute`/`set_track_solo` per click; returns come and go
 * through `add_return`/`remove_return`. Strip mute/solo on returns and
 * master has no command yet, so those strips show no M/S buttons —
 * no UI-only state.
 *
 * Insert chains (C-188): each strip's `.strip-fx` lists the mirrored
 * `strip.fx` chain — a kind picker fed by `list_effect_kinds` adds,
 * bypass/move/remove buttons dispatch the effect commands, params
 * expand inline under the selected effect and commit one
 * `set_effect_param` on release. Compressors get a sidechain source
 * select (`set_compressor_sidechain`, tracks only, "none" clears).
 * Dispatch errors (e.g. a sidechain cycle) show inline on the strip.
 * Peak meters (C-190): while the transport plays, the view polls
 * `get_meters` (~100 ms) and each strip's `.strip-meter` draws two thin
 * vertical bars (L, R). Stopped strips show the −96 dBFS floor.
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
import { AppWindow, ArrowDown, ArrowUp, Power, SlidersHorizontal, X } from "lucide-solid";
import type { Command, Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";
import PluginControls, { createPluginList } from "./PluginControls";
import { PandoraControls, type PandoraSlotData } from "./PandoraControls";
import { actionForCmd, uiError, type UiError } from "./uiError";
import {
  flashStatus,
  flashTagAt,
  FlashRing,
  FlashStatus,
  hostFlash,
  type FlashHost,
} from "./editFlash";

/** `STRIP_*`/`SEND_*` ranges in crates/core/src/model.rs. */
const DB_MIN = -120;
const DB_MAX = 6;
/** Bottom of the fader's active audible window; 0 on the slider snaps to
 * `DB_MIN` (−inf) so the lower half of the travel isn't wasted on inaudible dB. */
const FADER_MIN_DB = -60;
const FADER_SPAN_DB = DB_MAX - FADER_MIN_DB; // 66 dB
const PAN_MIN = -1;
const PAN_MAX = 1;

/** Map normalized fader position [0, 1] → dB in [DB_MIN, DB_MAX].
 * Uses a square-root taper over −60…+6 dB so 0 dB sits at ~83% travel
 * and −12…+6 dB gets nearly half the fader's physical range; 0 = −inf. */
export function faderToDb(pos: number): number {
  if (!Number.isFinite(pos) || pos <= 0) return DB_MIN;
  const clamped = Math.min(1, pos);
  const db = FADER_MIN_DB + FADER_SPAN_DB * Math.sqrt(clamped);
  return Math.round(db * 10) / 10;
}

/** Inverse of `faderToDb`: dB in [DB_MIN, DB_MAX] → normalized position [0, 1]. */
export function dbToFader(db: number): number {
  if (!Number.isFinite(db) || db <= FADER_MIN_DB) return 0;
  if (db >= DB_MAX) return 1;
  const norm = (db - FADER_MIN_DB) / FADER_SPAN_DB;
  return norm * norm;
}

/** The mirrored `Strip` (model.rs) — parsed defensively: every reply
 * is untrusted data. */
interface StripView {
  volume_db: number;
  pan: number;
  sends: Record<string, number>;
  fx: {
    id: string;
    kind: string;
    params: Record<string, number>;
    bypass: boolean;
    sidechain: string | null;
    /** The hosted plugin's name on a `plugin` insert. */
    plugin: string | null;
    /** Programmable DSP state on a `pandora` insert. */
    pandora: PandoraSlotData | null;
  }[];
  mute: boolean;
  solo: boolean;
}

/** One param descriptor inside `list_effect_kinds` — `param_desc_json`
 * shape, where `name` is the param id (`set_effect_param`'s `param`). */
interface EffectParamDesc {
  name: string;
  kind: "float" | "int";
  min: number;
  max: number;
  default: number;
  unit?: string;
}

/** One entry of `list_effect_kinds`: the `add_effect` kind value, its
 * display name and its param descriptor table. */
interface EffectKindDesc {
  kind: string;
  name: string;
  params: EffectParamDesc[];
}

interface StripRow {
  /** Track id, return-bus id, or "master" — the value
   * `set_track_volume`/`set_track_pan` take as `track`. */
  id: string;
  name: string;
  kind: "track" | "return" | "master";
  color: number | null;
  mute: boolean;
  solo: boolean;
  strip: StripView;
}

interface ReturnRow {
  id: string;
  name: string;
}

const finiteOr = (v: unknown, d: number): number =>
  typeof v === "number" && Number.isFinite(v) ? v : d;

/** Parse `effect.pandora` defensively for `PandoraControls`. */
function parsePandoraSlot(raw: unknown): PandoraSlotData | null {
  if (raw === null || typeof raw !== "object") return null;
  const o = raw as Record<string, unknown>;
  if (typeof o.source !== "string") return null;
  const schema = Array.isArray(o.params_schema)
    ? o.params_schema.flatMap((p) => {
        const d = p as Record<string, unknown> | null;
        if (
          d === null ||
          typeof d !== "object" ||
          typeof d.id !== "string" ||
          typeof d.min !== "number" ||
          typeof d.max !== "number" ||
          typeof d.default !== "number"
        ) {
          return [];
        }
        return [
          {
            id: d.id,
            name: typeof d.name === "string" ? d.name : d.id,
            min: d.min,
            max: d.max,
            default: d.default,
            unit: typeof d.unit === "string" ? d.unit : undefined,
          },
        ];
      })
    : [];
  return {
    name: typeof o.name === "string" && o.name !== "" ? o.name : "Pandora",
    source: o.source,
    params_schema: schema,
    preset_id: typeof o.preset_id === "string" ? o.preset_id : null,
  };
}

/** `strip` field → StripView; missing/hostile fields fall back to the
 * model's defaults like materialize does. */
function parseStrip(raw: unknown): StripView {
  const o = (raw !== null && typeof raw === "object" ? raw : {}) as Record<
    string,
    unknown
  >;
  const sends: Record<string, number> = {};
  if (o.sends !== null && typeof o.sends === "object") {
    for (const [k, v] of Object.entries(o.sends as Record<string, unknown>)) {
      if (typeof v === "number" && Number.isFinite(v)) sends[k] = v;
    }
  }
  const fx = Array.isArray(o.fx)
    ? o.fx.flatMap((e) => {
        const f = e as Record<string, unknown> | null;
        if (
          f === null ||
          typeof f.id !== "string" ||
          typeof f.kind !== "string"
        ) {
          return [];
        }
        const params: Record<string, number> = {};
        if (f.params !== null && typeof f.params === "object") {
          for (const [k, v] of Object.entries(
            f.params as Record<string, unknown>,
          )) {
            if (typeof v === "number" && Number.isFinite(v)) params[k] = v;
          }
        }
        return [
          {
            id: f.id,
            kind: f.kind,
            params,
            bypass: f.bypass === true,
            sidechain: typeof f.sidechain === "string" ? f.sidechain : null,
            plugin:
              typeof (f.plugin as { name?: unknown } | undefined)?.name ===
              "string"
                ? (f.plugin as { name: string }).name
                : null,
            pandora: parsePandoraSlot(f.pandora),
          },
        ];
      })
    : [];
  return {
    volume_db: finiteOr(o.volume_db, 0),
    pan: finiteOr(o.pan, 0),
    sends,
    fx,
    mute: o.mute === true,
    solo: o.solo === true,
  };
}

/** `list_effect_kinds` reply → the kind table (untrusted data — every
 * field is checked and hostile entries dropped). */
function parseEffectKinds(raw: unknown): EffectKindDesc[] {
  const kinds = (raw as { kinds?: unknown } | undefined)?.kinds;
  if (!Array.isArray(kinds)) return [];
  const out: EffectKindDesc[] = [];
  for (const k of kinds) {
    const o = k as Record<string, unknown> | null;
    if (
      o === null ||
      typeof o.kind !== "string" ||
      typeof o.name !== "string"
    ) {
      continue;
    }
    const params: EffectParamDesc[] = [];
    if (Array.isArray(o.params)) {
      for (const p of o.params) {
        const d = p as Record<string, unknown> | null;
        if (
          d === null ||
          typeof d.name !== "string" ||
          (d.kind !== "float" && d.kind !== "int") ||
          typeof d.min !== "number" ||
          !Number.isFinite(d.min) ||
          typeof d.max !== "number" ||
          !Number.isFinite(d.max) ||
          typeof d.default !== "number" ||
          !Number.isFinite(d.default)
        ) {
          continue;
        }
        params.push({
          name: d.name,
          kind: d.kind,
          min: d.min,
          max: d.max,
          default: d.default,
          unit: typeof d.unit === "string" ? d.unit : undefined,
        });
      }
    }
    out.push({ kind: o.kind, name: o.name, params });
  }
  return out;
}

/** `project.returns` → ids + names in mixer order (untrusted). */
function parseReturns(project: unknown): ReturnRow[] {
  const list = (project as { returns?: unknown } | undefined)?.returns;
  if (!Array.isArray(list)) return [];
  return list.flatMap((r) => {
    const b = r as Record<string, unknown> | null;
    return b !== null && typeof b.id === "string"
      ? [{ id: b.id, name: typeof b.name === "string" ? b.name : b.id }]
      : [];
  });
}

/** `METER_FLOOR_DB` in core.rs — silence reads −96 dBFS (JSON has no
 * −inf). `METER_MIN_DB` is the bottom of the bar's visible scale: the
 * floor and anything below it draws 0 height. */
const METER_FLOOR_DB = -96;
const METER_MIN_DB = -60;
/** `get_meters` poll cadence while the transport plays. */
const METER_POLL_MS = 100;
/** Meter bar tint thresholds: ≥ −6 dB warms, ≥ 0 dB means it clipped. */
const METER_HOT_DB = -6;
const METER_CLIP_DB = 0;
const FLOOR_PEAK: readonly [number, number] = [METER_FLOOR_DB, METER_FLOOR_DB];
/** dB scale ticks drawn beside the meter bars — few enough that the
 * labels never overlap even when the meter column shrinks (M14.5). */
const METER_TICKS = [0, -12, -24, -48] as const;
/** `.strip-sends` shared height: the "Sends" label row plus one
 * single-line row per return (see .strip-sends/.strip-send in
 * app.css). Set as `--sends-h` on .mixer-strips so every strip —
 * tracks and the empty returns/master — reserves the same sends row
 * and the meter/pan/fader rows stay aligned. */
const SENDS_BASE_PX = 20;
const SEND_ROW_PX = 24;

/** `get_meters` reply → strip id → [L, R] peak dB (untrusted data —
 * hostile entries are dropped, missing fields read the floor). */
function parseMeters(raw: unknown): Record<string, readonly [number, number]> {
  const strips = (raw as { strips?: unknown } | undefined)?.strips;
  const out: Record<string, readonly [number, number]> = {};
  if (!Array.isArray(strips)) return out;
  for (const s of strips) {
    const o = s as Record<string, unknown> | null;
    if (o === null || typeof o.id !== "string" || !Array.isArray(o.peak_db)) {
      continue;
    }
    out[o.id] = [
      finiteOr(o.peak_db[0], METER_FLOOR_DB),
      finiteOr(o.peak_db[1], METER_FLOOR_DB),
    ];
  }
  return out;
}

/** Peak dB → bar fill on the −60…0 dB visible scale. */
const meterFrac = (db: number): number =>
  Math.min(1, Math.max(0, (db - METER_MIN_DB) / -METER_MIN_DB));

/** Peak dB → the bar's warn class: "" | "hot" (≥ −6 dB) | "clip" (≥ 0). */
const meterClass = (db: number): "" | "hot" | "clip" =>
  db >= METER_CLIP_DB ? "clip" : db >= METER_HOT_DB ? "hot" : "";

/** Meter readout: the floor stands in for −inf. */
const meterLabel = (v: number): string =>
  v <= METER_FLOOR_DB ? "-inf" : `${v.toFixed(1)} dB`;

/** One channel of a strip meter: a thin vertical bar, bottom-anchored,
 * height = the channel's peak on the visible scale. */
function MeterBar(props: { db: () => number }) {
  return (
    <span
      class="meter-bar"
      classList={{
        hot: meterClass(props.db()) === "hot",
        clip: meterClass(props.db()) === "clip",
      }}
      style={{ height: `${meterFrac(props.db()) * 100}%` }}
    />
  );
}

/** dB readout: −120 stands in for −inf (model.rs `STRIP_VOLUME_MIN_DB`). */
const dbLabel = (v: number | null): string =>
  v === null || v <= DB_MIN ? "-inf" : `${v.toFixed(1)} dB`;

/** Pan readout: center / left / right percent. */
const panLabel = (p: number): string =>
  p === 0 ? "C" : `${p < 0 ? "L" : "R"} ${Math.round(Math.abs(p) * 100)}`;

/** Param readout: int params show whole numbers, floats up to two
 * decimals, the unit attaches (a leading ":" means no space — "4:1"). */
const paramLabel = (v: number, d: EffectParamDesc): string => {
  const n =
    d.kind === "int"
      ? String(Math.round(v))
      : Number.isInteger(v)
        ? String(v)
        : v.toFixed(2).replace(/0+$/, "").replace(/\.$/, "");
  return d.unit === undefined
    ? n
    : d.unit.startsWith(":")
      ? `${n}${d.unit}`
      : `${n} ${d.unit}`;
};

/**
 * One commit-on-release range control: `input` previews in a local
 * signal, `change`/`pointerup` dispatch once (deduped), `pointercancel`
 * drops the preview, double-click runs `onReset` as one command. Same
 * gesture contract as InstrumentPanel's ParamSlider.
 */
function CommitSlider(props: {
  testid: string;
  class?: string;
  /** Accessible name for the range input (it has no visible label of
   * its own — the readout beside it is just the value). */
  label?: string;
  min: number;
  max: number;
  step?: string;
  value: () => number;
  /** Optional nonlinear mapping between domain value and slider position. */
  toSlider?: (v: number) => number;
  fromSlider?: (s: number) => number;
  /** Rendered next to the control; the drag preview shows live. */
  format: (v: number) => string;
  title: string;
  disabled?: boolean;
  onCommit: (v: number) => void;
  onReset: () => void;
}) {
  const [draft, setDraft] = createSignal<number | null>(null);
  let committed = Number.NaN;
  const toPos = (v: number) => (props.toSlider ? props.toSlider(v) : v);
  const fromPos = (s: number) => (props.fromSlider ? props.fromSlider(s) : s);
  const shown = () => draft() ?? props.value();

  const commit = (el: HTMLInputElement) => {
    const raw = Number(el.value);
    setDraft(null);
    if (!Number.isFinite(raw)) return;
    const v = fromPos(raw);
    if (!Number.isFinite(v) || v === props.value() || v === committed) {
      return;
    }
    committed = v;
    props.onCommit(v);
  };

  return (
    <>
      <input
        type="range"
        class={props.class}
        data-testid={props.testid}
        aria-label={props.label}
        min={props.min}
        max={props.max}
        step={props.step ?? "any"}
        value={toPos(shown())}
        title={props.title}
        disabled={props.disabled}
        onInput={(e) => {
          if (draft() === null) committed = Number.NaN;
          setDraft(fromPos(Number(e.currentTarget.value)));
        }}
        onChange={(e) => commit(e.currentTarget)}
        onPointerUp={(e) => commit(e.currentTarget)}
        onPointerCancel={() => setDraft(null)}
        onDblClick={(e) => {
          e.preventDefault();
          setDraft(null);
          props.onReset();
        }}
      />
      <span class="slider-value">{props.format(shown())}</span>
    </>
  );
}

export default function Mixer(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  /** The app's playing flag (the get_transport mirror) — meters poll
   * only while it reads true. Optional: without it meters stay at the
   * floor. */
  playing?: () => boolean;
}) {
  const [error, setError] = createSignal<UiError | null>(null);
  const [newReturnName, setNewReturnName] = createSignal("");
  // `remove_return` needs a second click on the armed button, like
  // remove_track in the playlist header.
  const [armedRemove, setArmedRemove] = createSignal<string | null>(null);

  // The kind table feeds the add pickers and the param sliders —
  // queried once, the registry is static for the session.
  const [effectKinds, setEffectKinds] = createSignal<EffectKindDesc[]>([]);
  // The effect whose params are expanded: `${stripId}:${effectId}` —
  // one expanded at a time, never a popup.
  const [expandedFx, setExpandedFx] = createSignal<string | null>(null);
  // Per-strip dispatch errors (a full chain, a sidechain cycle, …)
  // render inline under the strip's chain, keyed by strip id.
  const [stripErrors, setStripErrors] = createSignal<Record<string, UiError>>(
    {},
  );

  props.transport
    .query({ query: "list_effect_kinds", args: {} })
    .then((v) => setEffectKinds(parseEffectKinds(v)))
    .catch(() => {});

  // A history preview makes the view read-only — gestures dispatch
  // nothing (same rule as the playlist/piano views).
  const readOnly = () => props.context()?.previewing != null;

  // C-190: live peak meters. The app's `playing` accessor (the
  // get_transport mirror) gates the poll: `get_meters` runs ~every
  // 100 ms only while it reads true. A pending reply skips a tick so
  // polls never overlap; stop/unmount drops every strip to the floor.
  // `isPlaying` is a memo: the mirror's state is a fresh object on every
  // rAF reply while playing, and without the boolean dedupe this effect
  // would re-run each frame — clearing the interval before it ever fires.
  const isPlaying = createMemo(() => props.playing?.() === true);
  const [meters, setMeters] = createSignal<
    Record<string, readonly [number, number]>
  >({});
  let meterPending = false;
  const pollMeters = () => {
    if (meterPending) return;
    meterPending = true;
    props.transport
      .query({ query: "get_meters", args: {} })
      .then((m) => setMeters(parseMeters(m)))
      .catch(() => {
        // Keep the last good readings on a transport failure (same rule
        // as the transport mirror).
      })
      .finally(() => {
        meterPending = false;
      });
  };
  createEffect(() => {
    if (!isPlaying()) {
      setMeters({});
      return;
    }
    const id = setInterval(pollMeters, METER_POLL_MS);
    onCleanup(() => clearInterval(id));
  });

  /** A strip's [L, R] peak — the floor when stopped or unread. */
  const meterPeaks = (id: string): readonly [number, number] =>
    meters()[id] ?? FLOOR_PEAK;

  const run = (command: Command, stripId?: string, action?: string) => {
    if (readOnly()) return;
    props.transport.dispatch(command).then((r) => {
      const a = action ?? actionForCmd(command.cmd);
      if (stripId === undefined) {
        if (!r.ok) setError(uiError(a, r.error));
        else setError(null);
        return;
      }
      setStripErrors((prev) => {
        const next = { ...prev };
        if (r.ok) delete next[stripId];
        else next[stripId] = uiError(a, r.error);
        return next;
      });
    });
  };

  const returns = createMemo(() => parseReturns(props.context()?.project));

  const strips = createMemo<StripRow[]>(() => {
    const project = props.context()?.project;
    const out: StripRow[] = [];
    for (const t of project?.tracks ?? []) {
      // `strip`/`mute`/`solo`/`color` aren't declared on ContextTrack
      // yet — read them through a narrow cast like openPattern.ts does.
      const raw = t as ContextTrack & {
        mute?: unknown;
        solo?: unknown;
        color?: unknown;
        strip?: unknown;
      };
      out.push({
        id: t.id,
        name: typeof t.name === "string" ? t.name : t.id,
        kind: "track",
        color: typeof raw.color === "number" ? raw.color : null,
        mute: raw.mute === true,
        solo: raw.solo === true,
        strip: parseStrip(raw.strip),
      });
    }
    for (const r of returns()) {
      const bus = (
        project as { returns?: { id?: unknown; strip?: unknown }[] } | undefined
      )?.returns?.find((b) => b.id === r.id);
      const strip = parseStrip(bus?.strip);
      out.push({
        id: r.id,
        name: r.name,
        kind: "return",
        color: null,
        mute: strip.mute,
        solo: strip.solo,
        strip,
      });
    }
    const master = parseStrip(
      (project as { master?: unknown } | undefined)?.master,
    );
    out.push({
      id: "master",
      name: "Master",
      kind: "master",
      color: null,
      mute: master.mute,
      solo: master.solo,
      strip: master,
    });
    return out;
  });

  // M15 remote-edit flashes: a peer's (or their agent's) edit rings
  // the strip for a track/bus entity and the fx row for an effect
  // entity — the first flashed element per peer carries the name tag.
  // Pure rendering off the shared peers store.
  const flashHosts = createMemo<FlashHost[]>(() =>
    strips().flatMap((s) => [
      { el: `strip-${s.id}`, ids: [s.id] },
      ...s.strip.fx.map((f) => ({ el: `fx-${f.id}`, ids: [f.id] })),
    ]),
  );
  const flashTags = flashTagAt(flashHosts);
  const flashLines = flashStatus(flashHosts, (id) => {
    const s = strips().find((s) => s.id === id);
    if (s !== undefined) return s.name;
    for (const s2 of strips()) {
      const f = s2.strip.fx.find((f) => f.id === id);
      if (f !== undefined) return `${s2.name} ${kindName(f.kind)}`;
    }
    return undefined;
  });

  const anySolo = () => strips().some((s) => s.kind === "track" && s.solo);

  /** Track strips — the only valid compressor sidechain sources. */
  const trackRows = () => strips().filter((s) => s.kind === "track");

  /** Display name of an insert kind from `list_effect_kinds`
   * ("EQ", "Compressor", …); falls back to the raw kind id. */
  const kindName = (kind: string): string =>
    effectKinds().find((k) => k.kind === kind)?.name ?? kind;

  /** An insert's display name: the plugin's or Pandora program's own name. */
  const fxName = (f: {
    kind: string;
    plugin: string | null;
    pandora?: PandoraSlotData | null;
  }): string => f.plugin ?? f.pandora?.name ?? kindName(f.kind);

  const plugins = createPluginList(() => props.transport);

  /** The param descriptor table of an insert kind ([] for a kind the
   * registry doesn't know — e.g. an effect added before the query
   * landed or a kind from a newer core). */
  const paramsFor = (kind: string): EffectParamDesc[] =>
    effectKinds().find((k) => k.kind === kind)?.params ?? [];

  const addReturn = () => {
    const name = newReturnName().trim() || `Return ${returns().length + 1}`;
    run({ cmd: "add_return", args: { name } });
    setNewReturnName("");
  };

  const removeReturn = (id: string) => {
    if (armedRemove() !== id) {
      setArmedRemove(id);
      return;
    }
    setArmedRemove(null);
    run({ cmd: "remove_return", args: { return_id: id } });
  };

  const stripTitle = (s: StripRow): string =>
    s.kind === "master"
      ? "Master strip — the project's output channel."
      : s.kind === "return"
        ? `Return bus "${s.name}" — tracks feed it through their sends.`
        : `Mixer strip of "${s.name}".`;

  return (
    <div class="mixer" data-testid="mixer" tabIndex={0} aria-label="Mixer">
      <div class="mixer-toolbar">
        <span class="region-label">Mixer</span>
        <input
          type="text"
          data-testid="add-return-name"
          placeholder="Return name"
          title="Name for the new return bus; blank adds a numbered 'Return N'."
          value={newReturnName()}
          onInput={(e) => setNewReturnName(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") addReturn();
          }}
        />
        <button
          type="button"
          data-testid="add-return"
          title="Add a return bus tracks can feed with their sends (undoable)."
          onClick={addReturn}
        >
          + Return
        </button>
        <Show when={error() !== null}>
          <p
            class="field-error"
            data-testid="mixer-error"
            role="alert"
            title={error()!.detail}
          >
            {error()!.text}
          </p>
        </Show>
      </div>

      <div
        class="mixer-strips"
        style={{
          "--sends-h": `${SENDS_BASE_PX + returns().length * SEND_ROW_PX}px`,
        }}
      >
        <For each={strips()}>
          {(s) => (
            <div
              class="mixer-strip"
              classList={{
                track: s.kind === "track",
                return: s.kind === "return",
                master: s.kind === "master",
                dimmed: s.mute || (anySolo() && s.kind === "track" && !s.solo),
              }}
              data-testid={`strip-${s.id}`}
              title={stripTitle(s)}
              style={{
                position:
                  hostFlash([s.id]) !== undefined ? "relative" : undefined,
              }}
            >
              <Show when={hostFlash([s.id])} keyed>
                {(f) => (
                  <FlashRing
                    flash={f}
                    testid={`mixer-flash-strip-${s.id}`}
                    tag={flashTags().has(`strip-${s.id}`)}
                    tagTestid={`mixer-flash-tag-strip-${s.id}`}
                    // Just above the fader's dB readout on the right:
                    // the strip's only text-free corner (the name is
                    // top, meter ticks bottom-left, dB value bottom).
                    tagStyle={{
                      top: "auto",
                      left: "auto",
                      bottom: "18px",
                      right: "0",
                    }}
                  />
                )}
              </Show>
              <div class="strip-head">
                <Show when={s.color !== null}>
                  <span
                    class="strip-swatch"
                    style={{
                      background: `var(--track-${(s.color! % 12) + 1})`,
                    }}
                  />
                </Show>
                <span class="strip-name">{s.name}</span>
                {/* Mute/solo exist only for tracks — strip mute/solo on
                    returns and master has no command yet. They sit in
                    the head row so every strip keeps the same row grid. */}
                <Show when={s.kind === "track"}>
                  <div class="strip-flags">
                    <button
                      type="button"
                      data-testid={`strip-mute-${s.id}`}
                      aria-pressed={s.mute}
                      aria-label={`Mute ${s.name}`}
                      title="Mute this track at playback and render."
                      onClick={() =>
                        run({
                          cmd: "set_track_mute",
                          args: { track: s.id, mute: !s.mute },
                        })
                      }
                    >
                      M
                    </button>
                    <button
                      type="button"
                      data-testid={`strip-solo-${s.id}`}
                      aria-pressed={s.solo}
                      aria-label={`Solo ${s.name}`}
                      title="Solo this track — only soloed tracks play."
                      onClick={() =>
                        run({
                          cmd: "set_track_solo",
                          args: { track: s.id, solo: !s.solo },
                        })
                      }
                    >
                      S
                    </button>
                  </div>
                </Show>
                <Show when={s.kind === "return"}>
                  <button
                    type="button"
                    class="strip-remove"
                    classList={{ confirm: armedRemove() === s.id }}
                    data-testid={`remove-return-${s.id}`}
                    aria-label={`Remove return ${s.name}`}
                    title={`Remove return "${s.name}" and every send to it (undoable); click again to confirm.`}
                    onClick={() => removeReturn(s.id)}
                  >
                    {armedRemove() === s.id ? "Sure?" : <X />}
                  </button>
                </Show>
              </div>

              {/* C-188: the insert chain — a fixed-height docked list
                  that scrolls when long; params expand inline under
                  the selected effect. The picker stays pinned below. */}
              <div
                class="strip-fx"
                title="Insert FX chain — audio passes top to bottom."
              >
                <div class="strip-fx-list">
                  <For each={s.strip.fx}>
                    {(f, i) => {
                      const key = () => `${s.id}:${f.id}`;
                      const expanded = () => expandedFx() === key();
                      return (
                        <div
                          class="fx"
                          data-testid={`fx-${f.id}`}
                          style={{
                            position:
                              hostFlash([f.id]) !== undefined
                                ? "relative"
                                : undefined,
                          }}
                        >
                          <Show when={hostFlash([f.id])} keyed>
                            {(fl) => (
                              <FlashRing
                                flash={fl}
                                testid={`mixer-flash-fx-${f.id}`}
                                tag={flashTags().has(`fx-${f.id}`)}
                                tagTestid={`mixer-flash-tag-fx-${f.id}`}
                                // On the icon-controls row (20 px name
                                // row + 2 px gap), off the effect's
                                // kind-name text.
                                tagStyle={{ top: "22px" }}
                              />
                            )}
                          </Show>
                          {/* C-312: the name gets the strip's full width
                              on its own row; the four slot controls sit
                              on a second row so long kind names never
                              ellipsize behind the buttons. */}
                          <button
                            type="button"
                            class="fx-name"
                            classList={{
                              bypassed: f.bypass,
                              expanded: expanded(),
                            }}
                            title={`${fxName(f)} on "${s.name}" — click to ${expanded() ? "collapse" : "expand"} its parameters.`}
                            onClick={() =>
                              setExpandedFx(expanded() ? null : key())
                            }
                          >
                            {fxName(f)}
                          </button>
                          <div class="fx-ctls">
                            <Show when={f.kind === "plugin"}>
                              <button
                                type="button"
                                class="fx-ctl"
                                data-testid={`fx-window-${f.id}`}
                                aria-label={`Open ${fxName(f)}'s window`}
                                title={`Open ${fxName(f)}'s own window.`}
                                onClick={() =>
                                  run(
                                    { cmd: "open_plugin", args: { id: f.id } },
                                    s.id,
                                  )
                                }
                              >
                                <AppWindow />
                              </button>
                            </Show>
                            {/* C-320: a dedicated expand/collapse button
                                so the params are findable by sight — the
                                .fx-name button above does the same local
                                toggle, no command. */}
                            <button
                              type="button"
                              class="fx-ctl"
                              data-testid={`fx-edit-${f.id}`}
                              aria-expanded={expanded()}
                              aria-label={`${expanded() ? "Hide" : "Edit"} ${fxName(f)} parameters`}
                              title={`${expanded() ? "Hide" : "Edit"} ${fxName(f)} parameters`}
                              onClick={() =>
                                setExpandedFx(expanded() ? null : key())
                              }
                            >
                              <SlidersHorizontal />
                            </button>
                            <button
                              type="button"
                              class="fx-ctl"
                              data-testid={`fx-bypass-${f.id}`}
                              aria-pressed={f.bypass}
                              aria-label={`${f.bypass ? "Un-bypass" : "Bypass"} ${fxName(f)}`}
                              disabled={readOnly()}
                              title={`${f.bypass ? "Un-bypass" : "Bypass"} this ${fxName(f)} — a bypassed slot passes audio through untouched (undoable).`}
                              onClick={() =>
                                run(
                                  {
                                    cmd: "set_effect_bypass",
                                    args: {
                                      track: s.id,
                                      effect: f.id,
                                      bypass: !f.bypass,
                                    },
                                  },
                                  s.id,
                                )
                              }
                            >
                              <Power />
                            </button>
                            <button
                              type="button"
                              class="fx-ctl"
                              data-testid={`fx-up-${f.id}`}
                              aria-label={`Move ${fxName(f)} earlier`}
                              disabled={readOnly() || i() === 0}
                              title="Move this effect one slot earlier in the chain (undoable)."
                              onClick={() =>
                                run(
                                  {
                                    cmd: "move_effect",
                                    args: {
                                      track: s.id,
                                      effect: f.id,
                                      index: i() - 1,
                                    },
                                  },
                                  s.id,
                                )
                              }
                            >
                              <ArrowUp />
                            </button>
                            <button
                              type="button"
                              class="fx-ctl"
                              data-testid={`fx-down-${f.id}`}
                              aria-label={`Move ${fxName(f)} later`}
                              disabled={
                                readOnly() || i() === s.strip.fx.length - 1
                              }
                              title="Move this effect one slot later in the chain (undoable)."
                              onClick={() =>
                                run(
                                  {
                                    cmd: "move_effect",
                                    args: {
                                      track: s.id,
                                      effect: f.id,
                                      index: i() + 1,
                                    },
                                  },
                                  s.id,
                                )
                              }
                            >
                              <ArrowDown />
                            </button>
                            <button
                              type="button"
                              class="fx-ctl"
                              data-testid={`fx-remove-${f.id}`}
                              aria-label={`Remove ${fxName(f)}`}
                              disabled={readOnly()}
                              title={`Remove this ${fxName(f)} from the chain (undoable).`}
                              onClick={() =>
                                run(
                                  {
                                    cmd: "remove_effect",
                                    args: { track: s.id, effect: f.id },
                                  },
                                  s.id,
                                )
                              }
                            >
                              <X />
                            </button>
                          </div>
                          <Show when={expanded()}>
                            <div class="fx-params">
                              <Show when={f.kind === "plugin"}>
                                <PluginControls
                                  transport={props.transport}
                                  id={f.id}
                                  name={fxName(f)}
                                  readOnly={readOnly()}
                                  version={props.context()}
                                />
                              </Show>
                              <Show
                                when={
                                  f.kind === "pandora" && f.pandora !== null
                                }
                              >
                                <PandoraControls
                                  transport={props.transport}
                                  trackId={s.id}
                                  effectId={f.id}
                                  pandora={f.pandora!}
                                  params={f.params}
                                  readOnly={readOnly()}
                                  version={props.context()}
                                />
                              </Show>
                              <For each={paramsFor(f.kind)}>
                                {(d) => (
                                  <div class="fx-param">
                                    <span
                                      class="fx-param-name"
                                      title={`${d.name} on this ${fxName(f)} — ${d.min} to ${d.max}${d.unit !== undefined ? ` ${d.unit}` : ""}; drag previews, release commits; double-click resets to ${paramLabel(d.default, d)}.`}
                                    >
                                      {d.name}
                                    </span>
                                    <CommitSlider
                                      testid={`fx-param-${f.id}-${d.name}`}
                                      class="fx-param-slider"
                                      min={d.min}
                                      max={d.max}
                                      step={d.kind === "int" ? "1" : "any"}
                                      value={() =>
                                        f.params[d.name] ?? d.default
                                      }
                                      format={(v) => paramLabel(v, d)}
                                      title={`${d.name} on this ${fxName(f)} — ${d.min} to ${d.max}${d.unit !== undefined ? ` ${d.unit}` : ""}; drag previews, release commits; double-click resets to ${paramLabel(d.default, d)}.`}
                                      disabled={readOnly()}
                                      onCommit={(v) =>
                                        run(
                                          {
                                            cmd: "set_effect_param",
                                            args: {
                                              track: s.id,
                                              effect: f.id,
                                              param: d.name,
                                              value: v,
                                            },
                                          },
                                          s.id,
                                        )
                                      }
                                      onReset={() =>
                                        run(
                                          {
                                            cmd: "set_effect_param",
                                            args: {
                                              track: s.id,
                                              effect: f.id,
                                              param: d.name,
                                              value: d.default,
                                            },
                                          },
                                          s.id,
                                        )
                                      }
                                    />
                                  </div>
                                )}
                              </For>
                              <Show when={f.kind === "compressor"}>
                                <div class="fx-sidechain">
                                  <span
                                    class="fx-param-name"
                                    title="Sidechain source — the track whose level drives this compressor; 'none' follows the strip's own signal."
                                  >
                                    sidechain
                                  </span>
                                  <select
                                    data-testid={`fx-sidechain-${f.id}`}
                                    title="Sidechain source — the track whose level drives this compressor; 'none' follows the strip's own signal."
                                    value={f.sidechain ?? ""}
                                    disabled={readOnly()}
                                    onChange={(e) => {
                                      const v = e.currentTarget.value;
                                      run(
                                        {
                                          cmd: "set_compressor_sidechain",
                                          args: {
                                            track: s.id,
                                            effect: f.id,
                                            source: v === "" ? null : v,
                                          },
                                        },
                                        s.id,
                                      );
                                    }}
                                  >
                                    <option value="">none</option>
                                    <For each={trackRows()}>
                                      {(t) => (
                                        <option value={t.id}>{t.name}</option>
                                      )}
                                    </For>
                                  </select>
                                </div>
                              </Show>
                            </div>
                          </Show>
                        </div>
                      );
                    }}
                  </For>
                  <Show when={s.strip.fx.length === 0}>
                    <span class="strip-fx-empty">—</span>
                  </Show>
                </div>
                {/* The placeholder is a real first option (not disabled):
                    a disabled selected option falls back to the first
                    enabled one in Chromium, which made the picker read
                    "EQ" like a loaded effect. */}
                <select
                  class="fx-add"
                  data-testid={`fx-add-${s.id}`}
                  aria-label={`Add an effect to ${s.name}`}
                  title="Add an insert effect to this strip's chain (undoable; a chain holds at most 8)."
                  value=""
                  disabled={readOnly()}
                  onChange={(e) => {
                    const kind = e.currentTarget.value;
                    e.currentTarget.value = "";
                    if (kind === "scan-plugins") {
                      plugins.scan();
                    } else if (kind.startsWith("vst:")) {
                      run(
                        {
                          cmd: "add_plugin_effect",
                          args: { track: s.id, plugin: kind.slice(4) },
                        },
                        s.id,
                      );
                    } else if (kind !== "") {
                      run(
                        { cmd: "add_effect", args: { track: s.id, kind } },
                        s.id,
                      );
                    }
                  }}
                >
                  <option value="">+ Add FX</option>
                  <For each={effectKinds()}>
                    {(k) => <option value={k.kind}>{k.name}</option>}
                  </For>
                  <optgroup label="VST plugins">
                    <For
                      each={plugins.list().plugins.filter((p) => !p.instrument)}
                    >
                      {(p) => <option value={`vst:${p.uid}`}>{p.name}</option>}
                    </For>
                    <option
                      value="scan-plugins"
                      disabled={plugins.list().scanning}
                    >
                      {plugins.list().scanning
                        ? `Looking… ${plugins.list().scanned}/${plugins.list().total}`
                        : "Find my plugins…"}
                    </option>
                  </optgroup>
                </select>
                <Show when={stripErrors()[s.id] !== undefined}>
                  <p
                    class="field-error strip-error"
                    data-testid={`strip-error-${s.id}`}
                    role="alert"
                    title={stripErrors()[s.id]!.detail}
                  >
                    {stripErrors()[s.id]!.text}
                  </p>
                </Show>
              </div>

              {/* Sends: tracks only (only tracks send, per set_send).
                  The row renders on every strip — an empty spacer of the
                  same height on returns/master — so meters, pans and
                  faders line up horizontally across the mixer. */}
              <div class="strip-sends">
                <Show when={s.kind === "track"}>
                  <span class="sends-label">Sends</span>
                  <div class="strip-sends-list">
                    <For each={returns()}>
                      {(r) => {
                        const level = () => s.strip.sends[r.id] ?? null;
                        return (
                          <div class="strip-send">
                            <span
                              class="send-name"
                              title={`Send level from "${s.name}" to "${r.name}".`}
                            >
                              {r.name}
                            </span>
                            <div class="send-ctl">
                              <CommitSlider
                                testid={`send-${s.id}-${r.id}`}
                                class="send-slider"
                                min={0}
                                max={1}
                                step="0.001"
                                value={() => level() ?? DB_MIN}
                                toSlider={dbToFader}
                                fromSlider={faderToDb}
                                format={(v) =>
                                  level() === null && v <= DB_MIN
                                    ? "off"
                                    : dbLabel(v)
                                }
                                title={`Send level to "${r.name}" in dB (−inf, −60 … +6); drag previews, release commits; double-click removes the send.`}
                                disabled={readOnly()}
                                onCommit={(v) =>
                                  run({
                                    cmd: "set_send",
                                    args: {
                                      track: s.id,
                                      return_id: r.id,
                                      level_db: v,
                                    },
                                  })
                                }
                                onReset={() =>
                                  run({
                                    cmd: "set_send",
                                    args: {
                                      track: s.id,
                                      return_id: r.id,
                                      level_db: null,
                                    },
                                  })
                                }
                              />
                            </div>
                          </div>
                        );
                      }}
                    </For>
                  </div>
                </Show>
              </div>

              <div class="strip-pan">
                <span class="pan-label">Pan</span>
                <CommitSlider
                  testid={`strip-pan-${s.id}`}
                  class="pan-slider"
                  label={`Pan ${s.name}`}
                  min={PAN_MIN}
                  max={PAN_MAX}
                  value={() => s.strip.pan}
                  format={panLabel}
                  title="Stereo pan (−1 left … 1 right); drag previews, release commits; double-click centers."
                  disabled={readOnly()}
                  onCommit={(v) =>
                    run({
                      cmd: "set_track_pan",
                      args: { track: s.id, pan: v },
                    })
                  }
                  onReset={() =>
                    run({
                      cmd: "set_track_pan",
                      args: { track: s.id, pan: 0 },
                    })
                  }
                />
              </div>

              {/* C-190: live peak meter — two thin bars (L, R) with a
                  dB scale beside them. `data-peak-db` is max(L,R)
                  rounded to 0.1 (the floor when stopped) so tests can
                  assert the reading. C-312: the meter shares the
                  strip's flexible bottom row with the fader (the usual
                  mixer layout) so the readable sends/meter rows above
                  never squeeze the fader's value label off the strip. */}
              <div class="strip-volume">
                <div
                  class="strip-meter"
                  data-testid={`strip-meter-${s.id}`}
                  data-peak-db={Math.max(
                    meterPeaks(s.id)[0],
                    meterPeaks(s.id)[1],
                  ).toFixed(1)}
                  title={`Peak level — L ${meterLabel(meterPeaks(s.id)[0])}, R ${meterLabel(meterPeaks(s.id)[1])}.`}
                >
                  <div class="meter-bars">
                    <MeterBar db={() => meterPeaks(s.id)[0]} />
                    <MeterBar db={() => meterPeaks(s.id)[1]} />
                  </div>
                  <div class="meter-scale" aria-hidden="true">
                    <For each={METER_TICKS}>
                      {(db) => (
                        <span
                          class="meter-tick"
                          style={{
                            bottom: `clamp(6px, ${meterFrac(db) * 100}%, calc(100% - 6px))`,
                          }}
                        >
                          {db}
                        </span>
                      )}
                    </For>
                  </div>
                </div>
                <div class="strip-fader">
                  <CommitSlider
                    testid={`strip-volume-${s.id}`}
                    class="volume-fader"
                    min={0}
                    max={1}
                    step="0.001"
                    value={() => s.strip.volume_db}
                    toSlider={dbToFader}
                    fromSlider={faderToDb}
                    format={dbLabel}
                    title="Channel volume in dB (−inf, −60 … +6); drag previews, release commits; double-click resets to 0 dB."
                    disabled={readOnly()}
                    onCommit={(v) =>
                      run({
                        cmd: "set_track_volume",
                        args: { track: s.id, volume_db: v },
                      })
                    }
                    onReset={() =>
                      run({
                        cmd: "set_track_volume",
                        args: { track: s.id, volume_db: 0 },
                      })
                    }
                  />
                </div>
              </div>
            </div>
          )}
        </For>
      </div>
      <FlashStatus lines={flashLines()} />
    </div>
  );
}
