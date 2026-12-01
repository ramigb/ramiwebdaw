/**
 * Docked FX Inspector for the bottom detail strip's "FX" tab.
 *
 * Parity: all mutations go through core Commands (`set_effect_param`,
 * `set_effect_bypass`, `remove_effect`, `set_compressor_sidechain`,
 * `open_plugin`, and Pandora/VST commands inside their subcomponents).
 * Continuous knob drags preview locally and commit once on release.
 */
import {
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import { AppWindow, Power, SlidersHorizontal, X } from "lucide-solid";
import type { Command, Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";
import Knob, { knobColor } from "./Knob";
import PluginControls from "./PluginControls";
import { PandoraControls, type PandoraSlotData } from "./PandoraControls";
import { actionForCmd, uiError, type UiError } from "./uiError";
import { createLivePreview } from "./livePreview";

export interface SelectedFx {
  stripId: string;
  effectId: string;
}

interface EffectParamDesc {
  name: string;
  kind: "float" | "int";
  min: number;
  max: number;
  default: number;
  unit?: string;
}

interface EffectKindDesc {
  kind: string;
  name: string;
  params: EffectParamDesc[];
}

interface FxSlotView {
  id: string;
  kind: string;
  params: Record<string, number>;
  bypass: boolean;
  sidechain: string | null;
  plugin: string | null;
  pandora: PandoraSlotData | null;
}

interface StripInfo {
  id: string;
  name: string;
  kind: "track" | "return" | "master";
  color: number | null;
  fx: FxSlotView[];
}

function parseFxList(rawStrip: unknown): FxSlotView[] {
  const o = (rawStrip !== null && typeof rawStrip === "object"
    ? rawStrip
    : {}) as Record<string, unknown>;
  if (!Array.isArray(o.fx)) return [];
  return o.fx.flatMap((e) => {
    const f = e as Record<string, unknown> | null;
    if (f === null || typeof f.id !== "string" || typeof f.kind !== "string") {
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
    const rawPandora = f.pandora as Record<string, unknown> | null | undefined;
    const pandora: PandoraSlotData | null =
      rawPandora !== null &&
      rawPandora !== undefined &&
      typeof rawPandora === "object" &&
      typeof rawPandora.source === "string"
        ? {
            name:
              typeof rawPandora.name === "string" ? rawPandora.name : "Pandora",
            source: rawPandora.source,
            params_schema: Array.isArray(rawPandora.params_schema)
              ? rawPandora.params_schema.flatMap((ps) => {
                  const p = ps as Record<string, unknown> | null;
                  if (
                    p === null ||
                    typeof p.id !== "string" ||
                    typeof p.name !== "string" ||
                    typeof p.min !== "number" ||
                    typeof p.max !== "number" ||
                    typeof p.default !== "number"
                  ) {
                    return [];
                  }
                  return [
                    {
                      id: p.id,
                      name: p.name,
                      min: p.min,
                      max: p.max,
                      default: p.default,
                      unit: typeof p.unit === "string" ? p.unit : undefined,
                    },
                  ];
                })
              : [],
            preset_id:
              typeof rawPandora.preset_id === "string"
                ? rawPandora.preset_id
                : null,
          }
        : null;
    return [
      {
        id: f.id,
        kind: f.kind,
        params,
        bypass: f.bypass === true,
        sidechain: typeof f.sidechain === "string" ? f.sidechain : null,
        plugin:
          typeof (f.plugin as { name?: unknown } | undefined)?.name === "string"
            ? (f.plugin as { name: string }).name
            : null,
        pandora,
      },
    ];
  });
}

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

const prettyParamName = (raw: string): string =>
  raw.replace(/_/g, " ");

/** Rotary knob with commit-on-release semantics matching Mixer's CommitSlider. */
function FxParamKnob(props: {
  testid: string;
  desc: EffectParamDesc;
  fxName: string;
  value: () => number;
  disabled: boolean;
  onCommit: (v: number) => void;
  onReset: () => void;
  onPreview?: (v: number) => void;
  onWillCommit?: () => void;
}) {
  const [draft, setDraft] = createSignal<number | null>(null);
  let committed = Number.NaN;
  const shown = () => draft() ?? props.value();

  const commit = (v: number) => {
    setDraft(null);
    if (!Number.isFinite(v) || v === props.value() || v === committed) return;
    committed = v;
    props.onWillCommit?.();
    props.onCommit(v);
  };

  const commitEl = (el: HTMLInputElement) => {
    const raw = Number(el.value);
    commit(raw);
  };

  const title = () =>
    `${props.desc.name} on this ${props.fxName} — ${props.desc.min} to ${props.desc.max}${props.desc.unit !== undefined ? ` ${props.desc.unit}` : ""}; drag previews, release commits; double-click resets to ${paramLabel(props.desc.default, props.desc)}.`;

  return (
    <Knob
      testId={props.testid}
      label={prettyParamName(props.desc.name)}
      valueText={paramLabel(shown(), props.desc)}
      value={shown()}
      min={props.desc.min}
      max={props.desc.max}
      step={props.desc.kind === "int" ? 1 : "any"}
      title={title()}
      color={knobColor(props.desc.name)}
      disabled={props.disabled}
      defaultValue={props.desc.default}
      onPreview={(v) => {
        if (draft() === null) committed = Number.NaN;
        setDraft(v);
        props.onPreview?.(v);
      }}
      onCommit={commit}
      onReset={() => {
        setDraft(null);
        committed = Number.NaN;
        props.onReset();
      }}
      onRangeInput={(e) => {
        if (draft() === null) committed = Number.NaN;
        const v = Number(e.currentTarget.value);
        setDraft(v);
        props.onPreview?.(v);
      }}
      onRangeChange={(e) => commitEl(e.currentTarget)}
      onRangePointerUp={(e) => commitEl(e.currentTarget)}
      onRangePointerCancel={() => setDraft(null)}
    />
  );
}

/** Resolve a display name for an effect slot in `project` (used by the tab badge). */
export function resolveSelectedFxName(
  ctx: ProjectContext | undefined,
  sel: SelectedFx | null,
): string | null {
  if (sel === null || ctx === undefined) return null;
  const project = ctx.project as {
    tracks?: { id?: unknown; strip?: unknown }[];
    returns?: { id?: unknown; strip?: unknown }[];
    master?: unknown;
  };
  let rawStrip: unknown = undefined;
  if (sel.stripId === "master") {
    rawStrip = project.master;
  } else {
    rawStrip =
      project.tracks?.find((t) => t.id === sel.stripId)?.strip ??
      project.returns?.find((r) => r.id === sel.stripId)?.strip;
  }
  const slot = parseFxList(rawStrip).find((f) => f.id === sel.effectId);
  if (slot === undefined) return null;
  if (slot.plugin !== null) return slot.plugin;
  if (slot.pandora !== null) return slot.pandora.name;
  return slot.kind.toUpperCase() === "EQ"
    ? "EQ"
    : slot.kind.charAt(0).toUpperCase() + slot.kind.slice(1);
}

export default function FxPanel(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  selectedFx: Accessor<SelectedFx | null>;
  onSelectFx: (next: SelectedFx | null) => void;
}) {
  const [effectKinds, setEffectKinds] = createSignal<EffectKindDesc[]>([]);
  const [error, setError] = createSignal<UiError | null>(null);

  props.transport
    .query({ query: "list_effect_kinds", args: {} })
    .then((v) => setEffectKinds(parseEffectKinds(v)))
    .catch(() => {});

  const readOnly = () => props.context()?.previewing != null;

  const strips = createMemo<StripInfo[]>(() => {
    const project = props.context()?.project;
    const out: StripInfo[] = [];
    for (const t of project?.tracks ?? []) {
      const raw = t as ContextTrack & { color?: unknown; strip?: unknown };
      out.push({
        id: t.id,
        name: typeof t.name === "string" ? t.name : t.id,
        kind: "track",
        color: typeof raw.color === "number" ? raw.color : null,
        fx: parseFxList(raw.strip),
      });
    }
    const returns = (
      project as
        | { returns?: { id?: unknown; name?: unknown; strip?: unknown }[] }
        | undefined
    )?.returns;
    if (Array.isArray(returns)) {
      for (const r of returns) {
        if (typeof r.id !== "string") continue;
        out.push({
          id: r.id,
          name: typeof r.name === "string" ? r.name : r.id,
          kind: "return",
          color: null,
          fx: parseFxList(r.strip),
        });
      }
    }
    out.push({
      id: "master",
      name: "Master",
      kind: "master",
      color: null,
      fx: parseFxList(
        (project as { master?: unknown } | undefined)?.master,
      ),
    });
    return out;
  });

  const trackRows = () => strips().filter((s) => s.kind === "track");

  const kindName = (kind: string): string =>
    effectKinds().find((k) => k.kind === kind)?.name ?? kind;

  const fxName = (f: FxSlotView): string =>
    f.plugin ?? (f.pandora !== null ? f.pandora.name : kindName(f.kind));

  const paramsFor = (kind: string): EffectParamDesc[] =>
    effectKinds().find((k) => k.kind === kind)?.params ?? [];

  const active = createMemo<{ strip: StripInfo; fx: FxSlotView } | null>(() => {
    const sel = props.selectedFx();
    if (sel === null) return null;
    const strip = strips().find((s) => s.id === sel.stripId);
    if (strip === undefined) return null;
    const fx = strip.fx.find((f) => f.id === sel.effectId);
    if (fx === undefined) return null;
    return { strip, fx };
  });

  const run = (command: Command, action?: string) => {
    if (readOnly()) return;
    props.transport.dispatch(command).then((r) => {
      const a = action ?? actionForCmd(command.cmd);
      setError(r.ok ? null : uiError(a, r.error));
    });
  };
  const livePreview = createLivePreview(props.transport);
  onCleanup(() => livePreview.cancel());

  const stripsWithFx = createMemo(() =>
    strips().filter((s) => s.fx.length > 0),
  );

  return (
    <div class="fx-panel" data-testid="fx-panel">
      <Show
        when={active()}
        fallback={
          <div class="fx-panel-empty" data-testid="fx-panel-empty">
            <div class="fx-panel-empty-lead">
              <SlidersHorizontal />
              <span>
                Select an effect in the Mixer, or pick one below to inspect its
                controls:
              </span>
            </div>
            <div class="fx-panel-quicklist">
              <For each={stripsWithFx()}>
                {(s) => (
                  <div class="fx-quick-group">
                    <span class="fx-quick-strip">
                      <Show when={s.color !== null}>
                        <span
                          class="strip-swatch"
                          style={{
                            background: `var(--track-${(s.color! % 12) + 1})`,
                          }}
                        />
                      </Show>
                      {s.name}
                    </span>
                    <For each={s.fx}>
                      {(f) => (
                        <button
                          type="button"
                          class="fx-chain-pill"
                          classList={{ bypassed: f.bypass }}
                          data-testid={`fx-quick-${f.id}`}
                          title={`Inspect ${fxName(f)} on "${s.name}".`}
                          onClick={() => {
                            setError(null);
                            props.onSelectFx({ stripId: s.id, effectId: f.id });
                          }}
                        >
                          {fxName(f)}
                        </button>
                      )}
                    </For>
                  </div>
                )}
              </For>
            </div>
          </div>
        }
      >
        {(cur) => {
          const s = () => cur().strip;
          const f = () => cur().fx;
          return (
            <div class="fx-inspector" data-testid={`fx-inspector-${f().id}`}>
              <div class="fx-inspector-head">
                <div class="fx-inspector-title">
                  <span class="fx-strip-badge">
                    <Show when={s().color !== null}>
                      <span
                        class="strip-swatch"
                        style={{
                          background: `var(--track-${(s().color! % 12) + 1})`,
                        }}
                      />
                    </Show>
                    {s().name}
                  </span>
                  <span class="fx-breadcrumb-sep" aria-hidden="true">
                    /
                  </span>
                  <span
                    class="fx-inspector-name"
                    classList={{ bypassed: f().bypass }}
                  >
                    {fxName(f())}
                  </span>
                  <Show when={f().kind === "pandora"}>
                    <span class="fx-kind-tag fx-kind-pandora">Pandora DSP</span>
                  </Show>
                  <Show when={f().kind === "plugin"}>
                    <span class="fx-kind-tag fx-kind-vst">VST3</span>
                  </Show>
                </div>

                <div
                  class="fx-chain-pills"
                  role="tablist"
                  aria-label={`${s().name} insert chain`}
                >
                  <For each={s().fx}>
                    {(slot) => (
                      <button
                        type="button"
                        role="tab"
                        aria-selected={slot.id === f().id}
                        class="fx-chain-pill"
                        classList={{
                          active: slot.id === f().id,
                          bypassed: slot.bypass,
                        }}
                        data-testid={`fx-chain-pill-${slot.id}`}
                        title={`Switch to ${fxName(slot)} on "${s().name}".`}
                        onClick={() => {
                          setError(null);
                          props.onSelectFx({
                            stripId: s().id,
                            effectId: slot.id,
                          });
                        }}
                      >
                        {fxName(slot)}
                      </button>
                    )}
                  </For>
                </div>

                <div class="fx-inspector-actions">
                  <Show when={f().kind === "plugin"}>
                    <button
                      type="button"
                      class="icon-btn fx-head-btn"
                      data-testid={`fx-panel-window-${f().id}`}
                      aria-label={`Open ${fxName(f())}'s window`}
                      title={`Open ${fxName(f())}'s own window.`}
                      onClick={() =>
                        run({ cmd: "open_plugin", args: { id: f().id } })
                      }
                    >
                      <AppWindow />
                    </button>
                  </Show>
                  <button
                    type="button"
                    class="icon-btn fx-head-btn"
                    data-testid={`fx-panel-bypass-${f().id}`}
                    aria-pressed={f().bypass}
                    aria-label={`${f().bypass ? "Un-bypass" : "Bypass"} ${fxName(f())}`}
                    disabled={readOnly()}
                    title={`${f().bypass ? "Un-bypass" : "Bypass"} this ${fxName(f())} (undoable).`}
                    onClick={() =>
                      run({
                        cmd: "set_effect_bypass",
                        args: {
                          track: s().id,
                          effect: f().id,
                          bypass: !f().bypass,
                        },
                      })
                    }
                  >
                    <Power />
                  </button>
                  <button
                    type="button"
                    class="icon-btn fx-head-btn"
                    data-testid={`fx-panel-remove-${f().id}`}
                    aria-label={`Remove ${fxName(f())}`}
                    disabled={readOnly()}
                    title={`Remove this ${fxName(f())} from "${s().name}" (undoable).`}
                    onClick={() => {
                      const remaining = s().fx.filter((x) => x.id !== f().id);
                      run({
                        cmd: "remove_effect",
                        args: { track: s().id, effect: f().id },
                      });
                      props.onSelectFx(
                        remaining.length > 0
                          ? { stripId: s().id, effectId: remaining[0].id }
                          : null,
                      );
                    }}
                  >
                    <X />
                  </button>
                </div>
              </div>

              <Show when={error() !== null}>
                <p
                  class="field-error fx-panel-error"
                  data-testid={`strip-error-${s().id}`}
                  role="alert"
                  title={error()!.detail}
                >
                  {error()!.text}
                </p>
              </Show>

              <div class="fx-inspector-body">
                <Show when={f().kind === "plugin"}>
                  <PluginControls
                    transport={props.transport}
                    id={f().id}
                    name={fxName(f())}
                    readOnly={readOnly()}
                    version={props.context()}
                  />
                </Show>

                <Show when={f().kind === "pandora" && f().pandora !== null}>
                  <PandoraControls
                    transport={props.transport}
                    trackId={s().id}
                    effectId={f().id}
                    pandora={f().pandora!}
                    params={f().params}
                    readOnly={readOnly()}
                    version={props.context()}
                  />
                </Show>

                <Show when={paramsFor(f().kind).length > 0 || f().kind === "compressor"}>
                  <div class="fx-rack-knobs">
                    <For each={paramsFor(f().kind)}>
                      {(d) => (
                        <FxParamKnob
                          testid={`fx-param-${f().id}-${d.name}`}
                          desc={d}
                          fxName={fxName(f())}
                          value={() => f().params[d.name] ?? d.default}
                          disabled={readOnly()}
                          onPreview={(v) =>
                            livePreview.send({
                              cmd: "preview_param",
                              args: {
                                target: {
                                  kind: "effect_param",
                                  track: s().id,
                                  effect: f().id,
                                  param: d.name,
                                },
                                value: v,
                              },
                            })
                          }
                          onWillCommit={() => livePreview.cancel()}
                          onCommit={(v) =>
                            run({
                              cmd: "set_effect_param",
                              args: {
                                track: s().id,
                                effect: f().id,
                                param: d.name,
                                value: v,
                              },
                            })
                          }
                          onReset={() => {
                            livePreview.cancel();
                            run({
                              cmd: "set_effect_param",
                              args: {
                                track: s().id,
                                effect: f().id,
                                param: d.name,
                                value: d.default,
                              },
                            });
                          }}
                        />
                      )}
                    </For>
                    <Show when={f().kind === "compressor"}>
                      <div class="fx-sidechain-card">
                        <span
                          class="fx-sidechain-label"
                          title="Sidechain source — the track whose level drives this compressor; 'none' follows the strip's own signal."
                        >
                          Sidechain
                        </span>
                        <select
                          class="fx-sidechain-select"
                          data-testid={`fx-sidechain-${f().id}`}
                          aria-label="Compressor sidechain source"
                          title="Sidechain source — the track whose level drives this compressor; 'none' follows the strip's own signal."
                          value={f().sidechain ?? ""}
                          disabled={readOnly()}
                          onChange={(e) => {
                            const v = e.currentTarget.value;
                            run({
                              cmd: "set_compressor_sidechain",
                              args: {
                                track: s().id,
                                effect: f().id,
                                source: v === "" ? null : v,
                              },
                            });
                          }}
                        >
                          <option value="">none</option>
                          <For each={trackRows()}>
                            {(t) => <option value={t.id}>{t.name}</option>}
                          </For>
                        </select>
                      </div>
                    </Show>
                  </div>
                </Show>
              </div>
            </div>
          );
        }}
      </Show>
    </div>
  );
}
