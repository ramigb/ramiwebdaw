/**
 * The docked instrument strip in the bottom detail region (never a
 * floating window): preset picker + param controls for the track that
 * owns the pattern open in the main view — the same track Steps/Piano
 * edit (`openPatternTarget`). On kit tracks a per-pad strip edits the
 * pad selected in Steps (padSelection.ts): gain/pan/pitch/start/end/
 * ADSR sliders, choke, mode, row length and remove.
 *
 * Parity: picking a preset dispatches one `set_instrument`; a slider
 * previews locally while it moves and commits ONE
 * `set_instrument_param` on release (change/pointerup), never per move.
 * Displayed values come from the `get_context` mirror and
 * `list_param_descriptors`, replies parsed defensively.
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Index,
  on,
  onCleanup,
  onMount,
  Show,
  untrack,
  type Accessor,
} from "solid-js";
import { withImportStatus } from "./audioDrop";
import type { Command, Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";
import {
  openPatternTarget,
  parsePattern,
  type PatternView,
} from "./openPattern";
import SlicerView from "./SlicerView";
import { ResynthView, type ResynthModelView } from "./ResynthView";
import PluginControls from "./PluginControls";
import Knob, { knobColor } from "./Knob";
import { baseName } from "./Browser";
import { sampleDropTarget } from "./sampleDrag";
import { kindOf, type InstrumentKind } from "./trackActions";
import { effectivePad, padLabel, setPadPick } from "./padSelection";
import { pickPaths } from "./pickPath";
import { noteName } from "./keyboard";
import { actionForCmd, DispatchError, uiError, type UiError } from "./uiError";
import { createLivePreview } from "./livePreview";
import { createCommitHold } from "./commitHold";
import { ChevronDown, ChevronRight, FileUp, Square, Trash2 } from "lucide-solid";
import "./steps.css";

/** One `list_instruments_and_presets` preset row. */
interface PresetOption {
  id: string;
  name: string;
}

/** One `list_param_descriptors` row. */
interface ParamDesc {
  name: string;
  kind: string; // "float" | "int" | "enum"
  min: number | null;
  max: number | null;
  default: unknown;
  unit: string | null;
  values: string[];
}

/** `list_instruments_and_presets` reply → a flat preset list
 * (untrusted: keep only well-formed entries). */
function parsePresets(reply: unknown): PresetOption[] {
  const instruments = (reply as { instruments?: unknown })?.instruments;
  if (!Array.isArray(instruments)) return [];
  const out: PresetOption[] = [];
  for (const i of instruments) {
    const presets = (i as { presets?: unknown } | null)?.presets;
    if (!Array.isArray(presets)) continue;
    for (const p of presets) {
      const v = p as { id?: unknown; name?: unknown } | null;
      if (
        v !== null &&
        typeof v.id === "string" &&
        typeof v.name === "string"
      ) {
        out.push({ id: v.id, name: v.name });
      }
    }
  }
  return out;
}

/** `list_param_descriptors` reply → descriptors (untrusted). */
function parseDescriptors(reply: unknown): ParamDesc[] {
  const params = (reply as { params?: unknown })?.params;
  if (!Array.isArray(params)) return [];
  return params.flatMap((p) => {
    const v = p as Record<string, unknown> | null;
    if (
      v === null ||
      typeof v.name !== "string" ||
      typeof v.kind !== "string"
    ) {
      return [];
    }
    return [
      {
        name: v.name,
        kind: v.kind,
        min: typeof v.min === "number" ? v.min : null,
        max: typeof v.max === "number" ? v.max : null,
        default: v.default,
        unit: typeof v.unit === "string" ? v.unit : null,
        values: Array.isArray(v.values)
          ? v.values.filter((x): x is string => typeof x === "string")
          : [],
      },
    ];
  });
}

/** The `record_bars` choices the capture block offers (core's
 * `CAPTURE_RECORD_BARS_MAX` is 16). */
const CAPTURE_BARS = Array.from({ length: 16 }, (_, i) => i + 1);

/** `job_status` poll interval while a capture take records. */
const CAPTURE_JOB_POLL_MS = 250;

/** The running take a `record_bars` dispatch started — polled via
 * `job_status` until the host lands it as a new alternative (one undo
 * step) or it is stopped. Kept apart from the per-track status line
 * so a track switch mid-take neither drops the take nor lets a
 * second one start. */
interface CaptureTake {
  jobId: string;
  /** The track the take lands on (the one it was clicked on). */
  trackId: string;
  trackName: string;
  kind: "hum" | "beatbox";
  barsDone: number;
  barsTotal: number;
  /** Input level from the last poll (dBFS, -96 = silence). */
  peakDb: number;
  /** Loudest level heard so far in this take. */
  loudestDb: number;
}

/** Below this the take is close to silence: say so while it rolls. */
const CAPTURE_QUIET_DB = -45;

/** `job_status` for a capture take → the fields the block shows
 * (untrusted: keep only the four known states, clamp the bar
 * numbers). */
function parseCaptureJob(reply: unknown): {
  state: string;
  barsDone: number;
  barsTotal: number | null;
  error: string | null;
  peakDb: number | null;
} | null {
  const o = reply as {
    state?: unknown;
    bars_done?: unknown;
    bars_total?: unknown;
    error?: unknown;
    input_peak_db?: unknown;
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
    barsDone:
      typeof o.bars_done === "number" && Number.isFinite(o.bars_done)
        ? Math.max(0, Math.floor(o.bars_done))
        : 0,
    barsTotal:
      typeof o.bars_total === "number" &&
      Number.isInteger(o.bars_total) &&
      o.bars_total >= 1
        ? o.bars_total
        : null,
    error: typeof o.error === "string" ? o.error : null,
    peakDb:
      typeof o.input_peak_db === "number" && Number.isFinite(o.input_peak_db)
        ? Math.max(-96, Math.min(0, o.input_peak_db))
        : null,
  };
}

const STEP_TICKS = 240;

/** The pad fields the strip renders as sliders, in strip order. The
 * kit's other descriptors get their own controls (`choke`, `mode`) or
 * live elsewhere (`sample` by dropping on a Steps row, `key` unused). */
const PAD_SLIDERS = [
  "gain_db",
  "pan",
  "pitch",
  "start",
  "end",
  "attack_ms",
  "decay_ms",
  "sustain",
  "release_ms",
];

const PAD_LABEL: Record<string, string> = {
  gain_db: "Gain",
  pan: "Pan",
  pitch: "Pitch",
  start: "Start",
  end: "End",
  attack_ms: "Attack",
  decay_ms: "Decay",
  sustain: "Sustain",
  release_ms: "Release",
};

/** Descriptor unit → the short suffix shown after the label ("st" for
 * semitones, nothing for 0–1 fractions). */
const PAD_UNIT: Record<string, string> = {
  dB: "dB",
  semitones: "st",
  ms: "ms",
  fraction: "",
};

/** One kit pad from the `get_context` mirror, parsed defensively. */
interface PadView {
  id: string;
  key: number;
  label: string;
  /** Finite numeric fields, keyed by `update_pad` arg name. */
  values: Record<string, number>;
  /** Choke group 0–16 (0 = none); untrusted values fall back to 0. */
  choke: number;
  /** Pad mode; anything but `"gated"` mirrors as `"one_shot"`. */
  mode: "one_shot" | "gated";
  /** Pad muted. */
  mute: boolean;
  /** Pad soloed. */
  solo: boolean;
}

function parsePads(
  track: ContextTrack | undefined,
  audio?: Record<string, { name?: unknown }>,
): PadView[] {
  const pads = track?.kind?.instrument?.mode?.pads;
  if (!Array.isArray(pads)) return [];
  return pads.flatMap((p) => {
    const v = p as Record<string, unknown> | null;
    const id = v?.id;
    const key = v?.key;
    if (
      v === null ||
      typeof id !== "string" ||
      id === "" ||
      typeof key !== "number" ||
      !Number.isInteger(key) ||
      key < 0 ||
      key > 127
    ) {
      return [];
    }
    const values: Record<string, number> = {};
    for (const f of PAD_SLIDERS) {
      const n = v[f];
      if (typeof n === "number" && Number.isFinite(n)) values[f] = n;
    }
    const c = v.choke;
    const choke =
      typeof c === "number" && Number.isInteger(c) && c >= 0 && c <= 16 ? c : 0;
    const mode = v.mode === "gated" ? "gated" : "one_shot";
    const mute = v.mute === true;
    const solo = v.solo === true;
    return [
      { id, key, label: padLabel(v.sample, audio), values, choke, mode, mute, solo },
    ];
  });
}

const KIND_LABELS: Record<InstrumentKind, string> = {
  kit: "Kit sampler",
  synth: "Synth",
  melodic: "Melodic sampler",
  gm: "GM instrument",
  gm_percussion: "GM percussion",
  soundfont: "SoundFont",
  slicer: "Slicer",
  plugin: "Plugin",
  resynth: "Resynth",
  none: "Instrument",
};

/** Display rounding for a param value (ints stay whole). */
const fmt = (v: number, d: ParamDesc): string =>
  d.kind === "int" ? String(Math.round(v)) : String(Number(v.toFixed(2)));

/** The visible label for a wire param name: first letter upper case.
 * Ids, data-testids and dispatched args keep the wire name itself. */
/** Short panel labels for params whose registry ids are written for
 * commands, not humans (`os_osc1_octave` → "Osc1 oct"). Everything not
 * listed still becomes "Cutoff hz" → sentence case without underscores. */
const PARAM_LABELS: Record<string, string> = {
  wave: "Wave",
  gain_db: "Gain",
  cutoff_hz: "Cutoff",
  resonance: "Resonance",
  filter_env_oct: "Filter env",
  amp_attack_ms: "Amp attack",
  amp_decay_ms: "Amp decay",
  amp_sustain: "Amp sustain",
  amp_release_ms: "Amp release",
  filt_attack_ms: "Filt attack",
  filt_decay_ms: "Filt decay",
  filt_sustain: "Filt sustain",
  filt_release_ms: "Filt release",
  pitch_env_semis: "Pitch env",
  pitch_env_decay_ms: "Pitch env decay",
  drive: "Drive",
  mono: "Mono",
  glide_ms: "Glide",
  os_osc1_octave: "Osc1 oct",
  os_osc1_detune: "Osc1 detune",
  os_osc1_pw: "Osc1 width",
  os_osc1_level: "Osc1 level",
  os_osc2_wave: "Osc2 wave",
  os_osc2_octave: "Osc2 oct",
  os_osc2_detune: "Osc2 detune",
  os_osc2_pw: "Osc2 width",
  os_osc2_level: "Osc2 level",
  os_osc2_sync: "Osc2 sync",
  os_sub_level: "Sub level",
  os_noise_level: "Noise level",
  os_noise_color: "Noise color",
  os_filter_keytrack: "Key track",
  os_lfo1_rate_hz: "LFO1 rate",
  os_lfo1_shape: "LFO1 shape",
  os_lfo2_rate_hz: "LFO2 rate",
  os_lfo2_shape: "LFO2 shape",
  os_mod1_src: "Mod1 source",
  os_mod1_dst: "Mod1 dest",
  os_mod1_amt: "Mod1 amount",
  os_mod2_src: "Mod2 source",
  os_mod2_dst: "Mod2 dest",
  os_mod2_amt: "Mod2 amount",
  os_mod3_src: "Mod3 source",
  os_mod3_dst: "Mod3 dest",
  os_mod3_amt: "Mod3 amount",
  os_spread: "Spread",
};

const displayName = (name: string): string => {
  if (PARAM_LABELS[name]) return PARAM_LABELS[name];
  if (name === "") return name;
  const words = name.replace(/_/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
};

/** DVN-1 Osmium's knob sections. The first stays open; the deeper
 * sections are visible one click away instead of overwhelming the
 * first-time user with fifty knobs at once. */
const OSMIUM_SECTIONS: { label: string; open: boolean; ids: string[] }[] = [
  {
    label: "Voice",
    open: true,
    ids: ["wave", "gain_db", "drive", "mono", "glide_ms", "os_spread"],
  },
  {
    label: "Oscillators",
    open: false,
    ids: [
      "os_osc1_octave",
      "os_osc1_detune",
      "os_osc1_pw",
      "os_osc1_level",
      "os_osc2_wave",
      "os_osc2_octave",
      "os_osc2_detune",
      "os_osc2_pw",
      "os_osc2_level",
      "os_osc2_sync",
      "os_sub_level",
      "os_noise_level",
      "os_noise_color",
    ],
  },
  {
    label: "Filter",
    open: false,
    ids: [
      "cutoff_hz",
      "resonance",
      "filter_env_oct",
      "os_filter_keytrack",
      "filt_attack_ms",
      "filt_decay_ms",
      "filt_sustain",
      "filt_release_ms",
    ],
  },
  {
    label: "Envelopes",
    open: false,
    ids: [
      "amp_attack_ms",
      "amp_decay_ms",
      "amp_sustain",
      "amp_release_ms",
      "pitch_env_semis",
      "pitch_env_decay_ms",
    ],
  },
  {
    label: "Modulation",
    open: false,
    ids: [
      "os_lfo1_rate_hz",
      "os_lfo1_shape",
      "os_lfo2_rate_hz",
      "os_lfo2_shape",
      "os_mod1_src",
      "os_mod1_dst",
      "os_mod1_amt",
      "os_mod2_src",
      "os_mod2_dst",
      "os_mod2_amt",
      "os_mod3_src",
      "os_mod3_dst",
      "os_mod3_amt",
    ],
  },
];

/** Symbolic readouts for integer params that are really small enums —
 * the command value stays numeric, but nobody should have to memorize
 * that mod source 2 means LFO 2. */
const INT_VALUE_LABELS: Record<string, string[]> = {
  wave: ["Sine", "Saw", "Square", "Triangle"],
  os_osc2_wave: ["Sine", "Saw", "Square", "Triangle"],
  mono: ["Poly", "Mono"],
  os_osc2_sync: ["Off", "On"],
  os_lfo1_shape: ["Sine", "Triangle", "Saw", "Square", "Random"],
  os_lfo2_shape: ["Sine", "Triangle", "Saw", "Square", "Random"],
  os_mod1_src: ["Off", "LFO1", "LFO2", "Filter env", "Velocity", "Key", "Random"],
  os_mod2_src: ["Off", "LFO1", "LFO2", "Filter env", "Velocity", "Key", "Random"],
  os_mod3_src: ["Off", "LFO1", "LFO2", "Filter env", "Velocity", "Key", "Random"],
  os_mod1_dst: ["None", "Pitch", "Osc2 pitch", "Pulse width", "Cutoff", "Resonance", "Drive", "Pan", "Amp"],
  os_mod2_dst: ["None", "Pitch", "Osc2 pitch", "Pulse width", "Cutoff", "Resonance", "Drive", "Pan", "Amp"],
  os_mod3_dst: ["None", "Pitch", "Osc2 pitch", "Pulse width", "Cutoff", "Resonance", "Drive", "Pan", "Amp"],
};

/** Readout text for a numeric param: the melodic sampler's `root` is a
 * MIDI note, so it reads as a note name (35 → "B1") — the value the
 * slider dispatches stays a MIDI number. */
const valueText = (v: number, d: ParamDesc): string => {
  if (d.name === "root") return noteName(Math.round(v));
  const labels = INT_VALUE_LABELS[d.name];
  if (labels) return labels[Math.round(v)] ?? fmt(v, d);
  return fmt(v, d);
};

/** One numeric param: a slider that previews on `input` and dispatches
 * ONE `set_instrument_param` on release (`change`/`pointerup`). */
function ParamSlider(props: {
  transport: Transport;
  trackId: () => string | undefined;
  desc: ParamDesc;
  value: () => number;
  onError: (err: UiError | null) => void;
}) {
  // The gesture/commit overlay survives pointerup until the mirrored
  // instrument param proves the release commit landed (no bounce-back).
  const hold = createCommitHold(props.value);
  const livePreview = createLivePreview(props.transport);
  onCleanup(() => livePreview.cancel());
  const shown = () => hold.draft() ?? props.value();

  const previewValue = (raw: number) => {
    const tid = props.trackId();
    if (tid === undefined || !Number.isFinite(raw)) return;
    const v = props.desc.kind === "int" ? Math.round(raw) : raw;
    livePreview.send({
      cmd: "preview_param",
      args: {
        target: { kind: "instrument_param", track: tid, param: props.desc.name },
        value: v,
      },
    });
  };

  const commitValue = (raw: number) => {
    const v = props.desc.kind === "int" ? Math.round(raw) : raw;
    const tid = props.trackId();
    if (tid === undefined) {
      hold.cancel();
      return;
    }
    if (!hold.commit(v)) return;
    livePreview.cancel();
    props.transport
      .dispatch({
        cmd: "set_instrument_param",
        args: {
          track: tid,
          param: props.desc.name,
          value: v,
        },
      })
      .then((r) =>
        props.onError(
          r.ok
            ? null
            : uiError(`set ${props.desc.name.replace(/_/g, " ")}`, r.error),
        ),
      );
  };
  const commit = (el: HTMLInputElement) => commitValue(Number(el.value));

  const label = () =>
    `${displayName(props.desc.name)}${props.desc.unit !== null ? ` (${props.desc.unit})` : ""}`;
  return (
    <Knob
      testId={`param-${props.desc.name}`}
      label={displayName(props.desc.name)}
      valueText={valueText(shown(), props.desc)}
      value={shown()}
      min={props.desc.min ?? 0}
      max={props.desc.max ?? 1}
      step={props.desc.kind === "int" ? 1 : "any"}
      color={knobColor(props.desc.name)}
      title={`${label()}: drag up/down to preview; releasing commits it to the instrument. Middle-click resets it.`}
      defaultValue={typeof props.desc.default === "number" ? props.desc.default : undefined}
      onPreview={(v) => {
        hold.preview(v);
        previewValue(v);
      }}
      onCommit={commitValue}
      onRangeInput={(e) => {
        const v = Number(e.currentTarget.value);
        hold.preview(v);
        previewValue(v);
      }}
      onRangeChange={(e) => commit(e.currentTarget)}
      onRangePointerUp={(e) => commit(e.currentTarget)}
    />
  );
}

/** One enum param (e.g. a melodic sampler's `sample`): a pick commits
 * ONE `set_instrument_param` with the string value. */
function ParamEnum(props: {
  transport: Transport;
  trackId: () => string | undefined;
  desc: ParamDesc;
  value: () => string;
  onError: (err: UiError | null) => void;
}) {
  return (
    <label class="iparam">
      <span class="iparam-name">{displayName(props.desc.name)}</span>
      <select
        data-testid={`param-${props.desc.name}`}
        value={props.value()}
        title={`${displayName(props.desc.name)}: pick a value to commit it to the instrument.`}
        onChange={(e) => {
          const v = e.currentTarget.value;
          const tid = props.trackId();
          if (tid === undefined || v === "" || v === props.value()) return;
          props.transport
            .dispatch({
              cmd: "set_instrument_param",
              args: {
                track: tid,
                param: props.desc.name,
                value: v,
              },
            })
            .then((r) =>
              props.onError(
                r.ok
                  ? null
                  : uiError(
                      `set ${props.desc.name.replace(/_/g, " ")}`,
                      r.error,
                    ),
              ),
            );
        }}
      >
        <Show when={props.value() === ""}>
          <option value="">Pick a {displayName(props.desc.name)}…</option>
        </Show>
        <For each={props.desc.values}>
          {(v) => <option value={v}>{v.replace(/^kit:/, "")}</option>}
        </For>
      </select>
    </label>
  );
}

/** One numeric pad field: previews locally on `input`, dispatches ONE
 * `update_pad` on release (`change`/`pointerup`), never per move —
 * same gesture contract as `ParamSlider`. */
function PadSlider(props: {
  transport: Transport;
  trackId: () => string | undefined;
  padId: () => string | undefined;
  desc: ParamDesc;
  label: string;
  unit: string;
  value: () => number;
  readOnly: () => boolean;
  onError: (err: UiError | null) => void;
}) {
  // Like instrument params, the release value stays visible until the
  // mirrored pad catches up instead of flashing the pre-drag value.
  const hold = createCommitHold(props.value);
  const shown = () => hold.draft() ?? props.value();

  const commitValue = (raw: number) => {
    const v = props.desc.kind === "int" ? Math.round(raw) : raw;
    const tid = props.trackId();
    const pid = props.padId();
    if (props.readOnly() || tid === undefined || pid === undefined) {
      hold.cancel();
      return;
    }
    if (!hold.commit(v)) return;
    props.transport
      .dispatch({
        cmd: "update_pad",
        args: { track: tid, pad: pid, [props.desc.name]: v },
      })
      .then((r) =>
        props.onError(
          r.ok
            ? null
            : uiError(`set the ${props.label.toLowerCase()}`, r.error),
        ),
      );
  };
  const commit = (el: HTMLInputElement) => commitValue(Number(el.value));

  const label = () =>
    `${props.label}${props.unit !== "" ? ` (${props.unit})` : ""}`;
  return (
    <Knob
      testId={`pad-param-${props.desc.name}`}
      label={props.label}
      valueText={fmt(shown(), props.desc)}
      value={shown()}
      min={props.desc.min ?? 0}
      max={props.desc.max ?? 1}
      step={props.desc.kind === "int" ? 1 : "any"}
      color={knobColor(props.desc.name)}
      disabled={props.readOnly()}
      title={`${label()}: drag up/down to preview; releasing commits it to the pad. Middle-click resets it.`}
      defaultValue={typeof props.desc.default === "number" ? props.desc.default : undefined}
      onPreview={(v) => hold.preview(v)}
      onCommit={commitValue}
      onRangeInput={(e) => hold.preview(Number(e.currentTarget.value))}
      onRangeChange={(e) => commit(e.currentTarget)}
      onRangePointerUp={(e) => commit(e.currentTarget)}
      onRangePointerCancel={() => hold.cancel()}
    />
  );
}

export default function InstrumentPanel(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  /** A started take rolls the transport without a doc change, so the
   * app's transport mirror must be told to re-query. */
  onTransportChange?: () => void;
}) {
  const [presets, setPresets] = createSignal<PresetOption[]>([]);
  const [params, setParams] = createSignal<ParamDesc[]>([]);
  const [error, setError] = createSignal<UiError | null>(null);

  const target = createMemo(() => openPatternTarget(props.context()));
  const trackId = () => target().trackId;
  const track = createMemo(() =>
    props.context()?.project.tracks?.find((t) => t.id === trackId()),
  );
  const kind = createMemo(() => kindOf(track()));

  /** The capture block's flavor: "hum" on melodic tracks (synth,
   * melodic sampler), "beatbox" on kit tracks, hidden on
   * slicer/audio/none — a Slicer's docked row is for slicing, so the
   * mic take stays on the instruments that sing back notes. */
  const captureKind = createMemo((): "hum" | "beatbox" | null =>
    kind() === "kit"
      ? "beatbox"
      : kind() === "synth" ||
          kind() === "melodic" ||
          kind() === "gm" ||
          kind() === "soundfont"
        ? "hum"
        : kind() === "gm_percussion"
          ? "beatbox"
        : null,
  );
  const [captureBars, setCaptureBars] = createSignal(4);
  const [capturePending, setCapturePending] = createSignal(false);
  const [captureStatus, setCaptureStatus] = createSignal<UiError | null>(null);
  /** The take `record_bars` started — set until its `job_status` poll
   * reports done/cancelled/error, whichever track the block shows. */
  const [captureTake, setCaptureTake] = createSignal<CaptureTake | null>(null);
  /** Stop sends ONE `cancel_job` then waits on the poll — this latches
   * the button disabled until the take's end state docks. */
  const [captureStopSent, setCaptureStopSent] = createSignal(false);
  /** Hum-only gesture option: snap detected notes to the project key.
   * Local UI state — it travels in the one hum_to_notes dispatch,
   * never in the doc. */
  const [keySnap, setKeySnap] = createSignal(true);
  /** View-local: the synth/melodic knob block folded away (one click
   * instead of closing every Osmium section). */
  const [paramsOpen, setParamsOpen] = createSignal(true);

  /** A "Slicer" preset pick waits here until the Source select names
   * an imported file — `set_instrument` "slicer" needs `audio`, so the
   * pick alone never dispatches. Holds the track it was made on: a
   * track switch hides the pick on its own (no effect, no reset
   * timing). */
  const [slicerPickFor, setSlicerPickFor] = createSignal<string | null>(null);

  /** The slicer's current audio id, or "" on any other instrument. */
  const slicerAudio = (): string => {
    const i = track()?.kind?.instrument as
      { type?: unknown; audio?: unknown } | undefined;
    return i?.type === "slicer" && typeof i.audio === "string" ? i.audio : "";
  };

  /** `project.audio` entries for the Source select (untrusted). */
  const audioEntries = (): { id: string; name: string }[] => {
    const audio = props.context()?.project.audio;
    if (audio === undefined || audio === null) return [];
    return Object.values(audio).flatMap((a) =>
      a !== null && typeof a === "object" && typeof a.id === "string"
        ? [{ id: a.id, name: typeof a.name === "string" ? a.name : a.id }]
        : [],
    );
  };

  /** The Source row shows standalone for a pending slicer pick on
   * this track; on a real slicer the same row lives inside the Slicer
   * view's controls row (passed in as children). */
  const showSlicerPick = () =>
    kind() !== "slicer" && slicerPickFor() === trackId();

  const pluginName = (): string => {
    const i = track()?.kind?.instrument as
      { plugin?: { name?: unknown } } | undefined;
    return typeof i?.plugin?.name === "string" ? i.plugin.name : "Plugin";
  };

  const instrumentLabel = () =>
    kind() === "plugin"
      ? pluginName()
      : kind() === "soundfont"
        ? `${sf()?.name ?? "SoundFont"}`
        : KIND_LABELS[kind()];

  /** The open track's SoundFont fields from the (untrusted) mirror. */
  const sf = createMemo(() => {
    if (kind() !== "soundfont") return null;
    const i = track()?.kind?.instrument as unknown as
      | Record<string, unknown>
      | undefined;
    return {
      font: typeof i?.font === "string" ? i.font : "",
      name: typeof i?.name === "string" ? i.name : "SoundFont",
      value: `${Number(i?.bank)}:${Number(i?.preset)}`,
    };
  });
  /** The font's presets (`list_soundfont_presets`), refetched when the
   * track or its font changes; a stale reply never lands. */
  const [sfPresets, setSfPresets] = createSignal<
    { value: string; label: string }[]
  >([]);
  let sfSeq = 0;
  createEffect(
    on(
      () => [trackId(), sf()?.font] as const,
      ([tid, font]) => {
        const mine = ++sfSeq;
        if (tid === undefined || !font) {
          setSfPresets([]);
          return;
        }
        props.transport
          .query({ query: "list_soundfont_presets", args: { track: tid } })
          .then(
            (v) => {
              if (mine !== sfSeq) return;
              const rows = (v as { presets?: unknown })?.presets;
              setSfPresets(
                (Array.isArray(rows) ? rows : []).flatMap((r) => {
                  const p = r as Record<string, unknown> | null;
                  if (typeof p?.bank !== "number" || typeof p?.preset !== "number") {
                    return [];
                  }
                  const name = typeof p.name === "string" ? p.name : "";
                  return [
                    {
                      value: `${p.bank}:${p.preset}`,
                      label: `${p.bank === 128 ? "Drums · " : ""}${name || `Preset ${p.preset}`}`,
                    },
                  ];
                }),
              );
            },
            (e: unknown) => {
              if (mine !== sfSeq) return;
              setSfPresets([]);
              setError(uiError("read this SoundFont's sounds", e));
            },
          );
      },
    ),
  );
  const onSfPresetChange = (value: string) => {
    const tid = trackId();
    const [bank, preset] = value.split(":").map(Number);
    if (tid === undefined || value === sf()?.value) return;
    props.transport
      .dispatch({ cmd: "set_soundfont", args: { track: tid, bank, preset } })
      .then((r) => setError(r.ok ? null : uiError("switch the SoundFont sound", r.error)));
  };

  onMount(() => {
    props.transport
      .query({ query: "list_instruments_and_presets", args: {} })
      .then(
        (v) => setPresets(parsePresets(v)),
        () => {
          // Keep the empty list on transport failure.
        },
      );
  });

  // Param descriptors follow the open track; a stale reply must not
  // overwrite a newer track's list. Kit tracks get one descriptor per
  // `update_pad` field — they feed the per-pad strip, not ParamSlider.
  let seq = 0;
  const refreshParams = () => {
    const mine = ++seq;
    const tid = trackId();
    if (
      tid === undefined ||
      kind() === "slicer" ||
      track()?.kind?.type === "audio"
    ) {
      setParams([]);
      return;
    }
    props.transport
      .query({ query: "list_param_descriptors", args: { track: tid } })
      .then(
        (v) => {
          if (mine === seq) setParams(parseDescriptors(v));
        },
        () => {
          if (mine === seq) setParams([]);
        },
      );
  };
  // The scope key is a string so the memo only notifies on a real
  // track/kind switch — `target()` mints a new object on every mirror
  // refresh, which would wipe the status line the moment a capture's
  // own landing pushes project_changed. `refreshParams` reads the
  // same memos, so it runs untracked or the effect still subscribes
  // to every context update through it.
  const captureScope = createMemo(() => `${trackId() ?? ""}${kind()}`);
  createEffect(() => {
    captureScope();
    // A track or kind switch retires the last capture's status line.
    setCaptureStatus(null);
    untrack(refreshParams);
  });
  onCleanup(props.transport.onChange(refreshParams));

  // Kit pads: the strip edits the pick from Steps' pad-name buttons,
  // or the kit's first pad by default (padSelection.ts).
  const pads = createMemo(() => (kind() === "kit" ? parsePads(track(), props.context()?.project.audio) : []));
  const pad = createMemo(() => effectivePad(trackId(), pads()));

  // The open pattern's row lengths feed the strip's Row length field —
  // kit tracks only, re-queried on every transport change like params.
  const [kitPattern, setKitPattern] = createSignal<PatternView | null>(null);
  let kitSeq = 0;
  const refreshKitPattern = () => {
    const mine = ++kitSeq;
    const pid = target().patternId;
    if (kind() !== "kit" || pid === undefined) {
      setKitPattern(null);
      return;
    }
    props.transport
      .query({ query: "get_pattern", args: { pattern: pid } })
      .then(
        (v) => {
          if (mine === kitSeq) setKitPattern(parsePattern(v));
        },
        () => {
          // Keep the last good pattern on transport failure.
        },
      );
  };
  const kitPatternId = createMemo(() =>
    kind() === "kit" ? target().patternId : undefined,
  );
  createEffect(() => {
    kitPatternId();
    untrack(refreshKitPattern);
  });
  onCleanup(props.transport.onChange(refreshKitPattern));

  const kitPatternSteps = createMemo(() =>
    Math.max(1, Math.floor((kitPattern()?.length_ticks ?? 0) / STEP_TICKS)),
  );

  /** Steps in the selected pad's row (its own length or the pattern's). */
  const padRowLength = () => {
    const p = pad();
    if (p === null) return kitPatternSteps();
    return kitPattern()?.row_lengths[String(p.key)] ?? kitPatternSteps();
  };

  /** Choke group options come from the "choke" descriptor's max. */
  const chokeMax = () => params().find((d) => d.name === "choke")?.max ?? 16;
  const chokeOptions = () => {
    const max = chokeMax();
    const opts = Array.from({ length: max + 1 }, (_, i) => i);
    const cur = pad()?.choke ?? 0;
    // A mirrored group above the descriptor max still shows the truth.
    return cur > max ? [...opts, cur] : opts;
  };

  // While a history preview is active the strip is read-only: edits
  // snap back to the mirror value — the scrubber's banner explains why.
  const readOnly = () => props.context()?.previewing != null;

  /** One `update_pad`/`remove_pad` from a strip control; a failed one
   * snaps the DOM control back to the mirror value. */
  const runPad = (cmd: Command, revert?: () => void) => {
    props.transport.dispatch(cmd).then((r) => {
      setError(r.ok ? null : uiError(actionForCmd(cmd.cmd), r.error));
      if (!r.ok) revert?.();
    });
  };

  const pickPad = (input: HTMLSelectElement) => {
    const tid = trackId();
    if (tid !== undefined) setPadPick({ track: tid, pad: input.value });
  };

  // Null-safe accessors for the strip's JSX — `pad()` flips to null
  // the moment the kit empties, before Show disposes the strip.
  const padId = () => pad()?.id ?? "";
  const padName = () => pad()?.label ?? "pad";
  const padChoke = () => pad()?.choke ?? 0;
  const padMode = () => pad()?.mode ?? "one_shot";

  /** The Hum/Beatbox click dispatches ONE command —
   * `hum_to_notes`/`beatbox_to_pattern` with the picked bar count.
   * The reply's `job_id` starts the `job_status` poll chain (~250 ms,
   * only while the take reports `running`); the docked status line
   * counts bars and offers Stop, then docks the end state. A take
   * keeps running on its own track when the panel moves to another —
   * the line names the track there and no second take can start. */
  const startCapture = () => {
    const tid = trackId();
    const capture = captureKind();
    if (
      tid === undefined ||
      capture === null ||
      capturePending() ||
      captureTake() !== null
    ) {
      return;
    }
    const bars = captureBars();
    const name = track()?.name ?? tid;
    const cmd = capture === "hum" ? "hum_to_notes" : "beatbox_to_pattern";
    const action =
      capture === "hum"
        ? "turn the hum into notes"
        : "turn the beatbox into a pattern";
    setCapturePending(true);
    setCaptureStatus({ text: `Recording ${bars} bars…` });
    props.transport
      .dispatch({
        cmd,
        args: {
          track: tid,
          record_bars: bars,
          ...(capture === "hum" ? { key_snap: keySnap() } : {}),
        },
      })
      .then(
        (r) => {
          setCapturePending(false);
          if (captureDisposed) return;
          // The panel moved to another track while the call was in
          // flight — the landing is real but this status line is not.
          const here = trackId() === tid;
          if (!r.ok) {
            if (here) setCaptureStatus(uiError(action, r.error));
            // A missing model: swap the button for the download step.
            if (capture === "hum") checkHumModel();
            return;
          }
          const v = r.value as {
            job_id?: unknown;
            bars?: unknown;
            pattern_id?: unknown;
          } | null;
          if (typeof v?.job_id === "string") {
            // A `record_bars` take: the job runs until a poll lands it
            // (or a cancel stops it) — track it on whichever track
            // the block ends up showing.
            const jobId = v.job_id;
            setCaptureTake({
              jobId,
              trackId: tid,
              trackName: name,
              kind: capture,
              barsDone: 0,
              barsTotal:
                typeof v.bars === "number" &&
                Number.isInteger(v.bars) &&
                v.bars >= 1
                  ? v.bars
                  : bars,
              peakDb: -96,
              loudestDb: -96,
            });
            setCaptureStopSent(false);
            setCaptureStatus(null);
            props.onTransportChange?.();
            // First poll on the same ~250 ms tick as the rest — the
            // just-started take reads "Recording bar 1" until then.
            captureTimer = setTimeout(
              () => pollCaptureJob(jobId),
              CAPTURE_JOB_POLL_MS,
            );
            return;
          }
          if (!here) return;
          // A `pattern_id` reply is the `audio`-source contract — the
          // take already landed synchronously.
          setCaptureStatus(
            typeof v?.pattern_id === "string"
              ? { text: "New alternative added" }
              : {
                  text: "Couldn't start the take — the reply was empty. Try again.",
                  detail: `${cmd} returned no job_id`,
                },
          );
        },
        (e) => {
          setCapturePending(false);
          if (captureDisposed || trackId() !== tid) return;
          setCaptureStatus(uiError(action, e));
        },
      );
  };

  // The poll chain's each reply decides: running → update the bar
  // count and poll again in ~250 ms; done → "New alternative added"
  // (the landing's own project_changed refreshes the mirror);
  // cancelled → the nothing-added note; error → the uiError mapping.
  // A failed or malformed reply stops the chain rather than guessing.
  let captureTimer: ReturnType<typeof setTimeout> | undefined;
  let captureDisposed = false;
  onCleanup(() => {
    captureDisposed = true;
    if (captureTimer !== undefined) clearTimeout(captureTimer);
    if (humTimer !== undefined) clearTimeout(humTimer);
  });

  /** Hum needs the Basic Pitch model. A first-time user doesn't know
   * that, so the block checks `ml_status` and offers the download in
   * place of the Hum button. A host without a basic-pitch row stays
   * "ready" (the command's own error still teaches the fix). */
  const [humModel, setHumModel] = createSignal<
    "ready" | "missing" | "downloading" | "no_runtime"
  >("ready");
  const [humDlPct, setHumDlPct] = createSignal(0);
  let humTimer: ReturnType<typeof setTimeout> | undefined;
  const checkHumModel = () => {
    if (humTimer !== undefined) clearTimeout(humTimer);
    humTimer = undefined;
    props.transport.query({ query: "ml_status", args: {} }).then(
      (v) => {
        if (captureDisposed) return;
        const o = v as { runtime_available?: unknown; models?: unknown } | null;
        const m = (Array.isArray(o?.models) ? o.models : []).find(
          (x) => (x as { name?: unknown } | null)?.name === "basic-pitch",
        ) as
          | {
              ready?: unknown;
              downloading?: unknown;
              bytes_done?: unknown;
              bytes_total?: unknown;
              error?: unknown;
            }
          | undefined;
        if (m === undefined) return void setHumModel("ready");
        // Model files on disk don't help without the runtime.
        if (o?.runtime_available === false) return void setHumModel("no_runtime");
        if (m.ready === true) return void setHumModel("ready");
        if (m.downloading !== true) {
          // A download that just failed says why, not just "Download" again.
          if (humModel() === "downloading" && typeof m.error === "string") {
            setCaptureStatus(uiError("download the hum model", m.error));
          }
          return void setHumModel("missing");
        }
        setHumModel("downloading");
        const done = typeof m.bytes_done === "number" ? m.bytes_done : 0;
        const total = typeof m.bytes_total === "number" ? m.bytes_total : 0;
        setHumDlPct(total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0);
        humTimer = setTimeout(checkHumModel, 1000);
      },
      () => {
        // Unknown: leave the button usable; its own error teaches the fix.
      },
    );
  };
  createEffect(
    on(captureKind, (k) => {
      if (k === "hum") checkHumModel();
    }),
  );
  const downloadHumModel = () => {
    if (humModel() === "downloading") return;
    setHumModel("downloading");
    setHumDlPct(0);
    setCaptureStatus(null);
    props.transport
      .dispatch({ cmd: "download_model", args: { name: "basic-pitch" } })
      .then(
        (r) => {
          if (captureDisposed) return;
          if (!r.ok) {
            setHumModel("missing");
            setCaptureStatus(uiError("download the hum model", r.error));
            return;
          }
          checkHumModel();
        },
        (e) => {
          if (captureDisposed) return;
          setHumModel("missing");
          setCaptureStatus(uiError("download the hum model", e));
        },
      );
  };
  /** Shown under the meter when the take is close to silence. */
  const captureTooQuiet = () => {
    const job = captureTake();
    return job !== null && job.barsDone >= 1 && job.loudestDb < CAPTURE_QUIET_DB;
  };

  const pollCaptureJob = (jobId: string) => {
    props.transport
      .query({ query: "job_status", args: { job_id: jobId } })
      .then(
        (v) => {
          if (captureDisposed) return;
          const job = captureTake();
          if (job === null || job.jobId !== jobId) {
            // The take already ended or was replaced — drop the reply.
            captureTimer = undefined;
            return;
          }
          const st = parseCaptureJob(v);
          if (st === null) {
            captureTimer = undefined;
            setCaptureTake(null);
            setCaptureStatus({
              text: "Couldn't check on the recording — try again.",
              detail: "job_status returned an unreadable reply",
            });
            return;
          }
          if (st.state === "running") {
            setCaptureTake({
              ...job,
              barsDone: Math.min(st.barsDone, job.barsTotal),
              barsTotal: st.barsTotal ?? job.barsTotal,
              peakDb: st.peakDb ?? job.peakDb,
              loudestDb: Math.max(job.loudestDb, st.peakDb ?? -96),
            });
            captureTimer = setTimeout(
              () => pollCaptureJob(jobId),
              CAPTURE_JOB_POLL_MS,
            );
            return;
          }
          captureTimer = undefined;
          setCaptureTake(null);
          // The take landed on its own track — when the block is
          // showing another one the line says whose take ended.
          const on = trackId() !== job.trackId ? ` on ${job.trackName}` : "";
          if (st.state === "done") {
            setCaptureStatus({ text: `New alternative added${on}` });
          } else if (st.state === "cancelled") {
            setCaptureStatus({
              text: `Recording stopped${on}. Nothing was added.`,
            });
          } else {
            setCaptureStatus(
              uiError(
                job.kind === "hum"
                  ? "turn the hum into notes"
                  : "turn the beatbox into a pattern",
                st.error ?? "the capture failed",
              ),
            );
          }
        },
        () => {
          if (captureDisposed) return;
          captureTimer = undefined;
          setCaptureTake(null);
          setCaptureStatus({
            text: "Lost contact with the recording — it may still be running; check the track in a moment.",
            detail: "lost contact with the capture job",
          });
        },
      );
  };

  /** The docked Stop: ONE `cancel_job` — the poll chain reads the
   * take's cancelled state on its next tick and docks the note. The
   * button latches disabled until then; a failed cancel re-arms it
   * and docks the error instead. */
  const stopCapture = () => {
    const job = captureTake();
    if (job === null || captureStopSent()) return;
    setCaptureStopSent(true);
    props.transport
      .dispatch({ cmd: "cancel_job", args: { job_id: job.jobId } })
      .then(
        (r) => {
          if (captureDisposed) return;
          if (!r.ok) {
            setCaptureStopSent(false);
            setCaptureStatus(uiError("stop the recording", r.error));
          }
        },
        (e) => {
          if (captureDisposed) return;
          setCaptureStopSent(false);
          setCaptureStatus(uiError("stop the recording", e));
        },
      );
  };

  /** What the status line reads while a take runs: the bar counter
   * until the last bar is in, then the model's "turning it into…"
   * step. On a track other than the take's own the name tags along
   * ("Recording bar 2 of 4 on Lead…") so the docked Stop stays
   * honest. */
  const captureRunningText = (): string | null => {
    const job = captureTake();
    if (job === null) return null;
    const on = job.trackId !== trackId() ? ` on ${job.trackName}` : "";
    if (job.barsDone >= job.barsTotal) {
      return job.kind === "hum"
        ? `Got it — turning it into notes${on}, this takes a few seconds…`
        : `Got it — turning it into a pattern${on}, this takes a few seconds…`;
    }
    return `Recording bar ${Math.min(job.barsDone + 1, job.barsTotal)} of ${job.barsTotal}${on}…`;
  };

  /** The status line's text: a docked note (terminal state, cancel
   * error, pending) wins over the live bar count. */
  const captureStatusText = (): string | null =>
    captureStatus()?.text ?? captureRunningText();

  const pickPreset = (preset: string) => {
    const tid = trackId();
    if (tid === undefined) return;
    props.transport
      .dispatch({ cmd: "set_instrument", args: { track: tid, preset } })
      .then((r) => setError(r.ok ? null : uiError("load the preset", r.error)));
  };

  // The picker shows the instrument kind, not the last pick — the doc
  // stores no preset id, so "which preset is loaded" is unknowable and
  // the panel never pretends otherwise. After a pick the DOM select
  // snaps back to the kind label.
  const onPresetChange = (e: { currentTarget: HTMLSelectElement }) => {
    const preset = e.currentTarget.value;
    e.currentTarget.value = "";
    // The slicer preset needs an audio id: hold the pick and let the
    // Source select dispatch the one `set_instrument` instead of
    // sending a command the core would reject.
    setSlicerPickFor(preset === "slicer" ? (trackId() ?? null) : null);
    if (preset !== "slicer") pickPreset(preset);
  };

  /** The Import… button's inline path field in browser mode (outside
   * Tauri pickPaths says "no-dialog" — there is no native picker). */
  const [slicerImportPath, setSlicerImportPath] = createSignal("");
  const [slicerImportOpen, setSlicerImportOpen] = createSignal(false);

  /** Import a file and load it as this track's Slicer source in ONE
   * undo step — `import_audio` then `set_instrument` inside one
   * `begin_tx`…`end_tx` (end always sent once begin succeeded, like
   * dropAudioFiles). Resolves a pending Slicer preset pick too. */
  const importForSlicer = async (path: string) => {
    const tid = trackId();
    const trimmed = path.trim();
    if (tid === undefined || trimmed === "") return;
    // Which step failed decides the visible text: only the actual
    // `import_audio` rejection keeps the "only WAV and MP3" line —
    // a failed begin_tx/set_instrument (or a malformed reply) is a
    // different problem and gets its own mapped message.
    let failedCmd = "import_audio";
    const send = async (cmd: Command) => {
      const r = await props.transport.dispatch(cmd);
      if (!r.ok) {
        failedCmd = cmd.cmd;
        throw new DispatchError(r.error.code, r.error.message);
      }
      return r.value;
    };
    try {
      failedCmd = "begin_tx";
      await send({
        cmd: "begin_tx",
        args: { label: "Import audio for Slicer" },
      });
      try {
        const v = await withImportStatus(trimmed, () =>
          send({ cmd: "import_audio", args: { path: trimmed } }),
        );
        const audio = (v as { audio_id?: unknown }).audio_id;
        if (typeof audio !== "string") {
          failedCmd = "malformed";
          throw new DispatchError(
            "malformed_reply",
            "import_audio returned no audio_id",
          );
        }
        await send({
          cmd: "set_instrument",
          args: { track: tid, preset: "slicer", audio },
        });
      } finally {
        await props.transport
          .dispatch({ cmd: "end_tx", args: {} })
          .catch(() => {});
      }
      setError(null);
      setSlicerImportPath("");
      setSlicerImportOpen(false);
      if (slicerPickFor() === tid) setSlicerPickFor(null);
    } catch (e) {
      if (failedCmd === "import_audio") {
        setError({
          text: `Couldn't import ${baseName(trimmed)}: only WAV and MP3 files work, and the path must be a full path to a file on this computer.`,
          detail: uiError("import the audio", e).detail,
        });
      } else {
        setError(
          uiError(
            failedCmd === "malformed"
              ? "import the audio"
              : actionForCmd(failedCmd),
            e,
          ),
        );
      }
    }
  };

  /** The native file dialog in Tauri; the docked inline path field
   * everywhere else. */
  const onSlicerImportClick = () => {
    pickPaths("audio").then(
      (r) => {
        if (r === "no-dialog") {
          setSlicerImportOpen((v) => !v);
          return;
        }
        const first = r[0];
        if (first !== undefined) void importForSlicer(first);
      },
      // A dead dialog plugin still leaves the inline field.
      () => setSlicerImportOpen(true),
    );
  };

  /** The Source pick is the commit: ONE `set_instrument` with both
   * the slicer preset and the chosen file. Picking the blank or the
   * already-set file snaps back without dispatching (re-setting the
   * same file would rebuild the slicer and drop its markers). */
  const onSlicerAudioChange = (e: { currentTarget: HTMLSelectElement }) => {
    const audio = e.currentTarget.value;
    const tid = trackId();
    if (tid === undefined || audio === "" || audio === slicerAudio()) {
      e.currentTarget.value = slicerAudio();
      return;
    }
    props.transport
      .dispatch({
        cmd: "set_instrument",
        args: { track: tid, preset: "slicer", audio },
      })
      .then((r) => {
        setError(r.ok ? null : uiError("load the slicer source", r.error));
        if (r.ok && slicerPickFor() === tid) setSlicerPickFor(null);
      });
  };

  /** The Slicer's Source controls: file picker + Import… button, the
   * Import… toggle's docked path field, and the no-audio-yet hint. One
   * copy shared by the pending-pick row (standalone in the strip) and
   * the Slicer view's controls row (passed in as children) — the two
   * mounts are mutually exclusive, so no testid ever duplicates. */
  const slicerSourceRow = () => (
    <>
      <div class="iparam">
        <span class="iparam-name">Source</span>
        <Show when={audioEntries().length > 0}>
          <select
            data-testid="slicer-audio-pick"
            value={slicerAudio()}
            title="Audio file the slicer chops — picking an imported file commits it to this track's slicer (undoable)."
            onChange={onSlicerAudioChange}
          >
            <option value="">Pick audio to slice…</option>
            {/* Index (not For): every get_context refresh mints
                fresh entry objects, and For's reference diff
                would rebuild the option nodes and drop the
                select's value. Index keys the nodes by
                position so the Source pick survives. */}
            <Index each={audioEntries()}>
              {(a) => <option value={a().id}>{a().name}</option>}
            </Index>
          </select>
        </Show>
        <button
          type="button"
          data-testid="slicer-audio-import"
          aria-label="Import an audio file for the Slicer"
          title="Import an audio file for the Slicer"
          onClick={onSlicerImportClick}
        >
          <FileUp />
          Import…
        </button>
      </div>
      <Show when={slicerImportOpen()}>
        <div class="iparam" data-testid="slicer-import-row">
          <input
            type="text"
            data-testid="slicer-import-input"
            placeholder="/path/to/file.wav"
            title="The full path of a WAV or MP3 file on this computer."
            value={slicerImportPath()}
            onInput={(e) => setSlicerImportPath(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                void importForSlicer(slicerImportPath());
              }
            }}
          />
          <button
            type="button"
            data-testid="slicer-import-submit"
            title="Import this file and load it as this track's Slicer source."
            onClick={() => void importForSlicer(slicerImportPath())}
          >
            Import
          </button>
        </div>
      </Show>
      <Show when={audioEntries().length === 0}>
        <p class="iparam-hint inext" data-testid="slicer-audio-empty">
          Import an audio file first: click Import… next to Source to pick a WAV
          or MP3 file.
        </p>
      </Show>
    </>
  );

  const numericValue = (d: ParamDesc): number => {
    const i = track()?.kind?.instrument;
    if (i?.type === "synth") {
      const v = i.params?.[d.name];
      if (typeof v === "number" && Number.isFinite(v)) return v;
    }
    if (
      i?.type === "sampler" &&
      i.mode?.type === "melodic" &&
      d.name === "root" &&
      typeof i.mode.root === "number"
    ) {
      return i.mode.root;
    }
    return typeof d.default === "number" ? d.default : (d.min ?? 0);
  };

  /** A Browser kit sample dropped on a melodic sampler loads it. */
  const melodicSample = () =>
    params().find((d) => d.name === "sample" && d.kind === "enum");
  const onSampleDrop = (ref: string) => {
    const tid = trackId();
    const d = melodicSample();
    if (kind() !== "melodic" || tid === undefined || !d) return;
    if (!d.values?.includes(ref)) {
      setError({
        text: "Only starter-kit samples load on a melodic sampler for now. Drop folder samples on a Steps pad row instead.",
        detail: ref,
      });
      return;
    }
    props.transport
      .dispatch({
        cmd: "set_instrument_param",
        args: {
          track: tid,
          param: "sample",
          value: ref,
        },
      })
      .then((r) => setError(r.ok ? null : uiError("load the sample", r.error)));
  };

  const [matchingOsmium, setMatchingOsmium] = createSignal(false);
  const [matchTarget, setMatchTarget] = createSignal("");
  const [matchStatus, setMatchStatus] = createSignal<string | null>(null);
  const runMatchOsmium = async () => {
    const tid = trackId();
    const target = matchTarget();
    if (!tid || !target || readOnly() || matchingOsmium()) return;
    setMatchingOsmium(true);
    setMatchStatus(null);
    setError(null);
    try {
      const r = await props.transport.dispatch({
        cmd: "match_synth",
        args: { track: tid, target },
      });
      if (!r.ok) {
        setError(uiError("match Osmium to the target sound", r.error));
        return;
      }
      const v = r.value as { summary?: unknown } | null;
      if (typeof v?.summary === "string") setMatchStatus(v.summary);
    } finally {
      setMatchingOsmium(false);
    }
  };

  /** One line telling the user what to do next with this instrument. */
  const nextStep = (): string | null => {
    // A pending Slicer pick shows its own source hint instead.
    if (slicerPickFor() === trackId() && kind() !== "slicer") return null;
    switch (kind()) {
      case "kit":
        return "Click steps in Steps (F6) to make a beat. Drag a Browser sample onto a row to swap that pad.";
      case "synth":
        return "Draw notes in Piano (F7), or play them on your computer keys (Z, X, C…).";
      case "plugin":
        return "Open its window to pick a sound, then draw notes in Piano (F7).";
      case "melodic":
        return melodicSample() && enumValue(melodicSample()!) === ""
          ? "1. Pick a sample below, or drag one from the Browser onto this panel.  2. Draw notes in Piano (F7)."
          : "Draw notes in Piano (F7). Drag another Browser sample here to swap it.";
      case "slicer":
        return "Double-click the waveform to add slice markers, or use Auto-slice — then play the slices from Steps (F6) or Piano (F7).";
      case "soundfont":
        return "Pick a sound in the Sound list, then draw notes in Piano (F7) or play them on your computer keys (Z, X, C…).";
      case "resynth":
        return "Play this resynthesized note on any key in Piano (F7) or on your computer keys (Z, X, C…) — formants stay fixed across pitches.";
      default:
        return "No instrument on this track yet: pick one from the list.";
    }
  };

  const enumValue = (d: ParamDesc): string => {
    const i = track()?.kind?.instrument;
    if (
      i?.type === "sampler" &&
      i.mode?.type === "melodic" &&
      d.name === "sample" &&
      typeof i.mode.sample === "string"
    ) {
      return i.mode.sample;
    }
    return typeof d.default === "string" ? d.default : "";
  };

  const renderParam = (d: ParamDesc) =>
    d.kind === "enum" ? (
      <ParamEnum
        transport={props.transport}
        trackId={trackId}
        desc={d}
        value={() => enumValue(d)}
        onError={setError}
      />
    ) : (
      <ParamSlider
        transport={props.transport}
        trackId={trackId}
        desc={d}
        value={() => numericValue(d)}
        onError={setError}
      />
    );

  const isOsmium = createMemo(
    () => kind() === "synth" && params().some((d) => d.name.startsWith("os_")),
  );
  const paramByName = createMemo(() => {
    const map = new Map<string, ParamDesc>();
    for (const d of params()) map.set(d.name, d);
    return map;
  });
  const sectionParams = (ids: string[]): ParamDesc[] =>
    ids.flatMap((id) => {
      const d = paramByName().get(id);
      return d ? [d] : [];
    });

  return (
    <div
      class="instrument-panel"
      data-testid="instrument-panel"
      aria-label="Instrument"
      ref={(el) => sampleDropTarget(el, { drop: onSampleDrop })}
    >
      <span class="region-label">Instrument</span>
      <Show
        when={track() !== undefined}
        fallback={
          <p class="iparam-hint" data-testid="instrument-empty">
            No instrument track.
          </p>
        }
      >
        <span
          class="instrument-track"
          data-testid="instrument-track"
          title="The selected track. Click a track header in the Playlist to switch."
        >
          {track()!.name}
        </span>
        <Show when={kind() === "synth" || kind() === "melodic"}>
          <button
            type="button"
            class="icon-btn"
            data-testid="instrument-params-toggle"
            aria-expanded={paramsOpen()}
            aria-label={paramsOpen() ? "Hide the sound settings" : "Show the sound settings"}
            title={paramsOpen() ? "Hide the sound settings (knobs) to free up space." : "Show the sound settings (knobs)."}
            onClick={() => setParamsOpen((v) => !v)}
          >
            {paramsOpen() ? <ChevronDown /> : <ChevronRight />}
          </button>
        </Show>
        <Show
          when={track()?.kind?.type !== "audio"}
          fallback={
            <p class="iparam-hint" data-testid="instrument-audio-hint">
              Audio track — plays audio clips; no instrument to edit.
            </p>
          }
        >
          <select
            data-testid="instrument-preset"
            value=""
            title="Load an instrument preset on this track (replaces the current instrument; undoable)."
            onChange={onPresetChange}
          >
            <option value="" disabled hidden selected>
              {instrumentLabel()}
            </option>
            <For each={presets()}>
              {(p) => <option value={p.id}>{p.name}</option>}
            </For>
          </select>
          <Show when={nextStep() !== null}>
            <p class="iparam-hint inext" data-testid="instrument-next">
              {nextStep()}
            </p>
          </Show>
          <Show when={kind() === "plugin" && trackId() !== undefined}>
            <PluginControls
              transport={props.transport}
              id={trackId()!}
              name={pluginName()}
              readOnly={props.context()?.previewing != null}
              version={props.context()}
            />
          </Show>
          {/* A pending Slicer pick shows ONLY the Source/Import… row
              and its hint: the track's own controls (kit pads, capture,
              params) stay hidden until the pick resolves or is
              abandoned — the strip is not a kit panel anymore. */}
          <Show when={showSlicerPick()}>
            <p class="iparam-hint inext" data-testid="slicer-pick-hint">
              Pick a file to slice — choosing a Source or importing one turns
              this track into a Slicer (undoable).
            </p>
            {slicerSourceRow()}
          </Show>
          {/* The capture block renders BEFORE the kind-specific
              content (the params strip has flex content that would
              shrink under it, hiding its own controls). */}
          <Show when={captureKind() !== null && !showSlicerPick()}>
            <div
              class="icapture"
              data-testid={
                captureKind() === "hum" ? "capture-hum" : "capture-beatbox"
              }
            >
              <label class="iparam">
                <span class="iparam-name">Bars</span>
                <select
                  data-testid="capture-bars"
                  value={captureBars()}
                  title="Bars to record from the input (1–16) at the project tempo."
                  onChange={(e) =>
                    setCaptureBars(Number(e.currentTarget.value))
                  }
                >
                  <For each={CAPTURE_BARS}>
                    {(b) => <option value={b}>{b}</option>}
                  </For>
                </select>
              </label>
              <Show when={captureKind() === "hum"}>
                <label
                  class="iparam"
                  title="Snap every detected note to the project key. Uncheck to keep the hum chromatic."
                >
                  <input
                    type="checkbox"
                    data-testid="capture-key-snap"
                    checked={keySnap()}
                    onChange={(e) => setKeySnap(e.currentTarget.checked)}
                  />
                  <span class="iparam-name">Snap to key</span>
                </label>
              </Show>
              <Show
                when={captureKind() === "hum" && humModel() !== "ready"}
                fallback={
              <button
                data-testid="capture-start"
                disabled={capturePending() || captureTake() !== null}
                title={
                  captureKind() === "hum"
                    ? `Record ${captureBars()} bars of humming from the input — the model turns it into notes that land as a new alternative on this track (undoable).`
                    : `Record ${captureBars()} bars of beatboxing from the input — the model turns it into a drum pattern that lands as a new alternative on this track (undoable). Want a melody instead? Open a synth track and use Hum.`
                }
                onClick={startCapture}
              >
                {captureKind() === "hum" ? "Hum" : "Beatbox"}
              </button>
                }
              >
                <p class="icapture-status" data-testid="capture-model-hint">
                  {humModel() === "no_runtime"
                    ? "Hum can't run here: no AI runtime. See Settings → AI models."
                    : humModel() === "downloading"
                      ? `Downloading the hum model… ${humDlPct()}%`
                      : "Hum needs a small AI model. Download it once (free)."}
                </p>
                <Show when={humModel() === "missing"}>
                  <button
                    type="button"
                    data-testid="capture-download-model"
                    title="Download the Basic Pitch model (free, one time). Then the Hum button appears."
                    onClick={downloadHumModel}
                  >
                    Download hum model
                  </button>
                </Show>
              </Show>
              <Show when={captureStatusText() !== null}>
                <p
                  class="icapture-status"
                  classList={{
                    processing:
                      captureStatus() === null &&
                      captureTake() !== null &&
                      captureTake()!.barsDone >= captureTake()!.barsTotal,
                  }}
                  data-testid="capture-status"
                  title={captureStatus()?.detail}
                >
                  {captureStatusText()}
                </p>
              </Show>
              <Show when={captureTake() !== null}>
                <div
                  class="icapture-meter"
                  data-testid="capture-meter"
                  role="meter"
                  aria-label="Input level"
                  aria-valuemin={-60}
                  aria-valuemax={0}
                  aria-valuenow={Math.round(captureTake()!.peakDb)}
                  title="How loud the input is right now. Hum or beatbox and the bar moves."
                >
                  <div
                    class="icapture-meter-fill"
                    style={{
                      width: `${Math.max(0, Math.min(1, (captureTake()!.peakDb + 60) / 60)) * 100}%`,
                    }}
                  />
                </div>
                <Show when={captureTooQuiet()}>
                  <p class="icapture-status" data-testid="capture-quiet">
                    Barely hearing you. Check Settings → Input device.
                  </p>
                </Show>
                <button
                  type="button"
                  data-testid="capture-stop"
                  aria-label={`Stop recording ${captureTake()!.kind}`}
                  title="Stop the take — nothing is added."
                  disabled={captureStopSent()}
                  onClick={stopCapture}
                >
                  <Square />
                  Stop
                </button>
              </Show>
            </div>
          </Show>
          <Show when={kind() === "kit" && pad() !== null && !showSlicerPick()}>
            <div class="quick-pads" data-testid="quick-pads" aria-label="Quick pads">
              <span class="quick-pads-label">QUICK PADS:</span>
              <For each={pads().slice(0, 8)}>
                {(p) => (
                  <button
                    type="button"
                    class="quick-pad-btn"
                    classList={{
                      dimmed:
                        p.mute ||
                        (pads().some((x) => x.solo) && !p.solo),
                    }}
                    aria-pressed={p.id === padId()}
                    title={`Select ${p.label} pad${p.mute ? " (muted)" : ""}${p.solo ? " (soloed)" : ""}`}
                    onClick={() => {
                      const tid = trackId();
                      if (tid !== undefined) setPadPick({ track: tid, pad: p.id });
                    }}
                  >
                    {p.label.slice(0, 3).toUpperCase()}
                  </button>
                )}
              </For>
            </div>
            <div class="pad-strip" data-testid="pad-strip">
              <label class="iparam">
                <span class="iparam-name">Pad</span>
                <select
                  data-testid="pad-select"
                  value={padId()}
                  title="Which kit pad these controls edit — the same as clicking a pad name in Steps."
                  onChange={(e) => pickPad(e.currentTarget)}
                >
                  <For each={pads()}>
                    {(p) => <option value={p.id}>{p.label}</option>}
                  </For>
                </select>
              </label>
              <span class="pad-ms pad-strip-ms">
                <button
                  type="button"
                  class="ms-btn mute"
                  classList={{ active: pad()?.mute === true }}
                  data-testid="pad-mute"
                  aria-label={`Mute ${padName()}`}
                  aria-pressed={pad()?.mute === true}
                  disabled={readOnly() || pad() === null}
                  title={`Mute ${padName()} pad`}
                  onClick={() => {
                    const p = pad();
                    const tid = trackId();
                    if (readOnly() || p === null || tid === undefined) return;
                    runPad({
                      cmd: "update_pad",
                      args: { track: tid, pad: p.id, mute: !p.mute },
                    });
                  }}
                >
                  M
                </button>
                <button
                  type="button"
                  class="ms-btn solo"
                  classList={{ active: pad()?.solo === true }}
                  data-testid="pad-solo"
                  aria-label={`Solo ${padName()}`}
                  aria-pressed={pad()?.solo === true}
                  disabled={readOnly() || pad() === null}
                  title={`Solo ${padName()} pad — while any pad is soloed, only soloed pads on this kit play.`}
                  onClick={() => {
                    const p = pad();
                    const tid = trackId();
                    if (readOnly() || p === null || tid === undefined) return;
                    runPad({
                      cmd: "update_pad",
                      args: { track: tid, pad: p.id, solo: !p.solo },
                    });
                  }}
                >
                  S
                </button>
              </span>
              <For each={params().filter((d) => PAD_SLIDERS.includes(d.name))}>
                {(d) => (
                  <PadSlider
                    transport={props.transport}
                    trackId={trackId}
                    padId={() => pad()?.id}
                    desc={d}
                    label={PAD_LABEL[d.name] ?? d.name}
                    unit={PAD_UNIT[d.unit ?? ""] ?? ""}
                    value={() =>
                      pad()?.values[d.name] ??
                      (typeof d.default === "number" ? d.default : (d.min ?? 0))
                    }
                    readOnly={readOnly}
                    onError={setError}
                  />
                )}
              </For>
              <label class="iparam">
                <span class="iparam-name">Choke</span>
                <select
                  data-testid="pad-choke"
                  value={padChoke()}
                  title={`Choke group for ${padName()}: pads sharing a group cut each other (0 = none).`}
                  onChange={(e) => {
                    const input = e.currentTarget;
                    const p = pad();
                    const tid = trackId();
                    const v = Number(input.value);
                    if (
                      readOnly() ||
                      p === null ||
                      tid === undefined ||
                      v === p.choke
                    ) {
                      input.value = String(p?.choke ?? 0);
                      return;
                    }
                    runPad(
                      {
                        cmd: "update_pad",
                        args: { track: tid, pad: p.id, choke: v },
                      },
                      () => {
                        input.value = String(pad()?.choke ?? 0);
                      },
                    );
                  }}
                >
                  <For each={chokeOptions()}>
                    {(c) => (
                      <option value={c}>{c === 0 ? "0 = none" : c}</option>
                    )}
                  </For>
                </select>
              </label>
              <label class="iparam">
                <span class="iparam-name">Mode</span>
                <select
                  data-testid="pad-mode"
                  value={padMode()}
                  title={`${padName()} mode: one-shot plays to the end; gated stops at note-off.`}
                  onChange={(e) => {
                    const input = e.currentTarget;
                    const p = pad();
                    const tid = trackId();
                    const v = input.value === "gated" ? "gated" : "one_shot";
                    if (
                      readOnly() ||
                      p === null ||
                      tid === undefined ||
                      v === p.mode
                    ) {
                      input.value = p?.mode ?? "one_shot";
                      return;
                    }
                    runPad(
                      {
                        cmd: "update_pad",
                        args: { track: tid, pad: p.id, mode: v },
                      },
                      () => {
                        input.value = pad()?.mode ?? "one_shot";
                      },
                    );
                  }}
                >
                  <option value="one_shot">One-shot</option>
                  <option value="gated">Gated</option>
                </select>
              </label>
              <Show when={kitPattern() !== null}>
                <label class="iparam">
                  <span class="iparam-name">Row length</span>
                  <input
                    data-testid="pad-row-length"
                    type="number"
                    min={1}
                    max={kitPatternSteps()}
                    step={1}
                    value={padRowLength()}
                    title={`Steps in the ${padName()} row (1–${kitPatternSteps()}); empty resets it to the pattern length.`}
                    onChange={(e) => {
                      const input = e.currentTarget;
                      const p = pad();
                      const pid = target().patternId;
                      if (readOnly() || p === null || pid === undefined) {
                        input.value = String(padRowLength());
                        return;
                      }
                      const raw = input.value.trim();
                      runPad(
                        {
                          cmd: "set_row_length",
                          args: {
                            pattern: pid,
                            key: p.key,
                            steps: raw === "" ? null : Math.round(Number(raw)),
                          },
                        },
                        () => {
                          input.value = String(padRowLength());
                        },
                      );
                    }}
                  />
                  <span class="iparam-value">steps</span>
                </label>
              </Show>
              <button
                type="button"
                class="icon-btn"
                data-testid="pad-remove"
                aria-label={`Remove the ${padName()} pad`}
                title={`Remove the ${padName()} pad (one undoable step).`}
                disabled={readOnly()}
                onClick={() => {
                  const p = pad();
                  const tid = trackId();
                  if (readOnly() || p === null || tid === undefined) return;
                  runPad({
                    cmd: "remove_pad",
                    args: { track: tid, pad: p.id },
                  });
                }}
              >
                <Trash2 />
              </button>
            </div>
          </Show>
          <Show when={isOsmium()}>
            <div
              class="iparam"
              data-testid="osmium-match-row"
              style={{ display: "flex", "align-items": "center", gap: "6px" }}
            >
              <span class="iparam-name">Match</span>
              <select
                data-testid="osmium-match-target"
                disabled={readOnly() || matchingOsmium()}
                title="Pick an imported single-note audio file to fit Osmium's knobs to."
                value={matchTarget()}
                onChange={(e) => setMatchTarget(e.currentTarget.value)}
              >
                <option value="">Pick target audio…</option>
                <For
                  each={Object.values(props.context()?.project?.audio ?? {}).filter(
                    (a) =>
                      typeof a?.id === "string" && typeof a?.name === "string",
                  )}
                >
                  {(a) => <option value={a.id}>{a.name}</option>}
                </For>
              </select>
              <button
                type="button"
                data-testid="osmium-match-btn"
                disabled={readOnly() || matchingOsmium() || matchTarget() === ""}
                aria-busy={matchingOsmium()}
                title="Fit Osmium's oscillator, filter, and envelope parameters to match the selected note (deterministic DSP search, one undo step)."
                onClick={() => void runMatchOsmium()}
              >
                {matchingOsmium() ? "Matching…" : "Match sound"}
              </button>
              <Show when={matchStatus()}>
                {(st) => (
                  <span
                    class="iparam-hint"
                    role="status"
                    data-testid="osmium-match-status"
                  >
                    {st()}
                  </span>
                )}
              </Show>
            </div>
          </Show>
          <Show when={kind() === "resynth"}>
            {(() => {
              const raw = (
                track()?.kind?.instrument as
                  | { model?: ResynthModelView }
                  | undefined
              )?.model;
              const tid = trackId();
              if (!raw || !tid) return null;
              const audioMap = props.context()?.project?.audio ?? {};
              const audioList = Object.values(audioMap)
                .filter(
                  (a) =>
                    typeof a?.id === "string" && typeof a?.name === "string",
                )
                .map((a) => ({ id: a.id, name: a.name }));
              return (
                <ResynthView
                  trackId={tid}
                  model={raw}
                  audioList={audioList}
                  transport={props.transport}
                  readOnly={readOnly()}
                  onError={(m) => setError(m)}
                />
              );
            })()}
          </Show>
          <Show when={kind() === "slicer"}>
            <SlicerView
              transport={props.transport}
              context={props.context}
              track={track}
              onError={setError}
            >
              {slicerSourceRow()}
            </SlicerView>
          </Show>
          <Show when={kind() === "soundfont" && !showSlicerPick()}>
            <label class="iparam" data-testid="instrument-soundfont">
              <span class="iparam-name">Sound</span>
              <select
                data-testid="soundfont-preset"
                value={sf()?.value ?? ""}
                disabled={props.context()?.previewing != null || sfPresets().length === 0}
                title="Pick a sound from this SoundFont (undoable). Drum kits play GM drum keys 35–81."
                onChange={(e) => onSfPresetChange(e.currentTarget.value)}
              >
                <Index each={sfPresets()}>
                  {(p) => <option value={p().value}>{p().label}</option>}
                </Index>
              </select>
            </label>
          </Show>
          <Show when={(kind() === "gm" || kind() === "gm_percussion") && !showSlicerPick()}>
            <div class="instrument-gm" data-testid="instrument-gm">
              {kind() === "gm"
                ? "General MIDI melodic instrument — choose any of the 128 GM programs above. The song stores the GM identity, not this bundled sound backend."
                : "General MIDI standard percussion — use MIDI keys 35–81 in the piano roll or step view. The song stores the GM identity, not this bundled sound backend."}
            </div>
          </Show>
          <Show
            when={
              (kind() === "synth" || kind() === "melodic") &&
              !showSlicerPick() &&
              paramsOpen()
            }
          >
            <Show
              when={isOsmium()}
              fallback={
                <div class="instrument-params" data-testid="instrument-params">
                  <For each={params()}>{(d) => renderParam(d)}</For>
                </div>
              }
            >
              <div
                class="instrument-params osmium-params"
                data-testid="instrument-params"
              >
                <For each={OSMIUM_SECTIONS}>
                  {(section) => (
                    <details
                      class="osmium-section"
                      data-testid={`osmium-section-${section.label.toLowerCase()}`}
                      open={section.open}
                    >
                      <summary>{section.label}</summary>
                      <div class="osmium-section-params">
                        <For each={sectionParams(section.ids)}>
                          {(d) => renderParam(d)}
                        </For>
                      </div>
                    </details>
                  )}
                </For>
              </div>
            </Show>
          </Show>
        </Show>
      </Show>
      <Show when={error() !== null}>
        <p
          class="field-error"
          data-testid="instrument-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
    </div>
  );
}
