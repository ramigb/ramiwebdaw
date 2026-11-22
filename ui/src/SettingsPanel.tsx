/**
 * The docked Settings region (right side dock, never a floating window). M1
 * exposes the audio output device, read via `list_audio_devices` and
 * picked with `set_audio_device` (id null = the system default); M7 adds
 * the recording latency offset from the same query, committed with
 * `set_latency_offset` once on Enter/blur, and a `run_latency_calibration`
 * loopback button. M11 adds the AI models row: `ml_status` reports each
 * manifest model's state and Download AI models fetches EVERY missing
 * one — one `download_model` per missing model, in manifest order —
 * then the panel polls `ml_status` (~1 s) only while a download is in
 * flight. M14 adds the docked Taste section (taste notes, the active
 * profile, .taste export/import — TasteSection.tsx). Replies are
 * re-queried after every dispatch — the core is truth, never a
 * UI-local copy.
 */
import { X } from "lucide-solid";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  type Accessor,
} from "solid-js";
import type { Transport } from "./transport";
import TasteSection from "./TasteSection";
import { uiError, type UiError } from "./uiError";

/** `ml_status` poll interval while a model download is in flight. */
const ML_POLL_MS = 1000;

/** Plain names for the manifest model ids — a first-time user reads
 * what the model does, not its internal id; unknown ids fall back to
 * the raw name. */
const MODEL_LABELS: Record<string, string> = {
  clap: "Vibe search",
  htdemucs: "Stem splitting",
  "basic-pitch": "Hum to notes",
};

const modelLabel = (name: string) => MODEL_LABELS[name] ?? name;

/** One entry of the `list_audio_devices` reply's `devices` array. */
interface AudioDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
}

/** One `ml_status` model row, parsed for display. */
interface ModelInfo {
  name: string;
  ready: boolean;
  downloading: boolean;
  bytesDone: number;
  bytesTotal: number;
  error: string | null;
}

/** `ml_status` → what the row shows (untrusted: keep only well-formed
 * model entries; a missing `runtime_available` reads as present so an
 * older host does not wrongly disable the button). */
function parseMlStatus(reply: unknown): {
  runtimeAvailable: boolean;
  models: ModelInfo[];
} {
  const v = reply as {
    runtime_available?: unknown;
    models?: unknown;
  } | null;
  const models = (Array.isArray(v?.models) ? v.models : []).flatMap((m) => {
    const x = m as {
      name?: unknown;
      ready?: unknown;
      downloading?: unknown;
      bytes_done?: unknown;
      bytes_total?: unknown;
      error?: unknown;
    } | null;
    if (x === null || typeof x.name !== "string") return [];
    return [
      {
        name: x.name,
        ready: x.ready === true,
        downloading: x.downloading === true,
        bytesDone:
          typeof x.bytes_done === "number" && Number.isFinite(x.bytes_done)
            ? x.bytes_done
            : 0,
        bytesTotal:
          typeof x.bytes_total === "number" && Number.isFinite(x.bytes_total)
            ? x.bytes_total
            : 0,
        error: typeof x.error === "string" ? x.error : null,
      },
    ];
  });
  return { runtimeAvailable: v?.runtime_available !== false, models };
}

export default function SettingsPanel(props: {
  transport: Transport;
  open: Accessor<boolean>;
  onClose?: () => void;
}) {
  const [devices, setDevices] = createSignal<AudioDeviceInfo[]>([]);
  const [current, setCurrent] = createSignal<string | null>(null);
  const [latencyMs, setLatencyMs] = createSignal(0);
  // `latencyDraft` is the gesture preview while the user types; the
  // command is dispatched once on commit, never per keystroke.
  const [latencyDraft, setLatencyDraft] = createSignal<string | null>(null);
  const [calibrating, setCalibrating] = createSignal(false);
  const [measured, setMeasured] = createSignal<string | null>(null);
  const [error, setError] = createSignal<UiError | null>(null);
  const [models, setModels] = createSignal<ModelInfo[]>([]);
  const [runtimeAvailable, setRuntimeAvailable] = createSignal(true);
  // In-flight guard so one click dispatches `download_model` once.
  const [downloadPending, setDownloadPending] = createSignal(false);

  const refresh = () => {
    props.transport.query({ query: "list_audio_devices", args: {} }).then(
      (value) => {
        // The reply is untrusted: keep only well-formed device entries.
        const v = value as {
          devices?: unknown;
          current?: unknown;
          latency_offset_ms?: unknown;
        };
        const list = Array.isArray(v.devices) ? v.devices : [];
        setDevices(
          list.filter(
            (d): d is AudioDeviceInfo =>
              typeof d === "object" &&
              d !== null &&
              typeof (d as AudioDeviceInfo).id === "string" &&
              typeof (d as AudioDeviceInfo).name === "string",
          ),
        );
        setCurrent(typeof v.current === "string" ? v.current : null);
        setLatencyMs(
          typeof v.latency_offset_ms === "number" &&
            Number.isFinite(v.latency_offset_ms)
            ? v.latency_offset_ms
            : 0,
        );
      },
      () => {
        // Keep the last good list on transport failure.
      },
    );
  };

  // `ml_status` is runtime host state — poll it ~1 s apart, but only
  // while open and a download is actually in flight; each reply
  // decides whether the chain continues.
  let mlTimer: ReturnType<typeof setTimeout> | undefined;
  let mlDisposed = false;
  const refreshMl = () => {
    props.transport.query({ query: "ml_status", args: {} }).then(
      (v) => {
        if (mlDisposed) return;
        const st = parseMlStatus(v);
        setRuntimeAvailable(st.runtimeAvailable);
        setModels(st.models);
        if (props.open() && st.models.some((m) => m.downloading)) {
          mlTimer = setTimeout(refreshMl, ML_POLL_MS);
        } else {
          mlTimer = undefined;
        }
      },
      () => {
        // A failed poll stops the chain; the row keeps its last value.
        mlTimer = undefined;
      },
    );
  };

  // Refresh whenever the panel is opened, and on core changes while open.
  createEffect(() => {
    if (props.open()) {
      refresh();
      refreshMl();
    }
  });
  onCleanup(
    props.transport.onChange(() => {
      if (props.open()) refresh();
    }),
  );
  onCleanup(() => {
    mlDisposed = true;
    if (mlTimer !== undefined) clearTimeout(mlTimer);
  });

  const pick = (id: string | null) => {
    props.transport
      .dispatch({ cmd: "set_audio_device", args: { id } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(uiError("switch the audio device", r.error));
        }
      });
  };

  const latencyDisplay = () => latencyDraft() ?? String(latencyMs());

  const commitLatency = () => {
    const d = latencyDraft();
    if (d === null) return;
    setLatencyDraft(null);
    const ms = d.trim() === "" ? NaN : Number(d);
    if (!Number.isFinite(ms) || ms === latencyMs()) return;
    props.transport
      .dispatch({ cmd: "set_latency_offset", args: { ms } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(uiError("set the latency offset", r.error));
        }
      });
  };

  const calibrate = () => {
    setCalibrating(true);
    setMeasured(null);
    props.transport
      .dispatch({ cmd: "run_latency_calibration", args: {} })
      .then((r) => {
        setCalibrating(false);
        if (r.ok) {
          const v = r.value as { offset_ms?: unknown };
          setMeasured(
            typeof v.offset_ms === "number" && Number.isFinite(v.offset_ms)
              ? `Measured ${v.offset_ms} ms`
              : null,
          );
          setError(null);
          refresh();
        } else {
          setError(uiError("measure the latency", r.error));
        }
      });
  };

  /** Every manifest model that still needs fetching — the button's
   * targets, in manifest order (an errored model is retryable, so it
   * counts too). */
  const modelsToFetch = () =>
    models().filter((m) => !m.ready && !m.downloading);
  const downloadDisabled = () =>
    !runtimeAvailable() ||
    downloadPending() ||
    models().length === 0 ||
    models().some((m) => m.downloading) ||
    modelsToFetch().length === 0;

  // One `download_model` per missing model, sequentially in manifest
  // order — the host runs each fetch in the background and a repeat
  // call never double-spawns it; the pending flag guards the whole
  // batch so one click never dispatches the same model twice.
  const downloadModels = () => {
    const missing = modelsToFetch();
    if (missing.length === 0) return;
    setDownloadPending(true);
    (async () => {
      for (const m of missing) {
        const r = await props.transport.dispatch({
          cmd: "download_model",
          args: { name: m.name },
        });
        if (!r.ok) {
          setError(uiError(`download the ${m.name} model`, r.error));
          setDownloadPending(false);
          refreshMl();
          return;
        }
      }
      setError(null);
      setDownloadPending(false);
      refreshMl();
    })();
  };

  /** The row's one-word status: a live download shows whole-percent
   * progress, a finished one says Ready, a failed one shows the
   * host's error text. */
  const modelStatusText = (m: ModelInfo): string => {
    if (m.downloading) {
      const pct =
        m.bytesTotal > 0 ? Math.floor((m.bytesDone / m.bytesTotal) * 100) : 0;
      return `Downloading ${pct}%`;
    }
    if (m.ready) return "Ready";
    if (m.error !== null) return uiError("download the model", m.error).text;
    return "Not downloaded";
  };

  return (
    <>
      <div class="settings-head">
        <p class="region-label">Settings</p>
        <button
          type="button"
          class="icon-btn"
          data-testid="settings-close"
          aria-label="Close settings"
          title="Close the Settings panel (Esc)."
          onClick={() => props.onClose?.()}
        >
          <X />
        </button>
      </div>
      <label class="settings-field">
        Audio device
        <select
          data-testid="audio-device-select"
          title="Audio output device; “System default” follows the OS."
          onChange={(e) =>
            pick(e.currentTarget.value === "" ? null : e.currentTarget.value)
          }
        >
          <option value="" selected={current() === null}>
            System default
          </option>
          <For each={devices()}>
            {(d) => (
              <option value={d.id} selected={current() === d.id}>
                {d.name}
                {d.is_default ? " (default)" : ""}
              </option>
            )}
          </For>
        </select>
      </label>
      {devices().length === 0 && (
        <p class="settings-note" data-testid="audio-devices-empty">
          No devices reported
        </p>
      )}
      <label class="settings-field">
        Latency offset (ms)
        <input
          data-testid="latency-offset-input"
          aria-label="Latency offset"
          type="number"
          min={0}
          max={500}
          step={0.1}
          value={latencyDisplay()}
          title="Input-latency compensation applied to recordings, in milliseconds (0–500); press Enter to apply."
          onInput={(e) => setLatencyDraft(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              commitLatency();
              e.currentTarget.blur();
            }
          }}
          onFocusOut={commitLatency}
        />
      </label>
      <button
        type="button"
        data-testid="calibrate-latency"
        title="Measure the latency offset by playing a click and recording it back — loop the output into the input first."
        disabled={calibrating()}
        onClick={calibrate}
      >
        {calibrating() ? "Calibrating…" : "Calibrate"}
      </button>
      <span class="settings-field" data-testid="ai-models">
        AI models
        <For each={models()}>
          {(m) => (
            <span
              class="settings-note"
              data-testid={`model-status-${m.name}`}
              title={m.error ?? undefined}
            >
              {modelLabel(m.name)}: {modelStatusText(m)}
            </span>
          )}
        </For>
        <button
          type="button"
          data-testid="download-models"
          title="Download the local AI models (e.g. CLAP, which powers vibe search) onto this machine."
          disabled={downloadDisabled()}
          onClick={downloadModels}
        >
          Download AI models
        </button>
      </span>
      <TasteSection transport={props.transport} open={props.open} />
      {!runtimeAvailable() && (
        <p class="settings-note" data-testid="ml-runtime-missing">
          ONNX runtime missing: run scripts/fetch-models.sh
        </p>
      )}
      {measured() !== null && (
        <p class="settings-note" data-testid="latency-measured">
          {measured()}
        </p>
      )}
      {error() && (
        <p class="field-error" role="alert" title={error()!.detail}>
          {error()!.text}
        </p>
      )}
    </>
  );
}
