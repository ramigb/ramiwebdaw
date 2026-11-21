/**
 * Mixer main view (F9) — one docked strip per track, then each return
 * bus, then master (docs/product.md §6.6). DOM, not canvas.
 *
 * Parity: strips are a read-only render of `get_context` →
 * `project.tracks[].strip`, `project.returns[]` and `project.master`.
 * Volume faders, pan sliders and send knobs preview locally while
 * dragging and dispatch ONE command on release (`set_track_volume`,
 * `set_track_pan`, `set_send`); mute/solo buttons dispatch
 * `set_track_mute`/`set_track_solo` per click; returns come and go
 * through `add_return`/`remove_return`. Strip mute/solo on returns and
 * master has no command yet, so those strips show no M/S buttons —
 * no UI-only state.
 *
 * Insert chains and peak meters are a later card (C-188): every strip
 * keeps a `.strip-fx` slot (the mirrored chain names for now) and an
 * empty `.strip-meter` slot so the layout doesn't move when they land.
 */
import { createMemo, createSignal, For, Show, type Accessor } from "solid-js";
import type { Command, Transport } from "./transport";
import type { ContextTrack, ProjectContext } from "./store";

/** `STRIP_*`/`SEND_*` ranges in crates/core/src/model.rs. */
const DB_MIN = -120;
const DB_MAX = 6;
const PAN_MIN = -1;
const PAN_MAX = 1;

/** The mirrored `Strip` (model.rs) — parsed defensively: every reply
 * is untrusted data. */
interface StripView {
  volume_db: number;
  pan: number;
  sends: Record<string, number>;
  fx: { id: string; kind: string; bypass: boolean }[];
  mute: boolean;
  solo: boolean;
}

interface StripRow {
  /** Track id, return-bus id, or "master" — the value
   * `set_track_volume`/`set_track_pan` take as `track`. */
  id: string;
  name: string;
  kind: "track" | "return" | "master";
  color: number | null;
  mute: boolean;
  solo: boolean;
  strip: StripView;
}

interface ReturnRow {
  id: string;
  name: string;
}

const finiteOr = (v: unknown, d: number): number =>
  typeof v === "number" && Number.isFinite(v) ? v : d;

/** `strip` field → StripView; missing/hostile fields fall back to the
 * model's defaults like materialize does. */
function parseStrip(raw: unknown): StripView {
  const o = (raw !== null && typeof raw === "object" ? raw : {}) as Record<
    string,
    unknown
  >;
  const sends: Record<string, number> = {};
  if (o.sends !== null && typeof o.sends === "object") {
    for (const [k, v] of Object.entries(o.sends as Record<string, unknown>)) {
      if (typeof v === "number" && Number.isFinite(v)) sends[k] = v;
    }
  }
  const fx = Array.isArray(o.fx)
    ? o.fx.flatMap((e) => {
        const f = e as Record<string, unknown> | null;
        return f !== null &&
          typeof f.id === "string" &&
          typeof f.kind === "string"
          ? [{ id: f.id, kind: f.kind, bypass: f.bypass === true }]
          : [];
      })
    : [];
  return {
    volume_db: finiteOr(o.volume_db, 0),
    pan: finiteOr(o.pan, 0),
    sends,
    fx,
    mute: o.mute === true,
    solo: o.solo === true,
  };
}

/** `project.returns` → ids + names in mixer order (untrusted). */
function parseReturns(project: unknown): ReturnRow[] {
  const list = (project as { returns?: unknown } | undefined)?.returns;
  if (!Array.isArray(list)) return [];
  return list.flatMap((r) => {
    const b = r as Record<string, unknown> | null;
    return b !== null && typeof b.id === "string"
      ? [{ id: b.id, name: typeof b.name === "string" ? b.name : b.id }]
      : [];
  });
}

/** dB readout: −120 stands in for −inf (model.rs `STRIP_VOLUME_MIN_DB`). */
const dbLabel = (v: number | null): string =>
  v === null || v <= DB_MIN ? "-inf" : `${v.toFixed(1)} dB`;

/** Pan readout: center / left / right percent. */
const panLabel = (p: number): string =>
  p === 0 ? "C" : `${p < 0 ? "L" : "R"}${Math.round(Math.abs(p) * 100)}`;

/**
 * One commit-on-release range control: `input` previews in a local
 * signal, `change`/`pointerup` dispatch once (deduped), `pointercancel`
 * drops the preview, double-click runs `onReset` as one command. Same
 * gesture contract as InstrumentPanel's ParamSlider.
 */
function CommitSlider(props: {
  testid: string;
  class?: string;
  min: number;
  max: number;
  value: () => number;
  /** Rendered next to the control; the drag preview shows live. */
  format: (v: number) => string;
  title: string;
  disabled?: boolean;
  onCommit: (v: number) => void;
  onReset: () => void;
}) {
  const [draft, setDraft] = createSignal<number | null>(null);
  let committed = Number.NaN;
  const shown = () => draft() ?? props.value();

  const commit = (el: HTMLInputElement) => {
    const v = Number(el.value);
    setDraft(null);
    if (!Number.isFinite(v) || v === props.value() || v === committed) {
      return;
    }
    committed = v;
    props.onCommit(v);
  };

  return (
    <>
      <input
        type="range"
        class={props.class}
        data-testid={props.testid}
        min={props.min}
        max={props.max}
        step="any"
        value={shown()}
        title={props.title}
        disabled={props.disabled}
        onInput={(e) => {
          if (draft() === null) committed = Number.NaN;
          setDraft(Number(e.currentTarget.value));
        }}
        onChange={(e) => commit(e.currentTarget)}
        onPointerUp={(e) => commit(e.currentTarget)}
        onPointerCancel={() => setDraft(null)}
        onDblClick={(e) => {
          e.preventDefault();
          setDraft(null);
          props.onReset();
        }}
      />
      <span class="slider-value">{props.format(shown())}</span>
    </>
  );
}

export default function Mixer(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
}) {
  const [error, setError] = createSignal<string | null>(null);
  const [newReturnName, setNewReturnName] = createSignal("");
  // `remove_return` needs a second click on the armed button, like
  // remove_track in the playlist header.
  const [armedRemove, setArmedRemove] = createSignal<string | null>(null);

  // A history preview makes the view read-only — gestures dispatch
  // nothing (same rule as the playlist/piano views).
  const readOnly = () => props.context()?.previewing != null;

  const run = (command: Command) => {
    if (readOnly()) return;
    props.transport.dispatch(command).then((r) => {
      if (!r.ok) setError(r.error.message);
      else setError(null);
    });
  };

  const returns = createMemo(() => parseReturns(props.context()?.project));

  const strips = createMemo<StripRow[]>(() => {
    const project = props.context()?.project;
    const out: StripRow[] = [];
    for (const t of project?.tracks ?? []) {
      // `strip`/`mute`/`solo`/`color` aren't declared on ContextTrack
      // yet — read them through a narrow cast like openPattern.ts does.
      const raw = t as ContextTrack & {
        mute?: unknown;
        solo?: unknown;
        color?: unknown;
        strip?: unknown;
      };
      out.push({
        id: t.id,
        name: typeof t.name === "string" ? t.name : t.id,
        kind: "track",
        color: typeof raw.color === "number" ? raw.color : null,
        mute: raw.mute === true,
        solo: raw.solo === true,
        strip: parseStrip(raw.strip),
      });
    }
    for (const r of returns()) {
      const bus = (
        project as { returns?: { id?: unknown; strip?: unknown }[] } | undefined
      )?.returns?.find((b) => b.id === r.id);
      const strip = parseStrip(bus?.strip);
      out.push({
        id: r.id,
        name: r.name,
        kind: "return",
        color: null,
        mute: strip.mute,
        solo: strip.solo,
        strip,
      });
    }
    const master = parseStrip(
      (project as { master?: unknown } | undefined)?.master,
    );
    out.push({
      id: "master",
      name: "Master",
      kind: "master",
      color: null,
      mute: master.mute,
      solo: master.solo,
      strip: master,
    });
    return out;
  });

  const anySolo = () => strips().some((s) => s.kind === "track" && s.solo);

  const addReturn = () => {
    const name = newReturnName().trim() || `Return ${returns().length + 1}`;
    run({ cmd: "add_return", args: { name } });
    setNewReturnName("");
  };

  const removeReturn = (id: string) => {
    if (armedRemove() !== id) {
      setArmedRemove(id);
      return;
    }
    setArmedRemove(null);
    run({ cmd: "remove_return", args: { return_id: id } });
  };

  const stripTitle = (s: StripRow): string =>
    s.kind === "master"
      ? "Master strip — the project's output channel."
      : s.kind === "return"
        ? `Return bus "${s.name}" — tracks feed it through their sends.`
        : `Mixer strip of "${s.name}".`;

  return (
    <div class="mixer" data-testid="mixer" tabIndex={0} aria-label="Mixer">
      <div class="mixer-toolbar">
        <span class="region-label">Mixer</span>
        <input
          type="text"
          data-testid="add-return-name"
          placeholder="Return name"
          title="Name for the new return bus; blank adds a numbered 'Return N'."
          value={newReturnName()}
          onInput={(e) => setNewReturnName(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") addReturn();
          }}
        />
        <button
          type="button"
          data-testid="add-return"
          title="Add a return bus tracks can feed with their sends (undoable)."
          onClick={addReturn}
        >
          + Return
        </button>
        <Show when={error() !== null}>
          <p class="field-error" data-testid="mixer-error" role="alert">
            {error()}
          </p>
        </Show>
      </div>

      <div class="mixer-strips">
        <For each={strips()}>
          {(s) => (
            <div
              class="mixer-strip"
              classList={{
                track: s.kind === "track",
                return: s.kind === "return",
                master: s.kind === "master",
                dimmed: s.mute || (anySolo() && s.kind === "track" && !s.solo),
              }}
              data-testid={`strip-${s.id}`}
              title={stripTitle(s)}
            >
              <div class="strip-head">
                <Show when={s.color !== null}>
                  <span
                    class="strip-swatch"
                    style={{
                      background: `var(--track-${(s.color! % 12) + 1})`,
                    }}
                  />
                </Show>
                <span class="strip-name">{s.name}</span>
                <Show when={s.kind === "return"}>
                  <button
                    type="button"
                    class="strip-remove"
                    classList={{ confirm: armedRemove() === s.id }}
                    data-testid={`remove-return-${s.id}`}
                    title={`Remove return "${s.name}" and every send to it (undoable); click again to confirm.`}
                    onClick={() => removeReturn(s.id)}
                  >
                    {armedRemove() === s.id ? "Sure?" : "×"}
                  </button>
                </Show>
              </div>

              {/* Mute/solo exist only for tracks — strip mute/solo on
                  returns and master has no command yet. */}
              <Show when={s.kind === "track"}>
                <div class="strip-flags">
                  <button
                    type="button"
                    data-testid={`strip-mute-${s.id}`}
                    aria-pressed={s.mute}
                    title="Mute this track at playback and render."
                    onClick={() =>
                      run({
                        cmd: "set_track_mute",
                        args: { track: s.id, mute: !s.mute },
                      })
                    }
                  >
                    M
                  </button>
                  <button
                    type="button"
                    data-testid={`strip-solo-${s.id}`}
                    aria-pressed={s.solo}
                    title="Solo this track — only soloed tracks play."
                    onClick={() =>
                      run({
                        cmd: "set_track_solo",
                        args: { track: s.id, solo: !s.solo },
                      })
                    }
                  >
                    S
                  </button>
                </div>
              </Show>

              {/* C-188 slot: the insert chain, shown as names until
                  effect controls land. */}
              <div
                class="strip-fx"
                title="Insert FX chain — effect controls land in a later milestone."
              >
                <For each={s.strip.fx}>
                  {(f) => (
                    <span
                      class="strip-fx-name"
                      classList={{ bypassed: f.bypass }}
                    >
                      {f.kind}
                    </span>
                  )}
                </For>
                <Show when={s.strip.fx.length === 0}>
                  <span class="strip-fx-empty">—</span>
                </Show>
              </div>

              {/* Sends: tracks only (only tracks send, per set_send). */}
              <Show when={s.kind === "track"}>
                <div class="strip-sends">
                  <For each={returns()}>
                    {(r) => {
                      const level = () => s.strip.sends[r.id] ?? null;
                      return (
                        <div class="strip-send">
                          <span
                            class="send-name"
                            title={`Send level from "${s.name}" to "${r.name}".`}
                          >
                            {r.name}
                          </span>
                          <CommitSlider
                            testid={`send-${s.id}-${r.id}`}
                            class="send-slider"
                            min={DB_MIN}
                            max={DB_MAX}
                            value={() => level() ?? DB_MIN}
                            format={(v) =>
                              level() === null && v === DB_MIN
                                ? "off"
                                : dbLabel(v)
                            }
                            title={`Send level to "${r.name}" in dB; drag previews, release commits; double-click removes the send.`}
                            disabled={readOnly()}
                            onCommit={(v) =>
                              run({
                                cmd: "set_send",
                                args: {
                                  track: s.id,
                                  return_id: r.id,
                                  level_db: v,
                                },
                              })
                            }
                            onReset={() =>
                              run({
                                cmd: "set_send",
                                args: {
                                  track: s.id,
                                  return_id: r.id,
                                  level_db: null,
                                },
                              })
                            }
                          />
                        </div>
                      );
                    }}
                  </For>
                </div>
              </Show>

              {/* C-188 slot: peak meter. */}
              <div
                class="strip-meter"
                title="Peak meter — lands with the mixer meters in a later milestone."
              />

              <div class="strip-pan">
                <CommitSlider
                  testid={`strip-pan-${s.id}`}
                  class="pan-slider"
                  min={PAN_MIN}
                  max={PAN_MAX}
                  value={() => s.strip.pan}
                  format={panLabel}
                  title="Stereo pan (−1 left … 1 right); drag previews, release commits; double-click centers."
                  disabled={readOnly()}
                  onCommit={(v) =>
                    run({
                      cmd: "set_track_pan",
                      args: { track: s.id, pan: v },
                    })
                  }
                  onReset={() =>
                    run({
                      cmd: "set_track_pan",
                      args: { track: s.id, pan: 0 },
                    })
                  }
                />
              </div>

              <div class="strip-volume">
                <CommitSlider
                  testid={`strip-volume-${s.id}`}
                  class="volume-fader"
                  min={DB_MIN}
                  max={DB_MAX}
                  value={() => s.strip.volume_db}
                  format={dbLabel}
                  title="Channel volume in dB (−120 … +6); drag previews, release commits; double-click resets to 0 dB."
                  disabled={readOnly()}
                  onCommit={(v) =>
                    run({
                      cmd: "set_track_volume",
                      args: { track: s.id, volume_db: v },
                    })
                  }
                  onReset={() =>
                    run({
                      cmd: "set_track_volume",
                      args: { track: s.id, volume_db: 0 },
                    })
                  }
                />
              </div>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}
