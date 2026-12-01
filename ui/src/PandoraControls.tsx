/**
 * Docked Pandora DSP controls inside a Mixer insert slot:
 * - Auto-generated parameter sliders for declared `param`s (`set_effect_param`)
 * - Live status & CPU telemetry badge (`get_pandora_status`)
 * - Reusable program library Load / Save (`list_pandora_programs`, `load_pandora_program`, `save_pandora_program`)
 * - Compact docked code editor with structured line:col compile feedback (`compile_pandora` → `set_pandora_code`)
 */
import {
  createEffect,
  createSignal,
  For,
  on,
  onMount,
  Show,
} from "solid-js";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";
import Knob, { knobColor } from "./Knob";
import { createCommitHold } from "./commitHold";
import "./pandora.css";

export interface PandoraParamSchema {
  id: string;
  name: string;
  min: number;
  max: number;
  default: number;
  unit?: string;
}

export interface PandoraSlotData {
  name: string;
  source: string;
  params_schema: PandoraParamSchema[];
  preset_id?: string | null;
}

interface PandoraProgramEntry {
  id: string;
  name: string;
  description: string;
  builtin: boolean;
}

interface PandoraTelemetryView {
  blocks_processed: number;
  avg_block_us: number;
  cpu_load_pct: number;
  avg_ops_per_sample: number;
  peak_output_db: number;
  clipped_samples: number;
  non_finite_samples: number;
  fuel_exceeded_count: number;
  fault: string;
}

const obj = (v: unknown): Record<string, unknown> =>
  v !== null && typeof v === "object" ? (v as Record<string, unknown>) : {};
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown, fallback = 0): number =>
  typeof v === "number" && Number.isFinite(v) ? v : fallback;

function formatParamVal(v: number, unit?: string): string {
  const rounded =
    Math.abs(v) >= 100
      ? Math.round(v).toString()
      : Math.abs(v) >= 10
        ? v.toFixed(1)
        : v.toFixed(2);
  return unit !== undefined && unit !== "" ? `${rounded} ${unit}` : rounded;
}

// Keep UI-only editor toggle and last compile note across Mixer `<For>` remounts
// when `get_context` refreshes after `set_pandora_code` / `load_pandora_program`.
const editorOpenByEffect = new Map<string, boolean>();
const compileNoteByEffect = new Map<string, { ok: boolean; text: string } | null>();

export function PandoraControls(props: {
  transport: Transport;
  trackId: string;
  effectId: string;
  pandora: PandoraSlotData;
  params: Record<string, number>;
  readOnly: boolean;
  version: unknown;
}) {
  const [draft, setDraft] = createSignal(props.pandora.source);
  const [dirty, setDirty] = createSignal(false);
  const [compileNote, setCompileNoteRaw] = createSignal<{
    ok: boolean;
    text: string;
  } | null>(compileNoteByEffect.get(props.effectId) ?? null);
  const setCompileNote = (next: { ok: boolean; text: string } | null) => {
    compileNoteByEffect.set(props.effectId, next);
    setCompileNoteRaw(next);
  };
  const [actionErr, setActionErr] = createSignal<UiError | null>(null);
  const [telemetry, setTelemetry] = createSignal<PandoraTelemetryView | null>(
    null,
  );
  const [programs, setPrograms] = createSignal<PandoraProgramEntry[]>([]);
  const [selectedPreset, setSelectedPreset] = createSignal(
    props.pandora.preset_id ?? "",
  );
  const [saveName, setSaveName] = createSignal("");
  const [showSave, setShowSave] = createSignal(false);
  const [showEditor, setShowEditorRaw] = createSignal(
    editorOpenByEffect.get(props.effectId) ?? false,
  );
  const setShowEditor = (fn: (v: boolean) => boolean) => {
    setShowEditorRaw((prev) => {
      const next = fn(prev);
      editorOpenByEffect.set(props.effectId, next);
      return next;
    });
  };
  const [busy, setBusy] = createSignal(false);

  // Sync draft when external edit (e.g. agent or preset load) updates source
  createEffect(
    on(
      () => props.pandora.source,
      (src) => {
        if (!dirty()) {
          setDraft(src);
        }
      },
    ),
  );

  const refreshLibrary = () => {
    props.transport
      .query({ query: "list_pandora_programs", args: {} })
      .then((raw) => {
        const list = obj(raw).programs;
        if (!Array.isArray(list)) return;
        const parsed: PandoraProgramEntry[] = list.flatMap((item) => {
          const o = obj(item);
          const id = str(o.id);
          const name = str(o.name);
          return id !== "" && name !== ""
            ? [
                {
                  id,
                  name,
                  description: str(o.description),
                  builtin: o.builtin === true,
                },
              ]
            : [];
        });
        setPrograms(parsed);
      })
      .catch(() => {
        // Ignore transient transport errors
      });
  };

  const refreshStatus = () => {
    props.transport
      .query({
        query: "get_pandora_status",
        args: { track: props.trackId, effect: props.effectId },
      })
      .then((raw) => {
        const tel = obj(raw).telemetry;
        if (tel !== null && typeof tel === "object") {
          const t = obj(tel);
          setTelemetry({
            blocks_processed: num(t.blocks_processed),
            avg_block_us: num(t.avg_block_us),
            cpu_load_pct: num(t.cpu_load_pct),
            avg_ops_per_sample: num(t.avg_ops_per_sample),
            peak_output_db: num(t.peak_output_db, -120),
            clipped_samples: num(t.clipped_samples),
            non_finite_samples: num(t.non_finite_samples),
            fuel_exceeded_count: num(t.fuel_exceeded_count),
            fault: str(t.fault) || "none",
          });
        } else {
          setTelemetry(null);
        }
      })
      .catch(() => {
        // Ignore transient transport errors
      });
  };

  onMount(() => {
    refreshLibrary();
    refreshStatus();
  });

  createEffect(
    on(
      () => props.version,
      () => {
        refreshStatus();
      },
      { defer: true },
    ),
  );

  const commitParam = (paramId: string, value: number) => {
    props.transport
      .dispatch({
        cmd: "set_effect_param",
        args: {
          track: props.trackId,
          effect: props.effectId,
          param: paramId,
          value,
        },
      })
      .then((r) => {
        setActionErr(r.ok ? null : uiError("change Pandora parameter", r.error));
      });
  };

  const applyCode = async () => {
    if (props.readOnly || busy()) return;
    setBusy(true);
    setActionErr(null);
    try {
      const check = obj(
        await props.transport.query({
          query: "compile_pandora",
          args: { source: draft() },
        }),
      );
      if (check.ok !== true) {
        const err = obj(check.error);
        const line = num(err.line, 1);
        const col = num(err.col, 1);
        const msg = str(err.message) || "Could not compile DSP program.";
        const hint = str(err.hint);
        setCompileNote({
          ok: false,
          text: `Line ${line}:${col} — ${msg}${hint !== "" ? ` (${hint})` : ""}`,
        });
        return;
      }
      const res = await props.transport.dispatch({
        cmd: "set_pandora_code",
        args: {
          track: props.trackId,
          effect: props.effectId,
          source: draft(),
        },
      });
      if (!res.ok) {
        setActionErr(uiError("apply Pandora DSP code", res.error));
        return;
      }
      setDirty(false);
      const val = obj(res.value);
      const ops = num(val.bytecode_ops);
      const us = num(val.compile_us);
      setCompileNote({
        ok: true,
        text: `Compiled (${ops} ops in ${us} µs)`,
      });
      refreshStatus();
    } finally {
      setBusy(false);
    }
  };

  const loadPreset = (programId: string) => {
    setSelectedPreset(programId);
    if (programId === "" || props.readOnly) return;
    setActionErr(null);
    props.transport
      .dispatch({
        cmd: "load_pandora_program",
        args: {
          track: props.trackId,
          effect: props.effectId,
          program_id: programId,
        },
      })
      .then((r) => {
        if (!r.ok) {
          setActionErr(uiError("load Pandora program", r.error));
          return;
        }
        setDirty(false);
        setCompileNote({ ok: true, text: "Loaded program" });
        refreshStatus();
      });
  };

  const savePreset = () => {
    const name = saveName().trim() || props.pandora.name || "Custom DSP";
    setActionErr(null);
    props.transport
      .dispatch({
        cmd: "save_pandora_program",
        args: {
          track: props.trackId,
          effect: props.effectId,
          name,
        },
      })
      .then((r) => {
        if (!r.ok) {
          setActionErr(uiError("save Pandora program", r.error));
          return;
        }
        setShowSave(false);
        setSaveName("");
        setCompileNote({ ok: true, text: `Saved "${name}"` });
        refreshLibrary();
      });
  };

  const statusBadge = () => {
    const t = telemetry();
    if (t === null || t.blocks_processed === 0) {
      return { kind: "ready", label: "Ready" };
    }
    if (t.fault !== "none") {
      return { kind: "fault", label: `Fault: ${t.fault.replace("_", " ")}` };
    }
    return {
      kind: "ok",
      label: `OK · ${t.cpu_load_pct.toFixed(1)}% CPU`,
    };
  };

  return (
    <div
      class="pandora-controls"
      data-testid={`pandora-controls-${props.effectId}`}
    >
      <div class="pandora-toolbar">
        <span
          class={`pandora-badge pandora-badge-${statusBadge().kind}`}
          data-testid={`pandora-status-${props.effectId}`}
          title="Pandora DSP runtime status and estimated CPU load."
        >
          {statusBadge().label}
        </span>

        <div class="pandora-library-row">
          <select
            class="pandora-preset-select"
            data-testid={`pandora-preset-${props.effectId}`}
            aria-label="Load Pandora DSP program"
            title="Load a built-in or saved Pandora DSP program into this slot."
            value={selectedPreset()}
            disabled={props.readOnly}
            onChange={(e) => loadPreset(e.currentTarget.value)}
          >
            <option value="">Load program…</option>
            <For each={programs()}>
              {(p) => (
                <option value={p.id}>
                  {p.builtin ? p.name : `★ ${p.name}`}
                </option>
              )}
            </For>
          </select>
          <button
            type="button"
            class="pandora-btn"
            data-testid={`pandora-save-toggle-${props.effectId}`}
            title="Save the current Pandora DSP program to your reusable library."
            disabled={props.readOnly}
            onClick={() => {
              setSaveName(props.pandora.name);
              setShowSave((v) => !v);
            }}
          >
            Save
          </button>
          <Show when={showSave()}>
            <div class="pandora-save-row">
              <input
                type="text"
                class="pandora-save-input"
                data-testid={`pandora-save-name-${props.effectId}`}
                placeholder="Program name…"
                aria-label="Program name to save"
                value={saveName()}
                onInput={(e) => setSaveName(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") savePreset();
                }}
              />
              <button
                type="button"
                class="pandora-btn pandora-btn-accent"
                data-testid={`pandora-save-confirm-${props.effectId}`}
                title="Save this Pandora DSP program to the library."
                onClick={savePreset}
              >
                Store
              </button>
            </div>
          </Show>
        </div>

        <button
          type="button"
          class="pandora-btn"
          classList={{ "pandora-btn-accent": showEditor() }}
          data-testid={`pandora-toggle-code-${props.effectId}`}
          title="Show or hide the docked Pandora DSP code editor."
          onClick={() => setShowEditor((v) => !v)}
        >
          {showEditor() ? "Hide Code" : "Edit Code"}
        </button>

        <Show when={compileNote() !== null}>
          <p
            class={
              compileNote()!.ok
                ? "pandora-note pandora-note-ok"
                : "pandora-note pandora-note-err"
            }
            data-testid={`pandora-compile-note-${props.effectId}`}
            role={compileNote()!.ok ? "status" : "alert"}
          >
            {compileNote()!.text}
          </p>
        </Show>
      </div>

      <Show when={actionErr() !== null}>
        <p
          class="field-error"
          role="alert"
          title={actionErr()!.detail}
        >
          {actionErr()!.text}
        </p>
      </Show>

      <div
        class="pandora-workspace"
        classList={{ "with-editor": showEditor() }}
      >
        <div class="pandora-params">
          <For each={props.pandora.params_schema}>
            {(d) => {
              const hold = createCommitHold(
                () => props.params[d.id] ?? d.default,
              );
              const val = () => hold.draft() ?? props.params[d.id] ?? d.default;
              const commit = (next: number) => {
                if (props.readOnly || !hold.commit(next)) return;
                commitParam(d.id, next);
              };
              return (
                <Knob
                  testId={`fx-param-${props.effectId}-${d.id}`}
                  label={d.name}
                  valueText={formatParamVal(val(), d.unit)}
                  value={val()}
                  min={d.min}
                  max={d.max}
                  step="any"
                  title={`${d.name} (${d.id}) — ${d.min} to ${d.max}${d.unit ? ` ${d.unit}` : ""}; drag to adjust, double-click to reset.`}
                  color={knobColor(d.name)}
                  disabled={props.readOnly}
                  defaultValue={d.default}
                  onPreview={(v) => hold.preview(v)}
                  onCommit={commit}
                  onReset={() => commit(d.default)}
                  onRangeInput={(e) =>
                    hold.preview(Number(e.currentTarget.value))
                  }
                  onRangeChange={(e) => commit(Number(e.currentTarget.value))}
                  onRangePointerUp={(e) =>
                    commit(Number(e.currentTarget.value))
                  }
                  onRangePointerCancel={() => hold.cancel()}
                />
              );
            }}
          </For>
          <Show when={props.pandora.params_schema.length === 0}>
            <span class="pandora-empty-params">
              No parameters declared — click Edit Code to add `param` controls.
            </span>
          </Show>
        </div>

        <Show when={showEditor()}>
          <div class="pandora-editor">
            <textarea
              class="pandora-code"
              data-testid={`pandora-code-${props.effectId}`}
              aria-label="Pandora DSP source code"
              spellcheck={false}
              rows={8}
              value={draft()}
              disabled={props.readOnly}
              onInput={(e) => {
                setDraft(e.currentTarget.value);
                setDirty(true);
              }}
              onKeyDown={(e) => {
                if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                  e.preventDefault();
                  void applyCode();
                }
              }}
            />
            <div class="pandora-editor-actions">
              <button
                type="button"
                class="pandora-btn pandora-btn-accent"
                data-testid={`pandora-apply-${props.effectId}`}
                title="Compile and hot-swap this DSP code smoothly (Ctrl+Enter)."
                disabled={props.readOnly || busy()}
                onClick={() => void applyCode()}
              >
                {busy() ? "Compiling…" : "Compile & Apply"}
              </button>
              <Show when={dirty()}>
                <button
                  type="button"
                  class="pandora-btn"
                  title="Discard unsaved code edits and restore the running program."
                  onClick={() => {
                    setDraft(props.pandora.source);
                    setDirty(false);
                    setCompileNote(null);
                  }}
                >
                  Revert
                </button>
              </Show>
              <span class="pandora-shortcut-hint">Ctrl+Enter to compile</span>
            </div>
          </div>
        </Show>
      </div>
    </div>
  );
}
