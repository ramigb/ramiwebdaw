/**
 * The docked Settings region (bottom dock, never a floating window). M1
 * exposes the audio output device, read via `list_audio_devices` and
 * picked with `set_audio_device` (id null = the system default); M7 adds
 * the recording latency offset from the same query, committed with
 * `set_latency_offset` once on Enter/blur, and a `run_latency_calibration`
 * loopback button. The reply is re-queried after every dispatch — the
 * core is truth, never a UI-local copy.
 */
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  type Accessor,
} from "solid-js";
import type { Transport } from "./transport";

/** One entry of the `list_audio_devices` reply's `devices` array. */
interface AudioDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
}

export default function SettingsPanel(props: {
  transport: Transport;
  open: Accessor<boolean>;
}) {
  const [devices, setDevices] = createSignal<AudioDeviceInfo[]>([]);
  const [current, setCurrent] = createSignal<string | null>(null);
  const [latencyMs, setLatencyMs] = createSignal(0);
  // `latencyDraft` is the gesture preview while the user types; the
  // command is dispatched once on commit, never per keystroke.
  const [latencyDraft, setLatencyDraft] = createSignal<string | null>(null);
  const [calibrating, setCalibrating] = createSignal(false);
  const [measured, setMeasured] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);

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

  // Refresh whenever the panel is opened, and on core changes while open.
  createEffect(() => {
    if (props.open()) refresh();
  });
  onCleanup(
    props.transport.onChange(() => {
      if (props.open()) refresh();
    }),
  );

  const pick = (id: string | null) => {
    props.transport
      .dispatch({ cmd: "set_audio_device", args: { id } })
      .then((r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(r.error.message);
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
          setError(r.error.message);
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
          setError(r.error.message);
        }
      });
  };

  return (
    <>
      <p class="region-label">Settings</p>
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
      {devices().length === 0 && (
        <p class="settings-note" data-testid="audio-devices-empty">
          No devices reported
        </p>
      )}
      {measured() !== null && (
        <p class="settings-note" data-testid="latency-measured">
          {measured()}
        </p>
      )}
      {error() && (
        <p class="field-error" role="alert">
          {error()}
        </p>
      )}
    </>
  );
}
