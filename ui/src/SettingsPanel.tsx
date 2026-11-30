/**
 * The docked Settings region (right side dock, never a floating
 * window) — every §6.9 item a first-time user can reach, top to
 * bottom: output and input devices (`set_audio_device`/
 * `set_input_device`, id null = the system default), the engine's
 * sample rate and buffer size (`set_audio_config` — one changed field
 * per pick; `applied:false` on a silent output reads as the calm
 * "Saved — applies when an audio output is running" note), the
 * recording latency offset + loopback Calibrate (M7), the sample
 * folders `list_library_folders` reports (`add_library_folder` /
 * `remove_library_folder`), and the MCP server switch
 * (`set_mcp_server`, state read on open with `get_mcp_server`) whose
 * url and bearer token sit in copyable read-only fields — a host that
 * cannot serve it shows "Not available in this build", never the raw
 * error. M11 adds the AI models row: `ml_status` reports each
 * manifest model's state and Download AI models fetches EVERY missing
 * one — one `download_model` per missing model, in manifest order —
 * then the panel polls `ml_status` (~1 s) only while a download is in
 * flight. M14 adds the docked Taste section (taste notes, the active
 * profile, .taste export/import — TasteSection.tsx). Replies are
 * re-queried after every dispatch — the core is truth, never a
 * UI-local copy.
 */
import {
  Copy,
  Cpu,
  Heart,
  FolderOpen,
  KeyboardMusic,
  Plug,
  RefreshCw,
  SlidersHorizontal,
  Terminal,
  Volume2,
  X,
} from "lucide-solid";
import { FREE_FONTS } from "./freeFonts";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import type { Transport } from "./transport";
import PathText from "./PathText";
import { createPluginList } from "./PluginControls";
import TasteSection from "./TasteSection";
import ApiKeysSection from "./ApiKeysSection";
import CreditsPage from "./CreditsPage";
import { uiError, type UiError } from "./uiError";

/** `ml_status` poll interval while a model download is in flight. */
const ML_POLL_MS = 1000;
/** How long the "Copied" note shows after a Copy click. */
const COPY_NOTE_MS = 1500;

/** `VALID_SAMPLE_RATES` / `VALID_BUFFER_SIZES` in crates/core — the
 * only values `set_audio_config` accepts, so the selects offer
 * exactly these. */
const SAMPLE_RATES = [44100, 48000, 96000];
const BUFFER_SIZES = [64, 128, 256, 512, 1024, 2048];

/** Plain names for the manifest model ids — a first-time user reads
 * what the model does, not its internal id; unknown ids fall back to
 * the raw name. */
const MODEL_LABELS: Record<string, string> = {
  clap: "Vibe search",
  htdemucs: "Stem splitting",
  "basic-pitch": "Hum + transcribe to notes",
};

const modelLabel = (name: string) => MODEL_LABELS[name] ?? name;

/** One entry of the `list_audio_devices` reply's `devices`/`inputs`
 * arrays — the same shape both ways. */
interface AudioDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
}

/** `get_mcp_server` → what the MCP row shows: "loading" until the
 * first reply, "unavailable" when the host cannot serve MCP at all
 * (a document-only core answers engine_required/unavailable). */
type McpView =
  | { state: "loading" }
  | { state: "unavailable" }
  | {
      state: "ready";
      enabled: boolean;
      url: string | null;
      token: string | null;
    };

/** `set_mcp_server` error codes meaning "this build cannot serve it". */
const mcpUnavailable = (e: { code: string }) =>
  e.code === "unavailable" || e.code === "engine_required";

/** The masked token: a fixed bullet run — nothing of the real value
 * (length included) leaks into the masked field. */
const TOKEN_MASK = "••••••••••••";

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

/** Keep only well-formed device entries — the reply is untrusted. */
const parseDevices = (list: unknown): AudioDeviceInfo[] =>
  (Array.isArray(list) ? list : []).filter(
    (d): d is AudioDeviceInfo =>
      typeof d === "object" &&
      d !== null &&
      typeof (d as AudioDeviceInfo).id === "string" &&
      typeof (d as AudioDeviceInfo).name === "string",
  );

/** "256 frames (5.3 ms)": the buffer pick's latency at the current
 * engine rate, one decimal — the number a person actually feels. */
const bufferLabel = (frames: number, rate: number) =>
  `${frames} frames (${((frames / rate) * 1000).toFixed(1)} ms)`;

export default function SettingsPanel(props: {
  transport: Transport;
  open: Accessor<boolean>;
  onClose?: () => void;
}) {
  const [devices, setDevices] = createSignal<AudioDeviceInfo[]>([]);
  const [fontCopied, setFontCopied] = createSignal<string | null>(null);
  const [current, setCurrent] = createSignal<string | null>(null);
  const [inputs, setInputs] = createSignal<AudioDeviceInfo[]>([]);
  const [currentInput, setCurrentInput] = createSignal<string | null>(null);
  const [sampleRate, setSampleRate] = createSignal(48000);
  const [bufferSize, setBufferSize] = createSignal(256);
  // The calm note after set_audio_config answers applied:false — the
  // pick was saved but the silent output cannot reopen.
  const [configDeferred, setConfigDeferred] = createSignal(false);
  const [latencyMs, setLatencyMs] = createSignal(0);
  // `latencyDraft` is the gesture preview while the user types; the
  // command is dispatched once on commit, never per keystroke.
  const [latencyDraft, setLatencyDraft] = createSignal<string | null>(null);
  const [calibrating, setCalibrating] = createSignal(false);
  const [measured, setMeasured] = createSignal<string | null>(null);
  const [folders, setFolders] = createSignal<string[]>([]);
  // `folderDraft` is the typed path; add_library_folder goes out once
  // per click/Enter, never per keystroke.
  const [folderDraft, setFolderDraft] = createSignal("");
  const [mcp, setMcp] = createSignal<McpView>({ state: "loading" });
  const [showToken, setShowToken] = createSignal(false);
  const [copied, setCopied] = createSignal<"url" | "token" | null>(null);
  const [error, setError] = createSignal<UiError | null>(null);
  const [credits, setCredits] = createSignal(false);
  const [models, setModels] = createSignal<ModelInfo[]>([]);
  const [runtimeAvailable, setRuntimeAvailable] = createSignal(true);
  // In-flight guard so one click dispatches `download_model` once.
  const [downloadPending, setDownloadPending] = createSignal(false);
  const plugins = createPluginList(() => props.transport);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;

  const refresh = () => {
    props.transport.query({ query: "list_audio_devices", args: {} }).then(
      (value) => {
        // The reply is untrusted: keep only well-formed entries and
        // known rate/buffer values.
        const v = value as {
          devices?: unknown;
          current?: unknown;
          inputs?: unknown;
          current_input?: unknown;
          sample_rate?: unknown;
          buffer_size?: unknown;
          latency_offset_ms?: unknown;
        };
        setDevices(parseDevices(v.devices));
        setInputs(parseDevices(v.inputs));
        setCurrent(typeof v.current === "string" ? v.current : null);
        setCurrentInput(
          typeof v.current_input === "string" ? v.current_input : null,
        );
        if (SAMPLE_RATES.includes(v.sample_rate as number)) {
          setSampleRate(v.sample_rate as number);
        }
        if (BUFFER_SIZES.includes(v.buffer_size as number)) {
          setBufferSize(v.buffer_size as number);
        }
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

  const refreshFolders = () => {
    props.transport.query({ query: "list_library_folders", args: {} }).then(
      (v) => {
        const f = (v as { folders?: unknown } | null)?.folders;
        setFolders(
          (Array.isArray(f) ? f : []).filter(
            (x): x is string => typeof x === "string",
          ),
        );
      },
      () => {
        // Keep the last good list on transport failure.
      },
    );
  };

  const refreshMcp = () => {
    props.transport.query({ query: "get_mcp_server", args: {} }).then(
      (v) => {
        const m = v as {
          enabled?: unknown;
          url?: unknown;
          token?: unknown;
        } | null;
        setMcp({
          state: "ready",
          enabled: m?.enabled === true,
          url: typeof m?.url === "string" ? m.url : null,
          token: typeof m?.token === "string" ? m.token : null,
        });
      },
      () => {
        // A document-only core cannot answer get_mcp_server.
        setMcp({ state: "unavailable" });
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
      refreshFolders();
      refreshMcp();
      refreshMl();
      plugins.refresh();
    }
  });
  onCleanup(
    props.transport.onChange(() => {
      if (props.open()) {
        refresh();
        refreshFolders();
      }
    }),
  );
  onCleanup(() => {
    mlDisposed = true;
    if (mlTimer !== undefined) clearTimeout(mlTimer);
    if (copyTimer !== undefined) clearTimeout(copyTimer);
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

  const pickInput = (id: string | null) => {
    props.transport
      .dispatch({ cmd: "set_input_device", args: { id } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(uiError("switch the input device", r.error));
        }
      });
  };

  /** One `set_audio_config` per pick, carrying only the field that
   * changed — the core leaves an omitted field alone. `applied:false`
   * (silent output: headless, no device) reads as a calm note, never
   * an error. */
  const applyAudioConfig = (args: {
    sample_rate?: number;
    buffer_size?: number;
  }) => {
    props.transport.dispatch({ cmd: "set_audio_config", args }).then((r) => {
      if (r.ok) {
        const v = (r.value ?? {}) as { applied?: unknown };
        setConfigDeferred(v.applied === false);
        setError(null);
        refresh();
      } else {
        setConfigDeferred(false);
        setError(uiError("set the audio config", r.error));
      }
    });
  };

  const addFolder = () => {
    const path = folderDraft().trim();
    if (path === "") return;
    props.transport
      .dispatch({ cmd: "add_library_folder", args: { path } })
      .then((r) => {
        if (r.ok) {
          setFolderDraft("");
          setError(null);
          refreshFolders();
        } else {
          setError(uiError("add that folder", r.error));
        }
      });
  };

  const removeFolder = (path: string) => {
    props.transport
      .dispatch({ cmd: "remove_library_folder", args: { path } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refreshFolders();
        } else {
          setError(uiError("remove that folder", r.error));
        }
      });
  };

  const toggleMcp = (enabled: boolean) => {
    props.transport
      .dispatch({ cmd: "set_mcp_server", args: { enabled } })
      .then((r) => {
        if (r.ok) {
          setError(null);
        } else if (mcpUnavailable(r.error)) {
          // This build cannot serve MCP — say so plainly, never JSON.
          setMcp({ state: "unavailable" });
          return;
        } else {
          setError(uiError("switch the MCP server", r.error));
        }
        // The mirror decides what the checkbox shows — re-read it so a
        // refused toggle flips back.
        refreshMcp();
      });
  };

  /** Copy the url or token to the clipboard; the "Copied" note shows
   * for 1.5 s. A missing clipboard (tests, odd webviews) still
   * confirms — the field stays selectable either way. */
  const copyField = (which: "url" | "token", text: string) => {
    const done = () => {
      setCopied(which);
      if (copyTimer !== undefined) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => {
        setCopied(null);
        copyTimer = undefined;
      }, COPY_NOTE_MS);
    };
    const clip = navigator.clipboard;
    if (clip === undefined || typeof clip.writeText !== "function") {
      done();
      return;
    }
    clip
      .writeText(text)
      .then(done, (e) => setError(uiError("copy to the clipboard", e)));
  };

  const mcpReady = () => {
    const m = mcp();
    return m.state === "ready" ? m : null;
  };
  const mcpOn = () => {
    const m = mcpReady();
    return m !== null && m.enabled ? m : null;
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

  const pluginInstrumentCount = () =>
    plugins.list().plugins.filter((p) => p.instrument).length;
  const pluginEffectCount = () =>
    plugins.list().plugins.filter((p) => !p.instrument).length;

  const commitLatencySlider = (ms: number) => {
    const rounded = Math.round(ms * 10) / 10;
    setLatencyDraft(null);
    if (!Number.isFinite(rounded) || rounded === latencyMs()) return;
    props.transport
      .dispatch({ cmd: "set_latency_offset", args: { ms: rounded } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(uiError("set the latency offset", r.error));
        }
      });
  };

  return (
    <div class="settings-shell">
      <div class="settings-head">
        <div class="settings-head-title">
          <h2 class="settings-title">{credits() ? "About & credits" : "Settings"}</h2>
          <span class="settings-subtitle">
            {credits()
              ? "Who made RamiWebDAW"
              : "Audio engine, plugins, sample folders, AI models, and preferences"}
          </span>
        </div>
        <button
          type="button"
          class="settings-credits-btn"
          data-testid="settings-credits"
          aria-pressed={credits()}
          title={credits() ? "Back to Settings." : "About RamiWebDAW and everyone who made it."}
          onClick={() => setCredits((c) => !c)}
        >
          <Heart class="icon" />
          {credits() ? "Back to Settings" : "About & credits"}
        </button>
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

      {error() && (
        <p class="field-error settings-banner-error" role="alert" title={error()!.detail}>
          {error()!.text}
        </p>
      )}

      <Show when={credits()}>
        <CreditsPage />
      </Show>
      <div class="settings-grid" style={{ display: credits() ? "none" : undefined }}>
        <section class="settings-card" aria-label="Audio engine">
          <header class="settings-card-head">
            <Volume2 class="icon" />
            <h3>Audio &amp; Latency</h3>
          </header>
          <label class="settings-field">
            Output device
            <select
              data-testid="audio-device-select"
              aria-label="Output device"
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
              No output devices reported
            </p>
          )}
          <label class="settings-field">
            Input device
            <select
              data-testid="input-device-select"
              aria-label="Input device"
              title="Audio input device recordings capture from; “System default” follows the OS."
              onChange={(e) =>
                pickInput(
                  e.currentTarget.value === "" ? null : e.currentTarget.value,
                )
              }
            >
              <option value="" selected={currentInput() === null}>
                System default
              </option>
              <For each={inputs()}>
                {(d) => (
                  <option value={d.id} selected={currentInput() === d.id}>
                    {d.name}
                    {d.is_default ? " (default)" : ""}
                  </option>
                )}
              </For>
            </select>
          </label>
          {inputs().length === 0 && (
            <p class="settings-note" data-testid="input-devices-empty">
              No input devices reported
            </p>
          )}
          <div class="settings-two-col">
            <label class="settings-field">
              Sample rate
              <select
                data-testid="sample-rate-select"
                aria-label="Sample rate"
                title="The audio engine's sample rate in Hz."
                onChange={(e) =>
                  applyAudioConfig({ sample_rate: Number(e.currentTarget.value) })
                }
              >
                <For each={SAMPLE_RATES}>
                  {(hz) => (
                    <option value={hz} selected={sampleRate() === hz}>
                      {hz} Hz
                    </option>
                  )}
                </For>
              </select>
            </label>
            <label class="settings-field">
              Buffer size
              <select
                data-testid="buffer-size-select"
                aria-label="Buffer size"
                title="Frames per audio block — smaller means lower latency, more CPU."
                onChange={(e) =>
                  applyAudioConfig({ buffer_size: Number(e.currentTarget.value) })
                }
              >
                <For each={BUFFER_SIZES}>
                  {(n) => (
                    <option value={n} selected={bufferSize() === n}>
                      {bufferLabel(n, sampleRate())}
                    </option>
                  )}
                </For>
              </select>
            </label>
          </div>
          {configDeferred() && (
            <p class="settings-note" data-testid="audio-config-saved">
              Saved — applies when an audio output is running
            </p>
          )}
          <label class="settings-field">
            Latency offset (ms)
            <span class="settings-row settings-latency-row">
              <input
                type="range"
                class="settings-slider"
                aria-label="Latency offset slider"
                min={0}
                max={200}
                step={0.5}
                value={Math.min(200, Math.max(0, Number(latencyDisplay()) || 0))}
                title="Drag to tweak recording latency compensation (0–200 ms); use the number box for up to 500 ms."
                onInput={(e) => setLatencyDraft(e.currentTarget.value)}
                onChange={(e) => commitLatencySlider(Number(e.currentTarget.value))}
                onPointerUp={(e) =>
                  commitLatencySlider(Number(e.currentTarget.value))
                }
              />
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
              <button
                type="button"
                data-testid="calibrate-latency"
                title="Measure the latency offset by playing a click and recording it back — loop the output into the input first."
                disabled={calibrating()}
                onClick={calibrate}
              >
                {calibrating() ? "Calibrating…" : "Calibrate"}
              </button>
            </span>
          </label>
          {measured() !== null && (
            <p class="settings-note" data-testid="latency-measured">
              {measured()}
            </p>
          )}
        </section>

        <section
          class="settings-card"
          data-testid="settings-plugins"
          aria-label="VST3 plugins"
        >
          <header class="settings-card-head">
            <Plug class="icon" />
            <h3>VST3 Plugins</h3>
          </header>
          <p class="settings-note">
            {plugins.list().plugins.length === 0
              ? "No VST3 plugins scanned yet. Scan your standard plugin folders to use them in the Browser and Mixer."
              : `${plugins.list().plugins.length} plugin${plugins.list().plugins.length === 1 ? "" : "s"} installed (${pluginInstrumentCount()} instrument${pluginInstrumentCount() === 1 ? "" : "s"}, ${pluginEffectCount()} effect${pluginEffectCount() === 1 ? "" : "s"}).`}
          </p>
          <div class="settings-row">
            <button
              type="button"
              data-testid="settings-plugins-scan"
              title="Scan this computer's standard VST3 plugin folders."
              disabled={plugins.list().scanning}
              onClick={plugins.scan}
            >
              <RefreshCw class="icon" />
              {plugins.list().scanning
                ? `Looking… ${plugins.list().scanned} of ${plugins.list().total}`
                : plugins.list().plugins.length > 0
                  ? "Rescan plugins"
                  : "Find my plugins"}
            </button>
          </div>
          <Show when={plugins.list().failed.length > 0}>
            <p
              class="settings-note"
              title={plugins.list().failed.join(", ")}
            >
              Could not read: {plugins.list().failed.join(", ")}
            </p>
          </Show>
          <Show when={plugins.error() !== null}>
            <p
              class="field-error"
              role="alert"
              title={plugins.error()!.detail}
            >
              {plugins.error()!.text}
            </p>
          </Show>
        </section>

        <section class="settings-card" aria-label="Sample folders">
          <header class="settings-card-head">
            <FolderOpen class="icon" />
            <h3>Sample Library</h3>
          </header>
          <span class="settings-field" data-testid="sample-folders">
            Sample folders
            <For each={folders()}>
              {(path) => (
                <span class="settings-row settings-folder-row">
                  <PathText path={path} class="settings-ellipsis" />
                  <button
                    type="button"
                    class="icon-btn"
                    aria-label={`Remove folder ${path}`}
                    title={`Remove ${path} from the sample library.`}
                    onClick={() => removeFolder(path)}
                  >
                    <X />
                  </button>
                </span>
              )}
            </For>
            {folders().length === 0 && (
              <p class="settings-note" data-testid="sample-folders-empty">
                No sample folders yet
              </p>
            )}
            <span class="settings-row">
              <input
                type="text"
                data-testid="sample-folder-input"
                aria-label="New sample folder"
                placeholder="/home/me/Samples"
                title="Full path to a folder of samples on this computer; Enter adds it."
                value={folderDraft()}
                onInput={(e) => setFolderDraft(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addFolder();
                }}
              />
              <button
                type="button"
                data-testid="sample-folder-add"
                aria-label="Add folder"
                title="Index this folder's audio files so search and pads can use them."
                onClick={addFolder}
              >
                Add folder
              </button>
            </span>
          </span>
        </section>

        <section class="settings-card" aria-label="AI models">
          <header class="settings-card-head">
            <Cpu class="icon" />
            <h3>Local AI Models</h3>
          </header>
          <span class="settings-field" data-testid="ai-models">
            <div class="settings-model-list">
              <For each={models()}>
                {(m) => (
                  <span
                    class="settings-model-row"
                    classList={{ ready: m.ready }}
                    data-testid={`model-status-${m.name}`}
                    title={m.error ?? undefined}
                  >
                    {modelLabel(m.name)}: {modelStatusText(m)}
                  </span>
                )}
              </For>
            </div>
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
          {!runtimeAvailable() && (
            <p class="settings-note" data-testid="ml-runtime-missing">
              ONNX runtime missing: run scripts/fetch-models.sh
            </p>
          )}
        </section>

        <section class="settings-card" aria-label="Free sounds" data-testid="free-sounds">
          <header class="settings-card-head">
            <KeyboardMusic class="icon" />
            <h3>Free Sounds</h3>
          </header>
          <p class="settings-note">
            Free SoundFonts (.sf2) to play in RamiWebDAW. Download one, put it
            in a folder, add that folder under Sample folders (or Your folders
            in the Browser), then click the file in the Browser. If a link
            stops working, search the web for the font's name.
          </p>
          <ul class="browser-list">
            <For each={FREE_FONTS}>
              {(f) => (
                <li class="browser-font" data-testid={`free-font-${f.name}`}>
                  <span class="browser-item-name">
                    {f.name} · {f.size}
                  </span>
                  <p class="browser-font-credit">{f.what} {f.steps}</p>
                  <div class="browser-font-row">
                    <span class="browser-font-credit browser-font-url">{f.url}</span>
                    <button
                      type="button"
                      data-testid={`free-font-copy-${f.name}`}
                      title="Copy the link, then open it in your web browser."
                      onClick={() => {
                        void navigator.clipboard?.writeText(f.url).then(
                          () => setFontCopied(f.name),
                          () => setFontCopied(null),
                        );
                      }}
                    >
                      {fontCopied() === f.name ? "Copied" : "Copy link"}
                    </button>
                  </div>
                  <p class="browser-font-credit">
                    {f.license} · {f.credit}
                  </p>
                </li>
              )}
            </For>
          </ul>
        </section>

        <ApiKeysSection open={props.open} />

        <section class="settings-card" aria-label="MCP server">
          <header class="settings-card-head">
            <Terminal class="icon" />
            <h3>MCP Server</h3>
          </header>
          <span class="settings-field" data-testid="mcp-server">
            {mcp().state === "unavailable" ? (
              <p class="settings-note" data-testid="mcp-unavailable">
                Not available in this build
              </p>
            ) : (
              <>
                <label
                  class="settings-row settings-check"
                  title="Let Claude Code or another MCP client control this project over a local HTTP server (off by default)."
                >
                  <input
                    type="checkbox"
                    class="toggle-switch"
                    data-testid="mcp-toggle"
                    aria-label="MCP server (for external agents)"
                    title="Let Claude Code or another MCP client control this project over a local HTTP server (off by default)."
                    checked={mcpReady()?.enabled === true}
                    disabled={mcpReady() === null}
                    onChange={(e) => toggleMcp(e.currentTarget.checked)}
                  />
                  MCP server (for external agents)
                </label>
                <Show when={mcpOn()}>
                  {(m) => (
                    <>
                      <span class="settings-field">
                        <label class="settings-sublabel" for="mcp-url">
                          Server URL
                        </label>
                        <span class="settings-row">
                          <input
                            id="mcp-url"
                            type="text"
                            readOnly
                            class="settings-mono"
                            data-testid="mcp-url"
                            aria-label="MCP url"
                            title={m().url ?? ""}
                            value={m().url ?? ""}
                          />
                          <button
                            type="button"
                            class="icon-btn"
                            aria-label="Copy MCP url"
                            title="Copy the MCP server url."
                            onClick={() => copyField("url", m().url ?? "")}
                          >
                            <Copy />
                          </button>
                        </span>
                      </span>
                      <span
                        class="settings-field"
                        ref={(el) => {
                          requestAnimationFrame(() =>
                            el.scrollIntoView?.({ block: "nearest" }),
                          );
                        }}
                      >
                        <label class="settings-sublabel" for="mcp-token">
                          Access token
                        </label>
                        <span class="settings-row">
                          <input
                            id="mcp-token"
                            type="text"
                            readOnly
                            class="settings-mono"
                            data-testid="mcp-token"
                            aria-label="MCP token"
                            title={
                              showToken()
                                ? (m().token ?? "")
                                : "Hidden — press Show to reveal the token."
                            }
                            value={showToken() ? (m().token ?? "") : TOKEN_MASK}
                          />
                          <button
                            type="button"
                            class="icon-btn"
                            aria-label="Copy MCP token"
                            title="Copy the bearer token an MCP client sends."
                            onClick={() => copyField("token", m().token ?? "")}
                          >
                            <Copy />
                          </button>
                          <button
                            type="button"
                            data-testid="mcp-token-visibility"
                            aria-label={
                              showToken() ? "Hide MCP token" : "Show MCP token"
                            }
                            title={
                              showToken()
                                ? "Mask the token again."
                                : "Reveal the token on screen."
                            }
                            onClick={() => setShowToken((v) => !v)}
                          >
                            {showToken() ? "Hide" : "Show"}
                          </button>
                        </span>
                      </span>
                    </>
                  )}
                </Show>
                {copied() !== null && (
                  <p class="settings-note" data-testid="mcp-copied">
                    Copied
                  </p>
                )}
                <Show when={mcpReady() !== null && !mcpReady()!.enabled}>
                  <p class="settings-note" data-testid="mcp-off">
                    Off — turn on to let Claude Code or another MCP client control
                    this project
                  </p>
                </Show>
              </>
            )}
          </span>
        </section>

        <section class="settings-card" aria-label="Taste profile">
          <header class="settings-card-head">
            <SlidersHorizontal class="icon" />
            <h3>Taste Profile</h3>
          </header>
          <TasteSection transport={props.transport} open={props.open} />
        </section>
      </div>
    </div>
  );
}
