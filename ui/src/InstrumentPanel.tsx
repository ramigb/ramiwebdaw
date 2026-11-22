/**
 * The docked instrument strip in the bottom detail region (never a
 * floating window): preset picker + param controls for the track that
 * owns the pattern open in the main view — the same track Steps/Piano
 * edit (`openPatternTarget`).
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
  onCleanup,
  onMount,
  Show,
  untrack,
  type Accessor,
} from "solid-js";
import type { Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";
import { openPatternTarget } from "./openPattern";
import SlicerView from "./SlicerView";
import { SAMPLE_DRAG_MIME } from "./Browser";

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

type InstrumentKind = "kit" | "synth" | "melodic" | "slicer" | "none";

/** The `record_bars` choices the capture block offers (core's
 * `CAPTURE_RECORD_BARS_MAX` is 16). */
const CAPTURE_BARS = Array.from({ length: 16 }, (_, i) => i + 1);

const kindOf = (track: ContextTrack | undefined): InstrumentKind => {
  const i = track?.kind?.instrument;
  if (i?.type === "synth") return "synth";
  if (i?.type === "sampler" && i.mode?.type === "melodic") return "melodic";
  if (i?.type === "sampler" && i.mode?.type === "kit") return "kit";
  if (i?.type === "slicer") return "slicer";
  return "none";
};

const KIND_LABELS: Record<InstrumentKind, string> = {
  kit: "Kit sampler",
  synth: "Synth",
  melodic: "Melodic sampler",
  slicer: "Slicer",
  none: "Instrument",
};

/** Display rounding for a param value (ints stay whole). */
const fmt = (v: number, d: ParamDesc): string =>
  d.kind === "int" ? String(Math.round(v)) : String(Number(v.toFixed(2)));

/** One numeric param: a slider that previews on `input` and dispatches
 * ONE `set_instrument_param` on release (`change`/`pointerup`). */
function ParamSlider(props: {
  transport: Transport;
  trackId: () => string | undefined;
  desc: ParamDesc;
  value: () => number;
  onError: (message: string | null) => void;
}) {
  // `draft` is the gesture preview; `committed` dedupes the
  // pointerup + change pair that ends one gesture.
  const [draft, setDraft] = createSignal<number | null>(null);
  let committed = Number.NaN;
  const shown = () => draft() ?? props.value();

  const commit = (el: HTMLInputElement) => {
    const raw = Number(el.value);
    const v = props.desc.kind === "int" ? Math.round(raw) : raw;
    setDraft(null);
    if (!Number.isFinite(v) || v === props.value() || v === committed) {
      return;
    }
    const tid = props.trackId();
    if (tid === undefined) return;
    committed = v;
    props.transport
      .dispatch({
        cmd: "set_instrument_param",
        args: {
          track: tid,
          param: props.desc.name,
          // The generated schema types `value` as an object; on the
          // wire it is a JSON scalar (number or "kit:<name>" string).
          value: v as unknown as { [k: string]: unknown },
        },
      })
      .then((r) => props.onError(r.ok ? null : r.error.message));
  };

  const label = () =>
    `${props.desc.name}${props.desc.unit !== null ? ` (${props.desc.unit})` : ""}`;
  return (
    <label class="iparam">
      <span class="iparam-name">{label()}</span>
      <input
        type="range"
        data-testid={`param-${props.desc.name}`}
        min={props.desc.min ?? 0}
        max={props.desc.max ?? 1}
        step={props.desc.kind === "int" ? 1 : "any"}
        value={shown()}
        title={`${label()}: drag previews the value; releasing commits it to the instrument.`}
        onInput={(e) => {
          // First move of a new gesture: re-arm the commit dedupe so a
          // repeated target value isn't swallowed by the last gesture.
          if (draft() === null) committed = Number.NaN;
          setDraft(Number(e.currentTarget.value));
        }}
        onChange={(e) => commit(e.currentTarget)}
        onPointerUp={(e) => commit(e.currentTarget)}
      />
      <span class="iparam-value">{fmt(shown(), props.desc)}</span>
    </label>
  );
}

/** One enum param (e.g. a melodic sampler's `sample`): a pick commits
 * ONE `set_instrument_param` with the string value. */
function ParamEnum(props: {
  transport: Transport;
  trackId: () => string | undefined;
  desc: ParamDesc;
  value: () => string;
  onError: (message: string | null) => void;
}) {
  return (
    <label class="iparam">
      <span class="iparam-name">{props.desc.name}</span>
      <select
        data-testid={`param-${props.desc.name}`}
        value={props.value()}
        title={`${props.desc.name}: pick a value to commit it to the instrument.`}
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
                // Same generated-schema wart: `value` is a JSON scalar.
                value: v as unknown as { [k: string]: unknown },
              },
            })
            .then((r) => props.onError(r.ok ? null : r.error.message));
        }}
      >
        <Show when={props.value() === ""}>
          <option value="">Pick a {props.desc.name}…</option>
        </Show>
        <For each={props.desc.values}>
          {(v) => <option value={v}>{v.replace(/^kit:/, "")}</option>}
        </For>
      </select>
    </label>
  );
}

export default function InstrumentPanel(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
}) {
  const [presets, setPresets] = createSignal<PresetOption[]>([]);
  const [params, setParams] = createSignal<ParamDesc[]>([]);
  const [error, setError] = createSignal<string | null>(null);

  const target = createMemo(() => openPatternTarget(props.context()));
  const trackId = () => target().trackId;
  const track = createMemo(() =>
    props.context()?.project.tracks?.find((t) => t.id === trackId()),
  );
  const kind = createMemo(() => kindOf(track()));

  /** The capture block's flavor: "hum" on melodic tracks (synth,
   * melodic sampler, slicer), "beatbox" on kit tracks, hidden on
   * audio/none. */
  const captureKind = createMemo((): "hum" | "beatbox" | null =>
    kind() === "kit" ? "beatbox" : kind() === "none" ? null : "hum",
  );
  const [captureBars, setCaptureBars] = createSignal(4);
  const [capturePending, setCapturePending] = createSignal(false);
  const [captureStatus, setCaptureStatus] = createSignal<string | null>(null);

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

  /** The Source select shows for a pending slicer pick on this track
   * and for an existing slicer (to change its file). */
  const showSlicerPick = () =>
    kind() === "slicer" || slicerPickFor() === trackId();

  const instrumentLabel = () => KIND_LABELS[kind()];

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
  // overwrite a newer track's list.
  let seq = 0;
  const refreshParams = () => {
    const mine = ++seq;
    const tid = trackId();
    if (
      tid === undefined ||
      kind() === "kit" ||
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

  /** The Hum/Beatbox click dispatches ONE command —
   * `hum_to_notes`/`beatbox_to_pattern` with the picked bar count —
   * through the transport (the mirror refreshes when the landing
   * commits); the docked status line reports pending/done/error. */
  const startCapture = () => {
    const tid = trackId();
    const capture = captureKind();
    if (tid === undefined || capture === null || capturePending()) {
      return;
    }
    const bars = captureBars();
    setCapturePending(true);
    setCaptureStatus(`Recording ${bars} bars…`);
    props.transport
      .dispatch({
        cmd: capture === "hum" ? "hum_to_notes" : "beatbox_to_pattern",
        args: { track: tid, record_bars: bars },
      })
      .then((r) => {
        setCapturePending(false);
        // The panel moved to another track while the call was in
        // flight — the landing is real but this status line is not.
        if (trackId() !== tid) return;
        setCaptureStatus(r.ok ? "New alternative added" : r.error.message);
      });
  };

  const pickPreset = (preset: string) => {
    const tid = trackId();
    if (tid === undefined) return;
    props.transport
      .dispatch({ cmd: "set_instrument", args: { track: tid, preset } })
      .then((r) => setError(r.ok ? null : r.error.message));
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
        setError(r.ok ? null : r.error.message);
        if (r.ok && slicerPickFor() === tid) setSlicerPickFor(null);
      });
  };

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
  const onSampleDrop = (e: DragEvent) => {
    const ref = e.dataTransfer?.getData(SAMPLE_DRAG_MIME);
    const tid = trackId();
    const d = melodicSample();
    if (kind() !== "melodic" || !ref || tid === undefined || !d) return;
    e.preventDefault();
    if (!d.values?.includes(ref)) {
      setError(`Only starter-kit samples load here for now (got ${ref}).`);
      return;
    }
    props.transport
      .dispatch({
        cmd: "set_instrument_param",
        args: {
          track: tid,
          param: "sample",
          value: ref as unknown as { [k: string]: unknown },
        },
      })
      .then((r) => setError(r.ok ? null : r.error.message));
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
      case "melodic":
        return melodicSample() && enumValue(melodicSample()!) === ""
          ? "1. Pick a sample below, or drag one from the Browser onto this panel.  2. Draw notes in Piano (F7)."
          : "Draw notes in Piano (F7). Drag another Browser sample here to swap it.";
      case "slicer":
        return "Chop the audio below, then play the slices from Steps (F6) or Piano (F7).";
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

  return (
    <div
      class="instrument-panel"
      data-testid="instrument-panel"
      aria-label="Instrument"
      onDragOver={(e) => {
        if (kind() === "melodic" && e.dataTransfer?.types.includes(SAMPLE_DRAG_MIME)) {
          e.preventDefault();
        }
      }}
      onDrop={onSampleDrop}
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
          <Show when={showSlicerPick()}>
            <Show
              when={audioEntries().length > 0}
              fallback={
                <p class="iparam-hint inext" data-testid="slicer-audio-empty">
                  Import an audio file first: drag a WAV or MP3 file from
                  your computer onto the Playlist. Then pick it here as the
                  Slicer's source.
                </p>
              }
            >
              <label class="iparam">
                <span class="iparam-name">Source</span>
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
              </label>
            </Show>
          </Show>
          {/* The capture block renders BEFORE the kind-specific
              content (SlicerView has flex:1 and would shrink under
              it, hiding its own controls). */}
          <Show when={captureKind() !== null}>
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
              <button
                data-testid="capture-start"
                disabled={capturePending()}
                title={
                  captureKind() === "hum"
                    ? `Record ${captureBars()} bars of humming from the input — the model turns it into notes that land as a new alternative on this track (undoable).`
                    : `Record ${captureBars()} bars of beatboxing from the input — the model turns it into a drum pattern that lands as a new alternative on this track (undoable).`
                }
                onClick={startCapture}
              >
                {captureKind() === "hum" ? "Hum" : "Beatbox"}
              </button>
              <Show when={captureStatus() !== null}>
                <p class="icapture-status" data-testid="capture-status">
                  {captureStatus()}
                </p>
              </Show>
            </div>
          </Show>
          <Show when={kind() === "slicer"}>
            <SlicerView
              transport={props.transport}
              context={props.context}
              track={track}
              onError={setError}
            />
          </Show>
          <Show when={kind() === "synth" || kind() === "melodic"}>
            <div class="instrument-params" data-testid="instrument-params">
              <For each={params()}>
                {(d) =>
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
                  )
                }
              </For>
            </div>
          </Show>
        </Show>
      </Show>
      <Show when={error() !== null}>
        <p class="field-error" data-testid="instrument-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  );
}
