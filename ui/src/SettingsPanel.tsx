/**
 * The docked Settings region (bottom dock, never a floating window). M1
 * exposes one setting: the audio output device, read via
 * `list_audio_devices` and picked with `set_audio_device` (id null = the
 * system default). The device list is re-queried every time the panel opens.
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
  const [error, setError] = createSignal<string | null>(null);

  const refresh = () => {
    props.transport.query({ query: "list_audio_devices", args: {} }).then(
      (value) => {
        // The reply is untrusted: keep only well-formed device entries.
        const v = value as { devices?: unknown; current?: unknown };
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
      {devices().length === 0 && (
        <p class="settings-note" data-testid="audio-devices-empty">
          No devices reported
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
