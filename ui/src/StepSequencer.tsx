/**
 * Pattern editor "Steps" view — a DOM step sequencer for the first
 * pattern of the first instrument track. Kit pads are the rows and
 * 16th-note steps the cells; a row can run its own step count
 * (polymeter) via `set_row_length`.
 *
 * The grid is a read-only mirror: every edit is a `dispatch` —
 * `toggle_step` on a cell click, `update_notes` from the docked
 * per-step strip, `set_swing`/`set_pattern_length`/`set_row_length`
 * from the toolbar — followed by a `get_pattern` re-query. Project
 * state is never mutated locally. Selecting an on-cell (right-click,
 * Shift+click, or Shift+Enter on the focused cell) opens the strip.
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import {
  openPatternTarget,
  parsePattern,
  type PatternView,
} from "./openPattern";
import { SAMPLE_DRAG_MIME } from "./Browser";

const STEP_TICKS = 240;

interface PadView {
  id: string;
  key: number;
  label: string;
  /** Choke group 0–16 (0 = none); untrusted values fall back to 0. */
  choke: number;
  /** Pad mode; anything but `"gated"` mirrors as `"one_shot"`. */
  mode: "one_shot" | "gated";
}

/** Choke select options are 0–8; a mirrored group outside that (the
 * model allows 0–16) is kept so the select shows the doc's truth. */
const CHOKE_OPTIONS = Array.from({ length: 9 }, (_, i) => i);
const chokeOptions = (choke: number) =>
  choke > 8 ? [...CHOKE_OPTIONS, choke] : CHOKE_OPTIONS;

/** `kit:<name>` sample refs label their pad `<name>`; anything else shows raw. */
const padLabel = (sample: unknown): string =>
  typeof sample === "string" ? sample.replace(/^kit:/, "") : "pad";

/** `get_track` reply → rows. The reply is untrusted: keep only valid pads. */
function parsePads(reply: unknown): PadView[] {
  const track = (reply as { track?: unknown })?.track;
  const pads = (
    track as {
      kind?: { instrument?: { mode?: { pads?: unknown } } };
    }
  )?.kind?.instrument?.mode?.pads;
  if (!Array.isArray(pads)) return [];
  return pads.flatMap((p) => {
    const id = (p as { id?: unknown })?.id;
    const key = (p as { key?: unknown })?.key;
    if (
      typeof id !== "string" ||
      id === "" ||
      typeof key !== "number" ||
      !Number.isInteger(key) ||
      key < 0 ||
      key > 127
    ) {
      return [];
    }
    const rawChoke = (p as { choke?: unknown }).choke;
    const choke =
      typeof rawChoke === "number" &&
      Number.isInteger(rawChoke) &&
      rawChoke >= 0 &&
      rawChoke <= 16
        ? rawChoke
        : 0;
    const mode =
      (p as { mode?: unknown }).mode === "gated" ? "gated" : "one_shot";
    return [
      {
        id,
        key,
        label: padLabel((p as { sample?: unknown }).sample),
        choke,
        mode,
      },
    ];
  });
}

export default function StepSequencer(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
}) {
  const [pads, setPads] = createSignal<PadView[]>([]);
  const [pattern, setPattern] = createSignal<PatternView | null>(null);
  const [selected, setSelected] = createSignal<{
    key: number;
    step: number;
  } | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [creating, setCreating] = createSignal(false);

  // The open pattern — `show`'s view.target when it names one, else the
  // first instrument track's active slot variant — discovered from the
  // get_context mirror, never from local state (openPattern.ts).
  const openTarget = createMemo(() => openPatternTarget(props.context()));
  const trackId = () => openTarget().trackId;
  const patternId = () => openTarget().patternId;

  // The track Steps is pointed at — used to tell an audio track's
  // "nothing to step-edit" state apart from a missing pattern.
  const openTrack = createMemo(() =>
    props.context()?.project.tracks?.find((t) => t.id === trackId()),
  );

  // Detail queries: rows from get_track, notes/swing/lengths from
  // get_pattern. Both re-run on mount, when the ids change, and on every
  // transport change event — plus after each dispatch below.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    const tid = trackId();
    if (tid === undefined) {
      setPads([]);
    } else {
      props.transport.query({ query: "get_track", args: { track: tid } }).then(
        (v) => {
          if (mine === seq) setPads(parsePads(v));
        },
        () => {
          // Keep the last good rows on transport failure.
        },
      );
    }
    const pid = patternId();
    if (pid === undefined) {
      setPattern(null);
    } else {
      props.transport
        .query({ query: "get_pattern", args: { pattern: pid } })
        .then(
          (v) => {
            if (mine === seq) setPattern(parsePattern(v));
          },
          () => {
            // Keep the last good pattern on transport failure.
          },
        );
    }
  };

  createEffect(() => {
    trackId();
    patternId();
    refresh();
  });
  onCleanup(props.transport.onChange(refresh));

  const patternSteps = createMemo(() =>
    Math.max(1, Math.floor((pattern()?.length_ticks ?? 0) / STEP_TICKS)),
  );

  const rowLength = (key: number) =>
    pattern()?.row_lengths[String(key)] ?? patternSteps();

  const notesAt = (key: number, step: number) =>
    (pattern()?.notes ?? []).filter(
      (n) => n.key === key && n.start === step * STEP_TICKS,
    );

  // The strip edits every note on the selected cell (toggle_step only
  // ever writes one, but the query reply is untrusted).
  const selNotes = createMemo(() => {
    const s = selected();
    return s === null ? [] : notesAt(s.key, s.step);
  });

  const selLabel = () => {
    const s = selected();
    if (s === null) return "";
    return pads().find((p) => p.key === s.key)?.label ?? `key ${s.key}`;
  };

  // While a history preview is active (get_context's `previewing`) the
  // grid is read-only: edit gestures dispatch nothing — the scrubber's
  // banner explains "Restore or go back to edit".
  const readOnly = () => props.context()?.previewing != null;

  const run = (
    cmd: Command,
    revert?: {
      input: HTMLInputElement | HTMLSelectElement;
      mirror: () => string;
    },
  ) => {
    // A field edit while read-only snaps back to the mirror value.
    if (readOnly()) {
      if (revert) revert.input.value = revert.mirror();
      return;
    }
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(r.error.message);
          if (revert) revert.input.value = revert.mirror();
        }
      },
      (e) => {
        setError(e instanceof Error ? e.message : String(e));
        if (revert) revert.input.value = revert.mirror();
      },
    );
  };

  const toggle = (key: number, step: number) => {
    const pid = patternId();
    if (pid !== undefined) {
      run({ cmd: "toggle_step", args: { pattern: pid, key, step } });
    }
  };

  const select = (key: number, step: number) => {
    setSelected(notesAt(key, step).length > 0 ? { key, step } : null);
  };

  // Rows are drop targets for browser samples: dropping a `kit:<name>`
  // ref on a row commits one `update_pad` for that row's pad.
  const [dropRow, setDropRow] = createSignal<number | null>(null);

  const onRowDragOver = (e: DragEvent, key: number) => {
    if (!e.dataTransfer?.types?.includes(SAMPLE_DRAG_MIME)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    setDropRow(key);
  };

  const onRowDrop = (e: DragEvent, pad: PadView) => {
    setDropRow(null);
    const sample = e.dataTransfer?.getData(SAMPLE_DRAG_MIME);
    if (typeof sample !== "string" || sample === "") return;
    e.preventDefault();
    const tid = trackId();
    if (tid === undefined) return;
    run({
      cmd: "update_pad",
      args: { track: tid, pad: pad.id, sample },
    });
  };

  // The docked per-row pad strip: every control commits one command —
  // choke via a 0–8 select, mode via a one_shot|gated toggle, remove
  // via the "×" button, all `update_pad`/`remove_pad` on the pad id.
  const setPadChoke = (pad: PadView, input: HTMLSelectElement) => {
    const tid = trackId();
    if (tid === undefined) return;
    run(
      {
        cmd: "update_pad",
        args: { track: tid, pad: pad.id, choke: Number(input.value) },
      },
      { input, mirror: () => String(pad.choke) },
    );
  };

  const togglePadMode = (pad: PadView) => {
    const tid = trackId();
    if (tid === undefined) return;
    run({
      cmd: "update_pad",
      args: {
        track: tid,
        pad: pad.id,
        mode: pad.mode === "gated" ? "one_shot" : "gated",
      },
    });
  };

  const removePad = (pad: PadView) => {
    const tid = trackId();
    if (tid === undefined) return;
    run({ cmd: "remove_pad", args: { track: tid, pad: pad.id } });
  };

  // "Add pad" takes the lowest free MIDI key from 36 up (the GM drum
  // range starts there) — the new pad plays kit:kick until the user
  // drops a sample on its row.
  const nextFreeKey = () => {
    const used = new Set(pads().map((p) => p.key));
    for (let k = 36; k <= 127; k++) {
      if (!used.has(k)) return k;
    }
    return undefined;
  };

  const addPad = () => {
    const tid = trackId();
    const key = nextFreeKey();
    if (tid === undefined || key === undefined) return;
    run({ cmd: "add_pad", args: { track: tid, key, sample: "kit:kick" } });
  };

  const updateSelected = (fields: { vel?: number; detune?: number }) => {
    const pid = patternId();
    const ids = selNotes().map((n) => n.id);
    if (pid === undefined || ids.length === 0) return;
    run({
      cmd: "update_notes",
      args: { pattern: pid, updates: ids.map((id) => ({ id, ...fields })) },
    });
  };

  const createDrumPattern = async () => {
    if (readOnly()) return;
    setCreating(true);
    setError(null);
    try {
      let tid = trackId();
      if (tid === undefined) {
        const r = await props.transport.dispatch({
          cmd: "add_track",
          args: { kind: "instrument" },
        });
        if (!r.ok) {
          setError(r.error.message);
          return;
        }
        const v = r.value as { track_id?: unknown };
        if (typeof v.track_id !== "string") {
          setError("add_track returned no track id");
          return;
        }
        tid = v.track_id;
      }
      const r = await props.transport.dispatch({
        cmd: "create_pattern",
        args: { track: tid },
      });
      if (r.ok) {
        refresh();
      } else {
        setError(r.error.message);
      }
    } finally {
      setCreating(false);
    }
  };

  const view = createMemo<"loading" | "empty" | "audio" | "grid">(() => {
    if (props.context() === undefined) return "loading";
    if (openTrack()?.kind?.type === "audio") return "audio";
    if (patternId() === undefined) return "empty";
    return pattern() === null ? "loading" : "grid";
  });

  return (
    <div class="step-sequencer" data-testid="step-sequencer" tabIndex={-1}>
      <Show
        when={view() === "grid"}
        fallback={
          view() === "audio" ? (
            <div class="seq-empty" data-testid="step-seq-audio">
              <p>
                Audio track — it plays audio clips; there is no pattern to
                step-edit.
              </p>
            </div>
          ) : view() === "empty" ? (
            <div class="seq-empty">
              <p>No drum pattern in this project yet.</p>
              <button
                type="button"
                data-testid="new-pattern-button"
                disabled={creating()}
                title="Create an instrument track with the starter kit and a one-bar pattern."
                onClick={createDrumPattern}
              >
                New drum pattern
              </button>
            </div>
          ) : (
            <p class="seq-empty">Loading…</p>
          )
        }
      >
        <div class="seq-toolbar">
          <span class="seq-title" data-testid="pattern-name">
            {pattern()?.name}
          </span>
          <label class="seq-field">
            Steps
            <input
              data-testid="pattern-length-input"
              type="number"
              min={1}
              max={1024}
              step={1}
              value={patternSteps()}
              title="Pattern length in 16th-note steps (1–1024; 16 is one bar)."
              onChange={(e) => {
                const pid = patternId();
                if (pid === undefined) return;
                const input = e.currentTarget;
                run(
                  {
                    cmd: "set_pattern_length",
                    args: {
                      pattern: pid,
                      length_ticks:
                        Math.round(Number(input.value)) * STEP_TICKS,
                    },
                  },
                  { input, mirror: () => String(patternSteps()) },
                );
              }}
            />
          </label>
          <label class="seq-field">
            Swing
            <input
              data-testid="swing-input"
              type="range"
              min={0}
              max={100}
              step={1}
              value={Math.round((pattern()?.swing ?? 0) * 100)}
              title="Swing 0–100%: delays every second 16th note at playback; it is not written into the notes."
              onChange={(e) => {
                const pid = patternId();
                if (pid === undefined) return;
                const input = e.currentTarget;
                run(
                  {
                    cmd: "set_swing",
                    args: {
                      pattern: pid,
                      amount: Number(input.value) / 100,
                    },
                  },
                  {
                    input,
                    mirror: () =>
                      String(Math.round((pattern()?.swing ?? 0) * 100)),
                  },
                );
              }}
            />
            <span class="seq-value">
              {Math.round((pattern()?.swing ?? 0) * 100)}%
            </span>
          </label>
        </div>

        <div
          class="step-grid"
          data-testid="step-grid"
          aria-label="Step sequencer"
        >
          <For each={pads()}>
            {(pad) => (
              <div
                class="step-row"
                classList={{ "drop-hover": dropRow() === pad.key }}
                data-testid={`step-row-${pad.key}`}
                onDragOver={(e) => onRowDragOver(e, pad.key)}
                onDragLeave={() => setDropRow(null)}
                onDrop={(e) => onRowDrop(e, pad)}
              >
                <span
                  class="step-row-label"
                  title={`Pad ${pad.label}, MIDI note ${pad.key}. Drop a kit sample here to change what it plays.`}
                >
                  {pad.label}
                </span>
                <select
                  data-testid={`pad-choke-${pad.key}`}
                  style={{ width: "48px" }}
                  value={pad.choke}
                  title={`Choke group for ${pad.label}: pads sharing a group cut each other (0 = none, 1–8).`}
                  onChange={(e) => setPadChoke(pad, e.currentTarget)}
                >
                  <For each={chokeOptions(pad.choke)}>
                    {(c) => <option value={c}>{c}</option>}
                  </For>
                </select>
                <button
                  type="button"
                  data-testid={`pad-mode-${pad.key}`}
                  style={{ "min-width": "56px" }}
                  aria-pressed={pad.mode === "gated"}
                  title={
                    pad.mode === "gated"
                      ? `${pad.label} is gated — it stops at note-off. Click for one-shot (plays to the end).`
                      : `${pad.label} is one-shot — it plays to the end. Click for gated (stops at note-off).`
                  }
                  onClick={() => togglePadMode(pad)}
                >
                  {pad.mode === "gated" ? "gated" : "1-shot"}
                </button>
                <button
                  type="button"
                  data-testid={`remove-pad-${pad.key}`}
                  title={`Remove the ${pad.label} pad (one undoable step).`}
                  onClick={() => removePad(pad)}
                >
                  ×
                </button>
                <input
                  class="step-row-len"
                  data-testid={`row-length-${pad.key}`}
                  type="number"
                  min={1}
                  max={patternSteps()}
                  step={1}
                  value={rowLength(pad.key)}
                  title={`Steps in the ${pad.label} row (1–${patternSteps()}); empty resets it to the pattern length.`}
                  onChange={(e) => {
                    const pid = patternId();
                    if (pid === undefined) return;
                    const input = e.currentTarget;
                    const raw = input.value.trim();
                    run(
                      {
                        cmd: "set_row_length",
                        args: {
                          pattern: pid,
                          key: pad.key,
                          steps: raw === "" ? null : Math.round(Number(raw)),
                        },
                      },
                      { input, mirror: () => String(rowLength(pad.key)) },
                    );
                  }}
                />
                <div class="step-cells">
                  <For
                    each={Array.from(
                      { length: rowLength(pad.key) },
                      (_, i) => i,
                    )}
                  >
                    {(step) => {
                      const on = () => notesAt(pad.key, step).length > 0;
                      const sel = () => {
                        const s = selected();
                        return s?.key === pad.key && s.step === step;
                      };
                      return (
                        <button
                          type="button"
                          class="seq-cell"
                          classList={{
                            on: on(),
                            selected: sel(),
                            beat: step % 4 === 0,
                          }}
                          data-testid={`step-${pad.key}-${step}`}
                          aria-label={`${pad.label} step ${step + 1}`}
                          aria-pressed={on()}
                          title={`${pad.label} step ${step + 1}: click toggles the note; right-click or Shift+click edits velocity and pitch.`}
                          onClick={(e) => {
                            if (e.shiftKey) select(pad.key, step);
                            else toggle(pad.key, step);
                          }}
                          onContextMenu={(e) => {
                            e.preventDefault();
                            select(pad.key, step);
                          }}
                          onKeyDown={(e) => {
                            if (
                              (e.key === "Enter" || e.key === " ") &&
                              e.shiftKey
                            ) {
                              e.preventDefault();
                              select(pad.key, step);
                            }
                          }}
                        />
                      );
                    }}
                  </For>
                </div>
              </div>
            )}
          </For>
          <div class="step-row" data-testid="add-pad-row">
            <span class="step-row-label" />
            <button
              type="button"
              data-testid="add-pad"
              disabled={nextFreeKey() === undefined}
              title="Add a pad on the lowest free MIDI key from 36 up — it plays kit:kick until you drop a sample on its row."
              onClick={addPad}
            >
              Add pad
            </button>
          </div>
          <Show when={pads().length === 0}>
            <p class="seq-note" data-testid="step-grid-empty">
              This track's instrument has no pads.
            </p>
          </Show>
        </div>

        <Show when={selNotes().length > 0}>
          <div class="step-detail" data-testid="step-detail">
            <span class="seq-detail-title">
              {selLabel()} · step {selected()!.step + 1}
            </span>
            <label class="seq-field">
              Velocity
              <input
                data-testid="step-vel-input"
                type="range"
                min={0}
                max={1}
                step={0.05}
                value={selNotes()[0]?.vel ?? 0.8}
                title="Velocity of this step's note (0–100%)."
                onChange={(e) =>
                  updateSelected({ vel: Number(e.currentTarget.value) })
                }
              />
              <span class="seq-value">
                {Math.round((selNotes()[0]?.vel ?? 0) * 100)}%
              </span>
            </label>
            <label class="seq-field">
              Pitch
              <input
                data-testid="step-pitch-input"
                type="number"
                step={1}
                value={selNotes()[0]?.detune ?? 0}
                title="Pitch offset of this step's note in semitones."
                onChange={(e) => {
                  const v = Number(e.currentTarget.value);
                  if (Number.isFinite(v)) updateSelected({ detune: v });
                }}
              />
              <span class="seq-value">st</span>
            </label>
            <button
              type="button"
              aria-label="Close step details"
              title="Close the per-step editor."
              onClick={() => setSelected(null)}
            >
              ×
            </button>
          </div>
        </Show>
      </Show>
      <Show when={error() !== null}>
        <p class="field-error" data-testid="step-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  );
}
