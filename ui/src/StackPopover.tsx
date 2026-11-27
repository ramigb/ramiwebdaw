/**
 * Stack popover — the alternatives of one clip slot, docked under the
 * clip whose stack badge opened it. It is anchored, not a floating
 * window: no drag, and it closes on Escape or a click outside it (a
 * click on another stack badge moves it instead).
 *
 * One row per alternative: a mini note preview (an SVG of the
 * pattern's note positions) plus the pattern name; the active variant
 * and the keeper are marked. Clicking a row flips the slot to it,
 * ★ marks it as the keeper, × removes it; the footer rolls a seeded
 * dice variation (what Shift+D does on a selected clip, at the shared
 * strength slider), duplicates the active alternative (Ctrl+Shift+D)
 * and cleans the stack down to the keeper.
 *
 * Every action is ONE dispatch through the transport — nothing is
 * mutated locally; the mirror re-renders the rows after each change.
 */
import {
  createEffect,
  createMemo,
  For,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import type { Command, Transport } from "./transport";
import { actionForCmd, uiError, type UiError } from "./uiError";
import type { ContextNote, ContextSlot, ProjectContext } from "./store";

/** A popover row: one stack variant with its pattern resolved. */
interface VariantRow {
  index: number;
  name: string;
  notes: ContextNote[];
  length: number;
}

export default function StackPopover(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  slotId: string;
  clipId: string;
  /** px offset of the anchor clip's left edge inside the lane's clip
   * area — the popover docks under that edge. */
  leftPx: number;
  /** Dice strength 0.1–0.9 — shared with the playlist's Shift+D so
   * the button, the key and the slider roll at the same intensity. */
  diceStrength: Accessor<number>;
  onDiceStrength(strength: number): void;
  onClose(): void;
  onError(err: UiError): void;
}) {
  let rootEl: HTMLDivElement | undefined;

  const slot = (): ContextSlot | undefined =>
    props.context()?.project.slots?.[props.slotId];

  // The slot can vanish under us (delete_clips, undo) — close instead
  // of rendering an empty popover.
  createEffect(() => {
    if (slot() === undefined) props.onClose();
  });

  const rows = createMemo<VariantRow[]>(() => {
    const s = slot();
    const variants = Array.isArray(s?.variants) ? s.variants : [];
    const patterns = props.context()?.project.patterns ?? {};
    return variants.map((pid, index) => {
      const p = typeof pid === "string" ? patterns[pid] : undefined;
      return {
        index,
        name: typeof p?.name === "string" ? p.name : String(pid),
        notes: Array.isArray(p?.notes) ? p.notes : [],
        length:
          typeof p?.length_ticks === "number" && p.length_ticks > 0
            ? p.length_ticks
            : 1,
      };
    });
  });
  const active = () => {
    const a = slot()?.active;
    return typeof a === "number" ? a : 0;
  };
  const keeper = () => {
    const k = slot()?.keeper;
    return typeof k === "number" ? k : null;
  };

  const run = (cmd: Command, after?: () => void) => {
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          if (after !== undefined) after();
        } else {
          props.onError(uiError(actionForCmd(cmd.cmd), r.error));
        }
      },
      (e) => props.onError(uiError(actionForCmd(cmd.cmd), e)),
    );
  };

  /** Row click: flip the slot so this alternative plays (lands on the
   * next bar while playing). */
  const flip = (index: number) =>
    run({
      cmd: "set_active_alternative",
      args: { slot: props.slotId, index, quantize: "bar" },
    });

  /** ★: mark the keeper clean_stack preserves — clicking the current
   * keeper clears the mark. */
  const toggleKeep = (index: number) =>
    run({
      cmd: "set_keeper",
      args: { slot: props.slotId, index: keeper() === index ? null : index },
    });

  const remove = (index: number) =>
    run({ cmd: "remove_alternative", args: { slot: props.slotId, index } });

  /** Dice: roll a seeded variation of the playing alternative — it
   * lands on top of the stack, made active (Shift+D on a selected
   * clip does the same at the same strength). */
  const roll = () =>
    run({
      cmd: "dice",
      args: { slot: props.slotId, clip: props.clipId, strength: props.diceStrength() },
    });

  const duplicate = () =>
    run({
      cmd: "add_alternative",
      args: { slot: props.slotId, from: "copy_active" },
    });

  const clean = () =>
    run({ cmd: "clean_stack", args: { slot: props.slotId } }, props.onClose);

  onMount(() => {
    // Escape closes; a mousedown outside the popover closes, except on
    // stack badges — those toggle or re-anchor it on their own click.
    // Capture phase: clip handlers stopPropagation before bubble.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        props.onClose();
      }
    };
    const onDown = (e: MouseEvent) => {
      const t = e.target;
      if (!(t instanceof Node) || rootEl?.contains(t)) return;
      if (t instanceof Element && t.closest("[data-stack-badge]") !== null) {
        return;
      }
      props.onClose();
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
    });
  });

  return (
    <div
      ref={rootEl}
      class="stack-popover"
      data-testid="stack-popover"
      data-slot={props.slotId}
      role="dialog"
      aria-label="Clip alternatives"
      style={{ left: `${props.leftPx}px` }}
      onMouseDown={(e) => e.stopPropagation()}
      onDblClick={(e) => e.stopPropagation()}
    >
      <For each={rows()}>
        {(row) => (
          <div
            class="stack-row"
            classList={{ active: row.index === active() }}
            data-testid={`stack-variant-${row.index}`}
            data-active={row.index === active() ? "" : undefined}
            data-keeper={row.index === keeper() ? "" : undefined}
          >
            <button
              type="button"
              class="stack-flip"
              title={
                row.index === active()
                  ? `${row.name} — the playing alternative.`
                  : `Play "${row.name}" instead — the switch lands on the next bar.`
              }
              aria-pressed={row.index === active()}
              onClick={() => flip(row.index)}
            >
              <MiniPreview notes={row.notes} length={row.length} />
              <span class="stack-name">
                {row.index + 1}. {row.name}
              </span>
              <Show when={row.index === keeper()}>
                <span class="stack-keeper" title="Keeper">
                  ★
                </span>
              </Show>
            </button>
            <button
              type="button"
              class="stack-btn"
              data-testid={`stack-keep-${row.index}`}
              title={
                row.index === keeper()
                  ? "Clear the keeper mark — nothing survives a stack cleanup yet."
                  : "Mark this alternative as the keeper — Clean keeps only it."
              }
              aria-pressed={row.index === keeper()}
              onClick={() => toggleKeep(row.index)}
            >
              ★
            </button>
            <button
              type="button"
              class="stack-btn"
              data-testid={`stack-remove-${row.index}`}
              disabled={rows().length < 2}
              title="Remove this alternative from the stack (the removed pattern is deleted, still in history)."
              onClick={() => remove(row.index)}
            >
              ×
            </button>
          </div>
        )}
      </For>
      <div class="stack-foot" style={{ "align-items": "center" }}>
        <button
          type="button"
          class="stack-btn"
          data-testid="stack-dice"
          title="Roll a seeded variation of the playing alternative — it lands active on top of the stack (Shift+D)."
          onClick={roll}
        >
          Dice
        </button>
        <input
          type="range"
          data-testid="stack-dice-strength"
          aria-label="Dice strength"
          min={0.1}
          max={0.9}
          step={0.1}
          value={props.diceStrength()}
          title="How wild the dice roll is — 0.1 subtle, 0.9 wild; Shift+D uses it too."
          style={{
            flex: "1",
            "min-width": "0",
            "accent-color": "var(--accent)",
          }}
          onInput={(e) => props.onDiceStrength(Number(e.currentTarget.value))}
        />
        <span
          style={{
            color: "var(--text-muted)",
            "font-size": "var(--text-xs)",
            width: "2em",
            "text-align": "right",
          }}
        >
          {props.diceStrength().toFixed(1)}
        </span>
      </div>
      <div class="stack-foot">
        <button
          type="button"
          class="stack-btn"
          data-testid="stack-duplicate"
          title="Copy the playing alternative as a new one to edit (Ctrl+Shift+D on the selected clip)."
          onClick={duplicate}
        >
          + Duplicate
        </button>
        <button
          type="button"
          class="stack-btn"
          data-testid="stack-clean"
          disabled={keeper() === null}
          title={
            keeper() === null
              ? "Mark a keeper with ★ first — Clean drops every other alternative."
              : "Keep only the ★ alternative and remove the rest (still in history)."
          }
          onClick={clean}
        >
          Clean stack
        </button>
      </div>
    </div>
  );
}

/**
 * A variant's notes as a strip: x is position inside the pattern, y is
 * pitch (higher note, higher mark). Pure presentation — jsdom renders
 * the SVG markup, which is all tests assert on.
 */
function MiniPreview(props: { notes: ContextNote[]; length: number }) {
  const W = 96;
  const H = 24;
  const range = createMemo(() => {
    let lo = Infinity;
    let hi = -Infinity;
    for (const n of props.notes) {
      if (typeof n.key === "number" && Number.isFinite(n.key)) {
        lo = Math.min(lo, n.key);
        hi = Math.max(hi, n.key);
      }
    }
    return Number.isFinite(lo) ? { lo, hi } : { lo: 0, hi: 0 };
  });
  const len = () => Math.max(1, props.length);
  const y = (key: number) => {
    const { lo, hi } = range();
    if (hi === lo) return (H - 3) / 2;
    return (1 - (key - lo) / (hi - lo)) * (H - 3);
  };
  return (
    <svg
      class="stack-mini"
      viewBox={`0 0 ${W} ${H}`}
      preserveAspectRatio="none"
      aria-hidden="true"
    >
      <For each={props.notes}>
        {(n) => (
          <rect
            x={(n.start / len()) * W}
            y={y(n.key)}
            width={Math.max(1.5, (n.len / len()) * W)}
            height={3}
          />
        )}
      </For>
    </svg>
  );
}
