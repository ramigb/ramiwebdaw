/**
 * Deterministic checker for hero prompt 6 — "Turn my humming into a
 * synth lead." (docs/product.md §7 hero 6). Pure: no I/O — the eval
 * hands it the post-turn `get_context` snapshot plus a reply set: the
 * pre-turn snapshot setup recorded, the grown alternative's pattern id,
 * and its `get_pattern` reply. Tests hand it fixtures. Every failure is
 * a readable sentence that names the fix.
 *
 * Pass criteria: the target track is a Synth instrument track; its slot
 * stack gained exactly one NEW alternative (variants count grew by 1,
 * earlier variants untouched — a new slot with one variant counts, an
 * overwritten stack never does); in the new pattern, ≥15 of the 16
 * expected notes are matched by a note with the same MIDI key whose
 * start sits within one 16th step (240 ticks, PPQ 960) of the expected
 * tick (startSec × TEMPO/60 × PPQ — the pattern plays the hum clip's
 * timeline position, so pattern ticks equal timeline ticks); and every
 * note of the new pattern is in the project key.
 */
import { KEY, NOTES, TEMPO } from "./fixture";
import type { CheckResult } from "../types";

/** Ticks per quarter note — mirrors core's `PPQ` (crates/core/model.rs). */
const PPQ = 960;
/** The onset tolerance: one 16th step in ticks. */
export const ONSET_TOL_TICKS = PPQ / 4; // 240
/** ≥90% of the 16 expected notes must match. */
export const MIN_MATCHED = 15;

/** Seconds → the tick the note's onset should land on. */
export const expectedTick = (startSec: number): number =>
  Math.round((startSec * TEMPO * PPQ) / 60);

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

/** Semitone intervals per scale id — mirrors SCALES in theory.rs. */
const SCALES: Record<string, readonly number[]> = {
  major: [0, 2, 4, 5, 7, 9, 11],
  minor: [0, 2, 3, 5, 7, 8, 10],
  dorian: [0, 2, 3, 5, 7, 9, 10],
  phrygian: [0, 1, 3, 5, 7, 8, 10],
  lydian: [0, 2, 4, 6, 7, 9, 11],
  mixolydian: [0, 2, 4, 5, 7, 9, 10],
  locrian: [0, 1, 2, 3, 5, 6, 8, 10],
  harmonic_minor: [0, 2, 3, 5, 7, 8, 11],
  melodic_minor: [0, 2, 3, 5, 7, 9, 11],
  major_pentatonic: [0, 2, 4, 7, 9],
  minor_pentatonic: [0, 3, 5, 7, 10],
  blues: [0, 3, 5, 6, 7, 10],
  chromatic: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};

const LETTER_PC: Record<string, number> = {
  C: 0,
  D: 2,
  E: 4,
  F: 5,
  G: 7,
  A: 9,
  B: 11,
};

/** Note root → pitch class, like theory.rs `parse_root`. */
const rootPc = (s: string): number | null => {
  const m = /^([A-Ga-g])([#bB]?)/.exec(s.trim());
  if (m === null) return null;
  const base = LETTER_PC[m[1].toUpperCase()];
  if (base === undefined) return null;
  if (m[2] === "#") return (base + 1) % 12;
  if (m[2] === "b" || m[2] === "B") return (base + 11) % 12;
  return base;
};

const ROOT_NAMES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
];

/** MIDI key → name like theory.rs `note_name` (60 → "C4"). */
const noteName = (key: number): string =>
  `${ROOT_NAMES[key % 12]}${Math.floor(key / 12) - 1}`;

/** The pitch classes of a {root, scale} key; `null` when unparseable. */
const keyPitchClasses = (
  root: string,
  scale: string,
): { pcs: Set<number>; label: string } | null => {
  const pc = rootPc(root);
  const intervals = SCALES[scale];
  if (pc === null || intervals === undefined) return null;
  return {
    pcs: new Set(intervals.map((i) => (pc + i) % 12)),
    label: `${root} ${scale}`,
  };
};

interface NoteLike {
  key: number;
  start: number;
}

/** Notes of a `get_pattern` reply (`{pattern:{notes:[…]}}`). */
const replyNotes = (reply: unknown): NoteLike[] => {
  const pattern = obj(obj(reply)?.pattern);
  const raw = Array.isArray(pattern?.notes) ? pattern.notes : [];
  const notes: NoteLike[] = [];
  for (const n of raw) {
    const o = obj(n);
    const key = num(o?.key);
    const start = num(o?.start);
    if (key !== null && start !== null) notes.push({ key, start });
  }
  return notes;
};

/** The `project.tracks[]` entry with `id`; `null` when absent. */
const trackById = (project: Obj, id: string): Obj | null => {
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  for (const t of tracks) {
    const track = obj(t);
    if (track !== null && str(track.id) === id) return track;
  }
  return null;
};

const isSynthTrack = (track: Obj): boolean => {
  const kind = obj(track.kind);
  return kind?.type === "instrument" && obj(kind.instrument)?.type === "synth";
};

/** Track kind name for failure text ("synth", "slicer", "audio", …). */
const trackKindName = (track: Obj): string => {
  const kind = obj(track.kind);
  if (kind === null) return "unknown";
  const type = str(kind.type) ?? "unknown";
  if (type !== "instrument") return type;
  return str(obj(kind.instrument)?.type) ?? "instrument";
};

/** A track's slot id → variant pattern ids, from a context snapshot. */
const slotVariants = (project: Obj, trackId: string): Map<string, string[]> => {
  const out = new Map<string, string[]>();
  const slots = obj(project.slots) ?? {};
  for (const [id, sv] of Object.entries(slots)) {
    const slot = obj(sv);
    if (slot === null || str(slot.track) !== trackId) continue;
    const variants = (Array.isArray(slot.variants) ? slot.variants : [])
      .map(str)
      .filter((v): v is string => v !== null);
    out.set(str(slot.id) ?? id, variants);
  }
  return out;
};

/**
 * Diff the track's slot stacks before/after the turn. Clean means every
 * pre-existing slot kept its variants as an untouched prefix and
 * exactly one stack grew by exactly one appended variant (a slot that
 * appeared during the turn with one variant counts too — it IS the new
 * alternative).
 */
interface SlotDiff {
  /** The appended alternative's pattern id when exactly one stack grew by 1. */
  newVariant: string | null;
  failures: string[];
}

function slotDiff(before: unknown, after: unknown, trackId: string): SlotDiff {
  const failures: string[] = [];
  const beforeSlots = slotVariants(obj(obj(before)?.project) ?? {}, trackId);
  const afterSlots = slotVariants(obj(obj(after)?.project) ?? {}, trackId);

  const grown: { slot: string; variant: string }[] = [];
  for (const [id, a] of afterSlots) {
    const b = beforeSlots.get(id);
    if (b === undefined) {
      // A slot made during the turn: its variant is the new alternative.
      if (a.length >= 1) grown.push({ slot: id, variant: a[a.length - 1] });
      continue;
    }
    const prefix = b.every((v, i) => a[i] === v);
    if (a.length === b.length && prefix) continue;
    if (a.length === b.length + 1 && prefix) {
      grown.push({ slot: id, variant: a[b.length] });
    } else if (prefix) {
      failures.push(
        `slot "${id}" on track "${trackId}" gained ` +
          `${a.length - b.length} alternatives, expected exactly 1 — ` +
          "hum_to_notes appends one new variant per transcription",
      );
    } else {
      failures.push(
        `slot "${id}"'s earlier alternatives were overwritten ` +
          `(variants [${b.join(", ")}] → [${a.join(", ")}]) — explore, ` +
          "don't edit: hum_to_notes must append a new alternative on " +
          "top of the stack (add_alternative), never rewrite it",
      );
    }
  }
  for (const id of beforeSlots.keys()) {
    if (!afterSlots.has(id)) {
      failures.push(
        `slot "${id}" on track "${trackId}" disappeared — earlier ` +
          "alternatives must stay untouched (explore, don't edit)",
      );
    }
  }

  if (grown.length === 0 && failures.length === 0) {
    const stacks = [...afterSlots.entries()]
      .map(([id, v]) => `"${id}" [${v.join(", ")}]`)
      .join("; ");
    failures.push(
      `no new alternative on track "${trackId}" (slots: ` +
        `${stacks === "" ? "none" : stacks}) — call hum_to_notes so ` +
        "the transcription lands as a NEW alternative on the slot " +
        "(add_alternative), not an edit of the active pattern",
    );
  } else if (grown.length > 1) {
    failures.push(
      `${grown.length} slot stacks on track "${trackId}" each gained ` +
        "a variant, expected exactly 1 — write the lead to a single slot",
    );
  }
  return {
    newVariant: grown.length === 1 ? grown[0].variant : null,
    failures,
  };
}

/**
 * The pattern id the turn appended to `trackId`'s stack, when exactly
 * one clean growth exists; `null` otherwise. The eval calls this in
 * `afterTurn` to know which `get_pattern` reply to fetch — the
 * structural failures themselves are `check`'s job.
 */
export function newAlternative(
  before: unknown,
  after: unknown,
  trackId: string,
): string | null {
  return slotDiff(before, after, trackId).newVariant;
}

/**
 * The transport replies `checkHero6` reads. `ctx` (the first argument)
 * is the post-turn `get_context` snapshot; when it is given, `before`
 * (the pre-turn snapshot setup recorded) enables the structural checks
 * — Synth track, exactly one grown alternative — and the project key
 * comes from it; `newVariant`/`patterns` re-enable the note checks
 * without re-walking the context (the eval's `afterTurn` calls the
 * checker this way). When `ctx` is undefined the note checks run
 * against the fixture key and `newVariant` must come from `newAlternative`.
 */
export interface Hero6Replies {
  /** The seeded Synth track's id — setup records it from `add_track`. */
  trackId?: string;
  /** `get_context` snapshot taken BEFORE the turn. */
  before?: unknown;
  /** The grown alternative's pattern id (see `newAlternative`). */
  newVariant?: string | null;
  /** pattern id → `get_pattern` reply, for the grown alternative. */
  patterns?: Record<string, unknown>;
}

export function checkHero6(ctx: unknown, replies: Hero6Replies): CheckResult {
  const failures: string[] = [];
  const project = obj(obj(ctx)?.project);
  let newVariant = replies.newVariant ?? null;

  // The in-key pitch classes — the project key when ctx carries it
  // (it is what the eval seeds: C major), the fixture key otherwise.
  // KEY is a statically valid {root, scale}; the null arm is unreachable.
  let inKey = keyPitchClasses(KEY.root, KEY.scale);
  if (inKey === null) {
    inKey = { pcs: new Set([0, 2, 4, 5, 7, 9, 11]), label: "C major" };
  }
  if (project !== null) {
    const key = obj(project.key);
    const root = str(key?.root);
    const scale = str(key?.scale);
    const parsed =
      root === null || scale === null ? null : keyPitchClasses(root, scale);
    if (parsed === null) {
      failures.push(
        `project key is ${JSON.stringify(key)}, expected {root, scale} ` +
          `with a scale from: ${Object.keys(SCALES).join(", ")} — set it ` +
          'first (set_key {"root":"C","scale":"major"})',
      );
      return { pass: false, failures };
    }
    inKey = parsed;
  }

  if (ctx !== undefined) {
    if (replies.before === undefined) {
      failures.push(
        "the eval never recorded the pre-turn context — can't prove a " +
          "new alternative was added",
      );
    } else {
      // (a) the target is a Synth instrument track.
      let track: Obj | null = null;
      let trackId = replies.trackId;
      if (trackId !== undefined) {
        track = trackById(project ?? {}, trackId);
        if (track === null) {
          failures.push(
            `the seeded track "${trackId}" is gone — the transcription ` +
              "must land as a new alternative on the existing Synth track",
          );
        }
      } else {
        const tracks = Array.isArray(project?.tracks) ? project.tracks : [];
        track =
          tracks
            .map(obj)
            .find((t): t is Obj => t !== null && isSynthTrack(t)) ?? null;
        trackId = str(track?.id) ?? undefined;
      }
      if (track === null && trackId === undefined) {
        failures.push(
          "no Synth instrument track in the project — the lead must " +
            'land on a Synth track (add_track {"kind":"instrument",' +
            ' "instrument_preset":"synth_basic"}), then call hum_to_notes ' +
            "on its slot",
        );
      } else if (track !== null && !isSynthTrack(track)) {
        failures.push(
          `track "${trackId}" is ${trackKindName(track)}, not a Synth ` +
            "instrument track — use a Synth track for the lead " +
            '(set_instrument {"preset":"synth_basic"}), then call ' +
            "hum_to_notes on its slot",
        );
      }
      // (b) the slot stack grew by exactly one untouched-prefix variant.
      if (track !== null && isSynthTrack(track) && trackId !== undefined) {
        const diff = slotDiff(replies.before, ctx, trackId);
        failures.push(...diff.failures);
        newVariant = diff.newVariant;
      }
    }
  }

  // (c)+(d) the new pattern's notes — needs its get_pattern reply.
  if (replies.patterns !== undefined && newVariant !== null) {
    const reply = replies.patterns[newVariant];
    if (reply === undefined) {
      failures.push(
        `no get_pattern reply for the new alternative "${newVariant}" ` +
          "— read the grown variant's pattern back to check its notes",
      );
    } else {
      const notes = replyNotes(reply);
      let matched = 0;
      const missed: string[] = [];
      for (const e of NOTES) {
        const tick = expectedTick(e.startSec);
        if (
          notes.some(
            (n) =>
              n.key === e.midi && Math.abs(n.start - tick) <= ONSET_TOL_TICKS,
          )
        ) {
          matched++;
        } else if (missed.length < 4) {
          missed.push(
            `${noteName(e.midi)} (key ${e.midi}) at tick ${tick}±${ONSET_TOL_TICKS}`,
          );
        }
      }
      if (matched < MIN_MATCHED) {
        failures.push(
          `only ${matched}/${NOTES.length} expected notes matched, need ` +
            `≥${MIN_MATCHED} — missed: ${missed.join("; ")} — the ` +
            "expected onsets are every 960 ticks from tick 960 at 120 " +
            "BPM; call hum_to_notes with key_snap true and quantize to " +
            "the 16th-step grid",
        );
      }
      for (const n of notes) {
        if (!inKey.pcs.has(n.key % 12)) {
          failures.push(
            `note ${noteName(n.key)} (key ${n.key}) at tick ${n.start} ` +
              `is out of key ${inKey.label} — call hum_to_notes with ` +
              "key_snap true so every note lands in the project key",
          );
        }
      }
    }
  }

  return { pass: failures.length === 0, failures };
}
