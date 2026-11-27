/**
 * Slicer view — the docked detail-strip panel InstrumentPanel swaps in
 * when the open pattern's track is a Slicer: the chopped file's
 * waveform with the slice markers the core keeps in
 * `instrument.markers_sec`, plus auto-slice and "Convert to kit"
 * controls. Steps stays the main view so the slices can be played
 * from step rows.
 *
 * Parity: the UI never mutates project state. Displayed markers and
 * the audio duration come from the `get_context` mirror only; a marker
 * drag previews through a local signal and commits ONE
 * `set_slice_markers` on pointerup (the full new list), a waveform
 * double-click adds a marker in ONE command, Delete/Backspace or
 * right-click removes the selected marker in ONE command, "Auto-slice"
 * is ONE `auto_slice`, "Convert to kit" ONE `slicer_to_kit`. A rejected
 * command's error text is shown by the panel (`onError`). The waveform
 * peaks come from the `audio_peaks` query, fetched once per audio id —
 * the same view-cache approach as Playlist's clip waveforms.
 */
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
  type JSX,
} from "solid-js";
import type { Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";
import { uiError, type UiError } from "./uiError";

/** Buckets the whole-file peak table is fetched at — one fetch
 * resolution for the strip's waveform. */
const PEAK_BUCKETS = 2048;

/** Flat colors for canvas — canvas can't read CSS vars cheaply. */
const C_WAVE = "#a9aeba"; // --text-secondary
/** Marker line colors: plain --accent (the flag color Steps' "Slice N"
 * rows share), selected --text-primary at 2 px so selection still reads. */
const C_MARKER = "#4f8cff";
const C_MARKER_SELECTED = "#e7e9ee";
/** Flag number text — --bg-0, for contrast on the accent flag. */
const C_FLAG_TEXT = "#101114";

/** px gap a dragged marker keeps from its neighbors and the file end —
 * `set_slice_markers` requires strictly increasing times below the
 * duration. */
const MARKER_EPS_SEC = 0.0001;

/** The validated `audio_peaks` reply (see Playlist's copy). */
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

/** One-promise-per-(audio id, content hash) view cache of `audio_peaks`
 * replies, like Playlist's — keying by hash ensures `replace_audio`
 * refetches; failures are evicted once settled so a later mount retries. */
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
    const store = byKey;
    void p.then((v) => {
      if (v === null && store.get(key) === p) store.delete(key);
    });
  }
  return p;
}

/** The slicer fields the mirror carries (`get_context` →
 * `tracks[].kind.instrument`), read defensively — the reply is
 * untrusted. `InstrumentPanel` only renders this view when `type` is
 * `"slicer"`. */
function slicerOf(track: ContextTrack | undefined): {
  audio: string | undefined;
  markers: number[];
  rootKey: number | undefined;
} {
  const i = track?.kind?.instrument as
    | {
        type?: unknown;
        audio?: unknown;
        markers_sec?: unknown;
        root_key?: unknown;
      }
    | undefined;
  return {
    audio: typeof i?.audio === "string" ? i.audio : undefined,
    markers: Array.isArray(i?.markers_sec)
      ? i.markers_sec.filter(
          (m): m is number => typeof m === "number" && Number.isFinite(m),
        )
      : [],
    rootKey: typeof i?.root_key === "number" ? i.root_key : undefined,
  };
}

/** File duration in seconds: the `seconds` field `get_context` derives,
 * or `frames / sample_rate` as the fallback. */
function fileSeconds(
  context: ProjectContext | undefined,
  audio: string | undefined,
): number | undefined {
  if (audio === undefined) return undefined;
  const file = context?.project.audio?.[audio];
  if (file === undefined || file === null) return undefined;
  if (
    typeof file.seconds === "number" &&
    Number.isFinite(file.seconds) &&
    file.seconds > 0
  ) {
    return file.seconds;
  }
  if (
    typeof file.frames === "number" &&
    file.frames > 0 &&
    typeof file.sample_rate === "number" &&
    file.sample_rate > 0
  ) {
    return file.frames / file.sample_rate;
  }
  return undefined;
}

const round6 = (v: number): number => Math.round(v * 1e6) / 1e6;

export default function SlicerView(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  track: Accessor<ContextTrack | undefined>;
  onError: (err: UiError | null) => void;
  /** The Source controls InstrumentPanel renders ahead of the slice
   * controls in this view's controls row (the picker's state lives
   * there — it also drives the pending-pick flow before a slicer
   * exists). */
  children?: JSX.Element;
}) {
  const [peaks, setPeaks] = createSignal<PeaksView | null>(null);
  /** The marker the last press selected (Delete/right-click target). */
  const [selected, setSelected] = createSignal<number | null>(null);
  /** The mid-gesture marker preview — display only, never state. */
  const [drag, setDrag] = createSignal<{ index: number; sec: number } | null>(
    null,
  );
  /** Auto-slice control state — local settings, committed by the
   * Auto-slice button's ONE `auto_slice`. */
  const [method, setMethod] = createSignal<"transients" | "grid">("transients");
  const [sensitivity, setSensitivity] = createSignal(0.5);
  const [count, setCount] = createSignal(16);

  const trackId = () => props.track()?.id;
  const slicer = () => slicerOf(props.track());
  const audioId = () => slicer().audio;
  /** The mirror's marker list — the view's truth. */
  const markers = () => slicer().markers;
  const duration = () => fileSeconds(props.context(), audioId());

  // Fetch the file's peaks once per (audio id, content hash); a
  // swapped slicer file or `replace_audio` refetches.
  const audioHash = () => {
    const aid = audioId();
    if (aid === undefined) return "";
    const h = props.context()?.project.audio?.[aid]?.hash;
    return typeof h === "string" ? h : "";
  };
  let fetchedKey: string | undefined;
  createEffect(() => {
    const aid = audioId();
    const hash = audioHash();
    const key = aid === undefined ? undefined : `${aid}:${hash}`;
    if (key === fetchedKey) return;
    fetchedKey = key;
    setPeaks(null);
    if (aid === undefined) return;
    // No onCleanup "live" flag: any context edit re-runs this effect and
    // early-returns, which would drop the in-flight reply. fetchedKey guards staleness.
    void fetchPeaks(props.transport, aid, hash).then((v) => {
      if (fetchedKey === key) setPeaks(v);
    });
  });

  let waveEl: HTMLDivElement | undefined;
  let canvas: HTMLCanvasElement | undefined;
  let waveObserver: ResizeObserver | undefined;
  onCleanup(() => waveObserver?.disconnect());

  /** Whole-file waveform: one column per canvas pixel, the bucket's
   * min..max bar. No canvas in jsdom: the draw bails and the data
   * attributes tests assert on still render. */
  const draw = () => {
    const r = peaks();
    if (canvas === undefined || r === null || import.meta.env.MODE === "test") {
      return;
    }
    const g = canvas.getContext("2d");
    if (g === null) return;
    const w = Math.max(1, Math.round(waveEl?.clientWidth ?? 320));
    const h = canvas.clientHeight || 56;
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    const mid = h / 2;
    const amp = h / 2 - 1;
    g.fillStyle = C_WAVE;
    for (let x = 0; x < w; x++) {
      const b = Math.min(r.buckets - 1, Math.floor((x / w) * r.buckets));
      const [mn, mx] = r.peaks[b];
      g.fillRect(x, mid - mx * amp, 1, Math.max(1, (mx - mn) * amp));
    }
  };
  createEffect(() => {
    draw();
  });

  /** x (client px) → seconds into the file, clamped to [0, dur). */
  const secAt = (clientX: number): number | undefined => {
    const dur = duration();
    const el = waveEl;
    if (el === undefined || dur === undefined || dur <= 0) {
      return undefined;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return undefined;
    const s = ((clientX - rect.left) / rect.width) * dur;
    return Math.min(dur - MARKER_EPS_SEC, Math.max(0, s));
  };

  /** ONE `set_slice_markers` — the only way markers ever change. */
  const commitMarkers = (list: number[]) => {
    const tid = trackId();
    if (tid === undefined) return;
    props.transport
      .dispatch({
        cmd: "set_slice_markers",
        args: { track: tid, markers_sec: list },
      })
      .then((r) =>
        props.onError(r.ok ? null : uiError("move the slice marker", r.error)),
      );
  };

  /** marker i's rendered time — the drag preview while i is mid-drag,
   * the mirror value otherwise. */
  const markerSec = (i: number): number => {
    const d = drag();
    return d !== null && d.index === i ? d.sec : (markers()[i] ?? 0);
  };

  /** Drag a marker: pointermove updates the local preview only; ONE
   * `set_slice_markers` commits on pointerup. The preview tracks the
   * pointer's pixel delta (no snap on grab) and stays strictly between
   * the neighbors so the committed list is valid. A pointercancel (the
   * browser/OS steals the gesture) drops the preview and commits
   * nothing. */
  const onMarkerPointerDown = (e: PointerEvent, i: number) => {
    if (e.button !== 0) return;
    e.preventDefault();
    setSelected(i);
    // preventDefault stops the drag selecting text but also blocks the
    // press's default focus — focus explicitly so Delete/Backspace
    // reach this marker's keydown.
    (e.currentTarget as HTMLElement).focus();
    // Pointer capture keeps the move/up/cancel events aimed at the
    // marker even off the strip; absent in jsdom, hence `?.`.
    (e.currentTarget as Element).setPointerCapture?.(e.pointerId);
    const list = markers();
    const orig = list[i];
    const dur = duration();
    const el = waveEl;
    if (
      orig === undefined ||
      dur === undefined ||
      dur <= 0 ||
      el === undefined
    ) {
      return;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return;
    const durPerPx = dur / rect.width;
    const lo = i > 0 ? list[i - 1] + MARKER_EPS_SEC : 0;
    const hi =
      i < list.length - 1 ? list[i + 1] - MARKER_EPS_SEC : dur - MARKER_EPS_SEC;
    if (hi < lo) return;
    const startX = e.clientX;
    const fromEvent = (ev: { clientX: number }): number =>
      Math.min(hi, Math.max(lo, orig + (ev.clientX - startX) * durPerPx));
    setDrag({ index: i, sec: orig });
    const endDrag = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
    };
    const onMove = (ev: PointerEvent) => {
      setDrag({ index: i, sec: fromEvent(ev) });
    };
    const onUp = (ev: PointerEvent) => {
      endDrag();
      const s = round6(fromEvent(ev));
      setDrag(null);
      if (s === orig) return;
      commitMarkers(list.map((m, j) => (j === i ? s : m)));
    };
    const onCancel = () => {
      endDrag();
      setDrag(null); // gesture stolen — drop the preview, commit nothing
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  };

  /** Double-click on empty waveform: insert a marker at that second —
   * ONE `set_slice_markers` with the sorted, deduped list. */
  const onWaveDoubleClick = (e: MouseEvent) => {
    if (
      e.target instanceof Element &&
      e.target.closest("[data-slice-marker]") !== null
    ) {
      return;
    }
    const s = secAt(e.clientX);
    const dur = duration();
    if (s === undefined || dur === undefined || dur <= 0) return;
    const sec = round6(s);
    const list = [...markers(), sec].sort((a, b) => a - b);
    const dedup = list.filter((m, i) => i === 0 || m > list[i - 1]);
    if (dedup.length === markers().length) return; // landed on a marker
    commitMarkers(dedup);
  };

  /** Removing marker i is ONE `set_slice_markers` with the rest of the
   * list; when that would empty the list the core's rejection shows in
   * the panel (the list never lies — it comes straight from core). */
  const removeMarker = (i: number) => {
    setSelected(i);
    commitMarkers(markers().filter((_, j) => j !== i));
  };

  const onMarkerKeyDown = (e: KeyboardEvent, i: number) => {
    if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      removeMarker(i);
    }
  };

  /** ONE `auto_slice` with the selected method's argument. */
  const autoSlice = () => {
    const tid = trackId();
    if (tid === undefined) return;
    const args =
      method() === "grid"
        ? {
            track: tid,
            method: "grid" as const,
            count: Math.max(1, Math.round(count())),
          }
        : {
            track: tid,
            method: "transients" as const,
            sensitivity: sensitivity(),
          };
    props.transport
      .dispatch({ cmd: "auto_slice", args })
      .then((r) =>
        props.onError(r.ok ? null : uiError("auto-slice the audio", r.error)),
      );
  };

  /** ONE `slicer_to_kit`. */
  const convertToKit = () => {
    const tid = trackId();
    if (tid === undefined) return;
    props.transport
      .dispatch({ cmd: "slicer_to_kit", args: { track: tid } })
      .then((r) =>
        props.onError(
          r.ok ? null : uiError("turn the slices into a kit", r.error),
        ),
      );
  };

  const markerPct = (i: number): number => {
    const dur = duration() ?? 0;
    return dur > 0 ? (markerSec(i) / dur) * 100 : 0;
  };

  const hasAudio = () => duration() !== undefined && duration()! > 0;

  return (
    <div
      class="slicer-view"
      data-testid="slicer-view"
      data-track={trackId()}
      data-audio={audioId()}
      data-duration-sec={duration()}
      data-markers={markers().join(",")}
      style={{
        display: "flex",
        "flex-direction": "column",
        "align-items": "stretch",
        gap: "var(--space-2)",
        "min-width": "0",
        // Own line in the strip's flex-wrap so the waveform gets the
        // full panel width under the controls row.
        flex: "1 1 100%",
      }}
    >
      {/* Row 1: the Source controls (the panel's children) + the
          slice controls, one line — the buttons never wrap. */}
      <div class="slicer-controls" data-testid="slicer-controls">
        {props.children}
        <Show when={hasAudio()}>
          <label class="iparam" style={{ "flex-shrink": "0" }}>
            <span class="iparam-name">Slice</span>
            <select
              data-testid="slicer-method"
              value={method()}
              title="Auto-slice method: 'transients' finds onsets in the audio (sensitivity sets how faint a hit still counts); 'grid' places an even number of markers."
              onChange={(e) =>
                setMethod(
                  e.currentTarget.value === "grid" ? "grid" : "transients",
                )
              }
            >
              <option value="transients">transients</option>
              <option value="grid">grid</option>
            </select>
          </label>
          <Show
            when={method() === "transients"}
            fallback={
              <label class="iparam" style={{ "flex-shrink": "0" }}>
                <span class="iparam-name">count</span>
                <input
                  type="number"
                  data-testid="slicer-count"
                  min={1}
                  step={1}
                  value={count()}
                  style={{ width: "56px" }}
                  title="How many equal slices the grid auto-slice writes — one per marker."
                  onInput={(e) => setCount(Number(e.currentTarget.value))}
                />
              </label>
            }
          >
            <label class="iparam" style={{ "flex-shrink": "0" }}>
              <span class="iparam-name">sensitivity</span>
              <input
                type="range"
                data-testid="slicer-sensitivity"
                min={0}
                max={1}
                step={0.01}
                value={sensitivity()}
                title="Onset sensitivity 0–1: higher finds quieter hits. Applies on Auto-slice."
                onInput={(e) => setSensitivity(Number(e.currentTarget.value))}
              />
              <span class="iparam-value">{sensitivity().toFixed(2)}</span>
            </label>
          </Show>
          <button
            type="button"
            data-testid="slicer-auto-slice"
            title="Replace the markers with an auto-slice of the audio — one undoable step."
            onClick={autoSlice}
          >
            Auto-slice
          </button>
          <button
            type="button"
            data-testid="slicer-to-kit"
            title="Turn this slicer into a kit sampler — one pad per slice on the same keys, one undoable step."
            onClick={convertToKit}
          >
            Convert to kit
          </button>
        </Show>
      </div>
      {/* Row 2: the marker waveform at the full strip width. */}
      <Show
        when={hasAudio()}
        fallback={
          <p class="iparam-hint" data-testid="slicer-no-audio">
            Slicer has no audio — pick a Source above.
          </p>
        }
      >
        <div
          ref={(el) => {
            waveEl = el;
            // The strip flexes, so the fixed-resolution canvas redraws
            // whenever the container's real width changes.
            waveObserver?.disconnect();
            if (typeof ResizeObserver !== "undefined") {
              waveObserver = new ResizeObserver(draw);
              waveObserver.observe(el);
            }
          }}
          class="slicer-wave"
          data-testid="slicer-wave"
          style={{
            position: "relative",
            // Column item: stretches to the controls row's width,
            // fixed strip height.
            flex: "0 0 auto",
            height: "56px",
            "min-width": "120px",
            overflow: "hidden",
            background: "var(--bg-0)",
            border: "1px solid var(--border)",
            "border-radius": "var(--radius-1)",
          }}
          title="Slice markers over the audio waveform: double-click to add a marker, drag a marker to move it, right-click or Delete to remove the selected marker."
          onDblClick={onWaveDoubleClick}
        >
          <canvas
            ref={(el) => {
              canvas = el;
              draw();
            }}
            data-slice-count={markers().length}
            style={{
              display: "block",
              width: "100%",
              height: "100%",
            }}
          />
          <For each={markers()}>
            {(_, i) => (
              <div
                data-slice-marker
                data-testid={`slice-marker-${i()}`}
                data-index={i()}
                data-sec={markerSec(i())}
                data-selected={selected() === i() || undefined}
                role="button"
                tabIndex={0}
                aria-label={`Slice marker ${i() + 1} at ${markerSec(i()).toFixed(3)} s`}
                title={`Slice marker ${i() + 1} (${markerSec(i()).toFixed(3)} s): drag to move, right-click or Delete to remove. Slice ${i() + 1} plays from here to the next marker.`}
                style={{
                  position: "absolute",
                  top: "0",
                  bottom: "0",
                  left: `${markerPct(i())}%`,
                  width: "9px",
                  transform: "translateX(-50%)",
                  cursor: "ew-resize",
                }}
                onPointerDown={(e) => onMarkerPointerDown(e, i())}
                onKeyDown={(e) => onMarkerKeyDown(e, i())}
                onContextMenu={(e) => {
                  e.preventDefault();
                  removeMarker(i());
                }}
              >
                <div
                  style={{
                    position: "absolute",
                    top: "0",
                    bottom: "0",
                    left: "50%",
                    width: selected() === i() ? "2px" : "1px",
                    transform: "translateX(-50%)",
                    background:
                      selected() === i() ? C_MARKER_SELECTED : C_MARKER,
                  }}
                />
              </div>
            )}
          </For>
          {/* Numbered flags, one per marker — Steps' slice i (key
              root+i) spans [markers[i], markers[i+1]), so flag i+1 sits
              at marker i. pointer-events:none keeps marker hit-testing
              untouched; the flag still moves with a drag preview. */}
          <For each={markers()}>
            {(_, i) => (
              <div
                data-slice-flag
                data-testid={`slice-flag-${i()}`}
                aria-hidden="true"
                style={{
                  position: "absolute",
                  top: "0",
                  // Centered on the marker's x, clamped 8 px (half the
                  // flag width) off the strip edges so an edge marker's
                  // flag stays readable.
                  left: `clamp(8px, ${markerPct(i())}%, calc(100% - 8px))`,
                  transform: "translateX(-50%)",
                  "min-width": "16px",
                  height: "16px",
                  padding: "0 2px",
                  "box-sizing": "border-box",
                  background: C_MARKER,
                  color: C_FLAG_TEXT,
                  "font-size": "var(--text-xs)",
                  "font-family": "var(--font-sans)",
                  "line-height": "16px",
                  "text-align": "center",
                  "pointer-events": "none",
                }}
              >
                {i() + 1}
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}
