/**
 * Dice moves (Rami, 2026-11-28): one row of named, clearly audible
 * variations: "Surprise" plus the moves this instrument offers (a kit
 * gets Fill, Busier, ...; a pitched track gets Answer, Arp, ...). Each
 * button is ONE `dice` dispatch with `move`; the roll lands as a new
 * active alternative named after the move ("Beat · Fill"), one undo
 * step. Used in the stack popover and the Steps / Piano toolbars, so
 * Dice is reachable wherever you edit a pattern.
 */
import { ChevronLeft, ChevronRight, Dices } from "lucide-solid";
import { createSignal, For, Show, type Accessor } from "solid-js";
import type { ProjectContext } from "./store";
import { viewState } from "./openPattern";
import type { DispatchResult, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

export interface DiceMoveInfo {
  id: string;
  label: string;
  tip: string;
}

/** Mirrors `DiceMove::DRUMS` in crates/core/src/dice/moves.rs. */
export const DRUM_MOVES: DiceMoveInfo[] = [
  { id: "fill", label: "Fill", tip: "Turn the last beat (two when stronger) into a snare and tom fill." },
  { id: "busier", label: "Busier", tip: "Add 16th hats, ghost snares and an extra kick." },
  { id: "sparser", label: "Sparser", tip: "Strip ghost notes and busy hats: a breakdown feel." },
  { id: "groove", label: "Groove", tip: "Accent the hats, push a kick early and add swing." },
  { id: "halftime", label: "Half-time", tip: "Move the snare to beat 3 (or back to 2 and 4)." },
  { id: "remix", label: "Remix", tip: "A fresh beat from a groove template, using the same sounds." },
];

/** Mirrors `DiceMove::MELODIC` in crates/core/src/dice/moves.rs. */
export const MELODIC_MOVES: DiceMoveInfo[] = [
  { id: "answer", label: "Answer", tip: "The second half answers the first and lands on the root." },
  { id: "busier", label: "Busier", tip: "Add approach notes and re-strike long notes." },
  { id: "sparser", label: "Sparser", tip: "Fewer notes, each held longer." },
  { id: "groove", label: "Groove", tip: "Push notes ahead of the beat, add accents and swing." },
  { id: "octave", label: "Octave", tip: "Move the line an octave; stronger pops every other note." },
  { id: "rhythm", label: "Rhythm", tip: "The same notes in order, on a new rhythm." },
  { id: "arp", label: "Arp", tip: "Chords (or each note's triad) become 16th arpeggios." },
  { id: "remix", label: "Remix", tip: "A new melody on the same rhythm, in key." },
];

/** Dice strength 0.1–0.9, shared by every Dice bar and Shift+D. */
export const [diceStrength, setDiceStrength] = createSignal(0.5);

/** The slot whose stack holds this pattern. */
export function slotOfPattern(
  context: ProjectContext | undefined,
  patternId: string | undefined,
): string | undefined {
  if (patternId === undefined) return undefined;
  const slots = context?.project.slots ?? {};
  return Object.values(slots).find((s) => s?.variants?.includes(patternId))?.id;
}

/** The moves a slot's track offers: kit tracks get the drum moves. */
export function movesForSlot(
  context: ProjectContext | undefined,
  slotId: string | undefined,
): DiceMoveInfo[] {
  const project = context?.project;
  const trackId = slotId === undefined ? undefined : project?.slots?.[slotId]?.track;
  const track = project?.tracks?.find((t) => t.id === trackId);
  return track?.kind?.instrument?.mode?.type === "kit" ? DRUM_MOVES : MELODIC_MOVES;
}

export default function DiceBar(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  slotId: Accessor<string | undefined>;
  clipId?: string;
  /** testid prefix: "stack" → stack-dice, stack-dice-fill, ... */
  testid: string;
  disabled?: Accessor<boolean>;
  onError(err: UiError): void;
  onRolled?(result: DispatchResult & { ok: true }): void;
  /** Pattern editors: when the view is pinned to the rolled pattern
   * (`show` target), re-point it at the new alternative. */
  follow?: { view: string; patternId: Accessor<string | undefined> };
}) {
  const follow = (r: DispatchResult & { ok: true }) => {
    const f = props.follow;
    const pid = (r.value as { pattern_id?: unknown } | null)?.pattern_id;
    if (f === undefined || typeof pid !== "string") return;
    if (viewState(props.context())?.target !== f.patternId()) return;
    void props.transport.dispatch({ cmd: "show", args: { view: f.view, target: pid } });
  };
  const moves = () => movesForSlot(props.context(), props.slotId());
  const roll = (move: string) => {
    const slot = props.slotId();
    if (slot === undefined) return;
    props.transport
      .dispatch({
        cmd: "dice",
        args: {
          slot,
          ...(props.clipId !== undefined ? { clip: props.clipId } : {}),
          strength: diceStrength(),
          move,
        },
      })
      .then(
        (r) => {
          if (r.ok) {
            follow(r);
            props.onRolled?.(r);
          }
          else props.onError(uiError("roll the dice", r.error));
        },
        (e) => props.onError(uiError("roll the dice", e)),
      );
  };
  const stack = () => {
    const id = props.slotId();
    return id === undefined ? undefined : props.context()?.project.slots?.[id];
  };
  // Dice varies notes: an empty pattern has nothing to roll yet.
  const empty = () => {
    const s = stack();
    const pid = s?.variants[s.active];
    const notes = pid === undefined ? undefined : props.context()?.project.patterns?.[pid]?.notes;
    return notes === undefined || notes.length === 0;
  };
  const off = () => props.slotId() === undefined || empty() || props.disabled?.() === true;
  const EMPTY_TIP = "Add a few notes first, then roll the dice.";
  // Flip through the rolls without leaving the editor (lands on the next bar).
  const flip = (delta: number) => {
    const s = stack();
    if (s === undefined) return;
    const index = (s.active + delta + s.variants.length) % s.variants.length;
    void props.transport
      .dispatch({
        cmd: "set_active_alternative",
        args: { slot: s.id, index, quantize: "bar" },
      })
      .then((r) => {
        if (!r.ok) props.onError(uiError("switch the alternative", r.error));
        else follow({ ...r, value: { pattern_id: s.variants[index] } });
      });
  };
  return (
    <div class="dice-bar" role="group" aria-label="Dice" data-testid={`${props.testid}-dice-bar`}>
      <button
        type="button"
        class="dice-roll"
        data-testid={`${props.testid}-dice`}
        disabled={off()}
        title={
          empty()
            ? EMPTY_TIP
            : "Roll a surprise: one of the moves on the right, picked at random. It lands as a new alternative on top of the stack (Shift+D in the Playlist); undo or flip back any time."
        }
        onClick={() => roll("surprise")}
      >
        <Dices />
        Dice
      </button>
      <For each={moves()}>
        {(m) => (
          <button
            type="button"
            class="dice-move"
            data-testid={`${props.testid}-dice-${m.id}`}
            disabled={off()}
            title={empty() ? EMPTY_TIP : `${m.tip} Lands as a new alternative named "${m.label}".`}
            onClick={() => roll(m.id)}
          >
            {m.label}
          </button>
        )}
      </For>
      <Show when={(stack()?.variants.length ?? 0) > 1}>
        <span class="dice-stack" data-testid={`${props.testid}-dice-stack`}>
          <button
            type="button"
            class="icon-btn"
            aria-label="Previous alternative"
            data-testid={`${props.testid}-dice-prev`}
            title="Play the previous alternative in this stack (lands on the next bar)."
            onClick={() => flip(-1)}
          >
            <ChevronLeft />
          </button>
          <span class="dice-stack-pos">
            {(stack()?.active ?? 0) + 1}/{stack()?.variants.length}
          </span>
          <button
            type="button"
            class="icon-btn"
            aria-label="Next alternative"
            data-testid={`${props.testid}-dice-next`}
            title="Play the next alternative in this stack (lands on the next bar)."
            onClick={() => flip(1)}
          >
            <ChevronRight />
          </button>
        </span>
      </Show>
      <input
        type="range"
        class="dice-strength"
        data-testid={`${props.testid}-dice-strength`}
        aria-label="Dice strength"
        min={0.1}
        max={0.9}
        step={0.1}
        value={diceStrength()}
        title="How far a move goes: 0.1 gentle, 0.9 bold. Shift+D uses it too."
        onInput={(e) => setDiceStrength(Number(e.currentTarget.value))}
      />
      <span class="dice-strength-value">{diceStrength().toFixed(1)}</span>
    </div>
  );
}
