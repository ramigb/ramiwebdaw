/**
 * VST plugins in the UI: `PluginControls` is one hosted plugin's docked
 * controls (Mixer insert or instrument panel); `createPluginList` is the
 * installed-plugin list the pickers share.
 */
import {
  createEffect,
  createSignal,
  For,
  on,
  onCleanup,
  onMount,
  Show,
} from "solid-js";
import type { Command, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";
import "./plugins.css";

export interface InstalledPlugin {
  uid: string;
  name: string;
  vendor: string;
  instrument: boolean;
}

interface PluginList {
  plugins: InstalledPlugin[];
  scanning: boolean;
  scanned: number;
  total: number;
  failed: string[];
}

const obj = (v: unknown): Record<string, unknown> =>
  v !== null && typeof v === "object" ? (v as Record<string, unknown>) : {};
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number =>
  typeof v === "number" && Number.isFinite(v) ? v : 0;

function parseList(raw: unknown): PluginList {
  const o = obj(raw);
  return {
    plugins: (Array.isArray(o.plugins) ? o.plugins : []).flatMap((p) => {
      const v = obj(p);
      return str(v.uid) !== "" && str(v.name) !== ""
        ? [
            {
              uid: str(v.uid),
              name: str(v.name),
              vendor: str(v.vendor),
              instrument: v.instrument === true,
            },
          ]
        : [];
    }),
    scanning: o.scanning === true,
    scanned: num(o.scanned),
    total: num(o.total),
    failed: (Array.isArray(o.failed) ? o.failed : []).map(str),
  };
}

const SCAN_POLL_MS = 500;

/** The installed plugins plus a scan action; polls while a scan runs. */
export function createPluginList(transport: () => Transport) {
  const [list, setList] = createSignal<PluginList>(parseList(null));
  const [error, setError] = createSignal<UiError | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const refresh = () => {
    clearTimeout(timer);
    transport()
      .query({ query: "list_plugins", args: {} })
      .then(
        (v) => {
          const l = parseList(v);
          setList(l);
          if (l.scanning) timer = setTimeout(refresh, SCAN_POLL_MS);
        },
        () => {
          // Keep the last good list on transport failure.
        },
      );
  };
  onMount(refresh);
  onCleanup(() => clearTimeout(timer));
  const scan = () => {
    transport()
      .dispatch({ cmd: "scan_plugins", args: {} })
      .then((r) => {
        setError(r.ok ? null : uiError("look for plugins", r.error));
        if (r.ok) refresh();
      });
  };
  return { list, error, scan, refresh };
}

interface PluginParam {
  id: string;
  name: string;
  value: number;
  display: string;
  default: number;
}

interface PluginView {
  status: string;
  note: string;
  hasWindow: boolean;
  params: PluginParam[];
  total: number;
}

function parsePlugin(raw: unknown): PluginView {
  const o = obj(raw);
  return {
    status: str(o.status),
    note: str(o.message),
    hasWindow: o.has_window === true,
    params: (Array.isArray(o.params) ? o.params : []).flatMap((p) => {
      const v = obj(p);
      return str(v.id) !== ""
        ? [
            {
              id: str(v.id),
              name: str(v.name),
              value: num(v.value),
              display: str(v.display),
              default: num(v.default),
            },
          ]
        : [];
    }),
    total: num(o.total_params),
  };
}

export default function PluginControls(props: {
  transport: Transport;
  /** Effect id, or track id for an instrument. */
  id: string;
  name: string;
  readOnly: boolean;
  /** Anything that changes when the project does — triggers a re-read. */
  version: unknown;
}) {
  const [view, setView] = createSignal<PluginView | null>(null);
  const [filter, setFilter] = createSignal("");
  const [error, setError] = createSignal<UiError | null>(null);
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    const text = filter().trim();
    props.transport
      .query({
        query: "get_plugin",
        args: text === "" ? { id: props.id } : { id: props.id, filter: text },
      })
      .then(
        (v) => {
          if (mine === seq) setView(parsePlugin(v));
        },
        () => {
          // Keep the last good view; the slot may just have been removed.
        },
      );
  };
  createEffect(on(() => [props.id, props.version, filter()], refresh));
  onCleanup(() => seq++);

  const run = (action: string, cmd: Command) => {
    props.transport.dispatch(cmd).then((r) => {
      setError(r.ok ? null : uiError(action, r.error));
      refresh();
    });
  };
  const setParam = (param: string, value: number) =>
    run(`change ${props.name}`, {
      cmd: "set_plugin_param",
      args: { id: props.id, param, value },
    });

  return (
    <div class="plugin" data-testid={`plugin-${props.id}`}>
      <Show when={view()?.note}>
        <p class="plugin-note" data-testid={`plugin-message-${props.id}`}>
          {view()!.note}
        </p>
      </Show>
      <Show when={view()?.status === "blocked"}>
        <button
          type="button"
          data-testid={`plugin-allow-${props.id}`}
          title={`Let ${props.name} run on this computer. Only allow plugins from people you trust.`}
          onClick={() =>
            run(`allow ${props.name}`, {
              cmd: "allow_plugin",
              args: { id: props.id },
            })
          }
        >
          Allow
        </button>
      </Show>
      <Show when={view()?.hasWindow}>
        <button
          type="button"
          data-testid={`plugin-open-${props.id}`}
          title={`Open ${props.name}'s own window.`}
          onClick={() =>
            run(`open ${props.name}`, {
              cmd: "open_plugin",
              args: { id: props.id },
            })
          }
        >
          Open window
        </button>
      </Show>
      <Show when={view()?.status === "ready"}>
        <Show when={filter() !== "" || view()!.total > view()!.params.length}>
          <input
            type="search"
            placeholder={`Find a control (${view()!.total})`}
            aria-label={`Find a ${props.name} control`}
            title={`Show only the ${props.name} controls whose name contains this text.`}
            value={filter()}
            onInput={(e) => setFilter(e.currentTarget.value)}
          />
        </Show>
        <div class="plugin-params">
          <For each={view()!.params}>
            {(p) => (
              <label
                class="plugin-param"
                title={`${p.name}: double-click resets it.`}
              >
                <span class="plugin-param-name">{p.name}</span>
                <input
                  type="range"
                  min="0"
                  max="1"
                  step="any"
                  aria-label={p.name}
                  data-testid={`plugin-param-${props.id}-${p.id}`}
                  value={p.value}
                  disabled={props.readOnly}
                  // "change" fires on release: one drag, one undo step.
                  onChange={(e) =>
                    setParam(p.id, Number(e.currentTarget.value))
                  }
                  onDblClick={() => setParam(p.id, p.default)}
                />
                <span class="plugin-param-value">{p.display}</span>
              </label>
            )}
          </For>
        </div>
      </Show>
      <Show when={error() !== null}>
        <p class="field-error" role="alert" title={error()!.detail}>
          {error()!.text}
        </p>
      </Show>
    </div>
  );
}
