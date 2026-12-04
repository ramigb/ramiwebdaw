/**
 * In-memory Transport for tests. It mirrors the core's command validation
 * and get_context shape so UI tests exercise realistic behavior.
 *
 * It is a test double only: the UI must never treat transport responses —
 * or any local state — as truth. The Loro doc in the Rust core is truth.
 */
import type { DispatchOptions, DispatchResult, Transport } from "./transport";
import toolsJson from "../gen/tools.json" with { type: "json" };

const TEMPO_MIN = 40;
const TEMPO_MAX = 300;
/** The largest timeline tick the fake can represent — the core's
 * bound is i64::MAX, which JavaScript numbers can't hold exactly. */
const MAX_TICK = Number.MAX_SAFE_INTEGER;
const NAME_MAX_CHARS = 100;
const SCHEMA_VERSION = 1;
const STEP_TICKS = 240;
const BAR_TICKS = 3840;
const PATTERN_LEN_MIN = STEP_TICKS;
const PATTERN_LEN_MAX = BAR_TICKS * 64;
/** `CAPTURE_RECORD_BARS_MAX` in crates/core/src/core.rs — the
 * `record_bars` bound `hum_to_notes`/`beatbox_to_pattern` accept. */
const CAPTURE_RECORD_BARS_MAX = 16;
const DEFAULT_VELOCITY = 0.8;
const TRACK_COLOR_COUNT = 12;
/** `TrackRole::ALL` — the roles `set_track_role` accepts, in order. */
const TRACK_ROLES = ["drums", "bass", "chords", "lead", "fx", "vocal", "other"];
/** `CLIP_GAIN_MIN_DB`/`CLIP_GAIN_MAX_DB` in crates/core/src/model.rs —
 * the dB range `set_clip_gain` accepts. */
const CLIP_GAIN_MIN_DB = -60;
const CLIP_GAIN_MAX_DB = 24;
/** `FADE_CURVES`/`DEFAULT_FADE_CURVE` in model.rs — the curve ids
 * `set_clip_fades` accepts, in order, and the one clips start with. */
const FADE_CURVES = ["linear", "equal_power", "exponential"];
const DEFAULT_FADE_CURVE = "linear";
/** `NORMALIZE_TARGET_DB`/`NORMALIZE_TARGET_MIN_DB` in core.rs — the
 * `normalize_clips` default target and its −60..=0 dBFS bound. */
const NORMALIZE_TARGET_DB = -1;
const NORMALIZE_TARGET_MIN_DB = -60;
/** `STRIP_*` in core.rs + `DB_FLOOR` in analysis — the `strip_silence`
 * defaults and bounds. */
const STRIP_THRESHOLD_DB = -50;
const STRIP_THRESHOLD_MIN_DB = -120;
const STRIP_MIN_SILENCE_MS = 200;
const STRIP_MIN_SILENCE_MAX_MS = 600000;
const STRIP_PAD_MS = 10;
const STRIP_PAD_MAX_MS = 10000;
const STRIP_FADE_MS = 5;
const STRIP_FADE_MAX_MS = 5000;
/** `STRIP_*`/`SEND_*`/`STRIP_PAN_*`/`MASTER_LIMITER_*` in
 * crates/core/src/model.rs — the mixer strip ranges and the stock
 * master limiter's id and ceiling. */
const STRIP_VOLUME_MIN_DB = -120;
const STRIP_VOLUME_MAX_DB = 6;
const STRIP_PAN_MIN = -1;
const STRIP_PAN_MAX = 1;
const SEND_MIN_DB = -120;
const SEND_MAX_DB = 6;
const MASTER_LIMITER_CEILING_DB = -0.3;
const MASTER_LIMITER_ID = "master-limiter";
/** `STRIP_FX_MAX` in crates/core/src/model.rs — a strip's insert
 * chain holds at most this many effects. */
const STRIP_FX_MAX = 8;
/** `METER_FLOOR_DB` in crates/core/src/core.rs — get_meters reads this
 * for silence (JSON has no −inf). While playing, the fake reports
 * `FAKE_METER_LEVEL_DB` for strips that would be producing sound. */
const METER_FLOOR_DB = -96;
const FAKE_METER_LEVEL_DB = -12;
/** `SLICER_ROOT_DEFAULT`/`SLICER_MAX_MARKERS`/`SLICER_EDGE_MS` in
 * model.rs — a new slicer's root key, the hard cap on its marker
 * count, and the ~2 ms edge fade `slicer_to_kit` writes as each pad's
 * attack/release. */
const SLICER_ROOT_DEFAULT = 36;
const SLICER_MAX_MARKERS = 128;
const SLICER_EDGE_MS = 2.0;
/** `slicer_max_markers`: slice i plays at `root_key + i`, which must
 * stay ≤ 127 — the cap binds first for root > 0. */
const slicerMaxMarkers = (rootKey: number) =>
  Math.min(SLICER_MAX_MARKERS, Math.max(0, 128 - rootKey));
/** `AUTOMATION_POINTS_MAX`/`AUTOMATION_LANES_MAX` in model.rs — the
 * breakpoint and lane caps `set_automation_points`/
 * `add_automation_lane` enforce. */
const AUTOMATION_POINTS_MAX = 4096;
const AUTOMATION_LANES_MAX = 64;
/** `ENERGY_POINTS_MAX` in model.rs — the curve cap
 * `set_energy_points` enforces. */
const ENERGY_POINTS_MAX = 512;
/** The doc stores ticks as i64 — the bound `set_automation_points`
 * reports. (JS reads the literal as the nearest double; the check
 * still catches every oversized value a wire number can hold.) */
const TICKS_I64_MAX = 9223372036854775807;

/** `TASTE_*`/`DICE_FOCI` bounds from crates/core/src/taste.rs — the note,
 * notes, name, stats-map and centroid limits the 6 taste tools share. */
const TASTE_NOTES_MAX = 64;
const TASTE_NOTE_MAX_CHARS = 280;
const TASTE_NAME_MAX_CHARS = 64;
const TASTE_MAP_ENTRIES_MAX = 64;
const TASTE_CENTROID_LEN_MAX = 1024;
const TASTE_PROFILE_ID_MAX_CHARS = 40;
const TASTE_IMPORTED_NAME = "Imported taste";
const DICE_FOCI = ["rhythm", "pitch", "velocity", "all"];

/** A taste profile like core's `TasteProfile` — `stats` keeps the wire
 * JSON shape (tempo_hist, swing…), so clone/JSON helpers work as-is. */
interface FakeTasteProfile {
  id: string;
  name: string;
  stats: Record<string, unknown>;
  notes: string[];
}

const emptyTasteStats = (): Record<string, unknown> => ({
  tempo_hist: {},
  swing: { n: 0, mean: 0 },
  velocity: {},
  dice_kept: {},
  dice_discarded: {},
  sound_centroids: {},
  mix_offsets_db: {},
});

let tasteIdSeq = 0;
/** `tp` + 12 chars, like core's `fresh_id` — random there, a counter is
 * deterministic enough for the fake. */
const freshTasteId = () => `tp${(tasteIdSeq++).toString(16).padStart(12, "0")}`;

const truncateTaste = (s: string, max: number) => [...s].slice(0, max).join("");

/** `kind_str` of taste.rs — the value kind named in parse errors. */
const tasteKind = (v: unknown): string => {
  if (v === null) return "null";
  if (Array.isArray(v)) return "an array";
  switch (typeof v) {
    case "boolean":
      return "a boolean";
    case "number":
      return "a number";
    case "string":
      return "a string";
    default:
      return "an object";
  }
};

/** `looks_like_filename` of taste.rs: `name.ext` with ext = 2–4 ASCII
 * alphanumerics including a letter (trailing punctuation trimmed, so
 * `kick.mp3,` still redacts; `3.14` does not). */
const looksLikeTasteFilename = (tok: string): boolean => {
  const t = tok.replace(/[^a-zA-Z0-9]+$/, "");
  const dot = t.lastIndexOf(".");
  if (dot === -1) return false;
  const ext = t.slice(dot + 1);
  return (
    ext.length >= 2 &&
    ext.length <= 4 &&
    /^[a-zA-Z0-9]+$/.test(ext) &&
    /[a-zA-Z]/.test(ext)
  );
};

/** `redact_text` of taste.rs: a whitespace-separated token becomes
 * `[file]` when it contains a path separator or looks like a file name. */
const redactTasteText = (s: string): string =>
  s
    .split(/\s+/)
    .filter((t) => t.length > 0)
    .map((t) =>
      t.includes("/") || t.includes("\\") || looksLikeTasteFilename(t)
        ? "[file]"
        : t,
    )
    .join(" ");

/** `export_json` of taste.rs: pretty-printed profile with redaction
 * applied to a clone — the stored profile keeps the full note text. */
const tasteExportJson = (p: FakeTasteProfile): string =>
  JSON.stringify(
    {
      id: p.id,
      name: redactTasteText(p.name),
      stats: p.stats,
      notes: p.notes.map(redactTasteText),
    },
    null,
    2,
  );

/** `clean_id` of taste.rs: an imported id is kept only when filename-safe
 * (non-empty, ≤ 40 chars, `[a-zA-Z0-9_-]`); anything else gets a fresh id. */
const cleanTasteId = (s: string): string | null => {
  const t = s.trim();
  return t.length > 0 &&
    t.length <= TASTE_PROFILE_ID_MAX_CHARS &&
    /^[a-zA-Z0-9_-]+$/.test(t)
    ? t
    : null;
};

const tasteU64 = (v: unknown): number | null =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : null;

const parseTasteMean = (v: unknown): { n: number; mean: number } | null => {
  if (v === null || typeof v !== "object" || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const n = tasteU64(o.n);
  const mean = typeof o.mean === "number" ? o.mean : null;
  if (n === null || mean === null || !Number.isFinite(mean)) return null;
  return { n, mean };
};

/** `parse_tempo_hist`: `{"120": 3}` — keys must parse to a non-negative
 * number (u16-saturated like Rust's `as u16`), values must be u32 ints. */
const parseTasteTempoHist = (v: unknown): Record<string, number> => {
  const out: Record<string, number> = {};
  if (v === null || typeof v !== "object" || Array.isArray(v)) return out;
  for (const [k, val] of Object.entries(v).slice(0, TASTE_MAP_ENTRIES_MAX)) {
    const f = Number(k);
    if (!Number.isFinite(f) || f < 0) continue;
    const n = tasteU64(val);
    if (n === null) continue;
    out[String(Math.min(Math.round(f), 65535))] = Math.min(n, 4294967295);
  }
  return out;
};

const parseTasteVel = (v: unknown): Record<string, unknown> | null => {
  if (v === null || typeof v !== "object" || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const n = tasteU64(o.n);
  const min = tasteU64(o.min);
  const max = tasteU64(o.max);
  const mean = typeof o.mean === "number" ? o.mean : null;
  if (n === null || min === null || max === null || mean === null) return null;
  if (
    min > 255 ||
    max > 255 ||
    n === 0 ||
    min > max ||
    !Number.isFinite(mean)
  ) {
    return null;
  }
  return { n, min, max, mean };
};

const parseTasteCentroid = (v: unknown): Record<string, unknown> | null => {
  if (v === null || typeof v !== "object" || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const n = tasteU64(o.n);
  const arr = Array.isArray(o.v) ? o.v : null;
  if (n === null || arr === null) return null;
  if (n === 0 || arr.length === 0 || arr.length > TASTE_CENTROID_LEN_MAX) {
    return null;
  }
  if (arr.some((x) => typeof x !== "number" || !Number.isFinite(x))) {
    return null;
  }
  return { n, v: arr };
};

/** `parse_role_map`/`parse_focus_map`: a stats map keyed by valid keys —
 * unknown keys and malformed values are dropped, never fatal. */
const parseTasteKeyMap = (
  v: unknown,
  valid: readonly string[],
  f: (x: unknown) => unknown,
): Record<string, unknown> => {
  const out: Record<string, unknown> = {};
  if (v === null || typeof v !== "object" || Array.isArray(v)) return out;
  for (const [k, val] of Object.entries(v).slice(0, TASTE_MAP_ENTRIES_MAX)) {
    if (!valid.includes(k)) continue;
    const x = f(val);
    if (x !== null) out[k] = x;
  }
  return out;
};

const parseTasteStats = (v: unknown): Record<string, unknown> => {
  const st = emptyTasteStats();
  if (v === null || typeof v !== "object" || Array.isArray(v)) return st;
  const o = v as Record<string, unknown>;
  st.tempo_hist = parseTasteTempoHist(o.tempo_hist);
  st.swing = parseTasteMean(o.swing) ?? { n: 0, mean: 0 };
  st.velocity = parseTasteKeyMap(o.velocity, TRACK_ROLES, parseTasteVel);
  st.dice_kept = parseTasteKeyMap(o.dice_kept, DICE_FOCI, parseTasteMean);
  st.dice_discarded = parseTasteKeyMap(
    o.dice_discarded,
    DICE_FOCI,
    parseTasteMean,
  );
  st.sound_centroids = parseTasteKeyMap(
    o.sound_centroids,
    TRACK_ROLES,
    parseTasteCentroid,
  );
  st.mix_offsets_db = parseTasteKeyMap(
    o.mix_offsets_db,
    TRACK_ROLES,
    parseTasteMean,
  );
  return st;
};

/** `parse_profile` of taste.rs: untrusted `.taste` JSON → a sanitized
 * profile. Never throws — bad JSON or a non-object root is an
 * invalid_args-shaped message; oversized/malformed fields are
 * truncated or dropped. */
const parseTasteProfile = (
  json: string,
): { profile: FakeTasteProfile } | { error: string } => {
  let v: unknown;
  try {
    v = JSON.parse(json);
  } catch (e) {
    return {
      error: `not a valid .taste file: ${(e as Error).message}. Expected a JSON object like {"name":"My taste","stats":{"swing":{"n":0,"mean":0}},"notes":[]}`,
    };
  }
  if (v === null || typeof v !== "object" || Array.isArray(v)) {
    return {
      error: `not a valid .taste file: root must be a JSON object, got ${tasteKind(v)}`,
    };
  }
  const obj = v as Record<string, unknown>;
  const id =
    typeof obj.id === "string"
      ? (cleanTasteId(obj.id) ?? freshTasteId())
      : freshTasteId();
  const name =
    typeof obj.name === "string" &&
    truncateTaste(obj.name.trim(), TASTE_NAME_MAX_CHARS).length > 0
      ? truncateTaste(obj.name.trim(), TASTE_NAME_MAX_CHARS)
      : TASTE_IMPORTED_NAME;
  const notes = Array.isArray(obj.notes)
    ? obj.notes
        .filter((n): n is string => typeof n === "string")
        .slice(0, TASTE_NOTES_MAX)
        .map((n) => truncateTaste(n, TASTE_NOTE_MAX_CHARS))
    : [];
  return {
    profile: { id, name, stats: parseTasteStats(obj.stats), notes },
  };
};

/** `TICKET_PREFIX`/`PARSE_HINT` in crates/net/src/ticket.rs — every
 * invite is `"rdaw1"` + base64url(ticket); `Ticket::parse`'s errors
 * name the expected shape so the caller can fix the paste. */
const TICKET_PREFIX = "rdaw1";
const TICKET_PARSE_HINT =
  'paste the whole text from create_invite — it is one line starting with "rdaw1"';
/** The fake host's stand-in iroh node id — `join`'s `peer` reply
 * field. Deterministic, like the fake's other ids. */
const FAKE_PEER_ID = "fakehost";

const COMMANDS =
  "set_tempo, set_key, rename_project, undo, redo, begin_tx, end_tx, new_project, save_project, open_project, list_history, preview_moment, restore_moment, create_branch, switch_branch, list_branches, merge_branch, resolve_conflict, add_track, remove_track, rename_track, set_track_color, set_track_role, move_track, set_track_mute, set_track_solo, set_track_arm, set_track_monitor, create_pattern, add_notes, remove_notes, update_notes, set_performance, set_swing, set_pattern_length, set_row_length, toggle_step, add_pattern_clip, add_audio_clip, move_clips, trim_clip, split_clip, duplicate_clips, duplicate_range, delete_clips, set_clip_muted, set_clip_gain, set_clip_fades, normalize_clips, strip_silence, make_slot_unique, add_alternative, set_active_alternative, dice, set_keeper, clean_stack, remove_alternative, set_active_take, add_section, update_section, remove_section, set_energy_points, fill_from_curve, add_pad, update_pad, remove_pad, set_instrument, set_instrument_param, set_slice_markers, auto_slice, slicer_to_kit, set_track_volume, set_track_pan, set_send, add_return, remove_return, add_effect, remove_effect, move_effect, set_effect_bypass, set_effect_param, set_compressor_sidechain, add_automation_lane, set_automation_points, remove_automation_lane, play, stop, start_recording, stop_recording, set_playhead, set_loop, set_metronome, set_audio_device, set_input_device, set_audio_config, set_latency_offset, run_latency_calibration, set_display_name, set_mcp_server, export_mix, import_audio, replace_audio, add_library_folder, remove_library_folder, download_model, split_stems, resynthesize_note, resynth_instrument, sculpt_resynth, set_resynth_morph_target, match_synth, cancel_job, hum_to_notes, transcribe_audio, beatbox_to_pattern, preview_sample, audition_note, preview_param, add_chat_message, clear_chat, add_taste_note, edit_taste_note, remove_taste_note, set_active_taste, export_taste, import_taste, show, select, create_invite, revoke_invites, join, leave, follow_peer";
const QUERIES =
  "get_context, get_track, get_pattern, get_slot, get_transport, get_meters, list_audio_devices, list_library_folders, list_library_dir, read_midi_file, search_samples, scale_notes, undo_history, get_chat, list_instruments_and_presets, list_param_descriptors, list_effect_kinds, audio_peaks, hear, ml_status, job_status, get_taste, list_peers, get_mcp_server, describe_tool";

const DEFAULT_KEY_ROOT = "C";
const DEFAULT_KEY_SCALE = "minor";
const SCALE_NOTES_DEFAULT_LOW = 36;
const SCALE_NOTES_DEFAULT_HIGH = 84;
const SCALE_NOTES_MAX_SPAN = 48;

/** `list_history` bounds, like core's HISTORY_*_LIMIT. */
const HISTORY_DEFAULT_LIMIT = 50;
const HISTORY_MAX_LIMIT = 1000;
/** `preview_moment`/`restore_moment` errors name this many newest ids. */
const HISTORY_ERROR_ID_COUNT = 5;
/** `create_branch`'s name bound, like core's BRANCH_NAME_MAX_CHARS. */
const BRANCH_NAME_MAX_CHARS = 64;
/** `undo_history` bounds, like core's UNDO_HISTORY_*_LIMIT. */
const UNDO_HISTORY_DEFAULT_LIMIT = 20;
const UNDO_HISTORY_MAX_LIMIT = 200;
/** `set_display_name`'s cap, like core's MAX_DISPLAY_NAME_CHARS —
 * counted in Unicode scalar values (code points), not UTF-16 units. */
const MAX_DISPLAY_NAME_CHARS = 32;

/** Canonical sharp spellings by pitch class, like theory::ROOT_NAMES. */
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

/** Flat spellings by pitch class — the enharmonic twin of ROOT_NAMES. */
const FLAT_NAMES = [
  "C",
  "Db",
  "D",
  "Eb",
  "E",
  "F",
  "Gb",
  "G",
  "Ab",
  "A",
  "Bb",
  "B",
];

/** Letter → pitch class, like theory::parse_root's base table. */
const LETTER_PC: Record<string, number> = {
  C: 0,
  D: 2,
  E: 4,
  F: 5,
  G: 7,
  A: 9,
  B: 11,
};

/** Scale id → semitone intervals from the root, like theory::SCALES. */
const SCALES: ReadonlyArray<readonly [string, readonly number[]]> = [
  ["major", [0, 2, 4, 5, 7, 9, 11]],
  ["minor", [0, 2, 3, 5, 7, 8, 10]],
  ["dorian", [0, 2, 3, 5, 7, 9, 10]],
  ["phrygian", [0, 1, 3, 5, 7, 8, 10]],
  ["lydian", [0, 2, 4, 6, 7, 9, 11]],
  ["mixolydian", [0, 2, 4, 5, 7, 9, 10]],
  ["locrian", [0, 1, 3, 5, 6, 8, 10]],
  ["harmonic_minor", [0, 2, 3, 5, 7, 8, 11]],
  ["melodic_minor", [0, 2, 3, 5, 7, 9, 11]],
  ["major_pentatonic", [0, 2, 4, 7, 9]],
  ["minor_pentatonic", [0, 3, 5, 7, 10]],
  ["blues", [0, 3, 5, 6, 7, 10]],
  ["chromatic", [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]],
];

/** theory::parse_root — returns (pitch class, canonical sharp) or null. */
const parseRoot = (s: string): [number, string] | null => {
  const t = s.trim();
  if (t.length === 0) return null;
  const base = LETTER_PC[t[0].toUpperCase()];
  if (base === undefined) return null;
  const rest = t.slice(1);
  const pc =
    rest === ""
      ? base
      : rest === "#"
        ? base + 1
        : rest === "b" || rest === "B"
          ? base + 11
          : null;
  if (pc === null) return null;
  const norm = pc % 12;
  return [norm, ROOT_NAMES[norm]];
};

/** theory::parse_scale — returns (canonical id, intervals) or null. */
const parseScale = (s: string): [string, readonly number[]] | null => {
  const lower = s.trim().toLowerCase();
  const hit = SCALES.find(([name]) => name === lower);
  return hit === undefined ? null : [hit[0], hit[1]];
};

/** theory::note_name — MIDI key → "C4" style name (60 → "C4"). */
const noteName = (key: number): string =>
  `${ROOT_NAMES[key % 12]}${Math.floor(key / 12) - 1}`;

/** The 7-note parent scale of each short scale (chromatic has none). */
const SHORT_SCALE_PARENT: Record<string, string> = {
  major_pentatonic: "major",
  minor_pentatonic: "minor",
  blues: "minor",
};

/**
 * One diatonic degree's spelling: the letter `letterIndex` steps from C
 * plus the accidental that lands on `pc` — or the plain sharp name when
 * that would need a double accidental (theory's fallback).
 */
const spellDegree = (letterIndex: number, pc: number): string => {
  const letter = "CDEFGAB"[letterIndex % 7];
  const diff = (pc + 12 - LETTER_PC[letter]) % 12;
  if (diff === 0) return letter;
  if (diff === 1) return `${letter}#`;
  if (diff === 11) return `${letter}b`;
  return ROOT_NAMES[pc];
};

/**
 * A 7-note scale spelled from `rootLetter`: degree i takes the letter
 * root_letter+i. `accidentals` counts the degrees that ended up with a
 * sharp or flat — the metric the enharmonic root choice compares.
 */
const spellDiatonic = (
  rootPc: number,
  rootLetter: string,
  intervals: readonly number[],
): { names: string[]; accidentals: number } => {
  const first = "CDEFGAB".indexOf(rootLetter);
  const names = intervals.map((iv, i) =>
    spellDegree(first + i, (rootPc + iv) % 12),
  );
  return {
    names,
    accidentals: names.filter((n) => n.length > 1).length,
  };
};

/**
 * theory's key-aware `scale_notes` spelling: the root name the reply
 * reports plus the name each scale tone gets.
 *
 * Root choice: a root arg written flat ("Bb") is kept as written;
 * otherwise both enharmonic spellings of a black-key root are tried
 * and the one whose scale spelling needs fewer accidentals wins (ties
 * → the sharp). In a 7-note scale every tone keeps its diatonic
 * letter. The short scales instead name each tone in their parent's
 * accidental type — flat keys name black keys with the flat enharmonic
 * — and chromatic is sharps unless the root was written flat.
 *
 * `rootArg` is the typed arg or null when the query defaulted to the
 * project key — like core's `written_flat`, only the typed arg keeps
 * a written spelling; the stored key always goes through the choice.
 */
const scaleSpelling = (
  rootPc: number,
  rootArg: string | null,
  scaleId: string,
  intervals: readonly number[],
): { root: string; name: (key: number) => string } => {
  const t = rootArg === null ? "" : rootArg.trim();
  const writtenSpelling =
    rootArg !== null && t.length > 1 && (t[1] === "b" || t[1] === "B")
      ? { name: `${t[0].toUpperCase()}b`, letter: t[0].toUpperCase() }
      : null;

  /** Fewest-accidentals root spelling for the 7-note `iv` — both
   * enharmonic names of a black-key root are tried (naturals have
   * only themselves); ties go to the sharp name, listed first. */
  const choose = (iv: readonly number[]): { name: string; letter: string } => {
    const sharp = ROOT_NAMES[rootPc];
    if (sharp.length === 1) return { name: sharp, letter: sharp };
    const flat = FLAT_NAMES[rootPc];
    return spellDiatonic(rootPc, flat[0], iv).accidentals <
      spellDiatonic(rootPc, sharp[0], iv).accidentals
      ? { name: flat, letter: flat[0] }
      : { name: sharp, letter: sharp[0] };
  };

  // The 7-note scale the spelling is chosen against: the scale
  // itself, or its parent for pentatonic/blues; chromatic has none.
  const parent = SHORT_SCALE_PARENT[scaleId];
  const reference =
    intervals.length === 7
      ? intervals
      : parent === undefined
        ? null
        : SCALES.find(([n]) => n === parent)![1];

  const spelling =
    writtenSpelling ??
    (reference === null
      ? { name: ROOT_NAMES[rootPc], letter: ROOT_NAMES[rootPc][0] }
      : choose(reference));

  // Non-heptatonic scales name tones by pitch class in the parent's
  // accidental type; 7-note scales letter-step each degree instead.
  const flatNames =
    intervals.length !== 7 &&
    (reference === null
      ? writtenSpelling !== null
      : spellDiatonic(rootPc, spelling.letter, reference).names.some((n) =>
          n.endsWith("b"),
        ));

  const byPc: string[] = [];
  if (intervals.length === 7) {
    spellDiatonic(rootPc, spelling.letter, intervals).names.forEach(
      (name, i) => {
        byPc[(rootPc + intervals[i]) % 12] = name;
      },
    );
  } else {
    const table = flatNames ? FLAT_NAMES : ROOT_NAMES;
    intervals.forEach((iv) => {
      const pc = (rootPc + iv) % 12;
      byPc[pc] = table[pc];
    });
  }

  return {
    root: spelling.name,
    name: (key: number) =>
      `${byPc[((key % 12) + 12) % 12]}${Math.floor(key / 12) - 1}`,
  };
};

/** The bundled starter kit: (GM key, kit sample name, choke group) in pad
 * order. The closed and open hat share group 1; 0 = no choke group. */
const STARTER_KIT: ReadonlyArray<readonly [number, string, number]> = [
  [36, "kick", 0],
  [35, "kick_808", 0],
  [38, "snare", 0],
  [39, "clap", 0],
  [37, "rim", 0],
  [42, "hat_closed", 1],
  [46, "hat_open", 1],
  [70, "shaker", 0],
  [45, "tom", 0],
  [60, "perc_1", 0],
  [61, "perc_2", 0],
  [49, "crash", 0],
];

const SAMPLE_KINDS = [
  "kick",
  "snare",
  "clap",
  "hat",
  "cymbal",
  "tom",
  "perc",
  "other",
];
const SEARCH_DEFAULT_LIMIT = 50;
const SEARCH_MAX_LIMIT = 200;
/** The fake's model manifest (the host's models.toml stand-in):
 * `clap` powers vibe search, `htdemucs` powers `split_stems`.
 * `FAKE_MODEL_BYTES` is the fixed size `ml_status` reports once the
 * instant fake download lands. */
const FAKE_MODELS = ["clap", "htdemucs", "basic-pitch"];
const FAKE_MODEL_BYTES = 409600;
/** `STEM_NAMES` in crates/core/src/core.rs — the stems `split_stems`
 * can keep, in HT-Demucs model order (a requested subset normalizes
 * to this order). */
const STEM_NAMES = ["drums", "bass", "other", "vocals"];
/** `job_status` polls a running fake split needs to finish — the
 * poll count stands in for the real job's wall-clock progress. */
const FAKE_STEM_POLLS = 3;
/** The fake's stand-in for the host's hum transcription model
 * (C-252): whatever the source, the model "hears" these four quarter
 * notes — C4 E4 G4 C5 in bar 1 — as [key, start, len] in ticks. */
const HUM_TAKE: ReadonlyArray<readonly [number, number, number]> = [
  [60, 0, 960],
  [64, 960, 960],
  [67, 1920, 960],
  [72, 2880, 960],
];
/** The stand-in for the beatbox onset+classifier (C-252): kick on
 * beats 1+3, snare on 2+4, hat on every 8th — [label, start] in
 * ticks, in take order (pad resolution follows first appearance,
 * like `land_beatbox`). */
const BEATBOX_TAKE: ReadonlyArray<readonly ["kick" | "snare" | "hat", number]> =
  [
    ["kick", 0],
    ["hat", 0],
    ["hat", 480],
    ["snare", 960],
    ["hat", 960],
    ["hat", 1440],
    ["kick", 1920],
    ["hat", 1920],
    ["hat", 2400],
    ["snare", 2880],
    ["hat", 2880],
    ["hat", 3360],
  ];
const VIEW_NAMES = ["playlist", "steps", "piano", "mixer"];
const AUDIO_EXTS = new Set(["wav", "aif", "aiff", "flac", "mp3", "ogg"]);
const CHAT_TEXT_MAX_CHARS = 20000;
const CHAT_MAX_CHIPS = 50;
const CHAT_CHIP_MAX_CHARS = 160;
const CHAT_HISTORY_DEFAULT_LIMIT = 200;
const CHAT_HISTORY_MAX_LIMIT = 1000;
const PAD_FIELDS = [
  "key",
  "sample",
  "gain_db",
  "pan",
  "pitch",
  "start",
  "end",
  "attack_ms",
  "decay_ms",
  "sustain",
  "release_ms",
  "choke",
  "mode",
  "mute",
  "solo",
];
const MELODIC_ROOT_DEFAULT = 60;

/** One synth param descriptor, like `ParamDesc` in crates/core/src/params.rs. */
interface FakeParamDesc {
  id: string;
  name: string;
  min: number;
  max: number;
  default: number;
  unit?: string;
  kind: "float" | "int";
}

/** The synth param registry, mirroring `SYNTH_PARAMS` in params.rs. */
const SYNTH_PARAMS: FakeParamDesc[] = [
  {
    id: "wave",
    name: "Wave (0 sine, 1 saw, 2 square, 3 triangle)",
    min: 0,
    max: 3,
    default: 1,
    kind: "int",
  },
  {
    id: "gain_db",
    name: "Gain",
    min: -60,
    max: 12,
    default: 0,
    unit: "dB",
    kind: "float",
  },
  {
    id: "cutoff_hz",
    name: "Filter cutoff",
    min: 20,
    max: 20000,
    default: 8000,
    unit: "Hz",
    kind: "float",
  },
  {
    id: "resonance",
    name: "Filter resonance",
    min: 0,
    max: 1,
    default: 0.1,
    kind: "float",
  },
  {
    id: "filter_env_oct",
    name: "Filter env amount",
    min: 0,
    max: 8,
    default: 0,
    unit: "octaves",
    kind: "float",
  },
  {
    id: "amp_attack_ms",
    name: "Amp attack",
    min: 0,
    max: 5000,
    default: 2,
    unit: "ms",
    kind: "float",
  },
  {
    id: "amp_decay_ms",
    name: "Amp decay",
    min: 0,
    max: 10000,
    default: 300,
    unit: "ms",
    kind: "float",
  },
  {
    id: "amp_sustain",
    name: "Amp sustain",
    min: 0,
    max: 1,
    default: 0.8,
    kind: "float",
  },
  {
    id: "amp_release_ms",
    name: "Amp release",
    min: 0,
    max: 10000,
    default: 200,
    unit: "ms",
    kind: "float",
  },
  {
    id: "filt_attack_ms",
    name: "Filter env attack",
    min: 0,
    max: 5000,
    default: 2,
    unit: "ms",
    kind: "float",
  },
  {
    id: "filt_decay_ms",
    name: "Filter env decay",
    min: 0,
    max: 10000,
    default: 300,
    unit: "ms",
    kind: "float",
  },
  {
    id: "filt_sustain",
    name: "Filter env sustain",
    min: 0,
    max: 1,
    default: 0.5,
    kind: "float",
  },
  {
    id: "filt_release_ms",
    name: "Filter env release",
    min: 0,
    max: 10000,
    default: 200,
    unit: "ms",
    kind: "float",
  },
  {
    id: "pitch_env_semis",
    name: "Pitch env amount",
    min: -24,
    max: 24,
    default: 0,
    unit: "semitones",
    kind: "float",
  },
  {
    id: "pitch_env_decay_ms",
    name: "Pitch env decay",
    min: 1,
    max: 2000,
    default: 50,
    unit: "ms",
    kind: "float",
  },
  { id: "drive", name: "Drive", min: 0, max: 1, default: 0, kind: "float" },
  {
    id: "mono",
    name: "Mono (0 poly, 1 mono)",
    min: 0,
    max: 1,
    default: 0,
    kind: "int",
  },
  {
    id: "glide_ms",
    name: "Glide (portamento)",
    min: 0,
    max: 2000,
    default: 0,
    unit: "ms",
    kind: "float",
  },
  {
    id: "synth_model",
    name: "Synth model (0 Basic, 1 DVN-1 Osmium)",
    min: 0,
    max: 1,
    default: 0,
    kind: "int",
  },
  { id: "os_osc1_octave", name: "Osmium osc 1 octave", min: -2, max: 2, default: 0, unit: "octaves", kind: "int" },
  { id: "os_osc1_detune", name: "Osmium osc 1 detune", min: -100, max: 100, default: 0, unit: "cents", kind: "float" },
  { id: "os_osc1_pw", name: "Osmium osc 1 pulse width", min: 0.05, max: 0.95, default: 0.5, kind: "float" },
  { id: "os_osc1_level", name: "Osmium osc 1 level", min: 0, max: 1, default: 0.8, kind: "float" },
  { id: "os_osc2_wave", name: "Osmium osc 2 wave (0 sine, 1 saw, 2 square, 3 triangle)", min: 0, max: 3, default: 1, kind: "int" },
  { id: "os_osc2_octave", name: "Osmium osc 2 octave", min: -2, max: 2, default: 0, unit: "octaves", kind: "int" },
  { id: "os_osc2_detune", name: "Osmium osc 2 detune", min: -100, max: 100, default: 7, unit: "cents", kind: "float" },
  { id: "os_osc2_pw", name: "Osmium osc 2 pulse width", min: 0.05, max: 0.95, default: 0.5, kind: "float" },
  { id: "os_osc2_level", name: "Osmium osc 2 level", min: 0, max: 1, default: 0.45, kind: "float" },
  { id: "os_osc2_sync", name: "Osmium osc 2 sync", min: 0, max: 1, default: 0, kind: "int" },
  { id: "os_sub_level", name: "Osmium sub oscillator level", min: 0, max: 1, default: 0, kind: "float" },
  { id: "os_noise_level", name: "Osmium noise level", min: 0, max: 1, default: 0, kind: "float" },
  { id: "os_noise_color", name: "Osmium noise color", min: 0, max: 1, default: 0.35, kind: "float" },
  { id: "os_filter_keytrack", name: "Osmium filter key tracking", min: 0, max: 1, default: 0.3, kind: "float" },
  { id: "os_lfo1_rate_hz", name: "Osmium LFO 1 rate", min: 0.01, max: 30, default: 1, unit: "Hz", kind: "float" },
  { id: "os_lfo1_shape", name: "Osmium LFO 1 shape (0 sine, 1 triangle, 2 saw, 3 square, 4 random)", min: 0, max: 4, default: 1, kind: "int" },
  { id: "os_lfo2_rate_hz", name: "Osmium LFO 2 rate", min: 0.01, max: 30, default: 0.25, unit: "Hz", kind: "float" },
  { id: "os_lfo2_shape", name: "Osmium LFO 2 shape (0 sine, 1 triangle, 2 saw, 3 square, 4 random)", min: 0, max: 4, default: 0, kind: "int" },
  { id: "os_mod1_src", name: "Osmium mod 1 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)", min: 0, max: 6, default: 1, kind: "int" },
  { id: "os_mod1_dst", name: "Osmium mod 1 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)", min: 0, max: 8, default: 4, kind: "int" },
  { id: "os_mod1_amt", name: "Osmium mod 1 amount", min: -1, max: 1, default: 0.15, kind: "float" },
  { id: "os_mod2_src", name: "Osmium mod 2 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)", min: 0, max: 6, default: 2, kind: "int" },
  { id: "os_mod2_dst", name: "Osmium mod 2 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)", min: 0, max: 8, default: 3, kind: "int" },
  { id: "os_mod2_amt", name: "Osmium mod 2 amount", min: -1, max: 1, default: 0.1, kind: "float" },
  { id: "os_mod3_src", name: "Osmium mod 3 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)", min: 0, max: 6, default: 0, kind: "int" },
  { id: "os_mod3_dst", name: "Osmium mod 3 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)", min: 0, max: 8, default: 0, kind: "int" },
  { id: "os_mod3_amt", name: "Osmium mod 3 amount", min: -1, max: 1, default: 0, kind: "float" },
  { id: "os_spread", name: "Osmium stereo voice spread", min: 0, max: 1, default: 0.25, kind: "float" },
];

/** `synth_basic`'s overrides on the descriptor defaults (core.rs). */
const SYNTH_BASIC_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ["wave", 1],
  ["cutoff_hz", 3000],
  ["resonance", 0.2],
  ["filter_env_oct", 2],
];

/** `808`'s overrides on the descriptor defaults (core.rs). */
const BASS_808_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ["wave", 0],
  ["mono", 1],
  ["glide_ms", 80],
  ["pitch_env_semis", 12],
  ["pitch_env_decay_ms", 40],
  ["amp_attack_ms", 1],
  ["amp_decay_ms", 2500],
  ["amp_sustain", 0.5],
  ["amp_release_ms", 150],
  ["drive", 0.3],
];

/** DVN-1 Osmium preset overrides (core.rs). The fake stores the same
 * param shape even though it never renders audio. */
const OSMIUM_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ["synth_model", 1], ["wave", 1], ["gain_db", -15], ["cutoff_hz", 1800],
  ["resonance", 0.28], ["filter_env_oct", 2.5], ["amp_attack_ms", 4],
  ["amp_decay_ms", 420], ["amp_sustain", 0.75], ["amp_release_ms", 240],
  ["filt_attack_ms", 5], ["filt_decay_ms", 350], ["filt_sustain", 0.25],
  ["filt_release_ms", 250], ["drive", 0.28], ["os_osc1_level", 0.8],
  ["os_osc2_wave", 1], ["os_osc2_detune", 9], ["os_osc2_level", 0.45],
  ["os_sub_level", 0.2], ["os_noise_level", 0.03], ["os_filter_keytrack", 0.45],
  ["os_lfo1_rate_hz", 0.8], ["os_lfo1_shape", 1], ["os_lfo2_rate_hz", 0.22],
  ["os_mod1_src", 1], ["os_mod1_dst", 4], ["os_mod1_amt", 0.08],
  ["os_mod2_src", 2], ["os_mod2_dst", 3], ["os_mod2_amt", 0.12],
  ["os_spread", 0.35],
];

/** Osmium Bass preset overrides (core.rs). */
const OSMIUM_BASS_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ["synth_model", 1], ["wave", 1], ["gain_db", -13], ["cutoff_hz", 750],
  ["resonance", 0.34], ["filter_env_oct", 1.8], ["amp_attack_ms", 2],
  ["amp_decay_ms", 260], ["amp_sustain", 0.82], ["amp_release_ms", 130],
  ["filt_attack_ms", 3], ["filt_decay_ms", 180], ["filt_sustain", 0.18],
  ["filt_release_ms", 160], ["drive", 0.42], ["mono", 1], ["glide_ms", 65],
  ["os_osc1_octave", -1], ["os_osc1_level", 0.85], ["os_osc2_wave", 2],
  ["os_osc2_octave", -1], ["os_osc2_detune", 5], ["os_osc2_level", 0.35],
  ["os_osc2_sync", 1], ["os_sub_level", 0.55], ["os_filter_keytrack", 0.3],
  ["os_lfo1_rate_hz", 0.5], ["os_mod1_src", 1], ["os_mod1_dst", 4],
  ["os_mod1_amt", 0.04], ["os_spread", 0],
];

/** Osmium Pad preset overrides (core.rs). */
const OSMIUM_PAD_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ["synth_model", 1], ["wave", 3], ["gain_db", -16], ["cutoff_hz", 2600],
  ["resonance", 0.18], ["filter_env_oct", 1.2], ["amp_attack_ms", 450],
  ["amp_decay_ms", 1200], ["amp_sustain", 0.85], ["amp_release_ms", 900],
  ["filt_attack_ms", 600], ["filt_decay_ms", 1400], ["filt_sustain", 0.55],
  ["filt_release_ms", 1000], ["drive", 0.18], ["os_osc1_pw", 0.5],
  ["os_osc1_level", 0.65], ["os_osc2_wave", 1], ["os_osc2_detune", 11],
  ["os_osc2_level", 0.42], ["os_sub_level", 0.12], ["os_noise_level", 0.025],
  ["os_noise_color", 0.65], ["os_filter_keytrack", 0.5], ["os_lfo1_rate_hz", 0.16],
  ["os_lfo1_shape", 0], ["os_lfo2_rate_hz", 0.31], ["os_lfo2_shape", 1],
  ["os_mod1_src", 1], ["os_mod1_dst", 4], ["os_mod1_amt", 0.16],
  ["os_mod2_src", 2], ["os_mod2_dst", 7], ["os_mod2_amt", 0.35],
  ["os_mod3_src", 3], ["os_mod3_dst", 5], ["os_mod3_amt", 0.18],
  ["os_spread", 0.72],
];

/** What a preset builds on a track, like `PresetBody` in core.rs. */
type FakePresetBody =
  | { type: "kit"; rows: ReadonlyArray<readonly [number, string, number]> }
  | { type: "synth"; params: ReadonlyArray<readonly [string, number]> }
  | { type: "melodic"; sample: string; root: number }
  | { type: "slicer" };

/** One instrument preset, like `InstrumentPreset` in core.rs. */
interface FakePreset {
  id: string;
  name: string;
  kind: string;
  trackName: string;
  role: string;
  body: FakePresetBody;
}

/** The preset table `add_track`/`set_instrument` choose from, like
 * `INSTRUMENT_PRESETS` in core.rs. */
const INSTRUMENT_PRESETS: FakePreset[] = [
  {
    id: "starter_kit",
    name: "Starter Kit",
    kind: "kit",
    trackName: "Drums",
    role: "drums",
    body: { type: "kit", rows: STARTER_KIT },
  },
  {
    id: "synth_basic",
    name: "Basic Synth",
    kind: "synth",
    trackName: "Synth",
    role: "lead",
    body: { type: "synth", params: SYNTH_BASIC_PARAMS },
  },
  {
    id: "808",
    name: "808 Bass",
    kind: "synth",
    trackName: "808",
    role: "bass",
    body: { type: "synth", params: BASS_808_PARAMS },
  },
  {
    id: "osmium",
    name: "DVN-1 Osmium",
    kind: "synth",
    trackName: "Osmium",
    role: "lead",
    body: { type: "synth", params: OSMIUM_PARAMS },
  },
  {
    id: "osmium_bass",
    name: "Osmium Bass",
    kind: "synth",
    trackName: "Osmium Bass",
    role: "bass",
    body: { type: "synth", params: OSMIUM_BASS_PARAMS },
  },
  {
    id: "osmium_pad",
    name: "Osmium Pad",
    kind: "synth",
    trackName: "Osmium Pad",
    role: "chords",
    body: { type: "synth", params: OSMIUM_PAD_PARAMS },
  },
  {
    id: "sampler_melodic",
    name: "Melodic Sampler",
    kind: "sampler_melodic",
    trackName: "Sampler",
    role: "other",
    body: { type: "melodic", sample: "kit:kick_808", root: 35 },
  },
  {
    id: "slicer",
    name: "Slicer",
    kind: "slicer",
    trackName: "Slicer",
    role: "drums",
    body: { type: "slicer" },
  },
];

/** The fake's view of the local sample library (runtime-only in core). */
export interface FakeLibrary {
  /** Folders `list_library_folders` reports before any add. */
  folders?: string[];
  /**
   * Absolute file paths reachable under the library folders — the
   * fake's filesystem. Only audio extensions are indexed by
   * `search_samples`.
   */
  files?: string[];
  /**
   * Directories that "exist": when this array is given,
   * `add_library_folder` rejects paths not in it with the same error
   * the core gives for a missing directory. Omit it to accept any
   * non-empty path.
   */
  dirs?: string[];
}

/** One entry of `list_audio_devices`, like the host-injected list in core. */
export interface FakeAudioDevice {
  id: string;
  name: string;
  is_default: boolean;
}

const DEFAULT_DEVICES: FakeAudioDevice[] = [
  { id: "builtin-out", name: "Built-in speakers", is_default: true },
  { id: "usb-dac", name: "USB DAC", is_default: false },
];
const DEFAULT_INPUTS: FakeAudioDevice[] = [
  { id: "builtin-mic", name: "Built-in microphone", is_default: true },
];
/** `VALID_SAMPLE_RATES` / `VALID_BUFFER_SIZES` in crates/core/src/core.rs. */
const VALID_SAMPLE_RATES = [44100, 48000, 96000];
const VALID_BUFFER_SIZES = [64, 128, 256, 512, 1024, 2048];

interface FakePad {
  id: string;
  key: number;
  sample: string;
  gain_db: number;
  pan: number;
  pitch: number;
  start: number;
  end: number;
  attack_ms: number;
  decay_ms: number;
  sustain: number;
  release_ms: number;
  choke: number;
  mode: "one_shot" | "gated";
  mute: boolean;
  solo: boolean;
}

interface FakeNote {
  id: string;
  key: number;
  start: number;
  len: number;
  vel: number;
  detune: number;
}

interface FakePattern {
  id: string;
  name: string;
  length_ticks: number;
  swing: number;
  row_lengths: Record<string, number>;
  notes: FakeNote[];
  /** The performance layer (`set_performance`); absent = none. Gestures
   * are stored as sent — the fake does not render sound. */
  performance?: { on: boolean; notes: Record<string, unknown> };
  origin:
    | { type: "manual" }
    | {
        type: "dice";
        parent: string;
        seed: number;
        strength: number;
        focus: string;
      }
    | { type: "hum" }
    | { type: "beatbox" };
}

/** `Instrument::Slicer` in crates/core/src/model.rs: an imported file
 * chopped at `markers_sec`, slice i playing at key `root_key + i`. */
interface FakeSlicer {
  type: "slicer";
  audio: string;
  markers_sec: number[];
  root_key: number;
  params: Record<string, number>;
}

/** A track's instrument, like `Instrument` in crates/core/src/model.rs. */
type FakeInstrument =
  | { type: "sampler"; mode: { type: "kit"; pads: FakePad[] } }
  | { type: "sampler"; mode: { type: "melodic"; sample: string; root: number } }
  | { type: "synth"; params: Record<string, number> }
  | FakeSlicer;

/** One take of an audio clip, like `Take` in crates/core/src/model.rs. */
interface FakeTake {
  audio: string;
  src_offset_sec: number;
}

/** A track-timeline clip, like `Clip` in crates/core/src/model.rs —
 * serde-tagged by `type`: pattern clips on instrument tracks, audio
 * clips on audio tracks. */
interface FakePatternClip {
  type: "pattern_clip";
  id: string;
  slot: string;
  start: number;
  len: number;
  /** Ticks into the pattern loop where the clip begins playing —
   * `split_clip`/`trim_clip` shift it so kept notes stay put. */
  offset: number;
  muted: boolean;
}

interface FakeAudioClip {
  type: "audio_clip";
  id: string;
  takes: FakeTake[];
  active: number;
  start: number;
  len: number;
  gain_db: number;
  fade_in: number;
  fade_out: number;
  fade_curve: string;
  muted: boolean;
}

type FakeClip = FakePatternClip | FakeAudioClip;

/** `AutomationTarget` in crates/core/src/model.rs — serde-tagged by
 * `"kind"`; every target lives on the lane's own track (`send`
 * resolves against `project.returns`). */
type FakeAutomationTarget =
  | { kind: "volume" }
  | { kind: "pan" }
  | { kind: "send"; return_id: string }
  | { kind: "instrument_param"; param: string }
  | { kind: "effect_param"; effect: string; param: string };

/** `AutomationPoint` in model.rs — the target's value at a tick. */
interface FakeAutomationPoint {
  ticks: number;
  value: number;
}

/** `AutomationLane` in model.rs — a linear breakpoint curve driving
 * one automatable parameter of its track. */
interface FakeAutomationLane {
  id: string;
  target: FakeAutomationTarget;
  points: FakeAutomationPoint[];
}

/** A track's kind, like `TrackKind` in crates/core/src/model.rs. */
type FakeTrackKind =
  | { type: "instrument"; instrument: FakeInstrument }
  | { type: "audio"; arm: boolean; monitor: boolean };

interface FakeTrack {
  id: string;
  name: string;
  color: number;
  role: string;
  kind: FakeTrackKind;
  clips: FakeClip[];
  /** The track's mixer strip, like `Track::strip` in model.rs. Its
   * `mute`/`solo` only mirror the track fields — `get_context` reports
   * the track values; on returns/master they are authoritative. */
  strip: FakeStrip;
  /** The track's automation lanes, like `Track::automation` in
   * model.rs — at most one lane per target. */
  automation: FakeAutomationLane[];
  mute: boolean;
  solo: boolean;
}

/** A FakeTrack known to hold an instrument — what `slicerParts`
 * proves before handing the track to a slicer command. */
type FakeInstrumentTrack = FakeTrack & {
  kind: { type: "instrument"; instrument: FakeInstrument };
};

/** One insert effect in a strip's `fx` chain, like `Effect` in
 * model.rs (`kind` is one of EffectKind's wire strings). */
interface FakeEffect {
  id: string;
  kind: string;
  params: Record<string, number>;
  bypass: boolean;
  sidechain: string | null;
}

/** A mixer strip, like `Strip` in model.rs: channel volume/pan, send
 * levels keyed by return-bus id, and the insert FX chain. */
interface FakeStrip {
  volume_db: number;
  pan: number;
  sends: Record<string, number>;
  fx: FakeEffect[];
  mute: boolean;
  solo: boolean;
}

/** A send/return bus, like `ReturnBus` in model.rs. */
interface FakeReturnBus {
  id: string;
  name: string;
  strip: FakeStrip;
}

interface FakeSlot {
  id: string;
  track: string;
  variants: string[];
  active: number;
  keeper: number | null;
}

/** A named range on the ruler, like `Section` in model.rs; the
 * `project.sections` list stays sorted by (start, end, id). */
interface FakeSection {
  id: string;
  name: string;
  start: number;
  end: number;
}

/** One breakpoint of the energy curve, like `EnergyPoint` in model.rs;
 * `project.energy` stays sorted by `tick` with unique ticks and
 * values in 0–1. */
interface FakeEnergyPoint {
  tick: number;
  value: number;
}

/** An imported audio file's doc metadata, like `AudioFile` in
 * model.rs. Seeded by tests via `seedAudio` — the fake cannot read
 * real files, so `import_audio` errors instead. */
interface FakeAudioFile {
  id: string;
  hash: string;
  name: string;
  sample_rate: number;
  channels: number;
  frames: number;
  derived_from: { audio: string; kind: string } | null;
  /** Import order, like `AudioFile.order` in model.rs: 1 = first, the
   * latest import has the highest, 0 = unknown. */
  order: number;
}

/** One doc chat message, mirroring core's `ChatMsg` serialization. */
interface FakeChatMsg {
  id: string;
  role: "user" | "assistant";
  text: string;
  chips: string[];
  origin: string;
  timestamp: number;
}

/** A host-side background job — a `split_stems` stem split or a
 * `record_bars` capture take (`hum_to_notes`/`beatbox_to_pattern`).
 * Runtime state, never in a snapshot: `polls` stands in for
 * wall-clock progress (the fake has no worker thread — each
 * `job_status` advances it) and `result`/`error` hold the terminal
 * record `job_status` keeps reporting after the job ends. */
interface FakeJobBase {
  id: string;
  state: "running" | "done" | "cancelled" | "error";
  progress: number;
  polls: number;
  error: string | null;
}

/** A `split_stems` job: `polls` advances progress 0→1, the last poll
 * lands the stem tracks via `finishStemJob`. */
interface FakeStemJob extends FakeJobBase {
  kind: "split_stems";
  /** The `project.audio` id being split and the normalized stem set. */
  audio: string;
  stems: string[];
  result: {
    tracks: {
      stem: string;
      track_id: string;
      audio_id: string;
      clip_id: string;
    }[];
  } | null;
}

/** A `record_bars` capture job: each `job_status` poll records one
 * more bar (`barsDone` 0→`barsTotal`), the poll after the last bar
 * runs the stand-in model and lands `notes` via `finishCaptureJob`.
 * `notes` are resolved at dispatch (pad mapping for beatbox happens
 * up front, like `land_beatbox`) so the take survives mid-record
 * edits. */
interface FakeCaptureJob extends FakeJobBase {
  kind: "hum_to_notes" | "beatbox_to_pattern";
  /** The track id the take lands on. */
  track: string;
  notes: FakeNote[];
  barsDone: number;
  barsTotal: number;
  /** The transport as the arm found it: a take that rolled from
   * stopped started playback itself and hands it back when it ends
   * (`wasPlaying` false → stopped + `startTick`); a take armed
   * mid-play leaves the transport alone. */
  wasPlaying: boolean;
  startTick: number;
  result: {
    pattern_id: string;
    hits?: number;
    labeler?: string;
  } | null;
}

type FakeJob = FakeStemJob | FakeCaptureJob;

interface Snapshot {
  name: string;
  tempo_bpm: number;
  key: { root: string; scale: string };
  sections: FakeSection[];
  energy: FakeEnergyPoint[];
  tracks: FakeTrack[];
  patterns: Record<string, FakePattern>;
  slots: Record<string, FakeSlot>;
  audio: Record<string, FakeAudioFile>;
  /** Send/return buses in mixer order, like `project.returns`. */
  returns: FakeReturnBus[];
  /** The master channel strip, like `project.master`. */
  master: FakeStrip;
}

/** A `save_project` write: what would sit in `<dir>/project.loro` —
 * the doc snapshot plus the doc-ish fields the fake keeps outside
 * `Snapshot` (loop region and metronome live next to it). */
interface SavedProject {
  project: Snapshot;
  loopRegion: { start: number; end: number } | null;
  metronome: { enabled: boolean };
}

/** A `list_history` moment plus the fake's restore payload: the project
 * snapshot right after that commit landed. */
interface FakeHistoryEntry {
  id: string;
  origin: string;
  message: string;
  timestamp: number;
  peer: string;
  snapshot: Snapshot;
}

/**
 * A named project fork — core's `branches` entry plus its stored doc.
 * While a branch is live its project/history stay in the class fields
 * and these two fields are stale; `switch_branch` swaps them in/out.
 * `baseSnapshot` is `merge_branch`'s three-way conflict base.
 */
interface FakeBranch {
  id: string;
  name: string;
  snapshot: Snapshot;
  /** The branch's doc history — the moments it shares with its parent
   * plus its own, oldest first (like `this.history` when live). */
  history: FakeHistoryEntry[];
  /** `list_branches`' `base` — the fork point's history ids. */
  base: string[];
  /** The project at the fork point — `merge_branch`'s conflict base. */
  baseSnapshot: Snapshot;
}

/**
 * One open merge conflict, like `Conflict` in conflict.rs — runtime
 * state only, never in a snapshot. `pattern` and `branch` are the
 * write-back payload `resolve_conflict` needs; the public JSON
 * (`get_context`/`merge_branch`) omits them.
 */
interface FakeConflict {
  id: string;
  /** The merge-target (`into`) branch id the pick is written to. */
  branch: string;
  entity: "note";
  entity_id: string;
  kind: "edit" | "delete_vs_edit";
  fields: string[];
  ours: FakeNote | null;
  theirs: FakeNote | null;
  merged: FakeNote | null;
  /** Pattern the note lives in — the resolve write target. */
  pattern: string;
}

/** Note fields the merge's three-way diff compares, like `note_fields`. */
const NOTE_FIELDS = ["detune", "key", "len", "start", "vel"] as const;

/** Structural equality for the fake's JSON-only project values. */
const same = (a: unknown, b: unknown): boolean =>
  JSON.stringify(a) === JSON.stringify(b);

/** The `get_context`/`merge_branch` conflict shape, like
 * `Conflict::to_json` — `branch`/`pattern` stay internal. */
const conflictJson = (c: FakeConflict): Record<string, unknown> => ({
  id: c.id,
  entity: c.entity,
  entity_id: c.entity_id,
  kind: c.kind,
  fields: [...c.fields],
  ours: clone(c.ours),
  theirs: clone(c.theirs),
  merged: clone(c.merged),
});

/**
 * `merge_branch`'s three-way entity merge (non-note): every field ours
 * left at the base value takes theirs' value; a field ours moved keeps
 * ours — a real clash favors ours silently. Notes go through
 * `mergeNotes` instead so their clashes surface as conflicts.
 */
const mergeFields = <T extends object>(
  base: T | undefined,
  ours: T,
  theirs: T,
): T => {
  const out = clone(ours);
  for (const k of Object.keys(theirs) as (keyof T & string)[]) {
    if (k === "id") continue;
    if (same(ours[k], base?.[k])) out[k] = clone(theirs[k]);
  }
  return out;
};

/**
 * Id-keyed union of two entity lists against a base list: order comes
 * from ours (theirs-only entities append in theirs' order), entities on
 * both sides field-merge, and an entity one side deleted stays only
 * when the other side changed it from base. `merge` may replace the
 * default `mergeFields` (patterns use it to merge notes inside).
 */
const mergeIdUnion = <T extends { id: string }>(
  base: T[],
  ours: T[],
  theirs: T[],
  merge: (base: T | undefined, ours: T, theirs: T) => T = mergeFields,
): T[] => {
  const bmap = new Map(base.map((e) => [e.id, e]));
  const tmap = new Map(theirs.map((e) => [e.id, e]));
  const out: T[] = [];
  for (const o of ours) {
    const t = tmap.get(o.id);
    const b = bmap.get(o.id);
    if (t === undefined) {
      // Theirs lacks it: an ours-side add stays; a base entity ours
      // left untouched follows the delete; ours' own edit survives.
      if (b === undefined || !same(o, b)) out.push(clone(o));
      continue;
    }
    out.push(merge(b, o, t));
  }
  for (const t of theirs) {
    if (ours.some((o) => o.id === t.id)) continue;
    const b = bmap.get(t.id);
    // Ours deleted it: a base entity theirs left untouched stays
    // deleted; theirs' own edit survives.
    if (b !== undefined && same(t, b)) continue;
    out.push(clone(t));
  }
  return out;
};

/** `mergeIdUnion` for `Record`-keyed collections (slots, audio). */
const mergeMapUnion = <T extends { id: string }>(
  base: Record<string, T>,
  ours: Record<string, T>,
  theirs: Record<string, T>,
): Record<string, T> =>
  Object.fromEntries(
    mergeIdUnion(
      Object.values(base),
      Object.values(ours),
      Object.values(theirs),
    ).map((e): [string, T] => [e.id, e]),
  );

/**
 * `changed_entity_count`: scalars plus each added/removed/changed
 * track, section, pattern, slot and audio file — a changed note rides
 * inside its pattern's diff, like core.
 */
const changedEntityCount = (before: Snapshot, after: Snapshot): number => {
  const mapDiff = (b: { id: string }[], a: { id: string }[]): number => {
    const bm = new Map(b.map((e) => [e.id, e]));
    let n = 0;
    for (const e of a) if (!same(bm.get(e.id), e)) n++;
    for (const e of b) if (!a.some((x) => x.id === e.id)) n++;
    return n;
  };
  let n = 0;
  if (before.name !== after.name) n++;
  if (before.tempo_bpm !== after.tempo_bpm) n++;
  if (!same(before.key, after.key)) n++;
  n += mapDiff(before.tracks, after.tracks);
  n += mapDiff(before.sections, after.sections);
  n += mapDiff(Object.values(before.patterns), Object.values(after.patterns));
  n += mapDiff(Object.values(before.slots), Object.values(after.slots));
  n += mapDiff(Object.values(before.audio), Object.values(after.audio));
  return n;
};

/** Runtime view state, like core's `ViewState`: never undoable. */
interface FakeView {
  view: string;
  target: string | null;
  range: { start: number; end: number } | null;
  selection: string[];
}

function err(code: string, message: string): DispatchResult {
  return { ok: false, error: { code, message } };
}

function ok(value: unknown, changed: boolean): DispatchResult {
  return { ok: true, value, changed };
}

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

const uniqueName = (existing: Set<string>, base: string): string => {
  if (!existing.has(base)) return base;
  for (let i = 2; ; i++) {
    const name = `${base} ${i}`;
    if (!existing.has(name)) return name;
  }
};

const numberedName = (existing: Set<string>, base: string): string => {
  for (let i = 1; ; i++) {
    const name = `${base} ${i}`;
    if (!existing.has(name)) return name;
  }
};

/** Splits a name into lowercase alphanumeric runs, like core's `name_tokens`. */
const nameTokens = (s: string): string[] =>
  s
    .split(/[^a-zA-Z0-9]+/)
    .filter((t) => t.length > 0)
    .map((t) => t.toLowerCase());

/**
 * Total name-match score of a stem against the query tokens, like core's
 * `name_score`: every query token must hit (exact stem token 3,
 * either-is-a-prefix-of-the-other 2, substring of the stem 1). `null`
 * when any token misses — the item is then excluded from results.
 */
const nameScore = (queryTokens: string[], stem: string): number | null => {
  const stemTokens = nameTokens(stem);
  const stemLower = stem.toLowerCase();
  let total = 0;
  for (const qt of queryTokens) {
    if (stemTokens.some((t) => t === qt)) {
      total += 3;
    } else if (stemTokens.some((t) => t.startsWith(qt) || qt.startsWith(t))) {
      total += 2;
    } else if (stemLower.includes(qt)) {
      total += 1;
    } else {
      return null;
    }
  }
  return total;
};

/** Drum kind guessed from the name, like core's `sample_kind`. */
const sampleKind = (stem: string): string => {
  const tokens = nameTokens(stem);
  const any = (pred: (t: string) => boolean) => tokens.some(pred);
  if (any((t) => t.includes("kick"))) return "kick";
  if (any((t) => t.includes("snare"))) return "snare";
  if (any((t) => t.includes("clap"))) return "clap";
  if (any((t) => t.includes("hat"))) return "hat";
  if (
    any(
      (t) =>
        t.includes("cymbal") ||
        t.includes("crash") ||
        t.includes("ride") ||
        t.includes("splash") ||
        t.includes("china"),
    )
  ) {
    return "cymbal";
  }
  if (any((t) => t.startsWith("tom"))) return "tom";
  if (
    any(
      (t) =>
        t.startsWith("perc") ||
        t.startsWith("rim") ||
        t.startsWith("shaker") ||
        t.includes("conga") ||
        t.includes("bongo") ||
        t.includes("tamb") ||
        t.includes("cowbell") ||
        t.includes("clave"),
    )
  ) {
    return "perc";
  }
  return "other";
};

/**
 * `add_notes`/`update_notes`/`toggle_step` field ranges, matching
 * `check_note_fields` in crates/core/src/core.rs. Returns the error message
 * (with the `ctx` index prefix) or null when every provided field is valid.
 */
function checkNoteFields(
  ctx: string,
  n: {
    key?: unknown;
    start?: unknown;
    len?: unknown;
    vel?: unknown;
    detune?: unknown;
  },
  patternLen: number,
): string | null {
  const { key, start, len, vel, detune } = n;
  if (key !== undefined) {
    if (
      typeof key !== "number" ||
      !Number.isInteger(key) ||
      key < 0 ||
      key > 127
    ) {
      return `${ctx}.key must be 0–127 (got ${JSON.stringify(key)}). Example: {"key":36}`;
    }
  }
  if (start !== undefined) {
    if (
      typeof start !== "number" ||
      !Number.isInteger(start) ||
      start < 0 ||
      start >= patternLen
    ) {
      return `${ctx}.start must be ≥ 0 and < the pattern's length_ticks ${patternLen} (got ${JSON.stringify(start)}). One bar is 3840, one step is 240`;
    }
  }
  if (len !== undefined) {
    if (typeof len !== "number" || !Number.isInteger(len) || len < 1) {
      return `${ctx}.len must be an integer ≥ 1 ticks (got ${JSON.stringify(len)}). One bar is 3840, one step is 240`;
    }
  }
  if (vel !== undefined) {
    if (
      typeof vel !== "number" ||
      !Number.isFinite(vel) ||
      vel < 0 ||
      vel > 1
    ) {
      return `${ctx}.vel must be between 0 and 1 (got ${JSON.stringify(vel)})`;
    }
  }
  if (detune !== undefined) {
    if (typeof detune !== "number" || !Number.isFinite(detune)) {
      return `${ctx}.detune must be a finite number of semitones (got ${JSON.stringify(detune)})`;
    }
  }
  return null;
}

const checkName = (value: unknown, field: string): string | DispatchResult => {
  const name = typeof value === "string" ? value.trim() : "";
  if (name.length === 0) {
    return err(
      "invalid_args",
      `${field} must not be empty or whitespace. Example: {"${field}":"Drums"}`,
    );
  }
  const len = [...name].length;
  if (len > NAME_MAX_CHARS) {
    return err(
      "invalid_args",
      `${field} must be at most ${NAME_MAX_CHARS} characters (got ${len})`,
    );
  }
  return name;
};

const isErr = (v: string | DispatchResult): v is DispatchResult =>
  typeof v !== "string";

/** The preset ids `add_track`/`set_instrument` accept, joined for errors
 * — like `preset_id_list` in core.rs. */
const presetIdList = () =>
  INSTRUMENT_PRESETS.map((p) => `"${p.id}"`).join(", ");

/** Every synth param id with its range, joined for `set_instrument_param`
 * errors — like `synth_param_list`: `wave 0–3 (int), gain_db -60–12, …`. */
const synthParamList = () =>
  SYNTH_PARAMS.map(
    (d) => `${d.id} ${d.min}–${d.max}${d.kind === "int" ? " (int)" : ""}`,
  ).join(", ");

/** Whether the instrument is a kit sampler, like `is_kit_track`. */
const isKitInstrument = (i: FakeInstrument): boolean =>
  i.type === "sampler" && i.mode.type === "kit";

/** A short instrument description for error messages, like
 * `instrument_desc`. */
const instrumentDesc = (i: FakeInstrument): string =>
  i.type === "synth"
    ? "synth"
    : i.type === "slicer"
      ? "slicer"
      : i.mode.type === "kit"
        ? "kit sampler"
        : "melodic sampler";

/** `pad_label` (core.rs): the kit sample name without its `kit:`
 * prefix — a non-kit ref is used as-is. */
const padLabel = (sample: string): string =>
  sample.startsWith("kit:") ? sample.slice(4) : sample;

/** `beatbox_pad` (core.rs): a hit label → the kit pad key its sample
 * name maps to — kick→kick*, snare→snare*, hat→hat* preferring
 * non-open hats; an exact stem match wins over a kind-only match, so
 * "kick" beats "kick_808" and "hat_closed" beats "hat_open". A label
 * with no matching pad errors listing the kit's pads. */
const beatboxPad = (
  trackId: string,
  pads: FakePad[],
  label: "kick" | "snare" | "hat",
): number | DispatchResult => {
  const labelOf = (p: FakePad) => padLabel(p.sample);
  const kind = (p: FakePad) => sampleKind(labelOf(p));
  const openHat = (p: FakePad) =>
    nameTokens(labelOf(p)).some((t) => t.includes("open"));
  const [want, exact] =
    label === "hat" ? ["hat", "hat_closed"] : [label, label];
  const key = (
    pads.find((p) => labelOf(p) === exact) ??
    pads.find((p) => kind(p) === want && !(want === "hat" && openHat(p))) ??
    pads.find((p) => kind(p) === want)
  )?.key;
  if (key !== undefined) return key;
  const known = pads
    .map((p) => `${p.id} (key ${p.key}, "${p.sample}")`)
    .join(", ");
  return err(
    "invalid_args",
    known === ""
      ? `the kit on track "${trackId}" has no pads — beatbox_to_pattern maps hits onto pads whose sample names start with kick/snare/hat. Add them with add_pad: {"track":"${trackId}","key":36,"sample":"kit:kick"}`
      : `the kit on track "${trackId}" has no pad for beatbox label "${label}" — pads map by sample name (kick*, snare*, hat*); re-sample a pad with update_pad. Pads on this kit: ${known}`,
  );
};

/** The `"kit:<name>"` refs a pad or melodic sampler may point at. */
const kitSampleRefs = () => STARTER_KIT.map(([, n]) => `kit:${n}`);

/** `v` as a number else the default — used when applying optional pad
 * fields after `checkPadArgs` already validated any provided ones. */
const numOr = (v: unknown, d: number): number =>
  typeof v === "number" ? v : d;

/** `check_pad_sample`: only starter-kit refs are valid today. Returns
 * the error message or null. */
const checkPadSample = (sample: string): string | null => {
  if (
    sample.startsWith("kit:") &&
    STARTER_KIT.some(([, n]) => n === sample.slice(4))
  ) {
    return null;
  }
  return `unknown sample ${JSON.stringify(sample)}. Valid sample refs: ${kitSampleRefs().join(", ")}. Imported audio refs arrive with import_audio; file paths are never stored`;
};

/** `value` as a number for synth param `d`, like `synth_param_number`:
 * non-numbers, non-finite and out-of-range values error naming the
 * descriptor's range; `int` params must be whole (never clamped).
 * Returns the error message or null. */
const checkSynthParamNumber = (
  track: string,
  d: FakeParamDesc,
  value: unknown,
): string | null => {
  if (typeof value !== "number") {
    return `param "${d.id}" (${d.name}) expects a number ${d.min}–${d.max} (got ${JSON.stringify(value)}). Example: {"track":"${track}","param":"${d.id}","value":${d.default}}`;
  }
  if (!Number.isFinite(value) || value < d.min || value > d.max) {
    return `${d.id} must be between ${d.min} and ${d.max} (got ${value}). Example: {"track":"${track}","param":"${d.id}","value":${d.default}}`;
  }
  if (d.kind === "int" && value % 1 !== 0) {
    return `${d.id} is an int param ${d.min}–${d.max} and must be a whole number (got ${value})`;
  }
  return null;
};

/** The `update_pad` field descriptors, like `pad_param_descriptors`:
 * name, kind, min/max, default and unit/enum values. */
const padParamDescriptors = (): Record<string, unknown>[] => [
  { name: "key", kind: "int", min: 0, max: 127, default: 0 },
  { name: "sample", kind: "enum", values: kitSampleRefs(), default: null },
  { name: "gain_db", kind: "float", min: -60, max: 12, default: 0, unit: "dB" },
  { name: "pan", kind: "float", min: -1, max: 1, default: 0 },
  {
    name: "pitch",
    kind: "float",
    min: -24,
    max: 24,
    default: 0,
    unit: "semitones",
  },
  {
    name: "start",
    kind: "float",
    min: 0,
    max: 1,
    default: 0,
    unit: "fraction",
  },
  { name: "end", kind: "float", min: 0, max: 1, default: 1, unit: "fraction" },
  {
    name: "attack_ms",
    kind: "float",
    min: 0,
    max: 5000,
    default: 0,
    unit: "ms",
  },
  {
    name: "decay_ms",
    kind: "float",
    min: 0,
    max: 5000,
    default: 0,
    unit: "ms",
  },
  {
    name: "sustain",
    kind: "float",
    min: 0,
    max: 1,
    default: 1,
    unit: "fraction",
  },
  {
    name: "release_ms",
    kind: "float",
    min: 0,
    max: 10000,
    default: 5,
    unit: "ms",
  },
  { name: "choke", kind: "int", min: 0, max: 16, default: 0 },
  {
    name: "mode",
    kind: "enum",
    values: ["one_shot", "gated"],
    default: "one_shot",
  },
  { name: "mute", kind: "bool", default: false },
  { name: "solo", kind: "bool", default: false },
];

/** `list_param_descriptors` for a synth track: the Basic model lists
 * its compact control set, Osmium its full `os_*` panel; `synth_model`
 * itself is structural and chosen by preset, not a knob. */
const synthParamDescriptors = (
  params?: Record<string, number>,
): Record<string, unknown>[] => {
  const osmium = (params?.synth_model ?? 0) >= 0.5;
  return SYNTH_PARAMS.filter(
    (d) => d.id !== "synth_model" && (osmium || !d.id.startsWith("os_")),
  ).map((d) => ({
    name: d.id,
    kind: d.kind,
    min: d.min,
    max: d.max,
    default: d.default,
    ...(d.unit !== undefined ? { unit: d.unit } : {}),
  }));
};

/** `list_param_descriptors` for a melodic-sampler track: `sample` + `root`. */
const melodicParamDescriptors = (): Record<string, unknown>[] => [
  { name: "sample", kind: "enum", values: kitSampleRefs(), default: null },
  {
    name: "root",
    kind: "int",
    min: 0,
    max: 127,
    default: MELODIC_ROOT_DEFAULT,
  },
];

/** mulberry32 — the tiny PRNG behind the fake's `dice` stub: same seed
 * → same stream, so a roll is reproducible by its seed alone. */
const mulberry32 = (seed: number): (() => number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

/** dice::fingerprint — the note fields the fake's dice may change,
 * vel rounded to 1/1000 like the core. Ids are ignored. */
const diceFingerprint = (n: FakeNote): string =>
  `${n.key}:${n.start}:${n.len}:${Math.round(n.vel * 1000)}`;

/** dice::changed_notes — multiset symmetric-difference count of two
 * note lists' fingerprints (a moved note counts twice). */
const diceChangedNotes = (before: FakeNote[], after: FakeNote[]): number => {
  const counts = new Map<string, number>();
  for (const n of before) {
    const f = diceFingerprint(n);
    counts.set(f, (counts.get(f) ?? 0) + 1);
  }
  for (const n of after) {
    const f = diceFingerprint(n);
    counts.set(f, (counts.get(f) ?? 0) - 1);
  }
  let total = 0;
  for (const c of counts.values()) total += Math.abs(c);
  return total;
};

/** `EffectKind::ALL` in model.rs — the insert kinds `add_effect`
 * accepts, in order. */
const EFFECT_KINDS = ["eq", "reverb", "delay", "compressor", "limiter"];

/** `EffectKind::display_name` per kind — the `name` field of
 * `list_effect_kinds`. */
const EFFECT_NAMES: Record<string, string> = {
  eq: "EQ",
  reverb: "Reverb",
  delay: "Delay",
  compressor: "Compressor",
  limiter: "Limiter",
};

/** `effects::effect_params` — the one descriptor table every kind
 * reads: `default_effect` seeds from it, `set_effect_param` validates
 * against it, `list_effect_kinds` describes it (crates/core/src/effects.rs). */
const EFFECT_PARAMS: Record<string, FakeParamDesc[]> = {
  eq: [
    {
      id: "hpf_hz",
      name: "High-pass frequency",
      min: 20,
      max: 20000,
      default: 20,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "lpf_hz",
      name: "Low-pass frequency",
      min: 20,
      max: 20000,
      default: 20000,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "low_shelf_hz",
      name: "Low shelf frequency",
      min: 20,
      max: 1000,
      default: 100,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "low_shelf_db",
      name: "Low shelf gain",
      min: -24,
      max: 24,
      default: 0,
      unit: "dB",
      kind: "float",
    },
    {
      id: "peak1_hz",
      name: "Peak 1 frequency",
      min: 20,
      max: 20000,
      default: 500,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "peak1_db",
      name: "Peak 1 gain",
      min: -24,
      max: 24,
      default: 0,
      unit: "dB",
      kind: "float",
    },
    {
      id: "peak1_q",
      name: "Peak 1 Q",
      min: 0.1,
      max: 10,
      default: 1,
      kind: "float",
    },
    {
      id: "peak2_hz",
      name: "Peak 2 frequency",
      min: 20,
      max: 20000,
      default: 2500,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "peak2_db",
      name: "Peak 2 gain",
      min: -24,
      max: 24,
      default: 0,
      unit: "dB",
      kind: "float",
    },
    {
      id: "peak2_q",
      name: "Peak 2 Q",
      min: 0.1,
      max: 10,
      default: 1,
      kind: "float",
    },
    {
      id: "high_shelf_hz",
      name: "High shelf frequency",
      min: 1000,
      max: 20000,
      default: 8000,
      unit: "Hz",
      kind: "float",
    },
    {
      id: "high_shelf_db",
      name: "High shelf gain",
      min: -24,
      max: 24,
      default: 0,
      unit: "dB",
      kind: "float",
    },
  ],
  reverb: [
    { id: "size", name: "Size", min: 0, max: 1, default: 0.5, kind: "float" },
    {
      id: "decay_s",
      name: "Decay",
      min: 0.1,
      max: 20,
      default: 1.8,
      unit: "s",
      kind: "float",
    },
    {
      id: "damping",
      name: "Damping",
      min: 0,
      max: 1,
      default: 0.5,
      kind: "float",
    },
    {
      id: "predelay_ms",
      name: "Pre-delay",
      min: 0,
      max: 250,
      default: 20,
      unit: "ms",
      kind: "float",
    },
    { id: "mix", name: "Mix", min: 0, max: 1, default: 0.3, kind: "float" },
  ],
  delay: [
    {
      id: "sync",
      name: "Tempo sync (0 free, 1 synced)",
      min: 0,
      max: 1,
      default: 1,
      kind: "int",
    },
    {
      id: "time_ms",
      name: "Time (free mode)",
      min: 1,
      max: 2000,
      default: 350,
      unit: "ms",
      kind: "float",
    },
    {
      id: "time_div",
      name: "Time (synced)",
      min: 0.0625,
      max: 4,
      default: 0.75,
      unit: "beats",
      kind: "float",
    },
    {
      id: "feedback",
      name: "Feedback",
      min: 0,
      max: 0.95,
      default: 0.35,
      kind: "float",
    },
    {
      id: "ping_pong",
      name: "Ping-pong (0 off, 1 on)",
      min: 0,
      max: 1,
      default: 1,
      kind: "int",
    },
    {
      id: "filter_hz",
      name: "Filter cutoff",
      min: 200,
      max: 20000,
      default: 4000,
      unit: "Hz",
      kind: "float",
    },
    { id: "mix", name: "Mix", min: 0, max: 1, default: 0.3, kind: "float" },
  ],
  compressor: [
    {
      id: "threshold_db",
      name: "Threshold",
      min: -60,
      max: 0,
      default: -18,
      unit: "dB",
      kind: "float",
    },
    {
      id: "ratio",
      name: "Ratio",
      min: 1,
      max: 20,
      default: 4,
      unit: ":1",
      kind: "float",
    },
    {
      id: "attack_ms",
      name: "Attack",
      min: 0.1,
      max: 100,
      default: 10,
      unit: "ms",
      kind: "float",
    },
    {
      id: "release_ms",
      name: "Release",
      min: 10,
      max: 1000,
      default: 120,
      unit: "ms",
      kind: "float",
    },
    {
      id: "makeup_db",
      name: "Makeup gain",
      min: 0,
      max: 24,
      default: 0,
      unit: "dB",
      kind: "float",
    },
    {
      id: "knee_db",
      name: "Knee",
      min: 0,
      max: 12,
      default: 6,
      unit: "dB",
      kind: "float",
    },
  ],
  limiter: [
    {
      id: "ceiling_db",
      name: "Ceiling",
      min: -12,
      max: 0,
      default: MASTER_LIMITER_CEILING_DB,
      unit: "dB",
      kind: "float",
    },
    {
      id: "release_ms",
      name: "Release",
      min: 1,
      max: 500,
      default: 50,
      unit: "ms",
      kind: "float",
    },
  ],
};

/** `effects::default_effect` — a fresh chain slot with the kind's
 * descriptor-default params, un-bypassed, no sidechain (a return bus
 * overrides `mix` to 1.0 — the caller's job, like `wet()` above). */
const defaultEffect = (kind: string, id: string): FakeEffect => ({
  id,
  kind,
  params: Object.fromEntries(
    (EFFECT_PARAMS[kind] ?? []).map((d) => [d.id, d.default]),
  ),
  bypass: false,
  sidechain: null,
});

/** `effect_chain_desc` — `"e1 (reverb), e2 (delay)"` for error lists. */
const effectChainDesc = (strip: FakeStrip): string =>
  strip.fx.map((e) => `${e.id} (${e.kind})`).join(", ");

/** `unknown_effect_err` — an `effect` arg not on the resolved strip:
 * lists the chain's `id (kind)` pairs, or how to add the first effect. */
const unknownEffectMessage = (
  track: unknown,
  strip: FakeStrip,
  effect: unknown,
): string => {
  const chain = effectChainDesc(strip);
  return chain === ""
    ? `unknown effect ${JSON.stringify(effect)} on strip ${JSON.stringify(track)} — the chain is empty. Add one with add_effect: {"track":${JSON.stringify(track)},"kind":"reverb"}`
    : `unknown effect ${JSON.stringify(effect)} on strip ${JSON.stringify(track)}. Its fx chain: ${chain}`;
};

/** `effect_param_list` — every param id of a kind with its range,
 * joined for `set_effect_param` errors: `threshold_db -60–0, sync 0–1 (int)`. */
const effectParamList = (descs: FakeParamDesc[]): string =>
  descs
    .map((d) => `${d.id} ${d.min}–${d.max}${d.kind === "int" ? " (int)" : ""}`)
    .join(", ");

/** `effects::sidechain_edges` — "track X depends on source S" for
 * every compressor on X's strip with sidechain S. Only tracks are
 * cycle members: returns and the master render after all tracks. */
const sidechainEdges = (tracks: FakeTrack[]): Map<string, string[]> => {
  const edges = new Map<string, string[]>();
  for (const t of tracks) {
    for (const fx of t.strip.fx) {
      if (fx.kind === "compressor" && fx.sidechain !== null) {
        const list = edges.get(t.id);
        if (list === undefined) edges.set(t.id, [fx.sidechain]);
        else list.push(fx.sidechain);
      }
    }
  }
  return edges;
};

/** `effects::sidechain_path` — a `from` → `to` path through sidechain
 * edges, both endpoints inclusive (`[from]` for a self-loop); null
 * when `to` is unreachable. */
const sidechainPath = (
  edges: Map<string, string[]>,
  from: string,
  to: string,
): string[] | null => {
  if (from === to) return [from];
  const visited = new Set([from]);
  const path = [from];
  const walk = (cur: string): boolean => {
    for (const next of edges.get(cur) ?? []) {
      if (next === to) {
        path.push(next);
        return true;
      }
      if (!visited.has(next)) {
        visited.add(next);
        path.push(next);
        if (walk(next)) return true;
        path.pop();
      }
    }
    return false;
  };
  return walk(from) ? path : null;
};

/** `Strip::default` — unity gain, centered, empty sends and chain. */
const defaultStrip = (): FakeStrip => ({
  volume_db: 0,
  pan: 0,
  sends: {},
  fx: [],
  mute: false,
  solo: false,
});

/** `Strip::default_master` — the default strip plus the stock limiter. */
const defaultMasterStrip = (): FakeStrip => ({
  ...defaultStrip(),
  fx: [defaultEffect("limiter", MASTER_LIMITER_ID)],
});

/** `automation_target_desc` in core.rs — a lane target as a short
 * label for commit messages and error text: `volume`,
 * `send "r4k2n9"`, `param "threshold_db" of effect "e4k2n9"`. */
const automationTargetDesc = (t: FakeAutomationTarget): string => {
  switch (t.kind) {
    case "volume":
      return "volume";
    case "pan":
      return "pan";
    case "send":
      return `send "${t.return_id}"`;
    case "instrument_param":
      return `instrument param "${t.param}"`;
    case "effect_param":
      return `param "${t.param}" of effect "${t.effect}"`;
  }
};

/** `automation_target_range` in effects.rs: the inclusive value range
 * the target takes on this track, or null when it does not resolve
 * there (a send to a return that does not exist, a param the
 * instrument or the strip's fx chain does not have). */
const automationTargetRange = (
  track: FakeTrack,
  returnIds: ReadonlySet<string>,
  target: FakeAutomationTarget,
): readonly [number, number] | null => {
  switch (target.kind) {
    case "volume":
      return [STRIP_VOLUME_MIN_DB, STRIP_VOLUME_MAX_DB];
    case "pan":
      return [STRIP_PAN_MIN, STRIP_PAN_MAX];
    case "send":
      return returnIds.has(target.return_id)
        ? [SEND_MIN_DB, SEND_MAX_DB]
        : null;
    case "instrument_param": {
      if (track.kind.type !== "instrument") return null;
      const ins = track.kind.instrument;
      if (ins.type === "synth") {
        const d = SYNTH_PARAMS.find((p) => p.id === target.param);
        return d === undefined ? null : [d.min, d.max];
      }
      // `instrument_param_range`: a melodic sampler exposes only
      // `"root"` (0–127); kits and slicers have no automatable params.
      if (ins.type === "sampler" && ins.mode.type === "melodic") {
        return target.param === "root" ? [0, 127] : null;
      }
      return null;
    }
    case "effect_param": {
      const fx = track.strip.fx.find((e) => e.id === target.effect);
      if (fx === undefined) return null;
      const d = (EFFECT_PARAMS[fx.kind] ?? []).find(
        (p) => p.id === target.param,
      );
      return d === undefined ? null : [d.min, d.max];
    }
  }
};

/** `automation_targets_desc` in core.rs — every target that resolves
 * on this track, wire-shaped with ranges, for the invalid-target
 * error. */
const automationTargetsDesc = (
  returns: FakeReturnBus[],
  track: FakeTrack,
): string => {
  const out = [
    `{"kind":"volume"} (−${-STRIP_VOLUME_MIN_DB}–${STRIP_VOLUME_MAX_DB} dB)`,
    `{"kind":"pan"} (−1–1)`,
  ];
  for (const r of returns) {
    out.push(
      `{"kind":"send","return_id":"${r.id}"} (−${-SEND_MIN_DB}–${SEND_MAX_DB} dB into "${r.name}")`,
    );
  }
  if (track.kind.type === "instrument") {
    const ins = track.kind.instrument;
    if (ins.type === "synth") {
      for (const d of SYNTH_PARAMS) {
        out.push(
          `{"kind":"instrument_param","param":"${d.id}"} (${d.min}–${d.max})`,
        );
      }
    } else if (ins.type === "sampler" && ins.mode.type === "melodic") {
      out.push('{"kind":"instrument_param","param":"root"} (0–127)');
    }
  }
  for (const fx of track.strip.fx) {
    for (const d of EFFECT_PARAMS[fx.kind] ?? []) {
      out.push(
        `{"kind":"effect_param","effect":"${fx.id}","param":"${d.id}"} (${fx.kind} ${d.min}–${d.max})`,
      );
    }
  }
  return out.join(", ");
};

/** One lane per target: the field-wise equality `add_automation_lane`
 * dedupes on (`l.target == target` in core.rs). */
const sameAutomationTarget = (
  a: FakeAutomationTarget,
  b: FakeAutomationTarget,
): boolean =>
  a.kind === b.kind &&
  (a.kind !== "send" || (b.kind === "send" && a.return_id === b.return_id)) &&
  (a.kind !== "instrument_param" ||
    (b.kind === "instrument_param" && a.param === b.param)) &&
  (a.kind !== "effect_param" ||
    (b.kind === "effect_param" &&
      a.effect === b.effect &&
      a.param === b.param));

/** The wire `target` arg → a normalized `FakeAutomationTarget`
 * (extra keys drop, like serde's deny-by-omission), or null when it
 * is not one of the five tagged shapes. */
const parseAutomationTarget = (v: unknown): FakeAutomationTarget | null => {
  const o = v as Record<string, unknown> | null;
  if (o === null || typeof o !== "object") return null;
  switch (o.kind) {
    case "volume":
      return { kind: "volume" };
    case "pan":
      return { kind: "pan" };
    case "send":
      return typeof o.return_id === "string"
        ? { kind: "send", return_id: o.return_id }
        : null;
    case "instrument_param":
      return typeof o.param === "string"
        ? { kind: "instrument_param", param: o.param }
        : null;
    case "effect_param":
      return typeof o.effect === "string" && typeof o.param === "string"
        ? { kind: "effect_param", effect: o.effect, param: o.param }
        : null;
    default:
      return null;
  }
};

/** `fill_role_rank` in crates/core/src/core.rs — fill_from_curve's
 * role ladder: drums first, `other` (and any role outside the list)
 * trailing so it is only ever a last resort. */
const fillRoleRank = (role: string): number => {
  const i = TRACK_ROLES.indexOf(role);
  return i === -1 ? TRACK_ROLES.length : i;
};

/** `fill_mix` in core.rs — the SplitMix64 finalizer `fill_from_curve`
 * keys per same-role group. JS needs BigInt for the u64 wrapping. */
const U64_MASK = (1n << 64n) - 1n;
const fillMix = (z: bigint): bigint => {
  z &= U64_MASK;
  z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & U64_MASK;
  z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & U64_MASK;
  return z ^ (z >> 31n);
};

/** `energy_at` in model.rs — the piecewise-linear curve value at one
 * tick: clamped to the edge values outside the breakpoints, linear
 * between them. `points` must be sorted by `tick`, like
 * `project.energy` always is. */
const energyAt = (points: FakeEnergyPoint[], tick: number): number => {
  if (points.length === 0) return 0;
  if (tick <= points[0].tick) return points[0].value;
  const last = points[points.length - 1];
  if (tick >= last.tick) return last.value;
  // Binary search for the first point at or after `tick`.
  let lo = 0;
  let hi = points.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (points[mid].tick < tick) lo = mid + 1;
    else hi = mid;
  }
  if (points[lo].tick === tick) return points[lo].value;
  const a = points[lo - 1];
  const b = points[lo];
  const t = (tick - a.tick) / (b.tick - a.tick);
  return a.value + (b.value - a.value) * t;
};

/** `mean_energy` in model.rs — the exact average of the curve over
 * `start..end`: the curve is piecewise-linear so each knot span's
 * trapezoid is exact (an integral, not a sampled mean). */
const meanEnergy = (
  points: FakeEnergyPoint[],
  start: number,
  end: number,
): number => {
  if (points.length === 0) return 0;
  if (end <= start) return energyAt(points, start);
  const knots = [
    start,
    ...points.map((p) => p.tick).filter((t) => t > start && t < end),
    end,
  ];
  let area = 0;
  for (let i = 0; i + 1 < knots.length; i++) {
    area +=
      (energyAt(points, knots[i]) + energyAt(points, knots[i + 1])) *
      0.5 *
      (knots[i + 1] - knots[i]);
  }
  return area / (end - start);
};

/** `clip_tiled` in core.rs — `fill_from_curve`'s copy of `clip` at a
 * new position: fresh `id`, new `start`/`len`, unmuted; every other
 * field carried over so a pattern clip stays linked to its slot and
 * an audio clip keeps its takes, active take, gain and fades. */
const clipTiled = (
  clip: FakeClip,
  id: string,
  start: number,
  len: number,
): FakeClip =>
  clip.type === "pattern_clip"
    ? {
        type: "pattern_clip",
        id,
        slot: clip.slot,
        start,
        len,
        offset: clip.offset,
        muted: false,
      }
    : {
        type: "audio_clip",
        id,
        takes: clone(clip.takes),
        active: clip.active,
        start,
        len,
        gain_db: clip.gain_db,
        fade_in: clip.fade_in,
        fade_out: clip.fade_out,
        fade_curve: clip.fade_curve,
        muted: false,
      };

/** The fake's ground-state document — the fake starts with no seed
 * track (unlike core's `seed_default_project`, which the UI tests do
 * not rely on); `new_project` returns to this same state. */
const newDoc = (): Snapshot => ({
  name: "Untitled",
  tempo_bpm: 90,
  key: { root: DEFAULT_KEY_ROOT, scale: DEFAULT_KEY_SCALE },
  sections: [],
  energy: [],
  tracks: [],
  patterns: {},
  slots: {},
  audio: {},
  returns: [],
  master: defaultStrip(),
});

export class FakeTransport implements Transport {
  private project: Snapshot = newDoc();
  // Runtime transport state (playing/playhead/audio device) lives outside
  // the doc — like the core it reports changed:false and fires no onChange.
  // Loop and metronome are doc fields (changed:true) that undo skips.
  private playing = false;
  private playheadTicks = 0;
  // `start_recording`/`stop_recording` runtime state — like the core's
  // `transport.recording` it never enters the doc, is not undoable, and
  // fires no onChange (the replies report changed:false).
  private recording: { start_tick: number; tracks: string[] } | null = null;
  private loopRegion: { start: number; end: number } | null = null;
  private metronome = { enabled: false };
  private audioDevice: string | null = null;
  // Input-latency compensation in ms — runtime only like the device
  // pick (never in the doc, not undoable, changed:false); read back
  // via list_audio_devices → latency_offset_ms.
  private latencyOffsetMs = 0;
  /** `set_mcp_server` host state: null = off. Never in the doc. */
  private mcpServer: { url: string; token: string } | null = null;
  // The fake reports `view` only after the first `show`: the core
  // defaults ViewState.view to "playlist", but the app's Steps view is
  // the default until the playlist flip lands (a later card), and a
  // `view` field present from the start would report "playlist" here.
  // This lets "no view reported yet" mean "the default, unset state".
  // shortcut: fake reports no view until show (core defaults to playlist); vitest stories rely on Steps; align when App tests press F6
  private view: FakeView | null = null;
  private devices: FakeAudioDevice[];
  /** Input side of `list_audio_devices` + host audio config (runtime only). */
  private inputs: FakeAudioDevice[];
  private inputDevice: string | null = null;
  private sampleRate = 48000;
  private bufferSize = 256;
  private libraryFolders: string[];
  private libraryFiles: string[];
  private libraryDirs: Set<string> | null;
  // Taste memory (taste.rs / docs §6.17): app-level state, never in the
  // doc — every taste command answers changed:false and skips undo and
  // history. The fake has no filesystem: `fakeTasteFiles` stands in for
  // `.taste` files and is a public test seam for pre-seeding imports.
  private tasteProfiles = new Map<string, FakeTasteProfile>();
  private activeTaste = "tp-fake-default";
  readonly fakeTasteFiles = new Map<string, string>();
  /** Models `download_model` has "fetched" — the fake's download and
   * the folder indexing it kicks both finish inside the call. */
  private readyModels = new Set<string>();
  /** The host's background-job table — `split_stems` and `record_bars`
   * captures add, `cancel_job` flags, `job_status` reads (and drives
   * the fake job forward). */
  private jobs = new Map<string, FakeJob>();
  /** `capture-<n>` job ids for `record_bars` takes. */
  private captureCounter = 0;
  private undoStack: Snapshot[] = [];
  private redoStack: Snapshot[] = [];
  // Labels mirroring the snapshot stacks (core's `undo_labels`/
  // `redo_labels`): pushed by dispatch once per commit(), carried
  // across undo/redo, reported by `undo_history`.
  private undoLabels: string[] = [];
  private redoLabels: string[] = [];
  private chat: FakeChatMsg[] = [];
  private openTx: string | null = null;
  private listeners = new Set<() => void>();
  private idCounter = 0;
  // History moments, oldest first — one per doc commit, like core's
  // doc.history(). `snapshot` is the project right after that commit so
  // restore_moment can write the moment back as new ops.
  private history: FakeHistoryEntry[] = [];
  private historyCounter = 0;
  // commit() calls during the dispatch in flight — dispatch() turns them
  // into a history entry so the snapshot lands post-mutation, not at
  // commit() time (which runs before the change it protects).
  private commitCount = 0;
  private pendingLabel: string | null = null;
  /** The `preview_moment` id being previewed; null = live project. */
  private previewing: string | null = null;
  // Named project forks (M6 branches). "main" always exists; the live
  // branch's project/history stay in the class fields — a branch entry's
  // own snapshot/history are only meaningful while it is not live, and
  // `switch_branch` swaps them in/out. Conflicts are runtime state —
  // switch clears them, a merge replaces them.
  private branches = new Map<string, FakeBranch>();
  private currentBranch = "main";
  private conflicts: FakeConflict[] = [];
  private conflictSeq = 0;
  // Multiplayer session flags (M15) — the running host's
  // `Net::hosting`/`Net::joined` the fake stands in for. Runtime only:
  // never in the doc, not undoable; `new_project`/`join` reset them
  // like headless's project-swap `end_sessions`. `ticketSeq` numbers
  // the minted `rdaw1fake…` tickets — net mints a fresh secret per
  // `create_invite`, so the fake's tickets differ per call too.
  private hosting = false;
  private joined = false;
  private ticketSeq = 0;
  // `Net`'s follow state — the peer whose presence the local UI
  // mirrors, reported by `list_peers`. Always null in the fake: its
  // peer list is empty, so `follow_peer` can only ever unfollow.
  private following: string | null = null;
  // `Core::display_name` — the `set_display_name` name peers see.
  // App state, not project state: like core's carry_app_state it
  // survives the `*self =` swaps (new/open/join), so resetRuntime
  // must NOT clear it. Read back via `list_peers` → `display_name`.
  private displayName: string | null = null;
  // `project_dir` — the dir `save_project` last wrote or `open_project`
  // last read, reported by get_context as `project_path`. Runtime
  // state: the `*self =` swap `new_project`/`join` run clears it.
  private projectPath: string | null = null;
  // The fake's filesystem for `project.loro` files — dir → saved doc,
  // like core's save writes and open reads. It survives every doc swap
  // (new/open/join), the way a real disk does.
  private savedProjects = new Map<string, SavedProject>();

  constructor(
    opts: {
      devices?: FakeAudioDevice[];
      inputs?: FakeAudioDevice[];
      library?: FakeLibrary;
      /** false = Basic Pitch is not downloaded yet (hum refuses to arm
       * until `download_model {"name":"basic-pitch"}`). Default ready, so
       * hum tests need no download step. */
      humModel?: boolean;
    } = {},
  ) {
    if (opts.humModel !== false) this.readyModels.add("basic-pitch");
    this.devices = opts.devices ?? DEFAULT_DEVICES.map((d) => ({ ...d }));
    this.inputs = opts.inputs ?? DEFAULT_INPUTS.map((d) => ({ ...d }));
    this.libraryFolders = [...(opts.library?.folders ?? [])];
    this.libraryFiles = [...(opts.library?.files ?? [])];
    this.libraryDirs =
      opts.library?.dirs === undefined ? null : new Set(opts.library.dirs);
    // `TasteStore::in_memory`: one empty "My taste" profile, active.
    this.tasteProfiles.set(this.activeTaste, {
      id: this.activeTaste,
      name: "My taste",
      stats: emptyTasteStats(),
      notes: [],
    });
    this.seedStock();
  }

  /**
   * The stock mixer and the initial "main" branch of a fresh document —
   * the constructor's `seed_default_project` stand-in, re-run by
   * `new_project` (callers reset `this.project`, `this.branches` and
   * `this.currentBranch` first).
   */
  private seedStock(): void {
    // Like `seed_default_project`'s mixer commit in core.rs: the stock
    // "Reverb"/"Delay" returns — each fully wet (`mix` 1.0) — and the
    // master strip's −0.3 dBFS limiter exist before the first undoable
    // change.
    const wet = (kind: string, id: string): FakeEffect => {
      const fx = defaultEffect(kind, id);
      fx.params.mix = 1;
      return fx;
    };
    this.project.returns = [
      {
        id: this.nextId(),
        name: "Reverb",
        strip: { ...defaultStrip(), fx: [wet("reverb", this.nextId())] },
      },
      {
        id: this.nextId(),
        name: "Delay",
        strip: { ...defaultStrip(), fx: [wet("delay", this.nextId())] },
      },
    ];
    this.project.master = {
      ...defaultStrip(),
      fx: [defaultEffect("limiter", this.nextId())],
    };
    this.seedMainBranch();
  }

  /** `Core::wrap`'s `branches: {"main": …}` — the live doc IS the main
   * branch. Called by `seedStock` (default project) and `join`'s
   * `reset_for_join` path (bare doc — same entry, empty snapshot). */
  private seedMainBranch(): void {
    this.branches.set("main", {
      id: "main",
      name: "main",
      snapshot: clone(this.project),
      history: [],
      base: [],
      baseSnapshot: clone(this.project),
    });
  }

  /**
   * The `*self = Core::…` swap `new_project` and `join`'s
   * `reset_for_join` share: every runtime field back to defaults —
   * undo/redo, history, branches, chat, transport, view, jobs and the
   * multiplayer session (headless's project-swap `end_sessions`).
   * The doc itself is the caller's: `new_project` seeds the default
   * project after this, `join` leaves the bare doc for the host's
   * sync to fill. Host-injected settings (devices, library, ready
   * models) and taste memory survive, like core's carried-over fields.
   */
  private resetRuntime(): void {
    this.playing = false;
    this.playheadTicks = 0;
    this.recording = null;
    this.loopRegion = null;
    this.metronome = { enabled: false };
    this.audioDevice = null;
    this.latencyOffsetMs = 0;
    this.view = null;
    this.undoStack = [];
    this.redoStack = [];
    this.undoLabels = [];
    this.redoLabels = [];
    this.chat = [];
    this.history = [];
    this.previewing = null;
    this.branches = new Map();
    this.currentBranch = "main";
    this.conflicts = [];
    // `jobs` is host state, not doc state — the swap's own end_capture
    // parks any running take, and ended records keep answering
    // job_status like the headless dispatcher's tables.
    this.hosting = false;
    this.joined = false;
    this.following = null;
    this.openTx = null;
    this.projectPath = null;
  }

  /** `get_taste` mirroring core: the full active profile except
   * `stats.sound_centroids`, summarized per role as `{n}` instead of
   * the vectors; `profiles` lists every known (id, name) sorted by id
   * like core's BTreeMap. Same answer regardless of the open project. */
  private tasteReply(): unknown {
    const active = this.tasteProfiles.get(this.activeTaste)!;
    const stats = clone(active.stats) as Record<string, unknown>;
    const centroids = stats.sound_centroids as
      Record<string, unknown> | undefined;
    if (centroids !== undefined) {
      for (const k of Object.keys(centroids)) {
        const c = centroids[k] as { n?: unknown };
        centroids[k] = { n: typeof c?.n === "number" ? c.n : 0 };
      }
    }
    return {
      active: {
        id: active.id,
        name: active.name,
        stats,
        notes: [...active.notes],
      },
      profiles: [...this.tasteProfiles.keys()]
        .sort()
        .map((id) => ({ id, name: this.tasteProfiles.get(id)!.name })),
    };
  }

  // `opts` (dispatch origin) only feeds the chat message's origin label:
  // the fake does not model per-peer undo or agent attribution.
  dispatch(cmd: unknown, opts?: DispatchOptions): Promise<DispatchResult> {
    this.pendingLabel = null;
    const commitsBefore = this.commitCount;
    const result = this.apply(cmd, opts);
    if (result.ok && this.commitCount > commitsBefore) {
      // A doc commit clears any active preview and is itself a moment —
      // recorded here, post-mutation, so its snapshot is the state the
      // commit produced (what preview/restore return to). One undo label
      // per commit() call keeps undoLabels level with undoStack.
      const label = this.pendingLabel ?? this.historyLabel(cmd);
      for (let i = commitsBefore; i < this.commitCount; i++) {
        this.undoLabels.push(label);
      }
      this.previewing = null;
      this.recordMoment(label, opts);
      this.pendingLabel = null;
    }
    if (result.ok && result.changed) this.emit();
    return Promise.resolve(result);
  }

  query(q: unknown): Promise<unknown> {
    const name = isWire(q, "query") ? q.query : undefined;
    const args = isWire(q, "query") ? (q.args ?? {}) : {};
    if (name === "get_context") {
      // While a `preview_moment` is active the context's project is
      // the moment's snapshot, like core; branch/view/undo/conflicts
      // stay live runtime state.
      const previewed =
        this.previewing === null
          ? undefined
          : this.history.find((e) => e.id === this.previewing)?.snapshot;
      const shown = previewed ?? this.project;
      return Promise.resolve({
        project: this.projectJson(shown),
        view: clone(this.view),
        can_undo: this.undoStack.length > 0,
        can_redo: this.redoStack.length > 0,
        project_path: this.projectPath,
        open_tx_label: this.openTx,
        previewing: this.previewing,
        branch: {
          id: this.currentBranch,
          name: this.branches.get(this.currentBranch)?.name ?? null,
        },
        conflicts: this.conflicts.map(conflictJson),
        warnings: [],
      });
    }
    if (name === "get_track") {
      const id = args.track;
      const track = this.project.tracks.find((t) => t.id === id);
      if (!track) {
        return Promise.reject(new Error(this.unknownTrackMessage(id)));
      }
      const slots = Object.values(this.project.slots).filter(
        (s) => s.track === track.id,
      );
      const trackJson = clone(track);
      trackJson.strip.mute = trackJson.mute;
      trackJson.strip.solo = trackJson.solo;
      return Promise.resolve({ track: trackJson, slots: clone(slots) });
    }
    if (name === "get_pattern") {
      const id = args.pattern;
      const pattern =
        typeof id === "string" ? this.project.patterns[id] : undefined;
      if (!pattern) {
        return Promise.reject(new Error(this.unknownPatternMessage(id)));
      }
      return Promise.resolve({ pattern: clone(pattern) });
    }
    if (name === "get_slot") {
      return Promise.resolve().then(() => this.getSlot(args));
    }
    if (name === "get_transport") {
      return Promise.resolve({
        playing: this.playing,
        playhead_ticks: this.playheadTicks,
        loop_region: this.loopRegion && { ...this.loopRegion },
        metronome: { ...this.metronome },
        audio_device: this.audioDevice,
        // The fake models a working output — always audible, no hint.
        audible: true,
        recording: this.recording === null ? null : clone(this.recording),
        // No engine behind the fake: the "sent" project is the preview
        // flag itself, and there is no quantized-switch queue to read.
        previewing: this.previewing,
        pending_switch_ticks: null,
      });
    }
    if (name === "get_meters") {
      return Promise.resolve(this.metersReply());
    }
    if (name === "list_audio_devices") {
      return Promise.resolve({
        devices: this.devices.map((d) => ({ ...d })),
        current: this.audioDevice,
        inputs: this.inputs.map((d) => ({ ...d })),
        current_input: this.inputDevice,
        sample_rate: this.sampleRate,
        buffer_size: this.bufferSize,
        latency_offset_ms: this.latencyOffsetMs,
        host: "none",
      });
    }
    if (name === "get_mcp_server") {
      return Promise.resolve(this.mcpServerReply());
    }
    if (name === "describe_tool") {
      const tool = toolsJson.tools.find((t) => t.name === args.name);
      if (!tool)
        return Promise.reject(new Error(`unknown tool "${String(args.name)}"`));
      return Promise.resolve({
        name: tool.name,
        kind: tool.kind,
        description: tool.description,
      });
    }
    if (name === "list_library_folders") {
      return Promise.resolve({ folders: [...this.libraryFolders] });
    }
    if (name === "read_midi_file") {
      // The fake filesystem holds names only, no MIDI bytes: refuse the
      // way core does for a path outside the library or a non-MIDI file.
      return Promise.resolve().then(() => {
        throw new Error(
          `cannot read "${String(args.path ?? "")}": not a .mid/.midi file under a library folder (${this.libraryFolders.join(", ") || "none"}). Pass a "midi" entry's path from list_library_dir`,
        );
      });
    }
    if (name === "list_library_dir") {
      // core.rs list_library_dir over the fake filesystem: immediate
      // subdirs, then .wav/.mp3 files, each sorted.
      return Promise.resolve().then(() => {
        const dir = String(args.path ?? "").replace(/\/+$/, "");
        if (!this.libraryFolders.some((f) => dir === f || dir.startsWith(f + "/"))) {
          throw new Error(
            `cannot list "${dir}": not under a library folder. Use a path under: ${this.libraryFolders.join(", ") || "(none)"}`,
          );
        }
        const dirs = new Set<string>();
        const files: string[] = [];
        const midi: string[] = [];
        for (const p of this.libraryFiles) {
          if (!p.startsWith(dir + "/")) continue;
          const rest = p.slice(dir.length + 1).split("/");
          if (rest.length > 1) dirs.add(rest[0]);
          else if (/\.(wav|mp3)$/i.test(rest[0])) files.push(rest[0]);
          else if (/\.midi?$/i.test(rest[0])) midi.push(rest[0]);
        }
        const entry = (n: string, kind: string) => ({ name: n, path: `${dir}/${n}`, kind });
        return {
          path: dir,
          entries: [
            ...[...dirs].sort().map((n) => entry(n, "dir")),
            ...[...files.map((n) => [n, "file"]), ...midi.map((n) => [n, "midi"])]
              .sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()))
              .map(([n, k]) => entry(n, k)),
          ],
        };
      });
    }
    if (name === "search_samples") {
      return Promise.resolve().then(() => this.searchSamples(args));
    }
    if (name === "scale_notes") {
      return Promise.resolve().then(() => this.scaleNotes(args));
    }
    if (name === "undo_history") {
      // `undo_history` in core.rs: the undo/redo stacks as labels,
      // newest first. The fake's stacks are per-command (no tx
      // grouping), so labels mirror historyLabel's messages.
      return Promise.resolve().then(() => {
        const limit = args.limit ?? UNDO_HISTORY_DEFAULT_LIMIT;
        if (
          typeof limit !== "number" ||
          !Number.isInteger(limit) ||
          limit < 1 ||
          limit > UNDO_HISTORY_MAX_LIMIT
        ) {
          throw new Error(
            `limit must be between 1 and ${UNDO_HISTORY_MAX_LIMIT} (got ${JSON.stringify(args.limit)}). Example: {"limit":20}`,
          );
        }
        const labels = (stack: string[]) =>
          stack
            .slice(-limit)
            .reverse()
            .map((label) => ({ label }));
        return {
          can_undo: this.undoStack.length > 0,
          can_redo: this.redoStack.length > 0,
          undo: labels(this.undoLabels),
          redo: labels(this.redoLabels),
        };
      });
    }
    if (name === "get_chat") {
      const limit = args.limit ?? CHAT_HISTORY_DEFAULT_LIMIT;
      if (
        typeof limit !== "number" ||
        !Number.isInteger(limit) ||
        limit < 1 ||
        limit > CHAT_HISTORY_MAX_LIMIT
      ) {
        return Promise.reject(
          new Error(
            `limit must be between 1 and ${CHAT_HISTORY_MAX_LIMIT} (got ${JSON.stringify(args.limit)}). Example: {"limit":200}`,
          ),
        );
      }
      return Promise.resolve({
        messages: clone(this.chat.slice(-limit)),
      });
    }
    if (name === "list_instruments_and_presets") {
      return Promise.resolve().then(() => this.instrumentsAndPresets());
    }
    if (name === "list_param_descriptors") {
      return Promise.resolve().then(() => this.paramDescriptors(args));
    }
    if (name === "list_plugins") {
      return Promise.resolve({
        plugins: [],
        scanning: false,
        scanned: 0,
        total: 0,
        failed: [],
      });
    }
    if (name === "compile_pandora") {
      return Promise.resolve({
        ok: true,
        name: "Pandora",
        hash: 0,
        params: [],
        compile_us: 10,
        bytecode_ops: 8,
        state_bytes: 0,
      });
    }
    if (name === "get_pandora_status") {
      return Promise.resolve({
        track: typeof args.track === "string" ? args.track : "",
        effect: typeof args.effect === "string" ? args.effect : "",
        name: "Pandora",
        source: "",
        preset_id: null,
        params_schema: [],
        params: {},
        bypass: false,
        telemetry: null,
      });
    }
    if (name === "list_pandora_programs") {
      return Promise.resolve({ programs: [] });
    }
    if (name === "get_plugin") {
      return Promise.reject(new Error("no plugin at that id"));
    }
    if (name === "list_effect_kinds") {
      // `list_effect_kinds` in core.rs: `kind` (the add_effect value),
      // `name` (the display name) and the kind's whole descriptor
      // table in param_desc_json shape ({name, kind, min, max,
      // default, unit?}) — the param descriptor's "name" is its id.
      return Promise.resolve({
        kinds: EFFECT_KINDS.map((k) => ({
          kind: k,
          name: EFFECT_NAMES[k],
          params: (EFFECT_PARAMS[k] ?? []).map((d) => ({
            name: d.id,
            kind: d.kind,
            min: d.min,
            max: d.max,
            default: d.default,
            ...(d.unit !== undefined ? { unit: d.unit } : {}),
          })),
        })),
      });
    }
    if (name === "audio_peaks") {
      return Promise.resolve().then(() => this.audioPeaks(args));
    }
    if (name === "ml_status") {
      return Promise.resolve().then(() => this.mlStatus());
    }
    if (name === "job_status") {
      return Promise.resolve().then(() => this.jobStatus(args));
    }
    if (name === "list_peers") {
      // `net_list_peers`: served from the host's session state — the
      // fake has no wire, so `peers` is always empty (each entry would
      // carry `{peer, connected, presence}`); the flags carry the
      // session mode (both false = offline, no session) and
      // `following` the follow_peer pick.
      return Promise.resolve({
        peers: [],
        display_name: this.displayName,
        hosting: this.hosting,
        joined: this.joined,
        following: this.following,
        // `recent_edits` rides the same reply (the edit-flash feed);
        // the fake has no wire, so it's always empty.
        recent_edits: [],
      });
    }
    if (name === "get_taste") {
      return Promise.resolve().then(() => this.tasteReply());
    }
    if (name === "hear") {
      const compareMoment =
        typeof args.compare_moment === "string" ? args.compare_moment : null;
      const compareBranch =
        typeof args.compare_branch === "string" ? args.compare_branch : null;
      if (compareMoment !== null && compareBranch !== null) {
        return Promise.reject(
          new Error("pass either compare_moment or compare_branch, not both"),
        );
      }
      const baseReport: Record<string, unknown> = {
        summary:
          "No timing, masking, tonal, pumping, tuning, stereo, or artifact issues above human threshold. Mix -16.0 LUFS.",
        range: { start: 0, end: 3840 },
        tempo_bpm: this.project.tempo_bpm,
        sample_rate: 48000,
        calibration: {
          timing_jnd_ms: 6.0,
          ref_ioi_ms: 166.67,
          pulse_anchor_ms: 0.0,
          spl_at_0dbfs: 94.0,
          masking_jnd_db: 2.0,
          tonal_jnd_db: 2.0,
          pumping_jnd_db: 1.5,
          tuning_jnd_cents: 10.0,
          unison_beating_jnd_cents: 5.0,
          phase_cancel_jnd_db: 2.0,
          low_end_mono_jnd_db: 2.0,
          stereo_balance_jnd_db: 1.5,
          dc_offset_jnd: 0.01,
          click_jnd_amp: 0.05,
          level_diff_jnd_db: 1.0,
          spectral_diff_jnd_db: 1.5,
          basis:
            "Friberg & Sundberg (1995) timing; Moore-Glasberg / ISO 532-2 loudness & masking; Toole & Olive (1988) EQ; Viemeister (1979) pumping; Wier/Vurma tuning & unison beating; mono/phase & artifact JNDs; Jesteadt (1977) level diff",
          provisional: true,
        },
        loudness: {
          mix_lufs: -16.0,
          mix_lra_lu: null,
          mix_true_peak_db: -1.0,
          pre_master_peak_db: -1.0,
          master_limiter_reduction_db: 0.0,
          mix_sones: 12.0,
          mix_phons: 76.0,
          pumping: {
            max_gr_db: 0.0,
            mean_gr_db: 0.0,
            pumping_depth_db: 0.0,
            dominant_rate_hz: null,
            jnd_db: 1.5,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
          },
          per_track: [],
        },
        masking: [],
        tonal_balance: {
          regions_vs_pink_db: {
            sub: 0.0,
            low_mid: 0.0,
            mid: 0.0,
            presence: 0.0,
            air: 0.0,
          },
          mud: {
            band_hz: "150-500",
            excess_db: 0.0,
            crowding_stems: 0,
            jnd_db: 2.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
            culprits: [],
          },
          harshness: {
            band_hz: "2000-6000",
            excess_db: 0.0,
            jnd_db: 2.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
            culprits: [],
          },
        },
        timing: [],
        flams: [],
        tuning: [],
        unison_beating: [],
        stereo: {
          correlation: 1.0,
          width: 0.0,
          lr_balance_db: 0.0,
          mono_loss_db: 0.0,
          phase_cancel_db: 0.0,
          phase_audibility_ratio: 0.0,
          phase_d_prime: 0.0,
          phase_tier: "imperceptible",
          balance_audibility_ratio: 0.0,
          balance_d_prime: 0.0,
          balance_tier: "imperceptible",
          low_end: {
            cutoff_hz: 150.0,
            active: false,
            correlation: 1.0,
            width: 0.0,
            mono_loss_db: 0.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
          },
          per_track: [],
        },
        artifacts: {
          clipping: {
            clipped_samples: 0,
            clip_events: 0,
            max_clip_run: 0,
            true_peak_overshoot_db: 0.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
            culprits: [],
          },
          dc_offset: {
            linear: 0.0,
            db: null,
            jnd_linear: 0.01,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
            culprits: [],
          },
          clicks: {
            count: 0,
            max_amp: 0.0,
            jnd_amp: 0.05,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
            events: [],
            culprits: [],
          },
        },
      };
      if (compareMoment !== null || compareBranch !== null) {
        const label =
          compareMoment !== null
            ? `moment ${compareMoment}`
            : `branch ${compareBranch}`;
        const diffSummary = `Diff vs ${label}: imperceptible change (ratio 0.00, d'=0.00).`;
        baseReport.summary = `${diffSummary} | Current mix: ${baseReport.summary}`;
        baseReport.diff = {
          summary: diffSummary,
          baseline: {
            moment: compareMoment,
            branch: compareBranch,
            range: { start: 0, end: 3840 },
            tempo_bpm: this.project.tempo_bpm,
            tempo_delta_bpm: 0.0,
          },
          verdict: {
            audible: false,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
          },
          loudness: {
            before_lufs: -16.0,
            after_lufs: -16.0,
            level_delta_db: 0.0,
            level_audibility_ratio: 0.0,
            level_d_prime: 0.0,
            level_tier: "imperceptible",
            mix_sones_delta: 0.0,
            mix_lra_delta_lu: null,
            pumping_delta_db: 0.0,
          },
          spectral: {
            loudness_match_gain_db: 0.0,
            erb_rms_diff_db: 0.0,
            max_region_delta_db: 0.0,
            top_changed_region: null,
            regions_delta_db: {
              sub: 0.0,
              low_mid: 0.0,
              mid: 0.0,
              presence: 0.0,
              air: 0.0,
            },
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
          },
          residual: {
            mean_sones: 0.0,
            mean_pct: 0.0,
            p95_pct: 0.0,
            audibility_ratio: 0.0,
            d_prime: 0.0,
            tier: "imperceptible",
          },
          per_track: [],
          collateral: [],
        };
      }
      return Promise.resolve(baseReport);
    }
    return Promise.reject(
      new Error(
        `unknown query ${JSON.stringify(name)}. Valid queries: ${QUERIES}`,
      ),
    );
  }

  /**
   * The `project` block of `get_context` (and `new_project`'s reply).
   * `shown` is the live project or a previewed moment's snapshot;
   * `loop_region`/`metronome` stay live runtime state either way.
   */
  private projectJson(shown: Snapshot): Record<string, unknown> {
    // Like core's context(): audio files report a derived `seconds`,
    // and audio clips carry the active take's audio id and source
    // offset as flat fields next to the full `takes` list.
    const tracks = clone(shown.tracks);
    for (const t of tracks) {
      // Like materialize: a missing strip defaults, and on track
      // strips `mute`/`solo` mirror the track fields.
      t.strip ??= defaultStrip();
      t.strip.mute = t.mute;
      t.strip.solo = t.solo;
      t.automation ??= [];
      for (const c of t.clips) {
        if (c.type !== "audio_clip") continue;
        const take = c.takes[c.active] ?? c.takes[0];
        if (take !== undefined) {
          (c as { audio?: string }).audio = take.audio;
          (c as { src_offset_sec?: number }).src_offset_sec =
            take.src_offset_sec;
        }
      }
    }
    const audio = clone(shown.audio);
    for (const a of Object.values(audio)) {
      if (a.sample_rate > 0) {
        (a as { seconds?: number }).seconds =
          Math.round((a.frames / a.sample_rate) * 1000) / 1000;
      }
    }
    return {
      name: shown.name,
      tempo_bpm: shown.tempo_bpm,
      key: { ...shown.key },
      schema_version: SCHEMA_VERSION,
      sections: clone(shown.sections),
      energy: clone(shown.energy),
      tracks,
      patterns: clone(shown.patterns),
      slots: clone(shown.slots),
      audio,
      loop_region: this.loopRegion && { ...this.loopRegion },
      metronome: { ...this.metronome },
      returns: clone(shown.returns),
      master: clone(shown.master),
    };
  }

  /** `{enabled,url,token}` as `set_mcp_server`/`get_mcp_server` reply. */
  private mcpServerReply() {
    const s = this.mcpServer;
    return {
      enabled: s !== null,
      url: s?.url ?? null,
      token: s?.token ?? null,
    };
  }

  /**
   * `get_meters`: the core's strip order (tracks in project order, then
   * returns, then master). The fake cannot measure audio, so while
   * stopped every strip reads the floor, and while playing it reports
   * `FAKE_METER_LEVEL_DB` on each unmuted track holding at least one
   * clip, on each return such a track feeds (a send entry above the
   * −120 dB silent floor), and on master when any such track exists.
   * Read-only like the core's query — peaks are not reset on read.
   */
  private metersReply() {
    const floor: [number, number] = [METER_FLOOR_DB, METER_FLOOR_DB];
    const hot: [number, number] = [FAKE_METER_LEVEL_DB, FAKE_METER_LEVEL_DB];
    const sounding = new Set<string>();
    const fedReturns = new Set<string>();
    if (this.playing) {
      for (const t of this.project.tracks) {
        if (t.mute || t.clips.length === 0) continue;
        sounding.add(t.id);
        for (const [rid, level] of Object.entries(t.strip.sends)) {
          if (Number.isFinite(level) && level > SEND_MIN_DB) {
            fedReturns.add(rid);
          }
        }
      }
    }
    return {
      floor_db: METER_FLOOR_DB,
      strips: [
        ...this.project.tracks.map((t) => ({
          id: t.id,
          kind: "track",
          peak_db: sounding.has(t.id) ? hot : floor,
        })),
        ...this.project.returns.map((r) => ({
          id: r.id,
          kind: "return",
          peak_db: fedReturns.has(r.id) ? hot : floor,
        })),
        {
          id: "master",
          kind: "master",
          peak_db: sounding.size > 0 ? hot : floor,
        },
      ],
    };
  }

  onChange(cb: () => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  /**
   * Test-only seeding helper: `import_audio` cannot read files in the
   * fake, so tests register a `project.audio` entry directly — the
   * same doc shape the core writes (metadata only, `derived_from`
   * null). Returns the audio id `add_audio_clip` accepts.
   */
  seedAudio(entry: {
    id?: string;
    name: string;
    sample_rate: number;
    channels: number;
    frames: number;
    hash?: string;
    /** Explicit `order` for tests; defaults to the core's
     * `next_audio_order` — one above the highest existing order. */
    order?: number;
  }): string {
    const id = entry.id ?? this.nextId();
    this.project.audio[id] = {
      id,
      hash: entry.hash ?? "0".repeat(64),
      name: entry.name,
      sample_rate: entry.sample_rate,
      channels: entry.channels,
      frames: entry.frames,
      derived_from: null,
      order: entry.order ?? this.nextAudioOrder(),
    };
    this.emit();
    return id;
  }

  /**
   * Test-only seeding helper: pushes one more take onto an audio
   * clip's take stack and activates it — what a re-record over the
   * clip's range lands in the core (the stack grows by one, `active`
   * moves to the new take). `audio` is an imported audio id from
   * `seedAudio` (the clip's current take's file by default). Returns
   * the new take's index. Not a wire command, not undoable.
   */
  seedTake(clipId: string, audio?: string): number {
    const hit = this.findClip(clipId);
    if (hit === null || hit.clip.type !== "audio_clip") {
      throw new Error(`seedTake: "${clipId}" is not an audio clip`);
    }
    const aid = audio ?? hit.clip.takes[hit.clip.active]?.audio;
    if (aid === undefined || this.project.audio[aid] === undefined) {
      throw new Error(
        `seedTake: unknown audio ${JSON.stringify(aid)} — seed one with seedAudio first`,
      );
    }
    hit.clip.takes.push({ audio: aid, src_offset_sec: 0 });
    hit.clip.active = hit.clip.takes.length - 1;
    this.emit();
    return hit.clip.active;
  }

  private nextId(): string {
    return `id${(++this.idCounter).toString(36)}`;
  }

  /** The `order` the next `project.audio` entry gets — one above the
   * highest current order, like core's `next_audio_order`. */
  private nextAudioOrder(): number {
    return (
      Object.values(this.project.audio).reduce(
        (m, a) => Math.max(m, a.order ?? 0),
        0,
      ) + 1
    );
  }

  private unknownTrackMessage(id: unknown): string {
    const known = this.project.tracks
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return known === ""
      ? `unknown track ${JSON.stringify(id)}: the project has no tracks yet. Create one first with add_track: {"kind":"instrument"}`
      : `unknown track ${JSON.stringify(id)}. Existing tracks: ${known}`;
  }

  /** `not_instrument_track_err`: a command that only works on
   * instrument tracks got an audio track — names the track and lists
   * the instrument track ids (or how to add one). */
  private notInstrumentTrackMessage(track: FakeTrack): string {
    const instruments = this.project.tracks
      .filter((t) => t.kind.type === "instrument")
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return instruments === ""
      ? `track "${track.id}" ("${track.name}") is an audio track — this command only works on instrument tracks. The project has no instrument tracks; create one with add_track: {"kind":"instrument"}`
      : `track "${track.id}" ("${track.name}") is an audio track — this command only works on instrument tracks. Instrument tracks: ${instruments}`;
  }

  /** `not_audio_track_err`: a command that needs an audio track got an
   * instrument track — names the track, states the purpose, and lists
   * the audio track ids or how to add one. */
  private notAudioTrackMessage(track: FakeTrack, purpose: string): string {
    const audioTracks = this.project.tracks
      .filter((t) => t.kind.type === "audio")
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return audioTracks === ""
      ? `track "${track.id}" ("${track.name}") is an instrument track — ${purpose}. The project has no audio tracks; create one with add_track: {"kind":"audio"}`
      : `track "${track.id}" ("${track.name}") is an instrument track — ${purpose}. Audio tracks: ${audioTracks}`;
  }

  /** `resolve_strip_target`: which strip `set_track_volume`/
   * `set_track_pan` write — `"master"` → `project.master`, a track id →
   * its strip, a return-bus id → the bus's strip. Anything else errors
   * listing every valid target kind. `label` is the commit-label name
   * (`strip_label`). */
  private stripTarget(
    id: unknown,
  ): { strip: FakeStrip; label: string } | { error: DispatchResult } {
    if (id === "master") {
      return { strip: this.project.master, label: "master" };
    }
    const track = this.project.tracks.find((t) => t.id === id);
    if (track !== undefined) {
      return { strip: track.strip, label: `"${track.name}"` };
    }
    const bus = this.project.returns.find((r) => r.id === id);
    if (bus !== undefined) {
      return { strip: bus.strip, label: `return "${bus.name}"` };
    }
    return { error: err("invalid_args", this.unknownStripMessage(id)) };
  }

  /** `unknown_strip_err`: `track` arg that is neither `"master"`, a
   * track id nor a return-bus id — lists every valid target so the
   * caller can fix the call. */
  private unknownStripMessage(target: unknown): string {
    const known = (list: { id: string; name: string }[], how: string) => {
      const ids = list.map((e) => `${e.id} ("${e.name}")`).join(", ");
      return ids === "" ? `none — create one with ${how}` : ids;
    };
    return (
      `unknown strip target ${JSON.stringify(target)} — pass a track id, "master", or a return-bus id. ` +
      `Tracks: ${known(this.project.tracks, 'add_track: {"kind":"instrument"}')}. ` +
      `Returns: ${known(this.project.returns, 'add_return: {"name":"Reverb"}')}. ` +
      `Master: "master". Example: {"track":"master","volume_db":-3}`
    );
  }

  /** `unknown_return_err`: a return-bus id not in the project —
   * lists every existing return `id ("name")`, or how to add one. */
  private unknownReturnMessage(id: unknown): string {
    const known = this.project.returns
      .map((r) => `${r.id} ("${r.name}")`)
      .join(", ");
    return known === ""
      ? `unknown return ${JSON.stringify(id)}: the project has no return buses. Add one with add_return: {"name":"Reverb"}`
      : `unknown return ${JSON.stringify(id)}. Valid returns: ${known}`;
  }

  /** `send_source_err`: `set_send`'s `track` arg named the master
   * strip or a return bus — only tracks send. Lists the track ids. */
  private sendSourceMessage(got: unknown): string {
    const tracks = this.project.tracks
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return tracks === ""
      ? `${JSON.stringify(got)} is not a track — only tracks send (returns and the master receive). The project has no tracks; create one with add_track: {"kind":"instrument"}`
      : `${JSON.stringify(got)} is not a track — only tracks send (returns and the master receive). Tracks: ${tracks}`;
  }

  /** `sidechain_source_err`: `set_compressor_sidechain`'s `source`
   * named `"master"`, a return bus or a non-string — only tracks can
   * be sidechain sources. Lists the track ids. */
  private sidechainSourceMessage(got: unknown): string {
    const tracks = this.project.tracks
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return tracks === ""
      ? `${JSON.stringify(got)} is not a track — a compressor sidechain source must be a track id, or null to clear. The project has no tracks; create one with add_track: {"kind":"instrument"}`
      : `${JSON.stringify(got)} is not a track — a compressor sidechain source must be a track id, or null to clear. Tracks: ${tracks}`;
  }

  /** `automation_track_err` in core.rs: the automation commands'
   * `track` arg named the master strip or a return bus — only tracks
   * carry lanes. Lists the track ids, like `send_source_err`. */
  private automationTrackMessage(got: unknown): string {
    const tracks = this.project.tracks
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return tracks === ""
      ? `${JSON.stringify(got)} is not a track — only tracks carry automation lanes. The project has no tracks; create one with add_track: {"kind":"instrument"}`
      : `${JSON.stringify(got)} is not a track — only tracks carry automation lanes. Tracks: ${tracks}`;
  }

  /** `unknown_lane_err` in core.rs: a lane id not on the track —
   * lists the track's lanes with their targets, or explains how to
   * add the first one. */
  private unknownLaneMessage(track: FakeTrack, lane: unknown): string {
    const known = (track.automation ?? [])
      .map((l) => `"${l.id}" (${automationTargetDesc(l.target)})`)
      .join(", ");
    return known === ""
      ? `unknown automation lane ${JSON.stringify(lane)} on track "${track.id}" — the track has no lanes. Add one with add_automation_lane: {"track":"${track.id}","target":{"kind":"volume"}}`
      : `unknown automation lane ${JSON.stringify(lane)} on track "${track.id}". Its lanes: ${known}`;
  }

  /** The shared `track` preamble of the three automation commands:
   * a track resolves, `"master"` or a return id gets
   * `automation_track_err`, anything else `unknown_track_err`. */
  private automationTrack(id: unknown): FakeTrack | { error: DispatchResult } {
    const track = this.project.tracks.find((t) => t.id === id);
    if (track !== undefined) return track;
    if (id === "master" || this.project.returns.some((r) => r.id === id)) {
      return { error: err("invalid_args", this.automationTrackMessage(id)) };
    }
    return { error: err("invalid_args", this.unknownTrackMessage(id)) };
  }

  /** `unknown_audio_err`: an audio id that is not a key of
   * `project.audio` — lists the imported file ids, or how to import. */
  private unknownAudioMessage(id: unknown): string {
    const known = Object.values(this.project.audio)
      .map((a) => `${a.id} ("${a.name}")`)
      .join(", ");
    return known === ""
      ? `unknown audio ${JSON.stringify(id)}: the project has no imported audio yet. Import a file first with import_audio: {"path":"/abs/path/to/file.wav"}`
      : `unknown audio ${JSON.stringify(id)}. Imported audio: ${known}`;
  }

  /** `audio_id_list`: the imported audio ids for error messages —
   * `id ("name")` pairs, or the import hint when the project has none. */
  private audioIdList(): string {
    const known = Object.values(this.project.audio)
      .map((a) => `${a.id} ("${a.name}")`)
      .join(", ");
    return known === ""
      ? 'none — import a file first with import_audio: {"path":"/abs/file.wav"}'
      : known;
  }

  /** `slicer_needs_audio_err`: `set_instrument` preset "slicer" with no
   * `audio` arg — the slicer needs an imported file to chop, so the
   * error lists the imported audio ids (or how to import one). */
  private slicerNeedsAudioMessage(): string {
    return `preset "slicer" needs an "audio" arg — an audio id from import_audio. Imported audio: ${this.audioIdList()}. Example: {"track":"<track_id>","preset":"slicer","audio":"<audio_id>"}`;
  }

  /** `non_slicer_track_err`: `set_slice_markers` on a track whose
   * instrument is not a slicer — names the track's actual instrument,
   * says to `set_instrument` preset "slicer" first, and lists the
   * slicer tracks that would work. */
  private nonSlicerTrackMessage(
    track: FakeTrack,
    instrument: FakeInstrument,
  ): string {
    const slicers = this.project.tracks
      .filter(
        (t) =>
          t.kind.type === "instrument" && t.kind.instrument.type === "slicer",
      )
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    const what = instrumentDesc(instrument);
    const how = `set one first with set_instrument: {"track":"${track.id}","preset":"slicer","audio":"<audio_id>"}`;
    return slicers === ""
      ? `track "${track.id}" ("${track.name}") is a ${what}, not a slicer — this command only works on slicer tracks; ${how}. The project has no slicer tracks yet`
      : `track "${track.id}" ("${track.name}") is a ${what}, not a slicer — this command only works on slicer tracks; ${how}. Slicer tracks: ${slicers}`;
  }

  /** `slicer_parts` in core.rs: resolve (track, slicer instrument) —
   * the shared `set_slice_markers`/`auto_slice`/`slicer_to_kit`
   * preamble. Unknown id → `unknown_track_err`, a non-instrument track
   * → `not_instrument_track_err`, another instrument →
   * `non_slicer_track_err`. */
  private slicerParts(
    id: unknown,
  ):
    | { track: FakeInstrumentTrack; instrument: FakeSlicer }
    | { error: DispatchResult } {
    const track = this.project.tracks.find((t) => t.id === id);
    if (!track) {
      return { error: err("invalid_args", this.unknownTrackMessage(id)) };
    }
    if (track.kind.type !== "instrument") {
      return {
        error: err("invalid_args", this.notInstrumentTrackMessage(track)),
      };
    }
    const instrument = track.kind.instrument;
    if (instrument.type !== "slicer") {
      return {
        error: err(
          "invalid_args",
          this.nonSlicerTrackMessage(track, instrument),
        ),
      };
    }
    // `track` stays the project's track object — the cast only labels
    // the narrowing the checks above proved.
    return { track: track as FakeInstrumentTrack, instrument };
  }

  /** `slicer_audio_file` in core.rs: the slicer's file in
   * `project.audio` — the shared dangling-id error naming the track
   * and the `set_instrument` fix. */
  private slicerAudioFile(
    track: FakeTrack,
    instrument: FakeSlicer,
  ): FakeAudioFile | { error: DispatchResult } {
    const file = this.project.audio[instrument.audio];
    if (file === undefined) {
      return {
        error: err(
          "invalid_args",
          `the slicer on track "${track.id}" references audio "${instrument.audio}", which is not in project.audio — re-set it with set_instrument: {"track":"${track.id}","preset":"slicer","audio":"<audio_id>"}. Imported audio: ${this.audioIdList()}`,
        ),
      };
    }
    return file;
  }

  /** `set_slice_markers`'s validate + write once `slicer_parts` has
   * resolved: markers must be ≥1 finite numbers ≥ 0, below the audio
   * duration, strictly increasing as given (the caller sorts), and
   * within the root-key marker cap. A same-markers set is a no-op:
   * `changed:false`. One commit, one undo step. `auto_slice` hands its
   * computed list through here, like core. */
  private applySliceMarkers(
    track: FakeTrack,
    instrument: FakeSlicer,
    markersRaw: unknown,
  ): DispatchResult {
    const markers = markersRaw;
    if (!Array.isArray(markers)) {
      return err(
        "invalid_args",
        `markers_sec must be an array of slice start times in seconds, sorted ascending (got ${JSON.stringify(markers)}). Example: {"track":"${track.id}","markers_sec":[0.0, 0.5]}`,
      );
    }
    if (markers.length === 0) {
      return err(
        "invalid_args",
        `markers_sec must hold at least one slice start — an empty list would leave zero slices. Example: {"track":"${track.id}","markers_sec":[0.0]}`,
      );
    }
    const max = slicerMaxMarkers(instrument.root_key);
    if (markers.length > max) {
      return err(
        "invalid_args",
        `markers_sec holds ${markers.length} markers but this slicer takes at most ${max} (slice i plays at root_key ${instrument.root_key} + i, which must stay ≤ 127, capped at ${SLICER_MAX_MARKERS} slices). Send fewer markers`,
      );
    }
    const file = this.slicerAudioFile(track, instrument);
    if ("error" in file) return file.error;
    const dur = file.frames / file.sample_rate;
    for (let i = 0; i < markers.length; i++) {
      const m = markers[i] as unknown;
      if (typeof m !== "number" || !Number.isFinite(m) || m < 0 || m >= dur) {
        return err(
          "invalid_args",
          `markers_sec[${i}] must be a finite number ≥ 0 and below the audio duration ${dur.toFixed(3)}s (got ${JSON.stringify(m)}). Example: {"track":"${track.id}","markers_sec":[0.0]}`,
        );
      }
    }
    for (let i = 1; i < markers.length; i++) {
      if ((markers[i] as number) <= (markers[i - 1] as number)) {
        return err(
          "invalid_args",
          `markers_sec must be strictly increasing — sort ascending and remove duplicates (got ${JSON.stringify(markers)})`,
        );
      }
    }
    if (
      markers.length === instrument.markers_sec.length &&
      markers.every((m, i) => m === instrument.markers_sec[i])
    ) {
      return ok(
        {
          track_id: track.id,
          markers_sec: markers,
          slices: markers.length,
        },
        false,
      );
    }
    this.commit();
    instrument.markers_sec = markers.map((m) => m as number);
    this.pendingLabel = `Set ${markers.length} slice markers on "${track.name}"`;
    return ok(
      {
        track_id: track.id,
        markers_sec: instrument.markers_sec,
        slices: instrument.markers_sec.length,
      },
      true,
    );
  }

  /** `unknown_section_err`: a section id that is not in the
   * materialized project — lists every section id + name. */
  private unknownSectionMessage(id: unknown): string {
    const known = this.project.sections
      .map((s) => `${s.id} ("${s.name}")`)
      .join(", ");
    return known === ""
      ? `unknown section ${JSON.stringify(id)}: the project has no sections yet. Create one first with add_section: {"name":"Verse","start":0,"end":15360}`
      : `unknown section ${JSON.stringify(id)}. Existing sections: ${known}`;
  }

  /** Keep `project.sections` sorted like materialize's `read_sections`
   * (start, then end, then id). */
  private sortSections(): void {
    this.project.sections.sort(
      (a, b) =>
        a.start - b.start ||
        a.end - b.end ||
        (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
    );
  }

  private unknownPatternMessage(id: unknown): string {
    const known = Object.values(this.project.patterns)
      .map((p) => `${p.id} ("${p.name}")`)
      .join(", ");
    return known === ""
      ? `unknown pattern ${JSON.stringify(id)}: the project has no patterns yet. Create one first with create_pattern: {"track":"<track_id>"}`
      : `unknown pattern ${JSON.stringify(id)}. Existing patterns: ${known}`;
  }

  /** `track_slot_list`: this track's slots, for slot errors. */
  private trackSlotList(trackId: string): string {
    const slots = Object.values(this.project.slots).filter(
      (s) => s.track === trackId,
    );
    if (slots.length === 0) {
      return `Track "${trackId}" has no slots; create one with create_pattern: {"track":"${trackId}"}`;
    }
    return `Slots on track "${trackId}": ${slots.map((s) => s.id).join(", ")}`;
  }

  /** `wrong_track_slot_err`: the slot doesn't belong to this track —
   * unknown slots land here too, same as the core. */
  private wrongTrackSlotMessage(trackId: string, slot: string): string {
    return `slot "${slot}" does not belong to track "${trackId}". ${this.trackSlotList(trackId)}`;
  }

  /** `unknown_slot_err`: a slot id that is not a key of `project.slots`
   * — lists every slot id + its track, or how to create one. */
  private unknownSlotMessage(id: unknown): string {
    const known = Object.values(this.project.slots)
      .map((s) => `${s.id} (track "${s.track}")`)
      .join(", ");
    return known === ""
      ? `unknown slot ${JSON.stringify(id)}: the project has no slots yet. Create one first with create_pattern: {"track":"<track_id>"}`
      : `unknown slot ${JSON.stringify(id)}. Existing slots: ${known}`;
  }

  /** `resolve_slot`: the slot a `slot`/`clip` argument pair points at —
   * exactly one must be given; a pattern clip resolves to its slot, an
   * audio clip's alternatives are takes, not slot variants. */
  private resolveSlot(slot: unknown, clip: unknown): FakeSlot | DispatchResult {
    const hasSlot = slot !== undefined && slot !== null;
    const hasClip = clip !== undefined && clip !== null;
    if (hasSlot === hasClip) {
      return err(
        "invalid_args",
        'pass exactly one of slot or clip. Example: {"slot":"<slot_id>"} or {"clip":"<clip_id>"}',
      );
    }
    if (hasClip) {
      const hit = this.resolveClip(clip);
      if (!("clip" in hit)) return hit;
      if (hit.clip.type !== "pattern_clip") {
        return err(
          "invalid_args",
          'audio clip alternatives are takes, not slot variants — use set_active_take: {"clip":"<clip_id>","take":<index>}. Pass a pattern clip or a slot id',
        );
      }
      const s = this.project.slots[hit.clip.slot];
      if (s === undefined) {
        return err(
          "invalid_args",
          `clip "${hit.clip.id}" references slot "${hit.clip.slot}", which is not in the project`,
        );
      }
      return s;
    }
    const s = this.project.slots[slot as string];
    return s ?? err("invalid_args", this.unknownSlotMessage(slot));
  }

  /** `default_clip_len`: the passed pattern's length, else the slot's
   * active variant's length (1 when neither resolves). */
  private defaultClipLen(slotId: string, patternId?: string): number {
    if (
      patternId !== undefined &&
      this.project.patterns[patternId] !== undefined
    ) {
      return this.project.patterns[patternId].length_ticks;
    }
    const slot = this.project.slots[slotId];
    const pid = slot?.variants[slot?.active ?? 0];
    return pid !== undefined
      ? (this.project.patterns[pid]?.length_ticks ?? 1)
      : 1;
  }

  /** `clip_groups`: the valid clip ids per track for error messages —
   * or guidance to create one when the project has none. */
  private clipGroups(): string {
    const groups = this.project.tracks
      .filter((t) => t.clips.length > 0)
      .map(
        (t) =>
          `track "${t.id}" ("${t.name}"): ${t.clips.map((c) => c.id).join(", ")}`,
      )
      .join(" · ");
    return groups === ""
      ? 'the project has no clips; place one with add_pattern_clip: {"track":"<track_id>","slot":"<slot_id>","start":0}'
      : `Clips by track: ${groups}`;
  }

  /** `find_clip`: `(track, clip)` for a clip id — clip ids are unique
   * across tracks. */
  private findClip(id: unknown): { track: FakeTrack; clip: FakeClip } | null {
    if (typeof id !== "string") return null;
    for (const track of this.project.tracks) {
      const clip = track.clips.find((c) => c.id === id);
      if (clip !== undefined) return { track, clip };
    }
    return null;
  }

  /** `resolve_clip`: one clip id to `(track, clip)` — unknown ids list
   * the valid clip ids grouped by track. */
  private resolveClip(
    id: unknown,
  ): { track: FakeTrack; clip: FakeClip } | DispatchResult {
    const hit = this.findClip(id);
    if (hit === null) {
      return err(
        "invalid_args",
        `unknown clip ids ${JSON.stringify([id])}. ${this.clipGroups()}`,
      );
    }
    return hit;
  }

  /** `resolve_clips`: every id to `(track, clip)` in input order — an
   * unknown id rejects the whole call; a repeated id resolves twice. */
  /** `move_clips` / `duplicate_clips` `track` (core `plan_dest`): kind
   * check, then the slot each incoming pattern clip plays there — its own
   * slot re-pointed when `moving` takes every clip of it along, else a
   * fork. `apply` writes the slots after `commit()`. */
  private planDest(
    targets: { track: FakeTrack; clip: FakeClip }[],
    id: unknown,
    moving: boolean,
  ):
    | { dest: FakeTrack; slotFor: Map<string, string>; apply: () => void }
    | { error: DispatchResult } {
    const dest = this.project.tracks.find((t) => t.id === id);
    if (dest === undefined) {
      return { error: err("invalid_args", this.unknownTrackMessage(id)) };
    }
    const destAudio = dest.kind.type === "audio";
    const moved = new Set(targets.map((t) => t.clip.id));
    const slotFor = new Map<string, string>();
    const writes: (() => void)[] = [];
    for (const { track, clip } of targets) {
      const isAudio = clip.type === "audio_clip";
      if (isAudio !== destAudio) {
        const [kind, want] = isAudio
          ? ["an audio", "audio"]
          : ["a pattern", "instrument"];
        const ok = this.project.tracks
          .filter((t) => (t.kind.type === "audio") === isAudio)
          .map((t) => `${t.id} ("${t.name}")`);
        return {
          error: err(
            "invalid_args",
            `clip "${clip.id}" is ${kind} clip and track "${dest.id}" ("${dest.name}") is not an ${want} track. ${want} tracks: ${ok.length ? ok.join(", ") : "none"}`,
          ),
        };
      }
      if (clip.type !== "pattern_clip" || track.id === dest.id) continue;
      if (slotFor.has(clip.slot)) continue;
      const slot = this.project.slots[clip.slot];
      if (slot === undefined) continue;
      const whole = this.project.tracks
        .flatMap((t) => t.clips)
        .every(
          (o) =>
            o.type !== "pattern_clip" || o.slot !== clip.slot || moved.has(o.id),
        );
      if (moving && whole) {
        slotFor.set(clip.slot, clip.slot);
        writes.push(() => (slot.track = dest.id));
        continue;
      }
      const copies = slot.variants.map((v) => {
        const copy = clone(this.project.patterns[v]);
        copy.id = this.nextId();
        const perf: Record<string, unknown> = {};
        copy.notes = copy.notes.map((n) => {
          const nid = this.nextId();
          if (copy.performance?.notes[n.id] !== undefined) {
            perf[nid] = copy.performance.notes[n.id];
          }
          return { ...n, id: nid };
        });
        if (copy.performance) copy.performance.notes = perf;
        return copy;
      });
      const slotId = this.nextId();
      slotFor.set(clip.slot, slotId);
      writes.push(() => {
        for (const p of copies) this.project.patterns[p.id] = p;
        this.project.slots[slotId] = {
          id: slotId,
          track: dest.id,
          variants: copies.map((p) => p.id),
          active: slot.active,
          keeper: slot.keeper,
        };
      });
    }
    return { dest, slotFor, apply: () => writes.forEach((w) => w()) };
  }

  private resolveClips(
    ids: unknown,
    field: string,
  ): { track: FakeTrack; clip: FakeClip }[] | DispatchResult {
    if (!Array.isArray(ids)) {
      return err(
        "invalid_args",
        `${field} must be an array of clip ids (got ${JSON.stringify(ids)}). Example: {"${field}":["<clip_id>"]}`,
      );
    }
    if (ids.length === 0) {
      return err(
        "invalid_args",
        `${field} must contain at least one clip id. ${this.clipGroups()}`,
      );
    }
    const out: { track: FakeTrack; clip: FakeClip }[] = [];
    const missing: unknown[] = [];
    for (const id of ids) {
      const hit = this.findClip(id);
      if (hit !== null) out.push(hit);
      else missing.push(id);
    }
    if (missing.length > 0) {
      return err(
        "invalid_args",
        `unknown clip ids ${JSON.stringify(missing)}. ${this.clipGroups()}`,
      );
    }
    return out;
  }

  /** `audio_clip_groups`: the valid AUDIO clip ids per track for error
   * messages — `set_clip_gain`/`set_clip_fades` apply to them only. */
  private audioClipGroups(): string {
    const groups = this.project.tracks
      .filter((t) => t.clips.some((c) => c.type === "audio_clip"))
      .map(
        (t) =>
          `track "${t.id}" ("${t.name}"): ${t.clips
            .filter((c) => c.type === "audio_clip")
            .map((c) => c.id)
            .join(", ")}`,
      )
      .join(" · ");
    return groups === ""
      ? 'the project has no audio clips; place one with add_audio_clip: {"track":"<audio_track_id>","audio":"<audio_id>","start":0}'
      : `Audio clips by track: ${groups}`;
  }

  /** `resolve_audio_clip`: one clip id to `(track, clip)` for the
   * audio-clip-only commands — an unknown id lists the valid audio clip
   * ids, a pattern clip errors saying so. */
  private resolveAudioClip(
    id: unknown,
  ): { track: FakeTrack; clip: FakeAudioClip } | DispatchResult {
    const hit = this.findClip(id);
    if (hit === null) {
      return err(
        "invalid_args",
        `unknown audio clip id ${JSON.stringify(id)}. ${this.audioClipGroups()}`,
      );
    }
    if (hit.clip.type !== "audio_clip") {
      return err(
        "invalid_args",
        `clip ${JSON.stringify(id)} is a pattern clip — this command applies to audio clips only. ${this.audioClipGroups()}`,
      );
    }
    return { track: hit.track, clip: hit.clip };
  }

  /** `resolve_audio_clips`: every id to `(track, clip)` in input order
   * — the `normalize_clips`/`strip_silence` resolver. An empty list, a
   * pattern clip and an unknown id all reject the whole call before
   * anything is written; repeated ids resolve once. */
  private resolveAudioClips(
    ids: unknown,
  ): { track: FakeTrack; clip: FakeAudioClip }[] | DispatchResult {
    if (!Array.isArray(ids)) {
      return err(
        "invalid_args",
        `ids must be an array of clip ids (got ${JSON.stringify(ids)}). Example: {"ids":["<clip_id>"]}`,
      );
    }
    if (ids.length === 0) {
      return err(
        "invalid_args",
        `ids must contain at least one clip id. ${this.audioClipGroups()}`,
      );
    }
    const seen = new Set<string>();
    const out: { track: FakeTrack; clip: FakeAudioClip }[] = [];
    const missing: unknown[] = [];
    for (const id of ids) {
      const hit = this.findClip(id);
      if (hit === null) {
        missing.push(id);
      } else if (hit.clip.type !== "audio_clip") {
        return err(
          "invalid_args",
          `clip ${JSON.stringify(id)} is a pattern clip — this command applies to audio clips only. ${this.audioClipGroups()}`,
        );
      } else if (!seen.has(hit.clip.id)) {
        seen.add(hit.clip.id);
        out.push({ track: hit.track, clip: hit.clip });
      }
    }
    if (missing.length > 0) {
      return err(
        "invalid_args",
        `unknown audio clip ids ${JSON.stringify(missing)}. ${this.audioClipGroups()}`,
      );
    }
    return out;
  }

  /** `clip_pattern_len`: the clip's slot's active variant's length —
   * the loop `offset` wraps into; null when it doesn't resolve or the
   * clip is an audio clip (audio clips have no slot). */
  private clipPatternLen(clip: FakeClip): number | null {
    if (clip.type !== "pattern_clip") return null;
    const slot = this.project.slots[clip.slot];
    if (slot === undefined) return null;
    const pid = slot.variants[slot.active];
    if (pid === undefined) return null;
    return this.project.patterns[pid]?.length_ticks ?? null;
  }

  private requirePattern(id: unknown): FakePattern | DispatchResult {
    const pattern =
      typeof id === "string" ? this.project.patterns[id] : undefined;
    return pattern ?? err("invalid_args", this.unknownPatternMessage(id));
  }

  /** The track's kit pads, or the `non_kit_track_err` the core gives
   * when a pad command hits a synth/melodic-sampler track — or the
   * `not_instrument_track_err` an audio track gets. */
  private kitPads(track: FakeTrack): FakePad[] | DispatchResult {
    if (track.kind.type !== "instrument") {
      return err("invalid_args", this.notInstrumentTrackMessage(track));
    }
    const instrument = track.kind.instrument;
    if (instrument.type === "sampler" && instrument.mode.type === "kit") {
      return instrument.mode.pads;
    }
    const kits = this.project.tracks
      .filter(
        (t) =>
          t.kind.type === "instrument" && isKitInstrument(t.kind.instrument),
      )
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    const what = instrumentDesc(instrument);
    return err(
      "invalid_args",
      kits === ""
        ? `track "${track.id}" ("${track.name}") is a ${what}, not a kit sampler — this command only works on kit tracks. The project has no kit tracks; create one with add_track: {"kind":"instrument","instrument_preset":"starter_kit"}`
        : `track "${track.id}" ("${track.name}") is a ${what}, not a kit sampler — this command only works on kit tracks. Kit tracks: ${kits}`,
    );
  }

  /** `capture_source` (core.rs): the `audio`|`record_bars` check
   * `hum_to_notes`/`beatbox_to_pattern` share — exactly one of the
   * two, `record_bars` 1–CAPTURE_RECORD_BARS_MAX, `audio` a known
   * project.audio id. Runs before the track-kind check, like
   * `validate_*`. Returns the error result, or null when the source
   * is valid. */
  private captureSource(
    cmdName: string,
    audio: unknown,
    recordBars: unknown,
  ): DispatchResult | null {
    const hasAudio = audio !== undefined && audio !== null;
    const hasBars = recordBars !== undefined && recordBars !== null;
    if (hasAudio === hasBars) {
      return err(
        "invalid_args",
        hasAudio
          ? `${cmdName} takes exactly one of \`audio\` or \`record_bars\`, not both — drop one: \`audio\` transcribes an imported file, \`record_bars\` records 1–${CAPTURE_RECORD_BARS_MAX} bars from the input`
          : `${cmdName} needs one of \`audio\` (an id from get_context → project.audio) or \`record_bars\` (1–${CAPTURE_RECORD_BARS_MAX} bars to record from the input)`,
      );
    }
    if (hasBars) {
      if (
        typeof recordBars !== "number" ||
        !Number.isInteger(recordBars) ||
        recordBars < 1 ||
        recordBars > CAPTURE_RECORD_BARS_MAX
      ) {
        return err(
          "invalid_args",
          `record_bars must be between 1 and ${CAPTURE_RECORD_BARS_MAX} (got ${JSON.stringify(recordBars)}). Example: {"track":"TRACK_ID","record_bars":4}`,
        );
      }
      return null;
    }
    // The fake holds no blobs: every seeded project.audio id counts
    // as synced (core adds `audio_not_synced` while a blob fetches).
    if (this.project.audio[audio as string] === undefined) {
      return err("invalid_args", this.unknownAudioMessage(audio));
    }
    return null;
  }

  /** The busy check a `record_bars` take runs before starting its job:
   * none while `start_recording`'s take runs, and one capture at a
   * time (the take rolls the transport off the same input). The
   * refusals mirror the host's wording, naming the job to poll or
   * cancel. */
  private captureBusy(): DispatchResult | null {
    if (this.recording !== null) {
      return err(
        "recording_in_progress",
        "a recording is in progress — stop it with stop_recording, then retry the call",
      );
    }
    const running = this.runningCapture();
    if (running !== undefined) {
      return err(
        "recording_in_progress",
        `a record_bars take is already running as "${running.id}": poll it with job_status or end it with cancel_job {"job_id":"${running.id}"} or stop, then retry`,
      );
    }
    return null;
  }

  /** A running capture take, if any — `start_recording`, the
   * transport `stop` and the doc swaps all look at the same table. */
  private runningCapture(): FakeCaptureJob | undefined {
    return [...this.jobs.values()].find(
      (j): j is FakeCaptureJob =>
        j.kind !== "split_stems" && j.state === "running",
    );
  }

  /** `restore_capture_transport`: a take that started playback hands
   * the transport back stopped + rewound to where it rolled from; a
   * take armed mid-play leaves it alone. */
  private restoreCaptureTransport(job: FakeCaptureJob): void {
    if (job.wasPlaying) return;
    this.playing = false;
    this.playheadTicks = job.startTick;
  }

  /** `end_capture`: end a running take WITHOUT landing — the
   * transport goes back like a finish and the job parks with `state`/
   * `error` for `job_status` to keep reporting. `cancel_job` and the
   * transport `stop` park it cancelled; a doc swap parks it error —
   * the take belonged to the project it armed on. */
  private endCaptureJob(
    job: FakeCaptureJob,
    state: "cancelled" | "error",
    error: string | null,
  ): void {
    this.restoreCaptureTransport(job);
    job.state = state;
    job.error = error;
  }

  /** A running take belongs to the project it armed on — every doc
   * swap (new_project/open_project/switch_branch/join) ends it with
   * error first; the parked record is what `job_status` reports. */
  private endTakeForDocSwap(): void {
    const take = this.runningCapture();
    if (take === undefined) return;
    this.endCaptureJob(
      take,
      "error",
      "the project changed while the take was recording — nothing landed; retry the call on the new project",
    );
  }

  /** `melodic_track` + `non_melodic_track_err` (core.rs): the id must
   * resolve to a melodic instrument track — a synth, melodic sampler
   * or slicer. Unknown ids list all tracks; a kit or audio track
   * errors naming what it is and listing the melodic ids + kinds. */
  private melodicTrack(id: unknown): FakeTrack | DispatchResult {
    const track = this.project.tracks.find((t) => t.id === id);
    if (track === undefined) {
      return err("invalid_args", this.unknownTrackMessage(id));
    }
    if (
      track.kind.type === "instrument" &&
      !isKitInstrument(track.kind.instrument)
    ) {
      return track;
    }
    const melodic = this.project.tracks
      .filter(
        (t): t is FakeInstrumentTrack =>
          t.kind.type === "instrument" && !isKitInstrument(t.kind.instrument),
      )
      .map((t) => `${t.id} ("${t.name}", ${instrumentDesc(t.kind.instrument)})`)
      .join(", ");
    const what =
      track.kind.type === "audio"
        ? "an audio track"
        : `a ${instrumentDesc(track.kind.instrument)} track`;
    return err(
      "invalid_args",
      melodic === ""
        ? `track "${track.id}" ("${track.name}") is ${what} — hum_to_notes works on melodic instrument tracks (synth, melodic sampler, slicer). The project has none; create one with add_track: {"kind":"instrument","instrument_preset":"synth_basic"}`
        : `track "${track.id}" ("${track.name}") is ${what} — hum_to_notes works on melodic instrument tracks (synth, melodic sampler, slicer). Melodic tracks: ${melodic}`,
    );
  }

  /** `kit_track_for` + `not_kit_track_err` (core.rs): the id must
   * resolve to a kit-sampler track — unknown ids list all tracks,
   * any other kind names what the track is and lists the kit ids. */
  private kitTrackFor(
    id: unknown,
  ): { track: FakeTrack; pads: FakePad[] } | DispatchResult {
    const track = this.project.tracks.find((t) => t.id === id);
    if (track === undefined) {
      return err("invalid_args", this.unknownTrackMessage(id));
    }
    const instrument =
      track.kind.type === "instrument" ? track.kind.instrument : undefined;
    if (instrument?.type === "sampler" && instrument.mode.type === "kit") {
      return { track, pads: instrument.mode.pads };
    }
    const kits = this.project.tracks
      .filter(
        (t) =>
          t.kind.type === "instrument" && isKitInstrument(t.kind.instrument),
      )
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    const what =
      instrument === undefined
        ? "an audio track"
        : `a ${instrumentDesc(instrument)} track`;
    return err(
      "invalid_args",
      kits === ""
        ? `track "${track.id}" ("${track.name}") is ${what} — beatbox_to_pattern works on kit tracks. The project has no kit tracks; create one with add_track: {"kind":"instrument","instrument_preset":"starter_kit"}`
        : `track "${track.id}" ("${track.name}") is ${what} — beatbox_to_pattern works on kit tracks. Kit tracks: ${kits}`,
    );
  }

  /** `land_capture` (core.rs): quantized take notes become a fresh
   * pattern landing as the NEW active alternative in the slot of
   * `track`'s earliest pattern clip — or, with no clip, in a fresh
   * slot plus a pattern clip at tick 0. The pattern runs at least
   * the slot's current length and covers the notes' end rounded up
   * to whole bars (the PATTERN_LEN_MAX cap can't trigger: the fake's
   * take is one bar). ONE commit, one undo step via `pendingLabel`.
   * Returns `{pattern_id}`. */
  private landCapture(
    track: FakeTrack,
    notes: FakeNote[],
    kind: "hum" | "beatbox",
  ): DispatchResult {
    // Only a pattern clip whose slot resolves to this track counts.
    let slot: FakeSlot | undefined;
    let earliest = Number.POSITIVE_INFINITY;
    for (const c of track.clips) {
      if (c.type !== "pattern_clip" || c.start >= earliest) continue;
      const s = this.project.slots[c.slot];
      if (s !== undefined && s.track === track.id) {
        earliest = c.start;
        slot = s;
      }
    }
    const notesEnd = notes.reduce((m, n) => Math.max(m, n.start + n.len), 0);
    const needLen = Math.ceil(notesEnd / BAR_TICKS) * BAR_TICKS;
    const name = numberedName(
      new Set(Object.values(this.project.patterns).map((p) => p.name)),
      kind === "hum" ? "Hum" : "Beatbox",
    );
    for (const n of notes) n.id = this.nextId();
    const pattern_id = this.nextId();
    const tooLong = (): DispatchResult =>
      err(
        "invalid_args",
        `the take's notes run to ${needLen / BAR_TICKS} bars — past the ${PATTERN_LEN_MAX / BAR_TICKS}-bar pattern cap. Pass a shorter audio (or fewer record_bars) so the result fits`,
      );
    if (slot !== undefined) {
      // Materialize guarantees a non-empty `variants` and a
      // resolvable active pattern — stay defensive anyway.
      const active = this.project.patterns[slot.variants[slot.active]];
      const length = Math.max(active?.length_ticks ?? 0, needLen);
      if (length > PATTERN_LEN_MAX) return tooLong();
      const index = slot.variants.length;
      this.pendingLabel =
        kind === "hum" ? "Hum to notes" : "Beatbox to pattern";
      this.commit();
      const newPat: FakePattern =
        active !== undefined
          ? clone(active)
          : {
              id: pattern_id,
              name,
              length_ticks: length,
              swing: 0,
              row_lengths: {},
              notes: [],
              origin: { type: "manual" },
            };
      newPat.id = pattern_id;
      newPat.name = name;
      newPat.length_ticks = length;
      newPat.notes = notes;
      newPat.origin = { type: kind };
      this.project.patterns[pattern_id] = newPat;
      slot.variants.push(pattern_id);
      slot.active = index;
      return ok({ pattern_id }, true);
    }
    const length = Math.max(BAR_TICKS /* DEFAULT_PATTERN_LEN */, needLen);
    if (length > PATTERN_LEN_MAX) return tooLong();
    const slot_id = this.nextId();
    const clip_id = this.nextId();
    this.pendingLabel = kind === "hum" ? "Hum to notes" : "Beatbox to pattern";
    this.commit();
    this.project.patterns[pattern_id] = {
      id: pattern_id,
      name,
      length_ticks: length,
      swing: 0,
      row_lengths: {},
      notes,
      origin: { type: kind },
    };
    this.project.slots[slot_id] = {
      id: slot_id,
      track: track.id,
      variants: [pattern_id],
      active: 0,
      keeper: null,
    };
    track.clips.push({
      type: "pattern_clip",
      id: clip_id,
      slot: slot_id,
      start: 0,
      len: length,
      offset: 0,
      muted: false,
    });
    return ok({ pattern_id }, true);
  }

  /** `unknown_kit_track_err`: a pad command got an id that is no track
   * — lists the kit-sampler track ids (or how to add one). */
  private unknownKitTrackMessage(id: unknown): string {
    if (this.project.tracks.length === 0) {
      return `unknown kit-sampler track ${JSON.stringify(id)}: the project has no tracks yet. Create one first with add_track: {"kind":"instrument"}`;
    }
    const kits = this.project.tracks
      .filter(
        (t) =>
          t.kind.type === "instrument" && isKitInstrument(t.kind.instrument),
      )
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return kits === ""
      ? `unknown kit-sampler track ${JSON.stringify(id)}: the project has no kit tracks. Create one with add_track: {"kind":"instrument","instrument_preset":"starter_kit"}`
      : `unknown kit-sampler track ${JSON.stringify(id)}. Kit tracks: ${kits}`;
  }

  /** `unknown_pad_err`: a pad id not on this kit — lists the kit's
   * pads with keys and samples (or how to add the first pad). */
  private unknownPadMessage(
    trackId: string,
    pads: FakePad[],
    pad: unknown,
  ): string {
    const known = pads
      .map((p) => `${p.id} (key ${p.key}, ${JSON.stringify(p.sample)})`)
      .join(", ");
    return known === ""
      ? `unknown pad ${JSON.stringify(pad)} on track "${trackId}": the kit has no pads. Add one with add_pad: {"track":"${trackId}","key":60,"sample":"kit:kick"}`
      : `unknown pad ${JSON.stringify(pad)} on track "${trackId}". Pads on this kit: ${known}`;
  }

  /** `duplicate_pad_key_err`: the error text or null when `key` is
   * free on the kit — `exclude` skips the pad being updated so keeping
   * its own key is not a conflict. */
  private duplicatePadKeyError(
    track: FakeTrack,
    pads: FakePad[],
    key: number,
    exclude?: string,
  ): string | null {
    const owner = pads.find((p) => p.key === key && p.id !== exclude);
    if (owner === undefined) return null;
    const used = pads.map((p) => p.key).join(", ");
    return `key ${key} is already used by pad "${owner.id}" on track "${track.id}". Used keys: ${used}. To change that pad use update_pad: {"track":"${track.id}","pad":"${owner.id}","key":<new key>}`;
  }

  /** `kit_track_param_err`: `set_instrument_param` on a kit points at
   * `update_pad` and lists the tracks that would work. */
  private kitTrackParamMessage(track: FakeTrack): string {
    const workable = this.project.tracks
      .filter((t) => {
        if (t.kind.type !== "instrument") return false;
        const i = t.kind.instrument;
        return (
          i.type === "synth" ||
          (i.type === "sampler" && i.mode.type === "melodic")
        );
      })
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    const how = `kit params are per pad, changed with update_pad: {"track":"${track.id}","pad":"<pad_id>","<field>":<value>} (list_param_descriptors with "pad" describes them)`;
    return workable === ""
      ? `track "${track.id}" ("${track.name}") is a kit sampler — ${how}. The project has no synth or melodic-sampler tracks; add one with add_track: {"kind":"instrument","instrument_preset":"synth_basic"}`
      : `track "${track.id}" ("${track.name}") is a kit sampler — ${how}. Synth/melodic tracks: ${workable}`;
  }

  /** Build a track's instrument from a preset body, like
   * `write_instrument_body`: kit pads get fresh ids, a synth stores the
   * materialized map (descriptor defaults + the preset's overrides), a
   * slicer starts with one marker at 0 on `SLICER_ROOT_DEFAULT`.
   * `slicerAudio` is the imported audio id `set_instrument` already
   * validated — a slicer body without one is a bug and throws, like
   * the core's `ArgErr`. */
  private buildInstrument(
    body: FakePresetBody,
    slicerAudio?: string,
  ): FakeInstrument {
    if (body.type === "kit") {
      const pads: FakePad[] = body.rows.map(([key, sample, choke]) => ({
        id: this.nextId(),
        key,
        sample: `kit:${sample}`,
        gain_db: 0,
        pan: 0,
        pitch: 0,
        start: 0,
        end: 1,
        attack_ms: 0,
        decay_ms: 0,
        sustain: 1,
        release_ms: 5,
        choke,
        mode: "one_shot",
        mute: false,
        solo: false,
      }));
      return { type: "sampler", mode: { type: "kit", pads } };
    }
    if (body.type === "synth") {
      const params: Record<string, number> = {};
      for (const d of SYNTH_PARAMS) params[d.id] = d.default;
      for (const [id, v] of body.params) params[id] = v;
      return { type: "synth", params };
    }
    if (body.type === "slicer") {
      if (slicerAudio === undefined) {
        throw new Error("slicer preset requires an audio id");
      }
      return {
        type: "slicer",
        audio: slicerAudio,
        markers_sec: [0],
        root_key: SLICER_ROOT_DEFAULT,
        params: {},
      };
    }
    return {
      type: "sampler",
      mode: { type: "melodic", sample: body.sample, root: body.root },
    };
  }

  /** `list_instruments_and_presets`: the preset table grouped by kind. */
  private instrumentsAndPresets(): unknown {
    const kinds: string[] = [];
    const byKind = new Map<string, Record<string, unknown>[]>();
    for (const p of INSTRUMENT_PRESETS) {
      let rows = byKind.get(p.kind);
      if (rows === undefined) {
        rows = [];
        byKind.set(p.kind, rows);
        kinds.push(p.kind);
      }
      const row: Record<string, unknown> = { id: p.id, name: p.name };
      if (p.body.type === "kit") row.pads = p.body.rows.length;
      rows.push(row);
    }
    return {
      instruments: kinds.map((kind) => ({
        kind,
        presets: byKind.get(kind),
      })),
    };
  }

  /** `list_param_descriptors`: kit → the update_pad fields, synth → the
   * param registry, melodic sampler → sample + root. Throws on invalid
   * args (queries reject), like the core. */
  private paramDescriptors(args: Record<string, unknown>): unknown {
    const track = this.project.tracks.find((t) => t.id === args.track);
    if (!track) {
      throw new Error(this.unknownTrackMessage(args.track));
    }
    if (track.kind.type !== "instrument") {
      throw new Error(this.notInstrumentTrackMessage(track));
    }
    const instrument = track.kind.instrument;
    if (instrument.type === "sampler" && instrument.mode.type === "kit") {
      const pads = instrument.mode.pads;
      if (
        typeof args.pad === "string" &&
        !pads.some((p) => p.id === args.pad)
      ) {
        const known = pads
          .map((p) => `${p.id} (key ${p.key}, ${JSON.stringify(p.sample)})`)
          .join(", ");
        throw new Error(
          known === ""
            ? `unknown pad ${JSON.stringify(args.pad)} on track "${track.id}": the kit has no pads. Add one with add_pad: {"track":"${track.id}","key":60,"sample":"kit:kick"}`
            : `unknown pad ${JSON.stringify(args.pad)} on track "${track.id}". Pads on this kit: ${known}`,
        );
      }
      return { params: padParamDescriptors() };
    }
    if (args.pad !== undefined && args.pad !== null) {
      throw new Error(
        `"pad" only applies to kit tracks — track "${track.id}" ("${track.name}") is a ${instrumentDesc(instrument)}; omit "pad"`,
      );
    }
    return {
      params:
        instrument.type === "synth"
          ? synthParamDescriptors(instrument.params)
          : // No registered slicer params yet — slices are set with
            // set_slice_markers, like core's empty list.
            instrument.type === "slicer"
            ? []
            : melodicParamDescriptors(),
    };
  }

  private apply(cmd: unknown, opts?: DispatchOptions): DispatchResult {
    if (!isWire(cmd, "cmd")) {
      return err(
        "invalid_args",
        `command must look like {"cmd":"<name>","args":{...}}. Valid commands: ${COMMANDS}`,
      );
    }
    const args = (cmd.args ?? {}) as Record<string, unknown>;

    switch (cmd.cmd) {
      case "set_tempo": {
        const bpm = args.bpm;
        if (
          typeof bpm !== "number" ||
          !Number.isFinite(bpm) ||
          bpm < TEMPO_MIN ||
          bpm > TEMPO_MAX
        ) {
          return err(
            "invalid_args",
            `bpm must be between ${TEMPO_MIN} and ${TEMPO_MAX} (got ${JSON.stringify(bpm)}). Example: {"bpm":120}`,
          );
        }
        // Same-value no-op, like core: no commit, no undo step.
        if (bpm === this.project.tempo_bpm) {
          return ok({ tempo_bpm: bpm }, false);
        }
        this.commit();
        this.project = { ...this.project, tempo_bpm: bpm };
        return ok({ tempo_bpm: bpm }, true);
      }
      case "set_key": {
        const root =
          typeof args.root === "string" ? parseRoot(args.root) : null;
        if (root === null) {
          return err(
            "invalid_args",
            `unknown root ${JSON.stringify(args.root)}. Valid roots: ${ROOT_NAMES.join(", ")} (flats like Db, Eb, Gb, Ab, Bb also accepted — stored as sharps). Example: {"root":"A","scale":"minor"}`,
          );
        }
        const scale =
          typeof args.scale === "string" ? parseScale(args.scale) : null;
        if (scale === null) {
          return err(
            "invalid_args",
            `unknown scale ${JSON.stringify(args.scale)}. Valid scales: ${SCALES.map(([n]) => n).join(", ")}. Example: {"root":"A","scale":"minor"}`,
          );
        }
        const canonical_root = root[1];
        const scale_id = scale[0];
        // Same-value no-op, like `set_tempo`: no commit, no undo step.
        if (
          this.project.key.root === canonical_root &&
          this.project.key.scale === scale_id
        ) {
          return ok({ key: { root: canonical_root, scale: scale_id } }, false);
        }
        this.commit();
        this.project = {
          ...this.project,
          key: { root: canonical_root, scale: scale_id },
        };
        return ok({ key: { root: canonical_root, scale: scale_id } }, true);
      }
      case "rename_project": {
        const name = checkName(args.name, "name");
        if (isErr(name)) return name;
        // Same-value no-op, like `set_tempo`: no commit, no undo step.
        if (name === this.project.name) {
          return ok({ name }, false);
        }
        this.commit();
        this.project = { ...this.project, name };
        return ok({ name }, true);
      }
      case "new_project": {
        const tx = this.requireNoTx("new_project");
        if (tx !== null) return tx;
        // `*self = Core::new()` in core.rs: the whole doc AND runtime
        // reset — chat, undo/redo, history, branches, preview,
        // conflicts, transport and view all return to defaults, and
        // the multiplayer session ends (headless's project-swap
        // `end_sessions`). Only host-injected settings (device list,
        // sample library) survive. NOT undoable and no history entry:
        // the defaults are the new doc's ground state.
        this.endTakeForDocSwap();
        this.project = newDoc();
        this.resetRuntime();
        this.seedStock();
        return ok({ project: this.projectJson(this.project) }, true);
      }
      case "save_project": {
        // Like core's save_project: no tx guard (it only snapshots the
        // doc). `savedProjects` stands in for `<dir>/project.loro`.
        // changed:false — the doc itself is untouched.
        const raw = args.path;
        let dir: string;
        if (raw === undefined || raw === null) {
          if (this.projectPath === null) {
            return err(
              "no_project_path",
              'no project path yet: pass path, e.g. {"path":"/home/me/beats/song1"}',
            );
          }
          dir = this.projectPath;
        } else if (typeof raw !== "string" || raw.trim() === "") {
          return err(
            "invalid_args",
            `path must be a non-empty string (got ${JSON.stringify(raw)}). Example: {"path":"/home/me/beats/song1"}`,
          );
        } else {
          dir = raw.trim();
        }
        this.savedProjects.set(dir, {
          project: clone(this.project),
          loopRegion: this.loopRegion && { ...this.loopRegion },
          metronome: { ...this.metronome },
        });
        this.projectPath = dir;
        return ok(
          { path: dir, bytes: JSON.stringify(this.project).length },
          false,
        );
      }
      case "open_project": {
        const tx = this.requireNoTx("open_project");
        if (tx !== null) return tx;
        const raw = args.path;
        if (typeof raw !== "string" || raw.trim() === "") {
          return err(
            "invalid_args",
            `path must be a non-empty string (got ${JSON.stringify(raw)}). Example: {"path":"/home/me/beats/song1"}`,
          );
        }
        const dir = raw.trim();
        const saved = this.savedProjects.get(dir);
        if (saved === undefined) {
          return err(
            "io",
            `cannot open project: failed to read "${dir}/project.loro": no project.loro in ${dir}`,
          );
        }
        // Core's `*self = Core::wrap(doc, dir)` swap — the same runtime
        // reset new_project runs, then the saved doc in place of the
        // default seed. Only "main" comes back: the fake's saved record
        // stands in for project.loro, which holds the live branch.
        this.endTakeForDocSwap();
        this.resetRuntime();
        this.project = clone(saved.project);
        this.loopRegion = saved.loopRegion && { ...saved.loopRegion };
        this.metronome = { ...saved.metronome };
        this.projectPath = dir;
        this.seedMainBranch();
        return ok({ path: dir, name: this.project.name }, true);
      }
      case "add_track": {
        if (args.kind === "audio") {
          // An audio track takes no instrument_preset and defaults to
          // the name "Audio" and role "other", like core's
          // add_audio_track.
          if (
            args.instrument_preset !== undefined &&
            args.instrument_preset !== null
          ) {
            return err(
              "invalid_args",
              `instrument_preset ${JSON.stringify(args.instrument_preset)} does not apply to audio tracks — omit it. Valid presets (${presetIdList()}) are for kind "instrument". Example: {"kind":"audio"}`,
            );
          }
          let audioName: string;
          if (args.name === undefined || args.name === null) {
            audioName = uniqueName(
              new Set(this.project.tracks.map((t) => t.name)),
              "Audio",
            );
          } else {
            const checked = checkName(args.name, "name");
            if (isErr(checked)) return checked;
            audioName = checked;
          }
          const id = this.nextId();
          const track: FakeTrack = {
            id,
            name: audioName,
            color: this.project.tracks.length % TRACK_COLOR_COUNT,
            role: "other",
            kind: { type: "audio", arm: false, monitor: false },
            clips: [],
            strip: defaultStrip(),
            automation: [],
            mute: false,
            solo: false,
          };
          const index =
            typeof args.index === "number" && Number.isInteger(args.index)
              ? Math.min(Math.max(args.index, 0), this.project.tracks.length)
              : this.project.tracks.length;
          this.commit();
          this.project.tracks.splice(index, 0, track);
          return ok({ track_id: id }, true);
        }
        if (args.kind !== "instrument") {
          return err(
            "invalid_args",
            `kind must be "instrument" or "audio", got ${JSON.stringify(args.kind)}. Examples: {"kind":"instrument"}, {"kind":"audio"}`,
          );
        }
        const presetId =
          args.instrument_preset === undefined ||
          args.instrument_preset === null
            ? "starter_kit"
            : args.instrument_preset;
        // shortcut: the fake has no GM sound — a `gm_NNN` program plays
        // the synth_basic body (enough for transcribe/landing tests).
        const preset = INSTRUMENT_PRESETS.find(
          (p) =>
            p.id ===
            (/^gm_\d{3}$/.test(String(presetId)) ? "synth_basic" : presetId),
        );
        if (preset === undefined) {
          return err(
            "invalid_args",
            `unknown instrument_preset ${JSON.stringify(presetId)}. Valid presets: ${presetIdList()}. Example: {"kind":"instrument","instrument_preset":"starter_kit"}`,
          );
        }
        if (preset.body.type === "slicer") {
          return err(
            "invalid_args",
            `instrument_preset "slicer" needs an imported audio file — add_track cannot take one. Add a plain instrument track first: {"kind":"instrument"}, then set_instrument: {"track":"<track_id>","preset":"slicer","audio":"<audio_id>"} (audio ids come from import_audio / get_context → project.audio)`,
          );
        }
        let name: string;
        if (args.name === undefined || args.name === null) {
          name = uniqueName(
            new Set(this.project.tracks.map((t) => t.name)),
            preset.trackName,
          );
        } else {
          const checked = checkName(args.name, "name");
          if (isErr(checked)) return checked;
          name = checked;
        }
        const id = this.nextId();
        const track: FakeTrack = {
          id,
          name,
          color: this.project.tracks.length % TRACK_COLOR_COUNT,
          role: preset.role,
          kind: {
            type: "instrument",
            instrument: this.buildInstrument(preset.body),
          },
          clips: [],
          strip: defaultStrip(),
          automation: [],
          mute: false,
          solo: false,
        };
        const index =
          typeof args.index === "number" && Number.isInteger(args.index)
            ? Math.min(Math.max(args.index, 0), this.project.tracks.length)
            : this.project.tracks.length;
        this.commit();
        this.project.tracks.splice(index, 0, track);
        return ok({ track_id: id }, true);
      }
      case "remove_track": {
        const i = this.project.tracks.findIndex((t) => t.id === args.track);
        if (i < 0) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const trackId = args.track as string;
        // Slots this track owns and the pattern ids they hold. A
        // pattern another track's slot also holds is not removed.
        const slotIds = Object.values(this.project.slots)
          .filter((s) => s.track === trackId)
          .map((s) => s.id);
        const held = new Set(
          Object.values(this.project.slots)
            .filter((s) => s.track === trackId)
            .flatMap((s) => s.variants),
        );
        const kept = new Set(
          Object.values(this.project.slots)
            .filter((s) => s.track !== trackId)
            .flatMap((s) => s.variants),
        );
        const dropPatterns = [...held].filter((p) => !kept.has(p));
        this.commit();
        this.project.tracks.splice(i, 1);
        for (const id of slotIds) {
          delete this.project.slots[id];
        }
        for (const id of dropPatterns) {
          delete this.project.patterns[id];
        }
        // Like materialize's fix_sidechains: a sidechain source that
        // no longer names a materialized track clears, on every
        // strip — inside the same commit so one undo restores all.
        const strips = [
          ...this.project.tracks.map((t) => t.strip),
          ...this.project.returns.map((r) => r.strip),
          this.project.master,
        ];
        for (const strip of strips) {
          for (const fx of strip.fx) {
            if (fx.sidechain === trackId) fx.sidechain = null;
          }
        }
        return ok({ removed: true }, true);
      }
      case "rename_track": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const name = checkName(args.name, "name");
        if (isErr(name)) return name;
        if (name === track.name) {
          return ok({ track_id: track.id, name }, false);
        }
        this.commit();
        track.name = name;
        return ok({ track_id: track.id, name }, true);
      }
      case "set_track_color": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const color = args.color;
        if (
          typeof color !== "number" ||
          !Number.isInteger(color) ||
          color < 0 ||
          color >= TRACK_COLOR_COUNT
        ) {
          return err(
            "invalid_args",
            `color must be a palette index 0–${TRACK_COLOR_COUNT - 1} (got ${JSON.stringify(color)}). Example: {"track":"${track.id}","color":3}`,
          );
        }
        if (track.color === color) {
          return ok({ track_id: track.id, color }, false);
        }
        this.commit();
        track.color = color;
        return ok({ track_id: track.id, color }, true);
      }
      case "set_track_role": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const role = args.role;
        if (typeof role !== "string" || !TRACK_ROLES.includes(role)) {
          return err(
            "invalid_args",
            `unknown role ${JSON.stringify(role)}. Valid roles: ${TRACK_ROLES.join(", ")}. Example: {"track":"${track.id}","role":"bass"}`,
          );
        }
        if (track.role === role) {
          return ok({ track_id: track.id, role }, false);
        }
        this.commit();
        track.role = role;
        return ok({ track_id: track.id, role }, true);
      }
      case "move_track": {
        const from = this.project.tracks.findIndex((t) => t.id === args.track);
        if (from < 0) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0
        ) {
          return err(
            "invalid_args",
            `index must be an integer ≥ 0 (got ${JSON.stringify(index)}). Values past the end clamp to the last position ${this.project.tracks.length - 1}. Example: {"track":"${args.track as string}","index":0}`,
          );
        }
        const to = Math.min(index, this.project.tracks.length - 1);
        if (from === to) {
          return ok({ track_id: args.track, index: to }, false);
        }
        this.commit();
        const [moved] = this.project.tracks.splice(from, 1);
        this.project.tracks.splice(to, 0, moved);
        return ok({ track_id: args.track, index: to }, true);
      }
      case "set_track_mute": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const mute = args.mute;
        if (typeof mute !== "boolean") {
          return err(
            "invalid_args",
            `mute must be true or false (got ${JSON.stringify(mute)}). Example: {"track":"${track.id}","mute":true}`,
          );
        }
        if (track.mute === mute) {
          return ok({ track_id: track.id, mute }, false);
        }
        this.commit();
        track.mute = mute;
        return ok({ track_id: track.id, mute }, true);
      }
      case "set_track_solo": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const solo = args.solo;
        if (typeof solo !== "boolean") {
          return err(
            "invalid_args",
            `solo must be true or false (got ${JSON.stringify(solo)}). Example: {"track":"${track.id}","solo":true}`,
          );
        }
        if (track.solo === solo) {
          return ok({ track_id: track.id, solo }, false);
        }
        this.commit();
        track.solo = solo;
        return ok({ track_id: track.id, solo }, true);
      }
      case "set_track_arm":
      case "set_track_monitor": {
        // `set_audio_track_flag` — audio tracks only; a same-value set
        // is a no-op (changed:false), a real change is one undo step.
        const flag = cmd.cmd === "set_track_arm" ? "arm" : "monitor";
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type !== "audio") {
          return err(
            "invalid_args",
            this.notAudioTrackMessage(
              track,
              "only audio tracks can be record-armed and monitored",
            ),
          );
        }
        const value = args[flag];
        if (typeof value !== "boolean") {
          return err(
            "invalid_args",
            `${flag} must be true or false (got ${JSON.stringify(value)}). Example: {"track":"${track.id}","${flag}":true}`,
          );
        }
        if (track.kind[flag] === value) {
          return ok({ track_id: track.id, [flag]: value }, false);
        }
        const label =
          flag === "arm"
            ? value
              ? "Arm"
              : "Disarm"
            : value
              ? "Enable monitor on"
              : "Disable monitor on";
        this.pendingLabel = `${label} track "${track.name}"`;
        this.commit();
        track.kind[flag] = value;
        return ok({ track_id: track.id, [flag]: value }, true);
      }
      case "create_pattern": {
        const found = this.project.tracks.find((t) => t.id === args.track);
        if (found === undefined) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (found.kind.type !== "instrument") {
          return err("invalid_args", this.notInstrumentTrackMessage(found));
        }
        const track = found.id;
        const length =
          args.length_ticks === undefined || args.length_ticks === null
            ? BAR_TICKS
            : args.length_ticks;
        const badLength = this.checkPatternLength(length);
        if (badLength !== null) return err("invalid_args", badLength);
        let name: string;
        if (args.name === undefined || args.name === null) {
          name = numberedName(
            new Set(Object.values(this.project.patterns).map((p) => p.name)),
            "Pattern",
          );
        } else {
          const checked = checkName(args.name, "name");
          if (isErr(checked)) return checked;
          name = checked;
        }
        const pattern_id = this.nextId();
        const slot_id = this.nextId();
        this.commit();
        this.project.patterns[pattern_id] = {
          id: pattern_id,
          name,
          length_ticks: length as number,
          swing: 0,
          row_lengths: {},
          notes: [],
          origin: { type: "manual" },
        };
        this.project.slots[slot_id] = {
          id: slot_id,
          track,
          variants: [pattern_id],
          active: 0,
          keeper: null,
        };
        return ok({ pattern_id, slot_id }, true);
      }
      case "add_notes": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const notes = args.notes;
        if (!Array.isArray(notes) || notes.length === 0) {
          return err(
            "invalid_args",
            'notes must contain at least one note. Example: {"notes":[{"key":36,"start":0,"len":240}]}',
          );
        }
        for (let i = 0; i < notes.length; i++) {
          const n = notes[i] as Record<string, unknown> | null;
          const fields = typeof n === "object" && n !== null ? n : {};
          if (
            fields.key === undefined ||
            fields.start === undefined ||
            fields.len === undefined
          ) {
            return err(
              "invalid_args",
              `notes[${i}] needs key, start and len. Example: {"key":36,"start":0,"len":240}`,
            );
          }
          const msg = checkNoteFields(
            `notes[${i}]`,
            {
              key: fields.key,
              start: fields.start,
              len: fields.len,
              vel: fields.vel ?? undefined,
              detune: fields.detune ?? undefined,
            },
            pattern.length_ticks,
          );
          if (msg !== null) return err("invalid_args", msg);
        }
        this.commit();
        const note_ids = (notes as Record<string, unknown>[]).map((n) => {
          const id = this.nextId();
          pattern.notes.push({
            id,
            key: n.key as number,
            start: n.start as number,
            len: n.len as number,
            vel: typeof n.vel === "number" ? n.vel : DEFAULT_VELOCITY,
            detune: typeof n.detune === "number" ? n.detune : 0,
          });
          return id;
        });
        return ok({ note_ids }, true);
      }
      case "remove_notes": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const ids = args.note_ids;
        if (!Array.isArray(ids) || ids.length === 0) {
          return err(
            "invalid_args",
            "note_ids must contain at least one note id (see get_pattern → notes[].id)",
          );
        }
        const missing = ids.filter(
          (id) => !pattern.notes.some((n) => n.id === id),
        );
        if (missing.length > 0) {
          return err(
            "invalid_args",
            `unknown note ids ${JSON.stringify(missing)} in pattern ${JSON.stringify(args.pattern)}. Valid note ids: ${pattern.notes.map((n) => n.id).join(", ")}`,
          );
        }
        this.commit();
        pattern.notes = pattern.notes.filter((n) => !ids.includes(n.id));
        return ok({ removed: ids.length }, true);
      }
      case "update_notes": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const updates = args.updates;
        if (!Array.isArray(updates) || updates.length === 0) {
          return err(
            "invalid_args",
            'updates must contain at least one update. Example: {"updates":[{"id":"<note_id>","vel":0.5}]}',
          );
        }
        for (let i = 0; i < updates.length; i++) {
          const u = updates[i] as Record<string, unknown> | null;
          const fields = typeof u === "object" && u !== null ? u : {};
          if (
            typeof fields.id !== "string" ||
            !pattern.notes.some((n) => n.id === fields.id)
          ) {
            return err(
              "invalid_args",
              `updates[${i}].id ${JSON.stringify(fields.id)} is not a note in pattern ${JSON.stringify(args.pattern)}. Valid note ids: ${pattern.notes.map((n) => n.id).join(", ")}`,
            );
          }
          const msg = checkNoteFields(
            `updates[${i}]`,
            {
              key: fields.key ?? undefined,
              start: fields.start ?? undefined,
              len: fields.len ?? undefined,
              vel: fields.vel ?? undefined,
              detune: fields.detune ?? undefined,
            },
            pattern.length_ticks,
          );
          if (msg !== null) return err("invalid_args", msg);
        }
        this.commit();
        for (const u of updates as Record<string, unknown>[]) {
          const note = pattern.notes.find((n) => n.id === u.id);
          if (!note) continue;
          if (typeof u.key === "number") note.key = u.key;
          if (typeof u.start === "number") note.start = u.start;
          if (typeof u.len === "number") note.len = u.len;
          if (typeof u.vel === "number") note.vel = u.vel;
          if (typeof u.detune === "number") note.detune = u.detune;
        }
        return ok({ updated: updates.length }, true);
      }
      case "set_performance": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const notes = Array.isArray(args.notes) ? args.notes : [];
        if (notes.length === 0 && typeof args.on !== "boolean") {
          return err(
            "invalid_args",
            "set_performance needs `notes` (at least one {id, gestures}) and/or `on`",
          );
        }
        for (let i = 0; i < notes.length; i++) {
          const n = notes[i] as Record<string, unknown> | null;
          if (typeof n?.id !== "string" || !pattern.notes.some((x) => x.id === n.id)) {
            return err(
              "invalid_args",
              `notes[${i}].id ${JSON.stringify(n?.id)} is not a note in pattern ${JSON.stringify(args.pattern)}. Valid note ids: ${pattern.notes.map((x) => x.id).join(", ")}`,
            );
          }
        }
        this.commit();
        const perf = (pattern.performance ??= { on: true, notes: {} });
        for (const n of notes as { id: string; gestures?: unknown }[]) {
          if (n.gestures == null) delete perf.notes[n.id];
          else perf.notes[n.id] = n.gestures;
        }
        if (typeof args.on === "boolean") perf.on = args.on;
        return ok({ performed: Object.keys(perf.notes).length, on: perf.on }, true);
      }
      case "set_swing": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const amount = args.amount;
        if (
          typeof amount !== "number" ||
          !Number.isFinite(amount) ||
          amount < 0 ||
          amount > 1
        ) {
          return err(
            "invalid_args",
            `amount must be a finite number between 0 and 1 (got ${JSON.stringify(args.amount)}). 0 = straight, 1 = maximum swing. Example: {"pattern":"${pattern.id}","amount":0.5}`,
          );
        }
        this.commit();
        pattern.swing = amount;
        return ok({ swing: amount }, true);
      }
      case "set_pattern_length": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        if (
          args.resize_clips !== undefined &&
          args.resize_clips !== null &&
          typeof args.resize_clips !== "boolean"
        ) {
          return err(
            "invalid_args",
            `resize_clips must be true or false (got ${JSON.stringify(args.resize_clips)}). Example: {"pattern":"${pattern.id}","length_ticks":7680,"resize_clips":true}`,
          );
        }
        const badLength = this.checkPatternLength(args.length_ticks);
        if (badLength !== null) return err("invalid_args", badLength);
        const newLength = args.length_ticks as number;
        const oldLength = pattern.length_ticks;
        // Clips that play this pattern: their slot's active variant
        // is it. resize_clips grows (or shrinks) the ones still at
        // the old length in the same commit; the rest are reported
        // so the caller can decide what to do about the silent tail.
        const linked: FakePatternClip[] = [];
        for (const t of this.project.tracks) {
          for (const c of t.clips) {
            if (c.type !== "pattern_clip") continue;
            const slot = this.project.slots[c.slot];
            if (
              slot !== undefined &&
              slot.variants[slot.active] === pattern.id
            ) {
              linked.push(c);
            }
          }
        }
        const resize = args.resize_clips === true;
        const resized = linked.filter((c) => resize && c.len === oldLength);
        this.commit();
        pattern.length_ticks = newLength;
        for (const c of resized) c.len = newLength;
        const shorter = linked
          .filter((c) => c.len < newLength)
          .map((c) => c.id)
          .sort();
        const value: Record<string, unknown> = {
          length_ticks: newLength,
          resized_clips: resized.map((c) => c.id).sort(),
          shorter_clips: shorter,
        };
        if (shorter.length > 0) {
          const n = shorter.length;
          value.hint =
            `${n} ${n === 1 ? "clip" : "clips"} that ${n === 1 ? "plays" : "play"} this pattern (${shorter.join(", ")}) ${n === 1 ? "is" : "are"} shorter than its new length ${newLength}, so the end of the pattern is silent there. ` +
            `Grow ${n === 1 ? "it" : "them"} with trim_clip {"clip":"${shorter[0]}","len":${newLength}}, or call set_pattern_length again with resize_clips:true.`;
        }
        return ok(value, true);
      }
      case "set_row_length": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const key = args.key;
        if (
          typeof key !== "number" ||
          !Number.isInteger(key) ||
          key < 0 ||
          key > 127
        ) {
          return err(
            "invalid_args",
            `key must be a MIDI note 0–127 (got ${JSON.stringify(args.key)}). Example: {"key":36}`,
          );
        }
        const patternSteps = Math.floor(pattern.length_ticks / STEP_TICKS);
        const steps = args.steps;
        if (steps === undefined || steps === null) {
          if (!(String(key) in pattern.row_lengths)) {
            return ok({ key, row_length: patternSteps }, false);
          }
          this.commit();
          delete pattern.row_lengths[String(key)];
          return ok({ key, row_length: patternSteps }, true);
        }
        if (
          typeof steps !== "number" ||
          !Number.isInteger(steps) ||
          steps < 1 ||
          steps > patternSteps
        ) {
          return err(
            "invalid_args",
            `steps must be between 1 and ${patternSteps}, the pattern's step count (got ${JSON.stringify(steps)}). Pass "steps":null to reset the row to the pattern length`,
          );
        }
        this.commit();
        pattern.row_lengths[String(key)] = steps;
        return ok({ key, row_length: steps }, true);
      }
      case "toggle_step": {
        const pattern = this.requirePattern(args.pattern);
        if (!("id" in pattern)) return pattern;
        const key = args.key;
        if (
          typeof key !== "number" ||
          !Number.isInteger(key) ||
          key < 0 ||
          key > 127
        ) {
          return err(
            "invalid_args",
            `key must be a MIDI note 0–127 (got ${JSON.stringify(args.key)}). Example: {"key":36}`,
          );
        }
        const vel = args.vel ?? undefined;
        const detune = args.detune ?? undefined;
        const msg = checkNoteFields(
          "toggle_step",
          { vel, detune },
          pattern.length_ticks,
        );
        if (msg !== null) return err("invalid_args", msg);
        const step = args.step;
        const patternSteps = Math.floor(pattern.length_ticks / STEP_TICKS);
        const rowLen = pattern.row_lengths[String(key)] ?? patternSteps;
        if (
          typeof step !== "number" ||
          !Number.isInteger(step) ||
          step < 0 ||
          step >= rowLen
        ) {
          return err(
            "invalid_args",
            `step must be between 0 and ${rowLen - 1} for row key ${key} (row length is ${rowLen} step${rowLen === 1 ? "" : "s"}; got ${JSON.stringify(args.step)}). Row lengths are set with set_row_length; the pattern has ${patternSteps} steps`,
          );
        }
        const positions: number[] = [];
        for (let p = 0; p < patternSteps; p++) {
          if (p % rowLen === step) positions.push(p * STEP_TICKS);
        }
        const on = pattern.notes.some(
          (n) => n.key === key && n.start === step * STEP_TICKS,
        );
        this.commit();
        if (on) {
          const removed = pattern.notes
            .filter((n) => n.key === key && positions.includes(n.start))
            .map((n) => n.id);
          pattern.notes = pattern.notes.filter(
            (n) => !(n.key === key && positions.includes(n.start)),
          );
          return ok({ on: false, note_ids: removed }, true);
        }
        const taken = new Set(
          pattern.notes.filter((n) => n.key === key).map((n) => n.start),
        );
        const note_ids: string[] = [];
        for (const start of positions) {
          if (taken.has(start)) continue;
          const id = this.nextId();
          pattern.notes.push({
            id,
            key,
            start,
            len: STEP_TICKS,
            vel: typeof vel === "number" ? vel : DEFAULT_VELOCITY,
            detune: typeof detune === "number" ? detune : 0,
          });
          note_ids.push(id);
        }
        return ok({ on: true, note_ids }, true);
      }
      case "add_pattern_clip": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type === "audio") {
          return err(
            "invalid_args",
            `track "${track.id}" ("${track.name}") is an audio track — pattern clips only go on instrument tracks. To place audio here use add_audio_clip: {"track":"${track.id}","audio":"<audio_id>","start":${typeof args.start === "number" ? args.start : 0}}`,
          );
        }
        const slotProvided = args.slot !== undefined && args.slot !== null;
        const patternProvided =
          args.pattern !== undefined && args.pattern !== null;
        if (slotProvided === patternProvided) {
          return err(
            "invalid_args",
            'pass exactly one of slot or pattern. Example: {"track":"<track_id>","slot":"<slot_id>","start":0}',
          );
        }
        if (
          (slotProvided && typeof args.slot !== "string") ||
          (patternProvided && typeof args.pattern !== "string")
        ) {
          return err(
            "invalid_args",
            `slot and pattern must be id strings (got slot ${JSON.stringify(args.slot)}, pattern ${JSON.stringify(args.pattern)})`,
          );
        }
        let slot_id: string;
        if (slotProvided) {
          const slot = this.project.slots[args.slot as string];
          if (slot === undefined || slot.track !== track.id) {
            return err(
              "invalid_args",
              this.wrongTrackSlotMessage(track.id, args.slot as string),
            );
          }
          slot_id = slot.id;
        } else {
          const pid = args.pattern as string;
          if (this.project.patterns[pid] === undefined) {
            return err("invalid_args", this.unknownPatternMessage(pid));
          }
          const owner = Object.values(this.project.slots).find(
            (s) => s.track === track.id && s.variants.includes(pid),
          );
          if (owner === undefined) {
            if (
              Object.values(this.project.slots).some((s) =>
                s.variants.includes(pid),
              )
            ) {
              return err(
                "invalid_args",
                this.wrongTrackSlotMessage(track.id, pid),
              );
            }
            return err(
              "invalid_args",
              `no slot contains pattern "${pid}"; pass a slot id instead. ${this.trackSlotList(track.id)}`,
            );
          }
          slot_id = owner.id;
        }
        const start = args.start;
        if (
          typeof start !== "number" ||
          !Number.isInteger(start) ||
          start < 0
        ) {
          return err(
            "invalid_args",
            `start must be an integer ≥ 0 ticks (got ${JSON.stringify(args.start)}). One bar is 3840, one step is 240. Example: {"track":"${track.id}","slot":"${slot_id}","start":0}`,
          );
        }
        let len: number;
        if (args.len === undefined || args.len === null) {
          len = this.defaultClipLen(
            slot_id,
            patternProvided ? (args.pattern as string) : undefined,
          );
        } else if (
          typeof args.len !== "number" ||
          !Number.isInteger(args.len) ||
          args.len < 1
        ) {
          return err(
            "invalid_args",
            `len must be an integer ≥ 1 ticks (got ${JSON.stringify(args.len)}). One bar is 3840, one step is 240`,
          );
        } else {
          len = args.len;
        }
        const clip_id = this.nextId();
        this.commit();
        track.clips.push({
          type: "pattern_clip",
          id: clip_id,
          slot: slot_id,
          start,
          len,
          offset: 0,
          muted: false,
        });
        return ok({ clip_id }, true);
      }
      case "add_audio_clip": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type !== "audio") {
          return err(
            "invalid_args",
            this.notAudioTrackMessage(
              track,
              "audio clips only go on audio tracks",
            ),
          );
        }
        const file = this.project.audio[args.audio as string];
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.audio));
        }
        const start = args.start;
        if (
          typeof start !== "number" ||
          !Number.isInteger(start) ||
          start < 0
        ) {
          return err(
            "invalid_args",
            `start must be an integer ≥ 0 ticks (got ${JSON.stringify(args.start)}). One bar is 3840, one step is 240. Example: {"track":"${track.id}","audio":"${file.id}","start":0}`,
          );
        }
        let len: number;
        if (args.len === undefined || args.len === null) {
          // File length in seconds → ticks at the current tempo
          // (PPQ 960); a sub-tick file still gets a playable 1.
          len = Math.max(
            1,
            Math.round(
              (file.frames / file.sample_rate) * this.project.tempo_bpm * 16, // 960 ticks/beat ÷ 60 s/min
            ),
          );
        } else if (
          typeof args.len !== "number" ||
          !Number.isInteger(args.len) ||
          args.len < 1 ||
          args.len > MAX_TICK
        ) {
          return err(
            "invalid_args",
            `len must be between 1 and ${MAX_TICK} ticks (got ${JSON.stringify(args.len)}). One bar is 3840, one step is 240`,
          );
        } else {
          len = args.len;
        }
        const clip_id = this.nextId();
        this.commit();
        track.clips.push({
          type: "audio_clip",
          id: clip_id,
          takes: [{ audio: file.id, src_offset_sec: 0 }],
          active: 0,
          start,
          len,
          gain_db: 0,
          fade_in: 0,
          fade_out: 0,
          fade_curve: DEFAULT_FADE_CURVE,
          muted: false,
        });
        return ok({ clip_id }, true);
      }
      case "move_clips": {
        const targets = this.resolveClips(args.clips, "clips");
        if (!Array.isArray(targets)) return targets;
        const delta = args.delta;
        if (typeof delta !== "number" || !Number.isSafeInteger(delta)) {
          return err(
            "invalid_args",
            `delta must be an integer number of ticks (got ${JSON.stringify(args.delta)}). Example: {"clips":["<clip_id>"],"delta":3840}`,
          );
        }
        const plan =
          args.track === undefined || args.track === null
            ? null
            : this.planDest(targets, args.track, true);
        if (plan !== null && "error" in plan) return plan.error;
        const crossing = (t: FakeTrack) => plan !== null && t.id !== plan.dest.id;
        if (delta === 0 && !targets.some(({ track }) => crossing(track))) {
          return ok({ moved: targets.length }, false);
        }
        const minStart = Math.min(...targets.map(({ clip }) => clip.start));
        const maxStart = Math.max(...targets.map(({ clip }) => clip.start));
        if (delta < 0 && minStart + delta < 0) {
          return err(
            "invalid_args",
            `delta ${delta} would move a clip before tick 0 (earliest clip start is ${minStart}); the minimum allowed delta is ${-minStart}`,
          );
        }
        if (delta > 0 && maxStart + delta > MAX_TICK) {
          return err(
            "invalid_args",
            `delta ${delta} would move a clip past the maximum tick ${MAX_TICK} (latest clip start is ${maxStart}); the maximum allowed delta is ${MAX_TICK - maxStart}`,
          );
        }
        // New starts computed before the commit — a repeated id writes
        // the same value twice, it never accumulates the delta.
        const writes = [...new Map(targets.map((t) => [t.clip.id, t])).values()].map(
          ({ track, clip }) => ({ track, clip, start: clip.start + delta }),
        );
        this.commit();
        plan?.apply();
        for (const w of writes) {
          w.clip.start = w.start;
          if (plan === null || !crossing(w.track)) continue;
          w.track.clips = w.track.clips.filter((c) => c !== w.clip);
          if (w.clip.type === "pattern_clip") {
            w.clip.slot = plan.slotFor.get(w.clip.slot) ?? w.clip.slot;
          }
          plan.dest.clips.push(w.clip);
        }
        return ok({ moved: writes.length }, true);
      }
      case "trim_clip": {
        const hasStart = args.start !== undefined && args.start !== null;
        const hasLen = args.len !== undefined && args.len !== null;
        if (!hasStart && !hasLen) {
          return err(
            "invalid_args",
            'trim_clip needs at least one of "start" or "len". Example: {"clip":"<clip_id>","start":480,"len":3360}',
          );
        }
        if (
          hasStart &&
          (typeof args.start !== "number" ||
            !Number.isInteger(args.start) ||
            args.start < 0)
        ) {
          return err(
            "invalid_args",
            `start must be an integer ≥ 0 ticks (got ${JSON.stringify(args.start)}). One bar is 3840, one step is 240`,
          );
        }
        if (
          hasLen &&
          (typeof args.len !== "number" ||
            !Number.isInteger(args.len) ||
            args.len < 1 ||
            args.len > MAX_TICK)
        ) {
          return err(
            "invalid_args",
            `len must be between 1 and ${MAX_TICK} ticks (got ${JSON.stringify(args.len)}). One bar is 3840, one step is 240`,
          );
        }
        const hit = this.resolveClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { clip } = hit;
        // The real core trims audio clips too (advancing the take's
        // src_offset_sec); the fake leaves that to the headless tests.
        if (clip.type !== "pattern_clip") {
          return err(
            "invalid_args",
            `trim_clip on audio clips is not implemented in FakeTransport (the real core supports it — the take's src_offset_sec shifts with the start edge). Exercise it against rdaw-headless instead`,
          );
        }
        const curEnd = clip.start + clip.len;
        const newStart = hasStart ? (args.start as number) : clip.start;
        let newLen: number;
        if (hasLen) {
          newLen = args.len as number;
        } else {
          // No len: the end is kept — start must stay before it.
          if (newStart >= curEnd) {
            return err(
              "invalid_args",
              `start must be before the clip's end ${curEnd} when "len" is omitted (got ${newStart}); pass an explicit "len" to move the clip or extend past the end`,
            );
          }
          newLen = curEnd - newStart;
        }
        if (newStart + newLen > MAX_TICK) {
          return err(
            "invalid_args",
            `start + len must fit in ${MAX_TICK} ticks (got start ${newStart}, len ${newLen})`,
          );
        }
        if (newStart === clip.start && newLen === clip.len) {
          return ok({ clip_id: clip.id, start: newStart, len: newLen }, false);
        }
        // The loop position at the clip start shifts by the start
        // delta, wrapped into the pattern — a left extension rolls the
        // offset back through the loop.
        const plen = this.clipPatternLen(clip);
        const shift = newStart - clip.start;
        const newOffset =
          plen !== null ? (((clip.offset + shift) % plen) + plen) % plen : null;
        this.commit();
        clip.start = newStart;
        clip.len = newLen;
        if (newOffset !== null) clip.offset = newOffset;
        return ok({ clip_id: clip.id, start: newStart, len: newLen }, true);
      }
      case "split_clip": {
        const hit = this.resolveClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { track, clip } = hit;
        if (clip.type !== "pattern_clip") {
          return err(
            "invalid_args",
            `split_clip on audio clips is not implemented in FakeTransport (the real core supports it — the tail take's src_offset_sec advances). Exercise it against rdaw-headless instead`,
          );
        }
        const at = args.at;
        const end = clip.start + clip.len;
        if (
          typeof at !== "number" ||
          !Number.isInteger(at) ||
          at <= clip.start ||
          at >= end
        ) {
          return err(
            "invalid_args",
            `at must be strictly inside clip ${JSON.stringify(args.clip)}: the valid range is ${clip.start} < at < ${end} (got ${JSON.stringify(args.at)}). One bar is 3840, one step is 240`,
          );
        }
        const plen = this.clipPatternLen(clip);
        // The tail starts `at - start` ticks deeper into the pattern
        // loop so every kept note stays at its absolute position.
        const tailOffset =
          plen !== null
            ? (clip.offset + (at - clip.start)) % plen
            : clip.offset + (at - clip.start);
        const tail: FakeClip = {
          type: "pattern_clip",
          id: this.nextId(),
          slot: clip.slot,
          start: at,
          len: end - at,
          offset: tailOffset,
          muted: clip.muted,
        };
        this.commit();
        clip.len = at - clip.start;
        track.clips.push(tail);
        return ok({ clip_ids: [clip.id, tail.id] }, true);
      }
      case "duplicate_clips": {
        const targets = this.resolveClips(args.clips, "clips");
        if (!Array.isArray(targets)) return targets;
        let delta: number;
        if (args.delta === undefined || args.delta === null) {
          // Default: the copies land right after the selection.
          const minStart = Math.min(...targets.map(({ clip }) => clip.start));
          const maxEnd = Math.max(
            ...targets.map(({ clip }) => clip.start + clip.len),
          );
          delta = maxEnd - minStart;
        } else if (
          typeof args.delta !== "number" ||
          !Number.isInteger(args.delta) ||
          Math.abs(args.delta) > MAX_TICK
        ) {
          return err(
            "invalid_args",
            `delta must be an integer number of ticks (got ${JSON.stringify(args.delta)}). Omit it to place the copies right after the selection`,
          );
        } else {
          delta = args.delta;
        }
        const plan =
          args.track === undefined || args.track === null
            ? null
            : this.planDest(targets, args.track, false);
        if (plan !== null && "error" in plan) return plan.error;
        for (const { clip } of targets) {
          if (clip.start + delta < 0) {
            return err(
              "invalid_args",
              `delta ${delta} would place clip "${clip.id}" before tick 0 (its start is ${clip.start}); the minimum allowed delta for it is ${-clip.start}`,
            );
          }
          if (clip.start + delta > MAX_TICK) {
            return err(
              "invalid_args",
              `delta ${delta} would place clip "${clip.id}" past the maximum tick ${MAX_TICK} (its start is ${clip.start}); the maximum allowed delta for it is ${MAX_TICK - clip.start}`,
            );
          }
        }
        // Copies keep the originals' fields — slots/offsets on pattern
        // clips, takes/gain/fades on audio clips — copies of the
        // originals, never of other copies.
        const copies = targets.map(({ track, clip }) => ({
          track: plan?.dest ?? track,
          copy:
            clip.type === "pattern_clip"
              ? ({
                  type: "pattern_clip",
                  id: this.nextId(),
                  slot: plan?.slotFor.get(clip.slot) ?? clip.slot,
                  start: clip.start + delta,
                  len: clip.len,
                  offset: clip.offset,
                  muted: clip.muted,
                } satisfies FakeClip)
              : ({
                  type: "audio_clip",
                  id: this.nextId(),
                  takes: clone(clip.takes),
                  active: clip.active,
                  start: clip.start + delta,
                  len: clip.len,
                  gain_db: clip.gain_db,
                  fade_in: clip.fade_in,
                  fade_out: clip.fade_out,
                  fade_curve: clip.fade_curve,
                  muted: clip.muted,
                } satisfies FakeClip),
        }));
        this.commit();
        plan?.apply();
        for (const { track, copy } of copies) track.clips.push(copy);
        return ok({ clip_ids: copies.map((c) => c.copy.id) }, true);
      }
      case "duplicate_range": {
        const start = args.start;
        const end = args.end;
        const to = args.to;
        if (
          typeof start !== "number" ||
          !Number.isInteger(start) ||
          start < 0 ||
          typeof end !== "number" ||
          !Number.isInteger(end) ||
          end <= start
        ) {
          return err(
            "invalid_args",
            `end must be greater than start (got start ${JSON.stringify(start)}, end ${JSON.stringify(end)})`,
          );
        }
        if (
          typeof to !== "number" ||
          !Number.isInteger(to) ||
          to < 0 ||
          to > MAX_TICK
        ) {
          return err(
            "invalid_args",
            `to must be an integer between 0 and ${MAX_TICK} (got ${JSON.stringify(to)})`,
          );
        }
        let allowed: Set<string> | null = null;
        if (args.tracks !== undefined && args.tracks !== null) {
          if (!Array.isArray(args.tracks)) {
            return err("invalid_args", "tracks must be an array of track ids");
          }
          allowed = new Set<string>();
          for (const id of args.tracks) {
            if (
              typeof id !== "string" ||
              !this.project.tracks.some((t) => t.id === id)
            ) {
              return err(
                "invalid_args",
                `unknown track ${JSON.stringify(id)}. Valid tracks: ${this.project.tracks.map((t) => t.id).join(", ")}`,
              );
            }
            allowed.add(id);
          }
        }
        const copies: Array<{ track: FakeTrack; copy: FakeClip }> = [];
        for (const track of this.project.tracks) {
          if (allowed !== null && !allowed.has(track.id)) continue;
          for (const clip of track.clips) {
            const cEnd = clip.start + clip.len;
            if (clip.start >= end || cEnd <= start) continue;
            const subStart = Math.max(clip.start, start);
            const subEnd = Math.min(cEnd, end);
            const subLen = subEnd - subStart;
            const rel = subStart - start;
            if (to + rel + subLen > MAX_TICK) {
              return err(
                "invalid_args",
                `to ${to} would place a copy of clip "${clip.id}" past the maximum tick ${MAX_TICK}; the maximum allowed "to" for this range is ${MAX_TICK - (rel + subLen)}`,
              );
            }
            const headTrim = subStart - clip.start;
            const tailTrimmed = subEnd < cEnd;
            const newStart = to + rel;
            if (clip.type === "pattern_clip") {
              const slot = this.project.slots[clip.slot];
              const pat = slot
                ? this.project.patterns[slot.variants[slot.active] ?? ""]
                : undefined;
              const plen = pat?.length_ticks;
              const newOffset =
                headTrim > 0 && plen && plen > 0
                  ? (clip.offset + headTrim) % plen
                  : clip.offset + headTrim;
              copies.push({
                track,
                copy: {
                  type: "pattern_clip",
                  id: this.nextId(),
                  slot: clip.slot,
                  start: newStart,
                  len: subLen,
                  offset: newOffset,
                  muted: clip.muted,
                },
              });
            } else {
              const secs = (headTrim * 60) / (this.project.tempo_bpm * 960);
              const newFadeIn =
                headTrim > 0 ? 0 : Math.min(clip.fade_in, subLen);
              const newFadeOut = tailTrimmed
                ? 0
                : Math.min(clip.fade_out, subLen - newFadeIn);
              copies.push({
                track,
                copy: {
                  type: "audio_clip",
                  id: this.nextId(),
                  takes: clip.takes.map((t) => ({
                    audio: t.audio,
                    src_offset_sec: Math.max(0, t.src_offset_sec + secs),
                  })),
                  active: clip.active,
                  start: newStart,
                  len: subLen,
                  gain_db: clip.gain_db,
                  fade_in: newFadeIn,
                  fade_out: newFadeOut,
                  fade_curve: clip.fade_curve,
                  muted: clip.muted,
                },
              });
            }
          }
        }
        if (copies.length === 0) return ok({ clip_ids: [] }, false);
        this.commit();
        for (const { track, copy } of copies) track.clips.push(copy);
        return ok({ clip_ids: copies.map((c) => c.copy.id) }, true);
      }
      case "delete_clips": {
        const targets = this.resolveClips(args.clips, "clips");
        if (!Array.isArray(targets)) return targets;
        // Dedupe: a repeated id is one clip, one delete, one count.
        const seen = new Set<string>();
        const clips = targets
          .map(({ clip }) => clip)
          .filter((c) => {
            if (seen.has(c.id)) return false;
            seen.add(c.id);
            return true;
          });
        this.commit();
        for (const clip of clips) {
          const track = this.project.tracks.find((t) => t.clips.includes(clip));
          if (track !== undefined) {
            track.clips.splice(track.clips.indexOf(clip), 1);
          }
        }
        return ok({ removed: clips.length }, true);
      }
      case "set_clip_muted": {
        const targets = this.resolveClips(args.clips, "clips");
        if (!Array.isArray(targets)) return targets;
        const muted = args.muted;
        if (typeof muted !== "boolean") {
          return err(
            "invalid_args",
            `muted must be true or false (got ${JSON.stringify(args.muted)}). Example: {"clips":["<clip_id>"],"muted":true}`,
          );
        }
        const seen = new Set<string>();
        const clips = targets
          .map(({ clip }) => clip)
          .filter((c) => {
            if (seen.has(c.id)) return false;
            seen.add(c.id);
            return true;
          });
        const need = clips.filter((c) => c.muted !== muted);
        if (need.length === 0) {
          return ok({ updated: 0, muted }, false);
        }
        this.commit();
        for (const c of clips) c.muted = muted;
        return ok({ updated: need.length, muted }, true);
      }
      case "set_clip_gain": {
        const gain = args.gain_db;
        // The range check comes before clip resolution, like core.
        if (
          typeof gain !== "number" ||
          !Number.isFinite(gain) ||
          gain < CLIP_GAIN_MIN_DB ||
          gain > CLIP_GAIN_MAX_DB
        ) {
          return err(
            "invalid_args",
            `gain_db must be between ${CLIP_GAIN_MIN_DB} and ${CLIP_GAIN_MAX_DB} dB (got ${JSON.stringify(args.gain_db)}). Example: {"clip":"<clip_id>","gain_db":-6.0}`,
          );
        }
        const hit = this.resolveAudioClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { clip } = hit;
        if (clip.gain_db === gain) {
          return ok({ clip_id: clip.id, gain_db: gain }, false);
        }
        this.commit();
        clip.gain_db = gain;
        return ok({ clip_id: clip.id, gain_db: gain }, true);
      }
      case "set_clip_fades": {
        const hasIn = args.fade_in !== undefined && args.fade_in !== null;
        const hasOut = args.fade_out !== undefined && args.fade_out !== null;
        const hasCurve = args.curve !== undefined && args.curve !== null;
        if (!hasIn && !hasOut && !hasCurve) {
          return err(
            "invalid_args",
            'set_clip_fades needs at least one of "fade_in", "fade_out" or "curve". Example: {"clip":"<clip_id>","fade_in":48,"fade_out":96,"curve":"equal_power"}',
          );
        }
        // Serde rejects non-u64 fades before the handler in core.
        const fadeTicks = (v: unknown) =>
          typeof v === "number" && Number.isInteger(v) && v >= 0;
        if (
          (hasIn && !fadeTicks(args.fade_in)) ||
          (hasOut && !fadeTicks(args.fade_out))
        ) {
          return err(
            "invalid_args",
            `fade_in/fade_out must be integers ≥ 0 ticks (got fade_in ${JSON.stringify(args.fade_in)}, fade_out ${JSON.stringify(args.fade_out)}). One bar is 3840, one step is 240`,
          );
        }
        if (hasCurve && !FADE_CURVES.includes(args.curve as string)) {
          return err(
            "invalid_args",
            `unknown fade curve ${JSON.stringify(args.curve)}. Valid curves: ${FADE_CURVES.join(", ")}`,
          );
        }
        const hit = this.resolveAudioClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { clip } = hit;
        // Omitted fields keep their current values, like core.
        const newIn = hasIn ? (args.fade_in as number) : clip.fade_in;
        const newOut = hasOut ? (args.fade_out as number) : clip.fade_out;
        const newCurve = hasCurve ? (args.curve as string) : clip.fade_curve;
        if (newIn + newOut > clip.len) {
          return err(
            "invalid_args",
            `fade_in + fade_out must be at most the clip's len ${clip.len} ticks (got ${newIn} + ${newOut} = ${newIn + newOut}); the maximum total fade for clip "${clip.id}" is ${clip.len} ticks`,
          );
        }
        if (
          newIn === clip.fade_in &&
          newOut === clip.fade_out &&
          newCurve === clip.fade_curve
        ) {
          return ok(
            {
              clip_id: clip.id,
              fade_in: newIn,
              fade_out: newOut,
              curve: newCurve,
            },
            false,
          );
        }
        this.commit();
        clip.fade_in = newIn;
        clip.fade_out = newOut;
        clip.fade_curve = newCurve;
        return ok(
          {
            clip_id: clip.id,
            fade_in: newIn,
            fade_out: newOut,
            curve: newCurve,
          },
          true,
        );
      }
      case "normalize_clips": {
        const target =
          args.target_db === undefined || args.target_db === null
            ? NORMALIZE_TARGET_DB
            : args.target_db;
        // The range check comes before clip resolution, like core.
        if (
          typeof target !== "number" ||
          !Number.isFinite(target) ||
          target < NORMALIZE_TARGET_MIN_DB ||
          target > 0
        ) {
          return err(
            "invalid_args",
            `target_db must be between ${NORMALIZE_TARGET_MIN_DB} and 0 dBFS (got ${JSON.stringify(args.target_db)}). Example: {"ids":["<clip_id>"],"target_db":${NORMALIZE_TARGET_DB}}`,
          );
        }
        const clips = this.resolveAudioClips(args.ids);
        if (!Array.isArray(clips)) return clips;
        // shortcut: fake has no samples, so it assumes a 0 dBFS peak —
        // the computed gain is target_db for every clip; real behavior
        // is covered by core tests.
        const normalized = clips.map(({ clip }) => ({
          clip: clip.id,
          gain_db: target,
        }));
        const writes = clips.filter(
          ({ clip }) => Math.abs(clip.gain_db - target) > 1e-6,
        );
        if (writes.length === 0) {
          return ok({ normalized }, false);
        }
        this.pendingLabel = `Normalize ${writes.length} clip(s)`;
        this.commit();
        for (const { clip } of writes) clip.gain_db = target;
        return ok({ normalized }, true);
      }
      case "strip_silence": {
        const pick = (v: unknown, dflt: number): unknown =>
          v === undefined || v === null ? dflt : v;
        const threshold = pick(args.threshold_db, STRIP_THRESHOLD_DB);
        const minSilence = pick(args.min_silence_ms, STRIP_MIN_SILENCE_MS);
        const pad = pick(args.pad_ms, STRIP_PAD_MS);
        const fade = pick(args.fade_ms, STRIP_FADE_MS);
        const inRange = (v: unknown, lo: number, hi: number): v is number =>
          typeof v === "number" && Number.isFinite(v) && v >= lo && v <= hi;
        // All four range checks run before clip resolution, like core.
        if (!inRange(threshold, STRIP_THRESHOLD_MIN_DB, 0)) {
          return err(
            "invalid_args",
            `threshold_db must be between ${STRIP_THRESHOLD_MIN_DB} and 0 dBFS (got ${JSON.stringify(threshold)})`,
          );
        }
        if (!inRange(minSilence, 1, STRIP_MIN_SILENCE_MAX_MS)) {
          return err(
            "invalid_args",
            `min_silence_ms must be between 1 and ${STRIP_MIN_SILENCE_MAX_MS} ms (got ${JSON.stringify(minSilence)})`,
          );
        }
        if (!inRange(pad, 0, STRIP_PAD_MAX_MS)) {
          return err(
            "invalid_args",
            `pad_ms must be between 0 and ${STRIP_PAD_MAX_MS} ms (got ${JSON.stringify(pad)})`,
          );
        }
        if (!inRange(fade, STRIP_FADE_MS, STRIP_FADE_MAX_MS)) {
          return err(
            "invalid_args",
            `fade_ms must be between ${STRIP_FADE_MS} and ${STRIP_FADE_MAX_MS} ms (got ${JSON.stringify(fade)}) — under ${STRIP_FADE_MS} ms a cut clicks`,
          );
        }
        const clips = this.resolveAudioClips(args.ids);
        if (!Array.isArray(clips)) return clips;
        // shortcut: fake has no samples, so no clip ever registers a
        // silent span — `stripped` comes back empty and nothing
        // changes; real behavior is covered by core tests.
        return ok({ stripped: [] }, false);
      }
      case "make_slot_unique": {
        const hit = this.resolveClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { track, clip } = hit;
        if (clip.type !== "pattern_clip") {
          return err(
            "invalid_args",
            "audio clips are not linked; nothing to make unique — make_slot_unique applies to pattern clips only",
          );
        }
        const slot = this.project.slots[clip.slot];
        if (slot === undefined) {
          return err(
            "invalid_args",
            `clip "${clip.id}" references slot "${clip.slot}", which is not in the project`,
          );
        }
        // Fresh copies of every variant: new pattern and note ids.
        const copies: FakePattern[] = [];
        for (const v of slot.variants) {
          const pat = this.project.patterns[v];
          if (pat === undefined) {
            return err("invalid_args", this.unknownPatternMessage(v));
          }
          const copy = clone(pat);
          copy.id = this.nextId();
          copy.notes = copy.notes.map((n) => ({
            ...n,
            id: this.nextId(),
          }));
          copies.push(copy);
        }
        const slotId = this.nextId();
        this.commit();
        for (const p of copies) this.project.patterns[p.id] = p;
        this.project.slots[slotId] = {
          id: slotId,
          track: track.id,
          variants: copies.map((p) => p.id),
          active: slot.active,
          keeper: slot.keeper,
        };
        clip.slot = slotId;
        return ok(
          { slot_id: slotId, pattern_ids: copies.map((p) => p.id) },
          true,
        );
      }
      case "add_alternative": {
        const slot = this.project.slots[args.slot as string];
        if (slot === undefined) {
          return err("invalid_args", this.unknownSlotMessage(args.slot));
        }
        const activePid = slot.variants[slot.active];
        const activePat =
          activePid !== undefined
            ? this.project.patterns[activePid]
            : undefined;
        if (activePat === undefined) {
          return err("invalid_args", this.unknownPatternMessage(activePid));
        }
        const from =
          args.from === undefined || args.from === null
            ? "copy_active"
            : args.from;
        const hasPatternId =
          args.pattern_id !== undefined && args.pattern_id !== null;
        // Always a fresh copy with new pattern + note ids — never a
        // shared reference — whatever `from` mode built it.
        let newPat: FakePattern;
        if (from === "copy_active" || from === "empty") {
          if (hasPatternId) {
            return err(
              "invalid_args",
              `pattern_id ${JSON.stringify(args.pattern_id)} is only used with from "pattern" (got from ${JSON.stringify(from)}). Drop it or pass from "pattern"`,
            );
          }
          newPat = clone(activePat);
          if (from === "empty") newPat.notes = [];
        } else if (from === "pattern") {
          if (!hasPatternId) {
            return err(
              "invalid_args",
              'from "pattern" needs pattern_id — any pattern in the project (a key of get_context → project.patterns). Example: {"slot":"<slot_id>","from":"pattern","pattern_id":"<pattern_id>"}',
            );
          }
          const src = this.project.patterns[args.pattern_id as string];
          if (src === undefined) {
            return err(
              "invalid_args",
              this.unknownPatternMessage(args.pattern_id),
            );
          }
          newPat = clone(src);
        } else {
          return err(
            "invalid_args",
            `unknown from ${JSON.stringify(from)}. Valid modes: "copy_active" (default), "empty", "pattern". Example: {"slot":"${slot.id}","from":"copy_active"}`,
          );
        }
        newPat.id = this.nextId();
        newPat.notes = newPat.notes.map((n) => ({ ...n, id: this.nextId() }));
        const index = slot.variants.length;
        this.commit();
        this.project.patterns[newPat.id] = newPat;
        slot.variants.push(newPat.id);
        slot.active = index;
        return ok({ pattern_id: newPat.id, index }, true);
      }
      case "set_active_alternative": {
        const sl = this.resolveSlot(args.slot, args.clip);
        if (!("variants" in sl)) return sl;
        const n = sl.variants.length;
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index >= n
        ) {
          return err(
            "invalid_args",
            `index must be between 0 and ${n - 1} (slot "${sl.id}" has ${n} alternatives; got ${JSON.stringify(args.index)}). Read the stack with get_slot: {"slot":"${sl.id}"}`,
          );
        }
        const q = args.quantize === undefined ? "bar" : args.quantize;
        if (q !== "now" && q !== "beat" && q !== "bar") {
          return err(
            "invalid_args",
            `unknown quantize ${JSON.stringify(args.quantize)}. Valid values: "now", "beat", "bar" (default "bar")`,
          );
        }
        // The intent is recorded even when the index is already active:
        // the engine bridge consumes it the same way either way.
        if (sl.active === index) {
          return ok({ slot_id: sl.id, index, quantize: q }, false);
        }
        this.commit();
        sl.active = index;
        return ok({ slot_id: sl.id, index, quantize: q }, true);
      }
      case "dice": {
        const slot = this.project.slots[args.slot as string];
        if (slot === undefined) {
          return err("invalid_args", this.unknownSlotMessage(args.slot));
        }
        if (args.clip != null) {
          const hit = this.resolveClip(args.clip);
          if (!("clip" in hit)) return hit;
          if (hit.clip.type !== "pattern_clip" || hit.clip.slot !== slot.id) {
            return err("invalid_args", "Choose a pattern clip linked to this slot or omit clip.");
          }
        }
        const strength = args.strength;
        if (
          typeof strength !== "number" ||
          !Number.isFinite(strength) ||
          strength < 0 ||
          strength > 1
        ) {
          return err(
            "invalid_args",
            `strength must be between 0 and 1 (got ${JSON.stringify(args.strength)}). 0.1 is subtle, 0.9 is wild. Example: {"slot":"${slot.id}","strength":0.5}`,
          );
        }
        const focus =
          args.focus === undefined || args.focus === null ? "all" : args.focus;
        if (
          focus !== "rhythm" &&
          focus !== "pitch" &&
          focus !== "velocity" &&
          focus !== "all"
        ) {
          return err(
            "invalid_args",
            `unknown focus ${JSON.stringify(args.focus)}. Valid values: "rhythm", "pitch", "velocity", "all" (default "all"). Example: {"slot":"${slot.id}","strength":${strength},"focus":"all"}`,
          );
        }
        const activePid = slot.variants[slot.active];
        const activePat =
          activePid !== undefined
            ? this.project.patterns[activePid]
            : undefined;
        if (activePat === undefined) {
          return err("invalid_args", this.unknownPatternMessage(activePid));
        }
        if (activePat.notes.length === 0) {
          return err(
            "invalid_args",
            `pattern "${activePat.id}" (slot "${slot.id}") has no notes — dice needs notes to vary; add notes first (add_notes / toggle_step)`,
          );
        }
        // Named moves (the core's dice/moves.rs): the fake only mirrors
        // the contract — validation, the "<name> · <Move>" name, the
        // returned move — not the musical transform.
        const MOVE_LABELS: Record<string, string> = {
          fill: "Fill",
          busier: "Busier",
          sparser: "Sparser",
          groove: "Groove",
          halftime: "Half-time",
          remix: "Remix",
          answer: "Answer",
          octave: "Octave",
          rhythm: "New rhythm",
          arp: "Arp",
        };
        let move: string | null = null;
        if (args.move !== undefined && args.move !== null) {
          const names = Object.keys(MOVE_LABELS);
          if (args.move === "surprise") {
            move = names[(Number(args.seed ?? this.idCounter) >>> 0) % names.length];
          } else if (typeof args.move === "string" && args.move in MOVE_LABELS) {
            move = args.move;
          } else {
            return err(
              "invalid_args",
              `unknown move ${JSON.stringify(args.move)}. Valid moves: ${names.map((n) => `"${n}"`).join(", ")}, or "surprise"`,
            );
          }
        }
        let seed: number;
        if (args.seed === undefined || args.seed === null) {
          // An omitted seed derives from the id counter — deterministic
          // per call, distinct across calls, like the core.
          seed = this.idCounter;
        } else if (
          typeof args.seed === "number" &&
          Number.isInteger(args.seed) &&
          args.seed >= 0
        ) {
          seed = args.seed;
        } else {
          return err(
            "invalid_args",
            `seed must be a non-negative integer (got ${JSON.stringify(args.seed)}) — omit it to derive one; the used seed is always returned`,
          );
        }
        // The stub mutator: a seeded per-note pass of pitch steps,
        // start nudges and velocity humanize, each touching ~strength
        // of the notes. The real drum/melodic pipelines live in the
        // core's dice.rs — what the fake mirrors is the contract:
        // seeded determinism, stack append + activate, one undo step.
        const rand = mulberry32(seed);
        const may = (fam: "rhythm" | "pitch" | "velocity") =>
          focus === "all" || focus === fam;
        const newPat = clone(activePat);
        newPat.id = this.nextId();
        newPat.notes = newPat.notes.map((n) => {
          const m = { ...n, id: this.nextId() };
          if (may("pitch") && rand() < strength) {
            m.key = Math.min(
              127,
              Math.max(
                0,
                m.key + (rand() < 0.5 ? -1 : 1) * (1 + Math.floor(rand() * 2)),
              ),
            );
          }
          if (may("rhythm") && rand() < strength * 0.5) {
            const room = Math.max(0, newPat.length_ticks - m.len);
            m.start = Math.min(
              room,
              Math.max(0, m.start + (rand() < 0.5 ? -STEP_TICKS : STEP_TICKS)),
            );
          }
          if (may("velocity") && rand() < strength) {
            const v = m.vel + (rand() * 2 - 1) * 0.4 * strength;
            m.vel = Math.round(Math.min(1, Math.max(0.05, v)) * 1000) / 1000;
          }
          return m;
        });
        if (move !== null) {
          newPat.name = `${activePat.name.split(" · ")[0]} · ${MOVE_LABELS[move]}`;
        }
        const changed = diceChangedNotes(activePat.notes, newPat.notes);
        newPat.origin = {
          type: "dice",
          parent: activePat.id,
          seed,
          strength,
          focus,
        };
        const index = slot.variants.length;
        this.commit();
        this.project.patterns[newPat.id] = newPat;
        slot.variants.push(newPat.id);
        slot.active = index;
        return ok(
          { pattern_id: newPat.id, index, seed, changed_notes: changed, move },
          true,
        );
      }
      case "set_keeper": {
        const slot = this.project.slots[args.slot as string];
        if (slot === undefined) {
          return err("invalid_args", this.unknownSlotMessage(args.slot));
        }
        const n = slot.variants.length;
        if (args.index === undefined) {
          return err(
            "invalid_args",
            `pass "index": the variant to mark (0–${n - 1}) or null to clear the keeper. Example: {"slot":"${slot.id}","index":0}`,
          );
        }
        let keeper: number | null;
        if (args.index === null) {
          keeper = null;
        } else if (
          typeof args.index === "number" &&
          Number.isInteger(args.index) &&
          args.index >= 0 &&
          args.index < n
        ) {
          keeper = args.index;
        } else {
          return err(
            "invalid_args",
            `index must be between 0 and ${n - 1} (slot "${slot.id}" has ${n} alternatives; got ${JSON.stringify(args.index)}), or null to clear the keeper`,
          );
        }
        if (keeper === slot.keeper) {
          return ok({ slot_id: slot.id, keeper }, false);
        }
        this.commit();
        slot.keeper = keeper;
        return ok({ slot_id: slot.id, keeper }, true);
      }
      case "clean_stack": {
        const slot = this.project.slots[args.slot as string];
        if (slot === undefined) {
          return err("invalid_args", this.unknownSlotMessage(args.slot));
        }
        if (slot.keeper === null || slot.variants[slot.keeper] === undefined) {
          return err(
            "invalid_args",
            `slot "${slot.id}" has no keeper set — call set_keeper first with one of the valid indices 0–${slot.variants.length - 1}. Example: {"slot":"${slot.id}","index":${slot.active}}`,
          );
        }
        const keptPid = slot.variants[slot.keeper];
        // Patterns another slot also references are removed from this
        // stack but not deleted from the patterns map.
        const stillUsed = new Set(
          Object.values(this.project.slots)
            .filter((s) => s.id !== slot.id)
            .flatMap((s) => s.variants),
        );
        const removed = slot.variants.filter((_, i) => i !== slot.keeper);
        const dropPatterns = removed.filter((p) => !stillUsed.has(p));
        this.commit();
        slot.variants = [keptPid];
        slot.active = 0;
        slot.keeper = 0;
        for (const pid of dropPatterns) delete this.project.patterns[pid];
        return ok({ removed_pattern_ids: removed }, true);
      }
      case "remove_alternative": {
        const slot = this.project.slots[args.slot as string];
        if (slot === undefined) {
          return err("invalid_args", this.unknownSlotMessage(args.slot));
        }
        const n = slot.variants.length;
        if (n === 1) {
          return err(
            "invalid_args",
            "a slot needs at least one alternative — remove_alternative cannot take the last one; delete the clips instead with delete_clips",
          );
        }
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index >= n
        ) {
          return err(
            "invalid_args",
            `index must be between 0 and ${n - 1} (slot "${slot.id}" has ${n} alternatives; got ${JSON.stringify(args.index)}). Read the stack with get_slot: {"slot":"${slot.id}"}`,
          );
        }
        const removedPid = slot.variants[index] as string;
        const newLen = n - 1;
        // Stay on the same pattern when it survives the removal (its
        // index shifts down when the removed variant was before it),
        // otherwise clamp to the shrunken stack.
        const newActive =
          slot.active > index
            ? slot.active - 1
            : slot.active === index
              ? Math.min(index, newLen - 1)
              : slot.active;
        const newKeeper =
          slot.keeper === null
            ? null
            : slot.keeper === index
              ? null
              : slot.keeper > index
                ? slot.keeper - 1
                : slot.keeper;
        // Drop the pattern only when no other slot still references it.
        const stillUsed = Object.values(this.project.slots).some(
          (s) => s.id !== slot.id && s.variants.includes(removedPid),
        );
        this.commit();
        slot.variants.splice(index, 1);
        slot.active = newActive;
        slot.keeper = newKeeper;
        if (!stillUsed) delete this.project.patterns[removedPid];
        return ok(
          {
            slot_id: slot.id,
            active: newActive,
            keeper: newKeeper,
            removed_pattern_id: removedPid,
          },
          true,
        );
      }
      case "set_active_take": {
        // Serde rejects a non-u32 `take` before the handler in core —
        // the shape check runs before clip resolution here too.
        const take = args.take;
        if (typeof take !== "number" || !Number.isInteger(take) || take < 0) {
          return err(
            "invalid_args",
            `take must be a non-negative integer (got ${JSON.stringify(args.take)}). Example: {"clip":"<clip_id>","take":1}`,
          );
        }
        const hit = this.resolveAudioClip(args.clip);
        if (!("clip" in hit)) return hit;
        const { clip } = hit;
        const n = clip.takes.length;
        if (take >= n) {
          return err(
            "invalid_args",
            `take ${take} is out of range for clip "${clip.id}": the clip has ${n} take${n === 1 ? "" : "s"}, valid take is 0 to ${n - 1}`,
          );
        }
        if (clip.active === take) {
          return ok({ clip_id: clip.id, take }, false);
        }
        this.commit();
        clip.active = take;
        return ok({ clip_id: clip.id, take }, true);
      }
      case "add_section": {
        const name = checkName(args.name, "name");
        if (isErr(name)) return name;
        const { start, end } = args;
        if (
          typeof start !== "number" ||
          !Number.isInteger(start) ||
          start < 0 ||
          typeof end !== "number" ||
          !Number.isInteger(end) ||
          end <= start
        ) {
          return err(
            "invalid_args",
            `end must be > start with both ≥ 0 (got start ${JSON.stringify(start)}, end ${JSON.stringify(end)}). One bar is 3840, one step is 240. Example: {"start":0,"end":7680}`,
          );
        }
        if (end > MAX_TICK) {
          return err(
            "invalid_args",
            `end must be ≤ ${MAX_TICK} ticks (got ${end}). One bar is 3840, one step is 240`,
          );
        }
        const section_id = this.nextId();
        this.commit();
        this.project.sections.push({ id: section_id, name, start, end });
        this.sortSections();
        return ok({ section_id }, true);
      }
      case "update_section": {
        const hasName = args.name !== undefined && args.name !== null;
        const hasStart = args.start !== undefined && args.start !== null;
        const hasEnd = args.end !== undefined && args.end !== null;
        if (!hasName && !hasStart && !hasEnd) {
          return err(
            "invalid_args",
            'update_section needs at least one of "name", "start", "end". Example: {"section":"<section_id>","name":"Hook"}',
          );
        }
        const section = this.project.sections.find(
          (s) => s.id === args.section,
        );
        if (section === undefined) {
          return err("invalid_args", this.unknownSectionMessage(args.section));
        }
        let name: string;
        if (hasName) {
          const checked = checkName(args.name, "name");
          if (isErr(checked)) return checked;
          name = checked;
        } else {
          name = section.name;
        }
        if (
          hasStart &&
          (typeof args.start !== "number" ||
            !Number.isInteger(args.start) ||
            args.start < 0)
        ) {
          return err(
            "invalid_args",
            `start must be an integer ≥ 0 ticks (got ${JSON.stringify(args.start)}). One bar is 3840, one step is 240`,
          );
        }
        const newStart = hasStart ? (args.start as number) : section.start;
        const newEnd = hasEnd ? (args.end as number) : section.end;
        if (
          typeof newEnd !== "number" ||
          !Number.isInteger(newEnd) ||
          newEnd > MAX_TICK ||
          newEnd <= newStart
        ) {
          return err(
            "invalid_args",
            `end must be > start after the update (got effective start ${newStart}, end ${JSON.stringify(hasEnd ? args.end : newEnd)}; section ${JSON.stringify(args.section)} is currently ${section.start}–${section.end}). One bar is 3840, one step is 240`,
          );
        }
        if (
          name === section.name &&
          newStart === section.start &&
          newEnd === section.end
        ) {
          return ok({ section_id: section.id }, false);
        }
        this.commit();
        section.name = name;
        section.start = newStart;
        section.end = newEnd;
        this.sortSections();
        return ok({ section_id: section.id }, true);
      }
      case "remove_section": {
        const i = this.project.sections.findIndex((s) => s.id === args.section);
        if (i < 0) {
          return err("invalid_args", this.unknownSectionMessage(args.section));
        }
        this.commit();
        this.project.sections.splice(i, 1);
        return ok({ removed: true }, true);
      }
      case "set_energy_points": {
        // `set_energy_points` in core.rs: validates, sorts, then
        // REPLACES the whole curve inside ONE commit (one undo step).
        // Errors index into the caller's `points` order (checked
        // before sorting) so an LLM can fix the exact entry it sent.
        const raw = args.points;
        const example = `{"points":[{"tick":0,"value":0.2},{"tick":15360,"value":0.9}]}`;
        if (!Array.isArray(raw)) {
          return err(
            "invalid_args",
            `points must be an array of {"tick":<u64>,"value":<0–1>} (got ${JSON.stringify(raw)}). Example: ${example}`,
          );
        }
        if (raw.length > ENERGY_POINTS_MAX) {
          return err(
            "invalid_args",
            `points has ${raw.length} entries, above the ${ENERGY_POINTS_MAX}-point curve cap — describe the curve with fewer breakpoints. Example: ${example}`,
          );
        }
        const points: FakeEnergyPoint[] = [];
        for (const [i, p] of raw.entries()) {
          const o = p as Record<string, unknown> | null;
          const tick = o?.tick;
          const value = o?.value;
          if (
            typeof tick !== "number" ||
            !Number.isInteger(tick) ||
            tick < 0 ||
            tick > TICKS_I64_MAX
          ) {
            return err(
              "invalid_args",
              `tick at index ${i} must be an integer between 0 and ${TICKS_I64_MAX} (got ${JSON.stringify(tick)}). One bar is 3840 ticks, one step is 240`,
            );
          }
          if (
            typeof value !== "number" ||
            !Number.isFinite(value) ||
            value < 0 ||
            value > 1
          ) {
            return err(
              "invalid_args",
              `value at index ${i} must be a finite number 0–1 (got ${JSON.stringify(value)}). 0 = sparse, 1 = everything playing. Example: {"points":[{"tick":0,"value":0.2},{"tick":3840,"value":1.0}]}`,
            );
          }
          points.push({ tick, value });
        }
        // The command sorts by tick; duplicate ticks are rejected —
        // each tick is a map key, so a duplicate is ambiguous.
        points.sort((a, b) => a.tick - b.tick);
        for (let i = 1; i < points.length; i++) {
          if (points[i].tick === points[i - 1].tick) {
            return err(
              "invalid_args",
              `points has more than one breakpoint at tick ${points[i].tick} — each tick may appear once (the map key is the tick, so a duplicate is ambiguous). Fix the duplicate and retry`,
            );
          }
        }
        // Same-curve no-op, like core: changed:false, no undo step.
        if (
          this.project.energy.length === points.length &&
          this.project.energy.every(
            (p, i) => p.tick === points[i].tick && p.value === points[i].value,
          )
        ) {
          return ok({ points: points.length }, false);
        }
        this.pendingLabel = `Set energy curve (${points.length} points)`;
        this.commit();
        this.project.energy = points;
        return ok({ points: points.length }, true);
      }
      case "fill_from_curve": {
        // `fill_from_curve` in core.rs: the section×energy arrangement
        // always lands in a NEW branch — the live project is untouched
        // (changed:false, no undo step, no history entry), exactly like
        // create_branch. The branch's stored history gains the ONE
        // "Fill from curve" moment the fork's doc commit would write.
        if (this.project.sections.length === 0) {
          return err(
            "invalid_args",
            `fill_from_curve needs at least one section to shape the arrangement around. Add sections first with add_section: {"cmd":"add_section","args":{"name":"Hook","start":15360,"end":30720}} (1 bar = 3840 ticks)`,
          );
        }
        if (this.project.energy.length === 0) {
          return err(
            "invalid_args",
            `fill_from_curve needs an energy curve — it reads each section's mean energy to pick how many tracks play. Draw one first with set_energy_points: {"cmd":"set_energy_points","args":{"points":[{"tick":0,"value":0.2},{"tick":15360,"value":0.9},{"tick":30720,"value":0.2}]}}`,
          );
        }
        // project.tracks is arrange order; the stable sort groups by
        // ladder rank keeping that order inside each run (core's
        // sort_by_key is stable too).
        const candidates = this.project.tracks.filter(
          (t) => t.clips.length > 0,
        );
        if (candidates.length === 0) {
          return err(
            "invalid_args",
            `fill_from_curve found no track with clips — there is nothing to arrange. Add clips first with add_pattern_clip or add_audio_clip, e.g. {"cmd":"add_pattern_clip","args":{"track":"<track_id>","pattern":"<pattern_id>","start":0}}`,
          );
        }
        // The name check is create_branch's (core shares
        // check_branch_name): trimmed, 1–64 chars, never a path,
        // unique — or auto "fill-N", the first free one.
        let name: string;
        if (args.name !== undefined && args.name !== null) {
          const picked = typeof args.name === "string" ? args.name.trim() : "";
          const nameLen = [...picked].length;
          if (nameLen === 0 || nameLen > BRANCH_NAME_MAX_CHARS) {
            return err(
              "invalid_args",
              `branch name must be 1–${BRANCH_NAME_MAX_CHARS} characters (got ${nameLen}). Example: {"name":"idea-2"}`,
            );
          }
          if (
            picked === "." ||
            picked === ".." ||
            [...picked].some(
              (c) => c === "/" || c === "\\" || c < " " || c === "\x7f",
            )
          ) {
            return err(
              "invalid_args",
              `branch name ${JSON.stringify(picked)} must not be a path — no "/", "\\", control characters, "." or "..". Pick a plain name like "idea-2"`,
            );
          }
          if ([...this.branches.values()].some((b) => b.name === picked)) {
            return err(
              "invalid_args",
              `branch name ${JSON.stringify(picked)} already exists. Existing names: ${this.branchNames().join(", ")}. Pick a different name`,
            );
          }
          name = picked;
        } else {
          let i = 1;
          while (
            [...this.branches.values()].some((b) => b.name === `fill-${i}`)
          ) {
            i++;
          }
          name = `fill-${i}`;
        }
        let seed: number;
        if (args.seed === undefined || args.seed === null) {
          seed = 0;
        } else if (
          typeof args.seed === "number" &&
          Number.isInteger(args.seed) &&
          args.seed >= 0
        ) {
          seed = args.seed;
        } else {
          return err(
            "invalid_args",
            `seed must be a non-negative integer (got ${JSON.stringify(args.seed)}) — it only rotates which same-role track leads each rung; omit it for the default 0`,
          );
        }
        candidates.sort((a, b) => fillRoleRank(a.role) - fillRoleRank(b.role));
        // The seed only ROTATES each same-role run — a keyed mix of
        // (seed, rank), so every group's rotation is deterministic and
        // independent of the other groups.
        for (let i = 0; i < candidates.length;) {
          const rank = fillRoleRank(candidates[i].role);
          let j = i + 1;
          while (
            j < candidates.length &&
            fillRoleRank(candidates[j].role) === rank
          ) {
            j++;
          }
          const len = j - i;
          if (len > 1) {
            const rot = Number(
              fillMix(BigInt(seed) ^ BigInt(rank)) % BigInt(len),
            );
            const run = candidates.slice(i, j);
            candidates.splice(i, len, ...run.slice(rot), ...run.slice(0, rot));
          }
          i = j;
        }
        const n = candidates.length;
        // clip id → muted: a clip inside overlapping sections settles
        // on the LAST section's verdict (sections are start-sorted),
        // like core's BTreeMap insert.
        const mutes = new Map<string, boolean>();
        // Tiled copies in section×candidate order.
        const adds: { track: string; clip: FakeClip }[] = [];
        const sectionsReport: Record<string, unknown>[] = [];
        for (const s of this.project.sections) {
          const m = meanEnergy(this.project.energy, s.start, s.end);
          const target = Math.min(Math.max(Math.round(m * n), 1), n);
          const active = new Set(candidates.slice(0, target).map((t) => t.id));
          for (const t of candidates) {
            const isActive = active.has(t.id);
            let startsInSection = false;
            for (const c of t.clips) {
              if (s.start <= c.start && c.start < s.end) {
                startsInSection = true;
                mutes.set(c.id, !isActive);
              }
            }
            if (isActive && !startsInSection) {
              // Tile the track's FIRST clip across the section — the
              // last copy trimmed to the section end.
              const template = t.clips.reduce((best, c) =>
                c.start < best.start ||
                (c.start === best.start && c.id < best.id)
                  ? c
                  : best,
              );
              const tlen = Math.max(1, template.len);
              for (let pos = s.start; pos < s.end; pos += tlen) {
                adds.push({
                  track: t.id,
                  clip: clipTiled(
                    template,
                    this.nextId(),
                    pos,
                    Math.min(tlen, s.end - pos),
                  ),
                });
              }
            }
          }
          sectionsReport.push({
            section: s.id,
            name: s.name,
            mean_energy: Math.round(m * 1000) / 1000,
            active_tracks: candidates.slice(0, target).map((t) => t.id),
            active_roles: candidates.slice(0, target).map((t) => t.role),
          });
        }
        // The branch: a fork of the live project whose snapshot gets
        // the mutes + tiled clips and whose history gains the fill
        // moment — then registers exactly like create_branch.
        const snapshot = clone(this.project);
        for (const t of snapshot.tracks) {
          for (const c of t.clips) {
            const muted = mutes.get(c.id);
            if (muted !== undefined) c.muted = muted;
          }
        }
        for (const { track, clip } of adds) {
          snapshot.tracks.find((t) => t.id === track)?.clips.push(clip);
        }
        const id = this.nextId();
        this.branches.set(id, {
          id,
          name,
          snapshot,
          history: [
            ...clone(this.history),
            this.makeMoment("Fill from curve", snapshot, opts),
          ],
          base:
            this.history.length > 0
              ? [this.history[this.history.length - 1].id]
              : [],
          baseSnapshot: clone(this.project),
        });
        return ok({ branch_id: id, name, sections: sectionsReport }, false);
      }
      case "import_audio": {
        return err(
          "invalid_args",
          "import_audio cannot read files in FakeTransport — the in-browser fake has no filesystem. Tests seed project.audio directly with FakeTransport.seedAudio({id?, name, sample_rate, channels, frames})",
        );
      }
      case "replace_audio": {
        return err(
          "invalid_args",
          "replace_audio cannot read files in FakeTransport — the in-browser fake has no filesystem.",
        );
      }
      case "add_pad": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownKitTrackMessage(args.track));
        }
        const padsOrErr = this.kitPads(track);
        if (!Array.isArray(padsOrErr)) return padsOrErr;
        const pads = padsOrErr;
        const bad = this.checkPadArgs(args);
        if (bad !== null) return err("invalid_args", bad);
        if (args.key === undefined || args.key === null) {
          return err(
            "invalid_args",
            `add_pad requires "key" (the MIDI note 0–127 that triggers the pad). Example: {"track":"<track_id>","key":50,"sample":"kit:rim"}`,
          );
        }
        const key = args.key as number;
        const dup = this.duplicatePadKeyError(track, pads, key);
        if (dup !== null) return err("invalid_args", dup);
        if (typeof args.sample !== "string") {
          return err(
            "invalid_args",
            `add_pad requires "sample" (a "kit:<name>" ref). Example: {"track":"<track_id>","key":50,"sample":"kit:rim"}`,
          );
        }
        const start = numOr(args.start, 0);
        const end = numOr(args.end, 1);
        if (start >= end) {
          return err(
            "invalid_args",
            `start must be < end (got start ${start}, end ${end}). Pass both, e.g. {"start":0.0,"end":0.5}`,
          );
        }
        this.commit();
        const pad: FakePad = {
          id: this.nextId(),
          key,
          sample: args.sample,
          gain_db: numOr(args.gain_db, 0),
          pan: numOr(args.pan, 0),
          pitch: numOr(args.pitch, 0),
          start,
          end,
          attack_ms: numOr(args.attack_ms, 0),
          decay_ms: numOr(args.decay_ms, 0),
          sustain: numOr(args.sustain, 1),
          release_ms: numOr(args.release_ms, 5),
          choke: numOr(args.choke, 0),
          mode: args.mode === "gated" ? "gated" : "one_shot",
          mute: args.mute === true,
          solo: args.solo === true,
        };
        pads.push(pad);
        const label = pad.sample.startsWith("kit:")
          ? pad.sample.slice(4)
          : pad.sample;
        this.pendingLabel = `Add pad "${label}" on key ${key}`;
        return ok({ pad_id: pad.id }, true);
      }
      case "update_pad": {
        const provided = PAD_FIELDS.filter(
          (f) => args[f] !== undefined && args[f] !== null,
        );
        if (provided.length === 0) {
          return err(
            "invalid_args",
            `update_pad needs at least one field to change: ${PAD_FIELDS.join(", ")}. Example: {"track":"<track_id>","pad":"<pad_id>","pitch":-2}`,
          );
        }
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownKitTrackMessage(args.track));
        }
        const padsOrErr = this.kitPads(track);
        if (!Array.isArray(padsOrErr)) return padsOrErr;
        const pads = padsOrErr;
        const pad = pads.find((p) => p.id === args.pad);
        if (!pad) {
          return err(
            "invalid_args",
            this.unknownPadMessage(track.id, pads, args.pad),
          );
        }
        const bad = this.checkPadArgs(args);
        if (bad !== null) return err("invalid_args", bad);
        if (typeof args.key === "number") {
          const dup = this.duplicatePadKeyError(track, pads, args.key, pad.id);
          if (dup !== null) return err("invalid_args", dup);
        }
        const effStart = numOr(args.start, pad.start);
        const effEnd = numOr(args.end, pad.end);
        if (effStart >= effEnd) {
          return err(
            "invalid_args",
            `start must be < end (effective start ${effStart}, end ${effEnd}); the pad's current values are start ${pad.start}, end ${pad.end} — pass both when shrinking the window`,
          );
        }
        this.commit();
        const mutable = pad as unknown as Record<string, unknown>;
        for (const f of provided) mutable[f] = args[f];
        return ok({ pad_id: pad.id }, true);
      }
      case "remove_pad": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownKitTrackMessage(args.track));
        }
        const padsOrErr = this.kitPads(track);
        if (!Array.isArray(padsOrErr)) return padsOrErr;
        const pads = padsOrErr;
        const i = pads.findIndex((p) => p.id === args.pad);
        if (i < 0) {
          return err(
            "invalid_args",
            this.unknownPadMessage(track.id, pads, args.pad),
          );
        }
        this.commit();
        const [pad] = pads.splice(i, 1);
        const label = pad.sample.startsWith("kit:")
          ? pad.sample.slice(4)
          : pad.sample;
        this.pendingLabel = `Remove pad "${label}"`;
        return ok({ removed: true }, true);
      }
      case "set_instrument": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type !== "instrument") {
          return err("invalid_args", this.notInstrumentTrackMessage(track));
        }
        const preset = INSTRUMENT_PRESETS.find((p) => p.id === args.preset);
        if (preset === undefined) {
          return err(
            "invalid_args",
            `unknown preset ${JSON.stringify(args.preset)}. Valid presets: ${presetIdList()} (see list_instruments_and_presets). Example: {"track":"${track.id}","preset":"808"}`,
          );
        }
        // The slicer preset chops an imported file: `audio` is required
        // for it and an error on any other preset, like core.
        const audioGiven = args.audio !== undefined && args.audio !== null;
        let slicerAudio: string | undefined;
        if (preset.body.type === "slicer") {
          if (!audioGiven) {
            return err("invalid_args", this.slicerNeedsAudioMessage());
          }
          if (
            typeof args.audio !== "string" ||
            this.project.audio[args.audio] === undefined
          ) {
            return err("invalid_args", this.unknownAudioMessage(args.audio));
          }
          slicerAudio = args.audio;
        } else if (audioGiven) {
          return err(
            "invalid_args",
            `"audio" only applies to preset "slicer" — omit it. Example: {"track":"${track.id}","preset":"${args.preset}"}`,
          );
        }
        this.commit();
        track.kind.instrument = this.buildInstrument(preset.body, slicerAudio);
        // Like core's set_instrument commit: instrument-param lanes
        // whose param the new body no longer has drop inside the same
        // commit (synth keeps the synth registry, melodic keeps
        // "root", kit/slicer keep nothing).
        const keepParams = new Set(
          preset.body.type === "synth"
            ? SYNTH_PARAMS.map((d) => d.id)
            : preset.body.type === "melodic"
              ? ["root"]
              : [],
        );
        track.automation = (track.automation ?? []).filter(
          (l) =>
            l.target.kind !== "instrument_param" ||
            keepParams.has(l.target.param),
        );
        return ok(
          { track_id: track.id, instrument: clone(track.kind.instrument) },
          true,
        );
      }
      case "set_instrument_param": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type !== "instrument") {
          return err("invalid_args", this.notInstrumentTrackMessage(track));
        }
        const instrument = track.kind.instrument;
        const param = args.param;
        if (instrument.type === "synth") {
          const d = SYNTH_PARAMS.find((p) => p.id === param);
          if (d === undefined) {
            return err(
              "invalid_args",
              `unknown synth param ${JSON.stringify(param)}. Valid params (id min–max): ${synthParamList()}`,
            );
          }
          const badValue = checkSynthParamNumber(track.id, d, args.value);
          if (badValue !== null) return err("invalid_args", badValue);
          const v = args.value as number;
          if (instrument.params[d.id] === v) {
            return ok({ track_id: track.id, param: d.id, value: v }, false);
          }
          this.commit();
          instrument.params[d.id] = v;
          return ok({ track_id: track.id, param: d.id, value: v }, true);
        }
        if (
          instrument.type === "sampler" &&
          instrument.mode.type === "melodic"
        ) {
          const mode = instrument.mode;
          if (param === "root") {
            const v = args.value;
            if (typeof v !== "number") {
              return err(
                "invalid_args",
                `param "root" expects a MIDI note 0–127 (got ${JSON.stringify(v)}). Example: {"track":"${track.id}","param":"root","value":60}`,
              );
            }
            if (!Number.isFinite(v) || v % 1 !== 0 || v < 0 || v > 127) {
              return err(
                "invalid_args",
                `root must be a whole MIDI note number between 0 and 127 (got ${v}). Example: {"track":"${track.id}","param":"root","value":60}`,
              );
            }
            if (v === mode.root) {
              return ok({ track_id: track.id, param: "root", value: v }, false);
            }
            this.commit();
            mode.root = v;
            return ok({ track_id: track.id, param: "root", value: v }, true);
          }
          if (param === "sample") {
            const s = args.value;
            if (typeof s !== "string") {
              return err(
                "invalid_args",
                `param "sample" expects a "kit:<name>" string (got ${JSON.stringify(s)}). Example: {"track":"${track.id}","param":"sample","value":"kit:snare"}`,
              );
            }
            const badSample = checkPadSample(s);
            if (badSample !== null) {
              return err("invalid_args", badSample);
            }
            if (s === mode.sample) {
              return ok(
                { track_id: track.id, param: "sample", value: s },
                false,
              );
            }
            this.commit();
            mode.sample = s;
            return ok({ track_id: track.id, param: "sample", value: s }, true);
          }
          return err(
            "invalid_args",
            `unknown param ${JSON.stringify(param)} on a melodic sampler. Valid params: "root" (MIDI note 0–127 the sample plays unpitched at), "sample" (a "kit:<name>" ref). See list_param_descriptors`,
          );
        }
        if (instrument.type === "slicer") {
          return err(
            "invalid_args",
            `track "${track.id}" ("${track.name}") is a slicer — it has no set_instrument_param params yet. Its slices are set with set_slice_markers: {"track":"${track.id}","markers_sec":[0.0, 0.5]}`,
          );
        }
        return err("invalid_args", this.kitTrackParamMessage(track));
      }
      case "set_slice_markers": {
        const parts = this.slicerParts(args.track);
        if ("error" in parts) return parts.error;
        return this.applySliceMarkers(
          parts.track,
          parts.instrument,
          args.markers_sec,
        );
      }
      case "auto_slice": {
        const parts = this.slicerParts(args.track);
        if ("error" in parts) return parts.error;
        const { track, instrument } = parts;
        const max = slicerMaxMarkers(instrument.root_key);
        const method = args.method;
        let markers: number[];
        let truncated = false;
        if (method === "transients") {
          if (args.count !== undefined && args.count !== null) {
            return err(
              "invalid_args",
              `method "transients" takes no "count" — drop it ("count" is for method "grid"). Example: {"track":"${track.id}","method":"transients"}`,
            );
          }
          const sens =
            args.sensitivity === undefined || args.sensitivity === null
              ? 0.5
              : args.sensitivity;
          if (
            typeof sens !== "number" ||
            !Number.isFinite(sens) ||
            sens < 0 ||
            sens > 1
          ) {
            return err(
              "invalid_args",
              `sensitivity must be between 0 and 1 (got ${JSON.stringify(args.sensitivity)})`,
            );
          }
          const file = this.slicerAudioFile(track, instrument);
          if ("error" in file) return file.error;
          const dur = file.frames / file.sample_rate;
          // FAKE: seeded audio has metadata only — no waveform to run
          // onset detection on. The canned substitute is deterministic
          // per file: 16 candidates at fixed fractions of the duration,
          // of which sensitivity keeps the first
          // `1 + round(sens * 15)`, so a higher sensitivity finds more
          // onsets like the real spectral-flux detector does.
          const kept = 1 + Math.round(sens * 15);
          const times: number[] = [];
          for (let k = 0; k < kept; k++) {
            times.push((dur * (2 * k + 1)) / 32);
          }
          times.sort((a, b) => a - b);
          markers = [...new Set(times.filter((t) => t >= 0 && t < dur))];
          if (markers.length === 0) {
            return err(
              "invalid_args",
              `no transients detected in audio "${instrument.audio}" at sensitivity ${sens} — raise it (try 0.8: {"track":"${track.id}","method":"transients","sensitivity":0.8}) or slice an even grid instead: {"track":"${track.id}","method":"grid","count":16}`,
            );
          }
          truncated = markers.length > max;
          markers = markers.slice(0, max);
        } else if (method === "grid") {
          if (args.sensitivity !== undefined && args.sensitivity !== null) {
            return err(
              "invalid_args",
              `method "grid" takes no "sensitivity" — drop it ("sensitivity" is for method "transients"). Example: {"track":"${track.id}","method":"grid","count":16}`,
            );
          }
          const n = args.count;
          if (n === undefined || n === null) {
            return err(
              "invalid_args",
              `method "grid" needs "count" — how many equal slices, 1..=${max} on this slicer (root_key ${instrument.root_key} + i must stay ≤ 127). Example: {"track":"${track.id}","method":"grid","count":16}`,
            );
          }
          if (
            typeof n !== "number" ||
            !Number.isInteger(n) ||
            n < 1 ||
            n > max
          ) {
            return err(
              "invalid_args",
              `count must be between 1 and ${max} — this slicer takes at most ${max} markers (slice i plays at root_key ${instrument.root_key} + i, which must stay ≤ 127). Got ${JSON.stringify(n)}`,
            );
          }
          const file = this.slicerAudioFile(track, instrument);
          if ("error" in file) return file.error;
          const dur = file.frames / file.sample_rate;
          const step = dur / n;
          markers = [];
          for (let i = 0; i < n; i++) {
            // `round_dec(i * step, 6)` in core.
            const m = Math.round(i * step * 1e6) / 1e6;
            if (m < dur && !markers.includes(m)) markers.push(m);
          }
        } else {
          return err(
            "invalid_args",
            `method must be "transients" or "grid" (got ${JSON.stringify(args.method)}). Example: {"track":"${track.id}","method":"grid","count":16}`,
          );
        }
        const res = this.applySliceMarkers(track, instrument, markers);
        if (res.ok) {
          const value = res.value as Record<string, unknown>;
          value.method = method;
          if (method === "transients") value.truncated = truncated;
        }
        return res;
      }
      case "slicer_to_kit": {
        const parts = this.slicerParts(args.track);
        if ("error" in parts) return parts.error;
        const { track, instrument } = parts;
        const file = this.slicerAudioFile(track, instrument);
        if ("error" in file) return file.error;
        const dur = file.frames / file.sample_rate;
        const frac = (sec: number) =>
          dur > 0 ? Math.max(0, Math.min(1, sec / dur)) : 0;
        // Slice i → a one-shot pad on key root_key + i playing the
        // slicer's file over [marker_i/dur, marker_{i+1}/dur) with the
        // slicer's SLICER_EDGE_MS fades as attack/release, so a
        // converted slicer renders identically.
        const pads: FakePad[] = [];
        for (const [i, m] of instrument.markers_sec.entries()) {
          const key = instrument.root_key + i;
          if (key > 127) break;
          const next = instrument.markers_sec[i + 1];
          pads.push({
            id: this.nextId(),
            key,
            sample: instrument.audio,
            gain_db: 0,
            pan: 0,
            pitch: 0,
            start: frac(m),
            end: dur > 0 && next !== undefined ? frac(next) : 1,
            attack_ms: SLICER_EDGE_MS,
            decay_ms: 0,
            sustain: 1,
            release_ms: SLICER_EDGE_MS,
            choke: 0,
            mode: "one_shot",
            mute: false,
            solo: false,
          });
        }
        this.commit();
        track.kind.instrument = {
          type: "sampler",
          mode: { type: "kit", pads },
        };
        this.pendingLabel = `Convert slicer on "${track.name}" to a ${pads.length}-pad kit`;
        return ok(
          {
            track_id: track.id,
            pads: pads.map((p) => ({ id: p.id, key: p.key })),
            instrument: clone(track.kind.instrument),
          },
          true,
        );
      }
      case "set_track_volume":
      case "set_track_pan": {
        // Same addressing for both: `track` names a track id, a
        // return-bus id or "master" (`resolve_strip_target` in core).
        const isVolume = cmd.cmd === "set_track_volume";
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const value = args[isVolume ? "volume_db" : "pan"];
        if (isVolume) {
          if (
            typeof value !== "number" ||
            !Number.isFinite(value) ||
            value < STRIP_VOLUME_MIN_DB ||
            value > STRIP_VOLUME_MAX_DB
          ) {
            return err(
              "invalid_args",
              `volume_db must be between ${STRIP_VOLUME_MIN_DB} and ${STRIP_VOLUME_MAX_DB} dB (got ${JSON.stringify(value)}). Example: {"track":${JSON.stringify(args.track)},"volume_db":-6}`,
            );
          }
        } else if (
          typeof value !== "number" ||
          !Number.isFinite(value) ||
          value < STRIP_PAN_MIN ||
          value > STRIP_PAN_MAX
        ) {
          return err(
            "invalid_args",
            `pan must be between ${STRIP_PAN_MIN} and ${STRIP_PAN_MAX} (got ${JSON.stringify(value)}). Example: {"track":${JSON.stringify(args.track)},"pan":-0.25}`,
          );
        }
        const v = value as number;
        if (target.strip[isVolume ? "volume_db" : "pan"] === v) {
          return ok(
            { track: args.track, [isVolume ? "volume_db" : "pan"]: v },
            false,
          );
        }
        this.pendingLabel = isVolume
          ? `Set volume of ${target.label} to ${v} dB`
          : `Set pan of ${target.label} to ${v}`;
        this.commit();
        target.strip[isVolume ? "volume_db" : "pan"] = v;
        return ok(
          { track: args.track, [isVolume ? "volume_db" : "pan"]: v },
          true,
        );
      }
      case "set_send": {
        // Only tracks send — a return id or "master" gets the
        // send_source_err, an unknown id the unknown_track_err.
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (track === undefined) {
          if (
            args.track === "master" ||
            this.project.returns.some((r) => r.id === args.track)
          ) {
            return err("invalid_args", this.sendSourceMessage(args.track));
          }
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const bus = this.project.returns.find((r) => r.id === args.return_id);
        if (bus === undefined) {
          return err("invalid_args", this.unknownReturnMessage(args.return_id));
        }
        const level = args.level_db === undefined ? null : args.level_db;
        if (level !== null) {
          if (
            typeof level !== "number" ||
            !Number.isFinite(level) ||
            level < SEND_MIN_DB ||
            level > SEND_MAX_DB
          ) {
            return err(
              "invalid_args",
              `level_db must be between ${SEND_MIN_DB} and ${SEND_MAX_DB} dB, or null to remove the send (got ${JSON.stringify(level)}). Example: {"track":"${track.id}","return_id":"${bus.id}","level_db":-12}`,
            );
          }
        }
        const current = track.strip.sends[bus.id] ?? null;
        if (current === level) {
          return ok(
            { track: track.id, return_id: bus.id, level_db: level },
            false,
          );
        }
        this.pendingLabel =
          level === null
            ? `Remove send from "${track.name}" to "${bus.name}"`
            : `Send track "${track.name}" to "${bus.name}" at ${level} dB`;
        this.commit();
        if (level === null) {
          delete track.strip.sends[bus.id];
        } else {
          track.strip.sends[bus.id] = level;
        }
        return ok(
          { track: track.id, return_id: bus.id, level_db: level },
          true,
        );
      }
      case "add_return": {
        const name = checkName(args.name, "name");
        if (isErr(name)) return name;
        // The new bus is an empty strip: unity gain, centered, unmuted.
        const id = this.nextId();
        this.pendingLabel = `Add return "${name}"`;
        this.commit();
        this.project.returns.push({ id, name, strip: defaultStrip() });
        return ok({ return_id: id }, true);
      }
      case "remove_return": {
        const i = this.project.returns.findIndex(
          (r) => r.id === args.return_id,
        );
        if (i < 0) {
          return err("invalid_args", this.unknownReturnMessage(args.return_id));
        }
        const bus = this.project.returns[i];
        this.pendingLabel = `Remove return "${bus.name}"`;
        this.commit();
        this.project.returns.splice(i, 1);
        // Every send to it drops inside the same commit — from all
        // tracks, the other returns and the master — so one undo
        // restores the bus AND the sends.
        for (const t of this.project.tracks) {
          delete t.strip.sends[bus.id];
          // `drop_send_lanes_everywhere`: the send lanes pointing at
          // the removed bus drop in the same commit too.
          t.automation = (t.automation ?? []).filter(
            (l) => !(l.target.kind === "send" && l.target.return_id === bus.id),
          );
        }
        for (const r of this.project.returns) {
          delete r.strip.sends[bus.id];
        }
        delete this.project.master.sends[bus.id];
        return ok({ removed: true }, true);
      }
      case "add_effect": {
        // `kind` parses before the strip resolves, like core's
        // EffectKind::parse in add_effect.
        const kind =
          typeof args.kind === "string" && EFFECT_KINDS.includes(args.kind)
            ? args.kind
            : null;
        if (kind === null) {
          return err(
            "invalid_args",
            `unknown effect kind ${JSON.stringify(args.kind)}. Valid kinds: ${EFFECT_KINDS.join(", ")} (list_effect_kinds describes their params). Example: {"track":"<track id>","kind":"compressor"}`,
          );
        }
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const strip = target.strip;
        if (strip.fx.length >= STRIP_FX_MAX) {
          return err(
            "invalid_args",
            `strip ${JSON.stringify(args.track)} already has ${STRIP_FX_MAX} effects — the maximum. Remove one first with remove_effect: {"track":${JSON.stringify(args.track)},"effect":"<effect_id>"}. Its fx chain: ${effectChainDesc(strip)}`,
          );
        }
        const len = strip.fx.length;
        const index =
          args.index === undefined || args.index === null ? len : args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index > len
        ) {
          return err(
            "invalid_args",
            `index must be between 0 and ${len} — the chain has ${len} effects and index ${len} appends at the end (got ${JSON.stringify(args.index)}). Example: {"track":${JSON.stringify(args.track)},"kind":"${kind}","index":${len}}`,
          );
        }
        const effect_id = this.nextId();
        this.pendingLabel = `Add ${kind} to ${target.label}`;
        this.commit();
        strip.fx.splice(index, 0, defaultEffect(kind, effect_id));
        return ok({ track: args.track, effect_id, index }, true);
      }
      case "remove_effect": {
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const i = target.strip.fx.findIndex((e) => e.id === args.effect);
        if (i < 0) {
          return err(
            "invalid_args",
            unknownEffectMessage(args.track, target.strip, args.effect),
          );
        }
        const kname = target.strip.fx[i].kind;
        this.pendingLabel = `Remove ${kname} ${JSON.stringify(args.effect)} from ${target.label}`;
        this.commit();
        target.strip.fx.splice(i, 1);
        // Lanes targeting the removed effect drop inside the same
        // commit, like core's drop_automation_lanes_where — only a
        // track strip can carry lanes.
        const owner = this.project.tracks.find((t) => t.id === args.track);
        if (owner !== undefined) {
          owner.automation = (owner.automation ?? []).filter(
            (l) =>
              !(
                l.target.kind === "effect_param" &&
                l.target.effect === args.effect
              ),
          );
        }
        return ok({ track: args.track, removed: true }, true);
      }
      case "move_effect": {
        const sourceTarget = this.stripTarget(args.track);
        if ("error" in sourceTarget) return sourceTarget.error;
        const destId =
          args.to_track === undefined || args.to_track === null
            ? args.track
            : args.to_track;
        const destTarget = this.stripTarget(destId);
        if ("error" in destTarget) return destTarget.error;
        const sourceStrip = sourceTarget.strip;
        const destStrip = destTarget.strip;
        const sameStrip = sourceStrip === destStrip;
        const copy = args.copy === true;
        const from = sourceStrip.fx.findIndex((e) => e.id === args.effect);
        if (from < 0) {
          return err(
            "invalid_args",
            unknownEffectMessage(args.track, sourceStrip, args.effect),
          );
        }
        const len = destStrip.fx.length;
        const maxIndex = sameStrip && !copy ? len - 1 : len;
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index > maxIndex
        ) {
          return err(
            "invalid_args",
            `index must be between 0 and ${maxIndex} — ${
              sameStrip && !copy
                ? `the chain has ${len} effects`
                : `the destination chain has ${len} effects and index ${len} appends at the end`
            } (got ${JSON.stringify(index)}). Example: {"track":${JSON.stringify(args.track)},"effect":${JSON.stringify(args.effect)},"to_track":${JSON.stringify(destId)},"index":${maxIndex}}`,
          );
        }
        if ((!sameStrip || copy) && len >= STRIP_FX_MAX) {
          return err(
            "invalid_args",
            `strip ${JSON.stringify(destId)} already has ${STRIP_FX_MAX} effects — the maximum. Remove one first with remove_effect: {"track":${JSON.stringify(destId)},"effect":"<effect_id>"}. Its fx chain: ${effectChainDesc(destStrip)}`,
          );
        }
        if (sameStrip && !copy && from === index) {
          return ok({ track: destId, effect: args.effect, index }, false);
        }

        const fxCopy = clone(sourceStrip.fx[from]);
        const sourceEffect = fxCopy.id;
        if (copy) fxCopy.id = this.nextId();

        // Like core: a compressor's sidechain edge follows the slot, so
        // moving/copying it onto a track can close a dependency cycle.
        if (fxCopy.kind === "compressor" && typeof fxCopy.sidechain === "string") {
          const destTrackId = this.project.tracks.find((t) => t.id === destId)?.id;
          if (destTrackId !== undefined) {
            const tracksAfter = clone(this.project.tracks);
            if (!copy) {
              const src = tracksAfter.find((t) => t.id === args.track);
              if (src !== undefined) {
                src.strip.fx = src.strip.fx.filter((e) => e.id !== sourceEffect);
              }
            }
            const dest = tracksAfter.find((t) => t.id === destTrackId);
            if (dest !== undefined) {
              dest.strip.fx.splice(Math.min(index, dest.strip.fx.length), 0, fxCopy);
            }
            const edges = sidechainEdges(tracksAfter);
            const path = sidechainPath(edges, fxCopy.sidechain, destTrackId);
            if (path !== null) {
              const valid = this.project.tracks
                .filter((t) => sidechainPath(edges, t.id, destTrackId) === null)
                .map((t) => `${t.id} ("${t.name}")`)
                .join(", ");
              return err(
                "sidechain_cycle",
                `sidechain source "${fxCopy.sidechain}" on track "${destTrackId}" would close a cycle: ${destTrackId} → ${path.join(" → ")}. Clear one with set_compressor_sidechain source null, or pick another source — valid sources without a cycle: ${valid === "" ? "none — every track would close a cycle" : valid}`,
              );
            }
          }
        }

        this.pendingLabel = sameStrip
          ? `${copy ? "Copy" : "Move"} effect ${JSON.stringify(args.effect)} on ${destTarget.label} to position ${index}`
          : `${copy ? "Copy" : "Move"} effect ${JSON.stringify(args.effect)} from ${sourceTarget.label} to ${destTarget.label} at position ${index}`;
        this.commit();

        if (sameStrip && !copy) {
          const [fx] = sourceStrip.fx.splice(from, 1);
          sourceStrip.fx.splice(index, 0, fx);
          return ok({ track: destId, effect: args.effect, index }, true);
        }
        if (!copy) {
          sourceStrip.fx.splice(from, 1);
          // Lanes live on their own track and cannot follow an effect to
          // another strip; core drops them in the same commit.
          const owner = this.project.tracks.find((t) => t.id === args.track);
          if (owner !== undefined) {
            owner.automation = (owner.automation ?? []).filter(
              (l) =>
                !(
                  l.target.kind === "effect_param" &&
                  l.target.effect === args.effect
                ),
            );
          }
        }
        destStrip.fx.splice(index, 0, fxCopy);
        return ok(
          copy
            ? {
                track: destId,
                effect: fxCopy.id,
                source_effect: sourceEffect,
                copied: true,
                index,
              }
            : { track: destId, effect: fxCopy.id, index },
          true,
        );
      }
      case "set_effect_bypass": {
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const fx = target.strip.fx.find((e) => e.id === args.effect);
        if (fx === undefined) {
          return err(
            "invalid_args",
            unknownEffectMessage(args.track, target.strip, args.effect),
          );
        }
        const bypass = args.bypass;
        if (typeof bypass !== "boolean") {
          return err(
            "invalid_args",
            `bypass must be true or false (got ${JSON.stringify(bypass)}). Example: {"track":${JSON.stringify(args.track)},"effect":${JSON.stringify(args.effect)},"bypass":true}`,
          );
        }
        if (fx.bypass === bypass) {
          return ok({ track: args.track, effect: args.effect, bypass }, false);
        }
        this.pendingLabel = `${bypass ? "Bypass" : "Un-bypass"} ${fx.kind} on ${target.label}`;
        this.commit();
        fx.bypass = bypass;
        return ok({ track: args.track, effect: args.effect, bypass }, true);
      }
      case "set_effect_param": {
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const fx = target.strip.fx.find((e) => e.id === args.effect);
        if (fx === undefined) {
          return err(
            "invalid_args",
            unknownEffectMessage(args.track, target.strip, args.effect),
          );
        }
        const descs = EFFECT_PARAMS[fx.kind] ?? [];
        const d = descs.find((p) => p.id === args.param);
        if (d === undefined) {
          return err(
            "invalid_args",
            `unknown param ${JSON.stringify(args.param)} on a ${fx.kind}. Its params: ${effectParamList(descs)}. Example: {"track":${JSON.stringify(args.track)},"effect":${JSON.stringify(args.effect)},"param":"${descs[0]?.id ?? ""}","value":${descs[0]?.default ?? 0}}`,
          );
        }
        const value = args.value;
        // Commands never clamp — out-of-range or non-finite is
        // rejected with the param's min–max (core.rs set_effect_param).
        if (
          typeof value !== "number" ||
          !Number.isFinite(value) ||
          value < d.min ||
          value > d.max
        ) {
          return err(
            "invalid_args",
            `${d.id} must be between ${d.min} and ${d.max} (got ${JSON.stringify(value)}). Example: {"track":${JSON.stringify(args.track)},"effect":${JSON.stringify(args.effect)},"param":"${d.id}","value":${d.default}}`,
          );
        }
        if (d.kind === "int" && value % 1 !== 0) {
          return err(
            "invalid_args",
            `${d.id} is an int param ${d.min}–${d.max} and must be a whole number (got ${value})`,
          );
        }
        if (fx.params[d.id] === value) {
          return ok(
            { track: args.track, effect: args.effect, param: d.id, value },
            false,
          );
        }
        this.pendingLabel = `Set ${d.id} of ${fx.kind} on ${target.label} to ${value}`;
        this.commit();
        fx.params[d.id] = value;
        return ok(
          { track: args.track, effect: args.effect, param: d.id, value },
          true,
        );
      }
      case "set_compressor_sidechain": {
        const target = this.stripTarget(args.track);
        if ("error" in target) return target.error;
        const fx = target.strip.fx.find((e) => e.id === args.effect);
        if (fx === undefined) {
          return err(
            "invalid_args",
            unknownEffectMessage(args.track, target.strip, args.effect),
          );
        }
        if (fx.kind !== "compressor") {
          return err(
            "invalid_args",
            `effect ${JSON.stringify(args.effect)} is a ${fx.kind} — only a compressor takes a sidechain source. Add one with add_effect: {"track":${JSON.stringify(args.track)},"kind":"compressor"}`,
          );
        }
        const source = args.source === undefined ? null : args.source;
        if (source !== null) {
          if (
            typeof source !== "string" ||
            source === "master" ||
            this.project.returns.some((r) => r.id === source)
          ) {
            return err("invalid_args", this.sidechainSourceMessage(source));
          }
          if (!this.project.tracks.some((t) => t.id === source)) {
            return err("invalid_args", this.unknownTrackMessage(source));
          }
          // A cycle needs the sidechained strip to be a track —
          // returns and the master render after all tracks, so a
          // track→return/master edge can never close.
          const tid = this.project.tracks.find((t) => t.id === args.track)?.id;
          if (tid !== undefined) {
            const edges = sidechainEdges(this.project.tracks);
            const path = sidechainPath(edges, source, tid);
            if (path !== null) {
              const valid = this.project.tracks
                .filter((t) => sidechainPath(edges, t.id, tid) === null)
                .map((t) => `${t.id} ("${t.name}")`)
                .join(", ");
              return err(
                "sidechain_cycle",
                `sidechain source "${source}" on track "${tid}" would close a cycle: ${tid} → ${path.join(" → ")}. Clear one with set_compressor_sidechain source null, or pick another source — valid sources without a cycle: ${valid === "" ? "none — every track would close a cycle" : valid}`,
              );
            }
          }
        }
        if (fx.sidechain === source) {
          return ok({ track: args.track, effect: args.effect, source }, false);
        }
        this.pendingLabel =
          source === null
            ? `Clear sidechain on ${target.label} compressor`
            : `Sidechain ${target.label} compressor to "${this.project.tracks.find((t) => t.id === source)?.name ?? source}"`;
        this.commit();
        fx.sidechain = source;
        return ok({ track: args.track, effect: args.effect, source }, true);
      }
      case "add_automation_lane": {
        const track = this.automationTrack(args.track);
        if ("error" in track) return track.error;
        const target = parseAutomationTarget(args.target);
        const returnIds = new Set(this.project.returns.map((r) => r.id));
        if (
          target === null ||
          automationTargetRange(track, returnIds, target) === null
        ) {
          // `invalid_automation_target_err`: echoes what was asked and
          // lists every target that DOES resolve on this track.
          return err(
            "invalid_args",
            `invalid automation target ${JSON.stringify(args.target)} on track "${track.id}" — it does not resolve there (a send needs a return id from get_context → returns, an instrument_param a param id the instrument has, an effect_param an effect id on the track's strip plus one of its param ids). Valid targets on this track: ${automationTargetsDesc(this.project.returns, track)}`,
          );
        }
        const lanes = (track.automation ??= []);
        const existing = lanes.find((l) =>
          sameAutomationTarget(l.target, target),
        );
        if (existing !== undefined) {
          return err(
            "invalid_args",
            `track "${track.id}" already automates ${automationTargetDesc(target)} — lane "${existing.id}". Retarget that lane's points with set_automation_points, or remove it with remove_automation_lane: {"track":"${track.id}","lane":"${existing.id}"}`,
          );
        }
        if (lanes.length >= AUTOMATION_LANES_MAX) {
          return err(
            "invalid_args",
            `track "${track.id}" already has ${AUTOMATION_LANES_MAX} automation lanes — the maximum. Remove one first with remove_automation_lane: {"track":"${track.id}","lane":"<lane_id>"}. Its lanes: ${lanes.map((l) => `"${l.id}" (${automationTargetDesc(l.target)})`).join(", ")}`,
          );
        }
        const lane_id = this.nextId();
        this.pendingLabel = `Add ${automationTargetDesc(target)} lane to "${track.name}"`;
        this.commit();
        lanes.push({ id: lane_id, target, points: [] });
        return ok({ track: track.id, lane_id }, true);
      }
      case "set_automation_points": {
        const track = this.automationTrack(args.track);
        if ("error" in track) return track.error;
        const lane = (track.automation ?? []).find((l) => l.id === args.lane);
        if (lane === undefined) {
          return err("invalid_args", this.unknownLaneMessage(track, args.lane));
        }
        const raw = args.points;
        const example = `{"track":"${track.id}","lane":"${lane.id}","points":[{"ticks":0,"value":0},{"ticks":3840,"value":-12}]}`;
        if (!Array.isArray(raw)) {
          return err(
            "invalid_args",
            `points must be an array of {"ticks":<u64>,"value":<f64>} (got ${JSON.stringify(raw)}). Example: ${example}`,
          );
        }
        if (raw.length > AUTOMATION_POINTS_MAX) {
          return err(
            "invalid_args",
            `points has ${raw.length} entries, above the ${AUTOMATION_POINTS_MAX}-point lane cap — split the curve into fewer breakpoints. Example: ${example}`,
          );
        }
        const points: FakeAutomationPoint[] = [];
        for (const p of raw) {
          const o = p as Record<string, unknown> | null;
          const ticks = o?.ticks;
          if (
            typeof ticks !== "number" ||
            !Number.isInteger(ticks) ||
            ticks < 0 ||
            ticks > TICKS_I64_MAX
          ) {
            return err(
              "invalid_args",
              `ticks must be between 0 and ${TICKS_I64_MAX} (got ${JSON.stringify(ticks)}) — the doc stores ticks as i64`,
            );
          }
          points.push({ ticks, value: o?.value as number });
        }
        // The command sorts by ticks; duplicate ticks are rejected,
        // not merged (the last value would win in a remote merge, so
        // the command asks for one).
        points.sort((a, b) => a.ticks - b.ticks);
        for (let i = 1; i < points.length; i++) {
          if (points[i].ticks === points[i - 1].ticks) {
            return err(
              "invalid_args",
              `points has more than one breakpoint at tick ${points[i].ticks} — each ticks value may appear once (the last value would win in a remote merge, so the command asks for one). Fix the duplicate and retry`,
            );
          }
        }
        const returnIds = new Set(this.project.returns.map((r) => r.id));
        const range = automationTargetRange(track, returnIds, lane.target);
        if (range === null) {
          // A materialized lane always resolves — its target was
          // validated at materialize — so this is unreachable; fail
          // cleanly instead of trusting that.
          return err(
            "invalid_args",
            `lane "${lane.id}"'s target no longer exists on track "${track.id}" — remove it with remove_automation_lane and re-add it with add_automation_lane`,
          );
        }
        const [min, max] = range;
        for (const p of points) {
          if (
            typeof p.value !== "number" ||
            !Number.isFinite(p.value) ||
            p.value < min ||
            p.value > max
          ) {
            return err(
              "invalid_args",
              `value for ${automationTargetDesc(lane.target)} must be between ${min} and ${max} (got ${JSON.stringify(p.value)} at tick ${p.ticks}). Example: {"track":"${track.id}","lane":"${lane.id}","points":[{"ticks":0,"value":${min}},{"ticks":3840,"value":${max}}]}`,
            );
          }
        }
        // Same-list no-op, like core: changed:false, no undo step.
        if (
          lane.points.length === points.length &&
          lane.points.every(
            (p, i) =>
              p.ticks === points[i].ticks && p.value === points[i].value,
          )
        ) {
          return ok(
            { track: track.id, lane: lane.id, points: points.length },
            false,
          );
        }
        this.pendingLabel = `Set ${automationTargetDesc(lane.target)} lane points on "${track.name}" (${points.length} breakpoints)`;
        this.commit();
        lane.points = points;
        return ok(
          { track: track.id, lane: lane.id, points: points.length },
          true,
        );
      }
      case "remove_automation_lane": {
        const track = this.automationTrack(args.track);
        if ("error" in track) return track.error;
        const lanes = (track.automation ??= []);
        const i = lanes.findIndex((l) => l.id === args.lane);
        if (i < 0) {
          return err("invalid_args", this.unknownLaneMessage(track, args.lane));
        }
        this.pendingLabel = `Remove ${automationTargetDesc(lanes[i].target)} lane from "${track.name}"`;
        this.commit();
        lanes.splice(i, 1);
        return ok({ track: track.id, removed: true }, true);
      }
      case "add_library_folder": {
        const path = args.path;
        if (typeof path !== "string" || path.trim() === "") {
          return err(
            "invalid_args",
            'path must be an existing directory, e.g. {"path":"/home/ada/samples"}',
          );
        }
        if (this.libraryDirs !== null && !this.libraryDirs.has(path)) {
          return err(
            "invalid_args",
            `library folder ${JSON.stringify(path)} does not exist or is not readable. Pass an existing directory.`,
          );
        }
        if (!this.libraryFolders.includes(path)) {
          this.libraryFolders.push(path);
        }
        return ok({ folders: [...this.libraryFolders] }, false);
      }
      case "remove_library_folder": {
        // `remove_library_folder` in core.rs: matched by canonical path;
        // the fake has no filesystem, so the literal string must match.
        // Runtime only — changed:false like add_library_folder.
        const path = args.path;
        const i =
          typeof path === "string" ? this.libraryFolders.indexOf(path) : -1;
        if (i === -1) {
          const known =
            this.libraryFolders.length === 0
              ? "(none)"
              : this.libraryFolders.join(", ");
          return err(
            "invalid_args",
            `unknown library folder ${JSON.stringify(path)}. Current folders: ${known}. Pass one of those paths.`,
          );
        }
        this.libraryFolders.splice(i, 1);
        return ok({ folders: [...this.libraryFolders] }, false);
      }
      // `download_model` is a host-side job in core: fetch + verify the
      // model files in the background, then index the library folders.
      // The fake has no network or background jobs — the download and
      // the indexing it kicks both finish inside the call, so the
      // model is ready by the next ml_status. Runtime only: nothing is
      // written to the doc, changed:false like add_library_folder.
      case "download_model": {
        const name = args.name;
        if (typeof name !== "string" || !FAKE_MODELS.includes(name)) {
          return err(
            "invalid_args",
            `unknown model ${JSON.stringify(name)}. Available: ${FAKE_MODELS.join(", ")}`,
          );
        }
        const wasReady = this.readyModels.has(name);
        this.readyModels.add(name);
        return ok({ status: wasReady ? "ready" : "downloading" }, false);
      }
      // `hum_to_notes`/`beatbox_to_pattern` run the host's ML workers
      // in the real app — the fake's stand-in for the model is the
      // fixed one-bar take above (HUM_TAKE / BEATBOX_TAKE). The
      // `audio` source still lands synchronously like before
      // (`land_capture`'s new-active-alternative write as ONE commit,
      // undo label "Hum to notes"/"Beatbox to pattern"); `record_bars`
      // is a host-side job instead: this call returns the job_id at
      // once and each `job_status` poll records a bar until
      // `finishCaptureJob` lands the take.
      case "hum_to_notes": {
        const badSource = this.captureSource(
          "hum_to_notes",
          args.audio,
          args.record_bars,
        );
        if (badSource !== null) return badSource;
        if (
          args.key_snap !== undefined &&
          args.key_snap !== null &&
          typeof args.key_snap !== "boolean"
        ) {
          return err(
            "invalid_args",
            `key_snap must be true or false (got ${JSON.stringify(args.key_snap)}). Example: {"track":"<track_id>","record_bars":4,"key_snap":false}`,
          );
        }
        const track = this.melodicTrack(args.track);
        if (!("id" in track)) return track;
        const notes: FakeNote[] = HUM_TAKE.map(([key, start, len]) => ({
          id: "",
          key,
          start,
          len,
          vel: DEFAULT_VELOCITY,
          detune: 0,
        }));
        if (args.audio !== undefined && args.audio !== null) {
          return this.landCapture(track, notes, "hum");
        }
        const busy = this.captureBusy();
        if (busy !== null) return busy;
        // Arm-time gate, like the host: never record into a missing model.
        if (!this.modelReady("basic-pitch")) {
          return err(
            "model_missing",
            'hum_to_notes/transcribe_audio need the local Basic Pitch model and the ONNX Runtime, which are not ready on this machine: call download_model {"name":"basic-pitch"}, poll ml_status until the model is ready, then retry',
          );
        }
        const jobId = `capture-${++this.captureCounter}`;
        this.jobs.set(jobId, {
          id: jobId,
          kind: "hum_to_notes",
          state: "running",
          progress: 0,
          polls: 0,
          track: track.id,
          notes,
          barsDone: 0,
          barsTotal: args.record_bars as number,
          wasPlaying: this.playing,
          startTick: this.playheadTicks,
          error: null,
          result: null,
        });
        // The take honestly rolls the transport: armed from stopped it
        // starts playback like `play`, and hands it back when it ends.
        if (!this.playing) this.playing = true;
        return ok({ job_id: jobId, bars: args.record_bars }, false);
      }
      // `transcribe_audio`: core validates (melodic track, quantize,
      // key range, an audio id or audio CLIP id) and lands like
      // hum_to_notes. The fake's stand-in for Basic Pitch is HUM_TAKE;
      // shortcut: it always lands at tick 0 (core places a new clip
      // where the source plays) — model it if a UI test needs it.
      case "transcribe_audio": {
        const track = this.melodicTrack(args.track);
        if (!("id" in track)) return track;
        const quantize = args.quantize ?? "16th";
        if (
          !["16th", "16th_triplet", "8th_triplet", "off"].includes(
            quantize as string,
          )
        ) {
          return err(
            "invalid_args",
            `unknown quantize ${JSON.stringify(quantize)} — pass "16th" (default), "16th_triplet", "8th_triplet" or "off"`,
          );
        }
        const src = args.source;
        const clipHit = this.findClip(src);
        const isAudio =
          typeof src === "string" && this.project.audio[src] !== undefined;
        if (!isAudio && clipHit?.clip.type !== "audio_clip") {
          return err("invalid_args", this.unknownAudioMessage(src));
        }
        const lo = typeof args.min_key === "number" ? args.min_key : 0;
        const hi = typeof args.max_key === "number" ? args.max_key : 127;
        const notes: FakeNote[] = HUM_TAKE.filter(
          ([key]) => key >= lo && key <= hi,
        ).map(([key, start, len]) => ({
          id: "",
          key,
          start,
          len,
          vel: DEFAULT_VELOCITY,
          detune: 0,
        }));
        if (notes.length === 0) {
          return err(
            "invalid_args",
            `no notes detected in MIDI ${lo}..${hi} — widen min_key/max_key`,
          );
        }
        const landed = this.landCapture(track, notes, "hum");
        if (!landed.ok) return landed;
        return ok(
          { ...(landed.value as object), notes: notes.length },
          landed.changed,
        );
      }
      case "beatbox_to_pattern": {
        const badSource = this.captureSource(
          "beatbox_to_pattern",
          args.audio,
          args.record_bars,
        );
        if (badSource !== null) return badSource;
        const kit = this.kitTrackFor(args.track);
        if (!("track" in kit)) return kit;
        // `land_beatbox` resolves each label the take uses before any
        // write — first-appearance order, so a kit missing several
        // pads reports the earliest hit's label.
        const keys = new Map<"kick" | "snare" | "hat", number>();
        for (const [label] of BEATBOX_TAKE) {
          if (keys.has(label)) continue;
          const key = beatboxPad(kit.track.id, kit.pads, label);
          if (typeof key !== "number") return key;
          keys.set(label, key);
        }
        const notes: FakeNote[] = BEATBOX_TAKE.map(([label, start]) => ({
          // Every take label resolved above — the `!` cannot miss.
          id: "",
          key: keys.get(label)!,
          start,
          len: STEP_TICKS,
          vel: DEFAULT_VELOCITY,
          detune: 0,
        })).sort((a, b) => a.start - b.start || a.key - b.key);
        if (args.audio !== undefined && args.audio !== null) {
          return this.landCapture(kit.track, notes, "beatbox");
        }
        const busy = this.captureBusy();
        if (busy !== null) return busy;
        const jobId = `capture-${++this.captureCounter}`;
        this.jobs.set(jobId, {
          id: jobId,
          kind: "beatbox_to_pattern",
          state: "running",
          progress: 0,
          polls: 0,
          track: kit.track.id,
          notes,
          barsDone: 0,
          barsTotal: args.record_bars as number,
          wasPlaying: this.playing,
          startTick: this.playheadTicks,
          error: null,
          result: null,
        });
        // The take honestly rolls the transport: armed from stopped it
        // starts playback like `play`, and hands it back when it ends.
        if (!this.playing) this.playing = true;
        return ok({ job_id: jobId, bars: args.record_bars }, false);
      }
      // `split_stems` is a host-side job in core: the model must be
      // downloaded, then the split runs in the background while
      // `job_status` reports progress — the stems land as new audio
      // tracks when it finishes. The fake has no worker thread: the
      // job record goes on the table here and each `job_status` poll
      // advances it until `finishStemJob` lands the tracks (ONE commit,
      // one undo step). Runtime only: this call changes nothing in the
      // doc, changed:false like download_model.
      case "split_stems": {
        // `audio` may be an audio clip id: its active take's audio.
        // shortcut: the fake splits the whole file, never just the clip.
        const stemClip = this.findClip(args.audio)?.clip;
        const audioId =
          stemClip?.type === "audio_clip"
            ? stemClip.takes[stemClip.active]?.audio
            : args.audio;
        const file =
          typeof audioId === "string"
            ? this.project.audio[audioId]
            : undefined;
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.audio));
        }
        // `validate_split_stems`: a missing list means all four; a
        // given one must be non-empty, valid and duplicate-free, and
        // normalizes to STEM_NAMES (model) order.
        let stems: string[];
        if (args.stems === undefined || args.stems === null) {
          stems = [...STEM_NAMES];
        } else if (!Array.isArray(args.stems) || args.stems.length === 0) {
          return err(
            "invalid_args",
            `stems must not be empty — pass a subset of [${STEM_NAMES.join(", ")}] or omit it for all four`,
          );
        } else {
          const seen = new Set<string>();
          for (const s of args.stems) {
            if (typeof s !== "string" || !STEM_NAMES.includes(s)) {
              return err(
                "invalid_args",
                `unknown stem ${JSON.stringify(s)}. Valid stems: ${STEM_NAMES.join(", ")} — pass a subset or omit \`stems\` for all four`,
              );
            }
            if (seen.has(s)) {
              return err(
                "invalid_args",
                `duplicate stem ${JSON.stringify(s)} — pass each of ${STEM_NAMES.join(", ")} at most once`,
              );
            }
            seen.add(s);
          }
          stems = STEM_NAMES.filter((n) => seen.has(n));
        }
        if (!this.modelReady("htdemucs")) {
          return err(
            "invalid_args",
            'model "htdemucs" is not downloaded. Run download_model {"name":"htdemucs"} or scripts/fetch-models.sh',
          );
        }
        const jobId = this.nextId();
        this.jobs.set(jobId, {
          id: jobId,
          kind: "split_stems",
          state: "running",
          progress: 0,
          polls: 0,
          audio: file.id,
          stems,
          error: null,
          result: null,
        });
        return ok({ job_id: jobId }, false);
      }
      case "resynthesize_note": {
        const resClip = this.findClip(args.audio)?.clip;
        const audioId =
          resClip?.type === "audio_clip"
            ? resClip.takes[resClip.active]?.audio
            : args.audio;
        const file =
          typeof audioId === "string"
            ? this.project.audio[audioId]
            : undefined;
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.audio));
        }
        const base = file.name.replace(/\.[^.]+$/, "") || "audio";
        const newAudioId = this.nextId();
        const newTrackId = this.nextId();
        const newClipId = this.nextId();
        const start = resClip?.type === "audio_clip" ? resClip.start : 0;
        const len = Math.max(
          1,
          Math.round(
            (file.frames / Math.max(1, file.sample_rate)) *
              ((this.project.tempo_bpm * 960) / 60),
          ),
        );
        this.project.audio[newAudioId] = {
          id: newAudioId,
          hash: `resynth-${newAudioId}`,
          name: `resynth_${base}.wav`,
          sample_rate: file.sample_rate,
          channels: 1,
          frames: file.frames,
          order: Object.keys(this.project.audio).length + 1,
          derived_from: { audio: file.id, kind: "resynth" },
        };
        this.project.tracks.push({
          id: newTrackId,
          name: `Resynth: ${base}`,
          color: this.project.tracks.length % TRACK_COLOR_COUNT,
          role: "other",
          kind: { type: "audio", arm: false, monitor: false },
          clips: [
            {
              type: "audio_clip",
              id: newClipId,
              takes: [{ audio: newAudioId, src_offset_sec: 0 }],
              active: 0,
              start,
              len,
              gain_db: 0,
              fade_in: 0,
              fade_out: 0,
              fade_curve: "linear",
              muted: false,
            },
          ],
          strip: defaultStrip(),
          automation: [],
          mute: false,
          solo: false,
        });
        return ok(
          {
            audio_id: newAudioId,
            track_id: newTrackId,
            f0_hz: 261.63,
            partials: 8,
            ruler: {
              distance: 0.12,
              passed: true,
              clipping: false,
              non_finite: false,
              dc_offset: false,
            },
            summary: `Resynthesized "${base}" (261.6 Hz, 8 partials, ruler distance 0.120, passed)`,
          },
          true,
        );
      }
      case "resynth_instrument": {
        const resClip = this.findClip(args.audio)?.clip;
        const audioId =
          resClip?.type === "audio_clip"
            ? resClip.takes[resClip.active]?.audio
            : args.audio;
        const file =
          typeof audioId === "string"
            ? this.project.audio[audioId]
            : undefined;
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.audio));
        }
        const base = file.name.replace(/\.[^.]+$/, "") || "note";
        const newTrackId = this.nextId();
        const newPatternId = this.nextId();
        const newSlotId = this.nextId();
        const newClipId = this.nextId();
        const attackAudioId = this.nextId();
        this.project.audio[attackAudioId] = {
          id: attackAudioId,
          hash: `attack-${attackAudioId}`,
          name: `attack_${base}.wav`,
          sample_rate: file.sample_rate,
          channels: 1,
          frames: Math.min(file.frames, Math.round(file.sample_rate * 0.03)),
          order: Object.keys(this.project.audio).length + 1,
          derived_from: { audio: file.id, kind: "resynth_attack" },
        };
        const model = {
          source_name: base,
          f0_hz: 261.63,
          root_key: 60,
          duration_sec: 1.0,
          partials: [
            { freq_ratio: 1, gain: 1, env: [0.6, 0.4, 0.2, 0] },
            { freq_ratio: 2, gain: 1, env: [0.3, 0.18, 0.08, 0] },
          ],
          noise_bands: [],
          attack_audio: attackAudioId,
          attack_ms: 30,
          brightness: 0,
          decay_stretch: 1,
          freeze_sec: null,
          morph_amount: 0,
          morph_target: null,
        };
        this.project.patterns[newPatternId] = {
          id: newPatternId,
          name: `Pattern ${Object.keys(this.project.patterns).length + 1}`,
          length_ticks: 15360,
          swing: 0,
          row_lengths: {},
          notes: [],
          origin: { type: "manual" },
        };
        this.project.slots[newSlotId] = {
          id: newSlotId,
          track: newTrackId,
          variants: [newPatternId],
          active: 0,
          keeper: null,
        };
        this.project.tracks.push({
          id: newTrackId,
          name:
            typeof args.name === "string" && args.name.trim() !== ""
              ? args.name
              : `Resynth: ${base}`,
          color: this.project.tracks.length % TRACK_COLOR_COUNT,
          role: "lead",
          kind: {
            type: "instrument",
            instrument: { type: "resynth", model } as never,
          },
          clips: [
            {
              type: "pattern_clip",
              id: newClipId,
              slot: newSlotId,
              start: 0,
              len: 15360,
              offset: 0,
              muted: false,
            },
          ],
          strip: defaultStrip(),
          automation: [],
          mute: false,
          solo: false,
        });
        return ok(
          {
            track_id: newTrackId,
            attack_audio_id: attackAudioId,
            pattern_id: newPatternId,
            slot_id: newSlotId,
            clip_id: newClipId,
            f0_hz: 261.63,
            root_key: 60,
            partials: 2,
            summary: `Created playable resynth instrument from "${base}" (261.6 Hz, root MIDI 60, 2 partials, 30 ms attack splice)`,
          },
          true,
        );
      }
      case "sculpt_resynth": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (track === undefined) {
          return err("not_found", this.unknownTrackMessage(args.track));
        }
        const inst =
          track.kind.type === "instrument"
            ? (track.kind.instrument as unknown as {
                type?: string;
                model?: Record<string, unknown>;
              })
            : undefined;
        if (inst?.type !== "resynth" || !inst.model) {
          return err(
            "invalid_args",
            `track ${JSON.stringify(args.track)} is not a resynth instrument`,
          );
        }
        const m = inst.model;
        if (typeof args.brightness === "number") m.brightness = args.brightness;
        if (typeof args.decay_stretch === "number")
          m.decay_stretch = args.decay_stretch;
        if (args.unfreeze === true) m.freeze_sec = null;
        else if (typeof args.freeze_sec === "number")
          m.freeze_sec = args.freeze_sec;
        if (typeof args.morph_amount === "number")
          m.morph_amount = args.morph_amount;
        if (typeof args.attack_ms === "number") m.attack_ms = args.attack_ms;
        if (Array.isArray(args.partial_gains) && Array.isArray(m.partials)) {
          for (const e of args.partial_gains as {
            index?: number;
            gain?: number;
          }[]) {
            if (
              typeof e.index === "number" &&
              typeof e.gain === "number" &&
              m.partials[e.index]
            ) {
              (m.partials[e.index] as { gain: number }).gain = e.gain;
            }
          }
        }
        return ok(
          {
            track_id: track.id,
            brightness: m.brightness,
            decay_stretch: m.decay_stretch,
            freeze_sec: m.freeze_sec,
            morph_amount: m.morph_amount,
            attack_ms: m.attack_ms,
          },
          true,
        );
      }
      case "set_resynth_morph_target": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (track === undefined) {
          return err("not_found", this.unknownTrackMessage(args.track));
        }
        const inst =
          track.kind.type === "instrument"
            ? (track.kind.instrument as unknown as {
                type?: string;
                model?: Record<string, unknown>;
              })
            : undefined;
        if (inst?.type !== "resynth" || !inst.model) {
          return err(
            "invalid_args",
            `track ${JSON.stringify(args.track)} is not a resynth instrument`,
          );
        }
        const resClip = this.findClip(args.audio)?.clip;
        const audioId =
          resClip?.type === "audio_clip"
            ? resClip.takes[resClip.active]?.audio
            : args.audio;
        const file =
          typeof audioId === "string"
            ? this.project.audio[audioId]
            : undefined;
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.audio));
        }
        const base = file.name.replace(/\.[^.]+$/, "") || "target";
        inst.model.morph_target = {
          source_name: base,
          partials: [{ freq_ratio: 1, gain: 1, env: [0.5, 0.25, 0] }],
          noise_bands: [],
        };
        if (typeof args.amount === "number") {
          inst.model.morph_amount = args.amount;
        } else if (
          typeof inst.model.morph_amount !== "number" ||
          inst.model.morph_amount <= 0
        ) {
          inst.model.morph_amount = 0.5;
        }
        return ok(
          {
            track_id: track.id,
            target_name: base,
            target_partials: 1,
            morph_amount: inst.model.morph_amount,
          },
          true,
        );
      }
      case "match_synth": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (track === undefined) {
          return err("not_found", this.unknownTrackMessage(args.track));
        }
        const inst =
          track.kind.type === "instrument" ? track.kind.instrument : undefined;
        if (
          inst?.type !== "synth" ||
          Number(inst.params?.synth_model ?? 0) < 0.5
        ) {
          return err(
            "invalid_args",
            `track ${JSON.stringify(args.track)} does not use the DVN-1 Osmium voice — load preset "osmium" first`,
          );
        }
        const resClip = this.findClip(args.target)?.clip;
        const audioId =
          resClip?.type === "audio_clip"
            ? resClip.takes[resClip.active]?.audio
            : args.target;
        const file =
          typeof audioId === "string"
            ? this.project.audio[audioId]
            : undefined;
        if (file === undefined) {
          return err("invalid_args", this.unknownAudioMessage(args.target));
        }
        const base = file.name.replace(/\.[^.]+$/, "") || "note";
        inst.params.cutoff_hz = 1200;
        inst.params.amp_decay_ms = 240;
        return ok(
          {
            track_id: track.id,
            f0_hz: 261.63,
            midi_key: 60,
            renders: 48,
            distance_before: 0.42,
            distance_after: 0.14,
            ruler_passed: true,
            summary: `Matched Osmium to "${base}" (261.6 Hz, 48 renders): ruler distance 0.420 → 0.140`,
          },
          true,
        );
      }
      // `cancel_job`: a still-running job stops and this returns its
      // new state; an ended job reports the final one. Runtime only —
      // cancelling never removes tracks a finished job already landed
      // (undo does), changed:false.
      case "cancel_job": {
        const job =
          typeof args.job_id === "string"
            ? this.jobs.get(args.job_id)
            : undefined;
        if (job === undefined) {
          return err("invalid_args", this.unknownJobMessage(args.job_id));
        }
        if (job.state === "running") {
          if (job.kind === "split_stems") {
            job.state = "cancelled";
          } else {
            this.endCaptureJob(job, "cancelled", null);
          }
        }
        return ok({ job_id: job.id, state: job.state }, false);
      }
      // Runtime-only preview commands: they validate like the core but
      // change nothing (changed:false), matching the real preview voice.
      case "preview_param": {
        const target = args.target as
          | {
              kind?: unknown;
              track?: unknown;
              return_id?: unknown;
              effect?: unknown;
              param?: unknown;
            }
          | undefined;
        const value = args.value;
        if (
          target === undefined ||
          typeof target.kind !== "string" ||
          typeof value !== "number" ||
          !Number.isFinite(value)
        ) {
          return err(
            "invalid_args",
            `preview_param needs a target object and a finite numeric value. Example: {"target":{"kind":"track_pan","track":"t1"},"value":-0.25}`,
          );
        }
        if (target.kind === "track_volume" || target.kind === "track_pan") {
          const resolved = this.stripTarget(target.track);
          if ("error" in resolved) return resolved.error;
          const isVolume = target.kind === "track_volume";
          const [min, max] = isVolume
            ? [STRIP_VOLUME_MIN_DB, STRIP_VOLUME_MAX_DB]
            : [STRIP_PAN_MIN, STRIP_PAN_MAX];
          if (value < min || value > max) {
            return err(
              "invalid_args",
              `${isVolume ? "volume_db" : "pan"} must be between ${min} and ${max} (got ${value})`,
            );
          }
          return ok({ track: target.track, value }, false);
        }
        if (target.kind === "send") {
          const track = this.project.tracks.find((t) => t.id === target.track);
          if (track === undefined) {
            return err("invalid_args", this.unknownTrackMessage(target.track));
          }
          if (!this.project.returns.some((r) => r.id === target.return_id)) {
            return err(
              "invalid_args",
              `unknown return ${JSON.stringify(target.return_id)}. Valid returns: ${this.project.returns.map((r) => r.id).join(", ")}`,
            );
          }
          if (value < SEND_MIN_DB || value > SEND_MAX_DB) {
            return err(
              "invalid_args",
              `level_db must be between ${SEND_MIN_DB} and ${SEND_MAX_DB} dB (got ${value})`,
            );
          }
          return ok(
            { track: target.track, return_id: target.return_id, level_db: value },
            false,
          );
        }
        if (target.kind === "effect_param") {
          const resolved = this.stripTarget(target.track);
          if ("error" in resolved) return resolved.error;
          const fx = resolved.strip.fx.find((e) => e.id === target.effect);
          if (fx === undefined) {
            return err(
              "invalid_args",
              unknownEffectMessage(target.track, resolved.strip, target.effect),
            );
          }
          const d = (EFFECT_PARAMS[fx.kind] ?? []).find(
            (p) => p.id === target.param,
          );
          if (d === undefined) {
            return err(
              "invalid_args",
              `unknown param ${JSON.stringify(target.param)} on a ${fx.kind}`,
            );
          }
          if (
            value < d.min ||
            value > d.max ||
            (d.kind === "int" && value % 1 !== 0)
          ) {
            return err(
              "invalid_args",
              `${d.id} must be between ${d.min} and ${d.max}${d.kind === "int" ? " as a whole number" : ""} (got ${value})`,
            );
          }
          return ok(
            { track: target.track, effect: target.effect, param: d.id, value },
            false,
          );
        }
        if (target.kind === "instrument_param") {
          const track = this.project.tracks.find((t) => t.id === target.track);
          if (track === undefined) {
            return err("invalid_args", this.unknownTrackMessage(target.track));
          }
          if (track.kind.type !== "instrument") {
            return err("invalid_args", this.notInstrumentTrackMessage(track));
          }
          const instrument = track.kind.instrument;
          if (instrument.type === "synth") {
            const d = SYNTH_PARAMS.find((p) => p.id === target.param);
            if (d === undefined) {
              return err(
                "invalid_args",
                `unknown synth param ${JSON.stringify(target.param)}. Valid params: ${SYNTH_PARAMS.map((p) => p.id).join(", ")}`,
              );
            }
            if (
              value < d.min ||
              value > d.max ||
              (d.kind === "int" && value % 1 !== 0)
            ) {
              return err(
                "invalid_args",
                `${d.id} must be between ${d.min} and ${d.max}${d.kind === "int" ? " as a whole number" : ""} (got ${value})`,
              );
            }
            return ok({ track_id: track.id, param: d.id, value }, false);
          }
          if (
            instrument.type === "sampler" &&
            instrument.mode.type === "melodic" &&
            target.param === "root" &&
            value >= 0 &&
            value <= 127 &&
            value % 1 === 0
          ) {
            return ok({ track_id: track.id, param: "root", value }, false);
          }
          return err(
            "invalid_args",
            `track "${track.id}" has no numeric instrument param ${JSON.stringify(target.param)} — use the matching committed setter's parameter list`,
          );
        }
        return err(
          "invalid_args",
          `unknown preview target kind ${JSON.stringify(target.kind)}. Valid kinds: track_volume, track_pan, send, effect_param, instrument_param`,
        );
      }
      case "preview_sample": {
        const gain = args.gain_db;
        if (
          gain !== undefined &&
          gain !== null &&
          (typeof gain !== "number" ||
            !Number.isFinite(gain) ||
            gain < -60 ||
            gain > 12)
        ) {
          return err(
            "invalid_args",
            `gain_db must be between -60 and 12 (got ${JSON.stringify(gain)})`,
          );
        }
        const sample =
          typeof args.sample === "string" && args.sample !== ""
            ? args.sample
            : null;
        const path =
          typeof args.path === "string" && args.path !== "" ? args.path : null;
        if (sample !== null && path !== null) {
          return err(
            "invalid_args",
            'preview_sample takes exactly one of `sample` or `path`, not both. Use `sample` for a "kit:<name>" ref or `path` for a file from a search_samples folder hit',
          );
        }
        if (sample === null && path === null) {
          return err(
            "invalid_args",
            'preview_sample needs one of `sample` (a "kit:<name>" ref like "kit:snare") or `path` (an absolute .wav path from a search_samples folder hit)',
          );
        }
        if (sample !== null) {
          const name = sample.startsWith("kit:") ? sample.slice(4) : null;
          if (name === null || !STARTER_KIT.some(([, n]) => n === name)) {
            const valid = STARTER_KIT.map(([, n]) => `kit:${n}`).join(", ");
            return err(
              "invalid_args",
              `unknown sample ${JSON.stringify(sample)}. Valid sample refs: ${valid}. Imported audio refs arrive with import_audio; file paths are never stored`,
            );
          }
          return ok({ previewing: name }, false);
        }
        const p = path as string;
        const folders =
          this.libraryFolders.length === 0
            ? "(none — add one with add_library_folder)"
            : this.libraryFolders.join(", ");
        if (!this.libraryFiles.includes(p)) {
          return err(
            "invalid_args",
            `cannot preview ${JSON.stringify(p)}: not an existing path. Preview paths must canonicalize to a file under a library folder: ${folders}`,
          );
        }
        const under = this.libraryFolders.some(
          (f) => p === f || p.startsWith(f.endsWith("/") ? f : `${f}/`),
        );
        if (!under) {
          return err(
            "invalid_args",
            `cannot preview ${JSON.stringify(p)}: ${JSON.stringify(p)} is not under a library folder — arbitrary paths are never read. Preview files under: ${folders} (use search_samples folder hits for \`path\`)`,
          );
        }
        if (!p.toLowerCase().endsWith(".wav")) {
          return err(
            "invalid_args",
            `preview supports .wav until the M7 decoder; use a kit sample or a .wav (got ${JSON.stringify(p)})`,
          );
        }
        const base = p.slice(p.lastIndexOf("/") + 1);
        const dot = base.lastIndexOf(".");
        return ok({ previewing: dot > 0 ? base.slice(0, dot) : base }, false);
      }
      case "audition_note": {
        const key = args.key;
        if (
          typeof key !== "number" ||
          !Number.isInteger(key) ||
          key < 0 ||
          key > 127
        ) {
          return err(
            "invalid_args",
            `key must be a MIDI note 0–127 (got ${JSON.stringify(key)}). Example: {"key":38}`,
          );
        }
        const velocity = args.velocity;
        if (
          velocity !== undefined &&
          velocity !== null &&
          (typeof velocity !== "number" ||
            !Number.isFinite(velocity) ||
            velocity < 0 ||
            velocity > 1)
        ) {
          return err(
            "invalid_args",
            `velocity must be between 0 and 1 (got ${JSON.stringify(velocity)})`,
          );
        }
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        if (track.kind.type !== "instrument") {
          return err("invalid_args", this.notInstrumentTrackMessage(track));
        }
        const instrument = track.kind.instrument;
        if (instrument.type === "sampler" && instrument.mode.type === "kit") {
          const pads = instrument.mode.pads;
          if (!pads.some((p) => p.key === key)) {
            const keys = pads.map((p) => String(p.key)).join(", ");
            return err(
              "invalid_args",
              keys === ""
                ? `key ${key} has no pad on track "${track.id}": the kit has no pads. Add one with add_pad: {"track":"${track.id}","key":${key},"sample":"kit:kick"}`
                : `key ${key} has no pad on track "${track.id}". Keys on this kit: ${keys}`,
            );
          }
          return ok({ auditioning: key }, false);
        }
        if (
          instrument.type === "sampler" &&
          instrument.mode.type === "melodic"
        ) {
          // Playback resolves `kit:` refs only today, so the audition
          // does too — anything else is "no playable sample".
          const sample = instrument.mode.sample;
          const playable =
            sample.startsWith("kit:") &&
            STARTER_KIT.some(([, n]) => n === sample.slice(4));
          if (!playable) {
            return err(
              "invalid_args",
              `the melodic sampler on track "${track.id}" ("${track.name}") has no playable sample ("${sample}") — pick a starter-kit sample first with set_instrument_param: {"track":"${track.id}","param":"sample","value":"kit:snare"}. Valid refs: ${kitSampleRefs().join(", ")}`,
            );
          }
          return ok({ auditioning: key }, false);
        }
        // Synth, 808, slicer: every key plays.
        return ok({ auditioning: key }, false);
      }
      case "play": {
        this.playing = true;
        return ok({ playing: true, audible: true }, false);
      }
      case "stop": {
        this.playing = false;
        // Transport stop during a capture take cancels it — nothing
        // lands (same as cancel_job on the take's job). The take's own
        // restore is a no-op here beyond the playhead: stop already
        // ended playback.
        const capture = this.runningCapture();
        if (capture !== undefined)
          this.endCaptureJob(capture, "cancelled", null);
        return ok({ playing: false }, false);
      }
      case "start_recording": {
        // Runtime state only — changed:false like `play`, never in the
        // doc. Recording starts at the playhead on every armed audio
        // track and starts playback.
        const capture = this.runningCapture();
        if (capture !== undefined) {
          return err(
            "recording_in_progress",
            `a record_bars take is already running as "${capture.id}": poll it with job_status or end it with cancel_job {"job_id":"${capture.id}"} or stop, then retry start_recording`,
          );
        }
        if (this.recording !== null) {
          return err(
            "invalid_args",
            `already recording since tick ${this.recording.start_tick} on tracks [${this.recording.tracks.join(", ")}]. Stop it first with stop_recording`,
          );
        }
        const armed = this.project.tracks.filter(
          (t) => t.kind.type === "audio" && t.kind.arm,
        );
        if (armed.length === 0) {
          const audioTracks = this.project.tracks
            .filter((t) => t.kind.type === "audio")
            .map((t) => `${t.id} ("${t.name}")`)
            .join(", ");
          return err(
            "invalid_args",
            audioTracks === ""
              ? 'no audio track is armed and the project has no audio tracks. Create one with add_track: {"kind":"audio"} then arm it with set_track_arm: {"track":"<id>","arm":true}'
              : `no audio track is armed — arm one first with set_track_arm: {"track":"<id>","arm":true}. Audio tracks: ${audioTracks}`,
          );
        }
        const start_tick = this.playheadTicks;
        const tracks = armed.map((t) => t.id);
        this.recording = { start_tick, tracks };
        this.playing = true;
        return ok(
          { recording: true, start_tick, tracks, playing: true },
          false,
        );
      }
      case "stop_recording": {
        // Clears the running take and reports where it began; the fake
        // lands nothing (the core's host drops files on the armed
        // tracks). Playback keeps its state.
        const r = this.recording;
        if (r === null) {
          return err(
            "invalid_args",
            "not recording — start one first with start_recording",
          );
        }
        this.recording = null;
        return ok({ start_tick: r.start_tick, tracks: r.tracks }, false);
      }
      case "set_playhead": {
        const ticks = args.ticks;
        if (
          typeof ticks !== "number" ||
          !Number.isInteger(ticks) ||
          ticks < 0
        ) {
          return err(
            "invalid_args",
            `ticks must be an integer ≥ 0 (got ${JSON.stringify(ticks)}). One bar is 3840, one beat 960, one step 240. Example: {"ticks":3840}`,
          );
        }
        this.playheadTicks = ticks;
        return ok({ playhead_ticks: ticks }, false);
      }
      case "set_loop": {
        const { start, end, clear } = args;
        if (clear === true && start === undefined && end === undefined) {
          this.loopRegion = null;
          return ok({ loop_region: null }, true);
        }
        if (
          typeof start === "number" &&
          typeof end === "number" &&
          Number.isInteger(start) &&
          Number.isInteger(end)
        ) {
          if (end <= start || start < 0) {
            return err(
              "invalid_args",
              `end must be > start with both ≥ 0 (got start ${start}, end ${end}). One bar is 3840, one step is 240. Example: {"start":0,"end":7680}`,
            );
          }
          this.loopRegion = { start, end };
          return ok({ loop_region: { start, end } }, true);
        }
        return err(
          "invalid_args",
          'set_loop needs {"start":<ticks>,"end":<ticks>} or {"clear":true} (not both). Example: {"start":0,"end":7680}',
        );
      }
      // Runtime view state (core's `show`): validates the target/range,
      // reports changed:true, never joins the undo history.
      case "show": {
        const view = args.view;
        if (typeof view !== "string" || !VIEW_NAMES.includes(view)) {
          return err(
            "invalid_args",
            `unknown view ${JSON.stringify(view)}. Valid views: ${VIEW_NAMES.join(", ")}. Example: {"view":"steps","target":"<pattern_id>"}`,
          );
        }
        let target = this.view?.target ?? null;
        if (args.target !== undefined) {
          if (args.target === null) {
            target = null;
          } else if (
            typeof args.target === "string" &&
            (args.target in this.project.patterns ||
              this.project.tracks.some((t) => t.id === args.target))
          ) {
            target = args.target;
          } else {
            const known = [
              ...Object.keys(this.project.patterns),
              ...this.project.tracks.map((t) => t.id),
            ].join(", ");
            return err(
              "invalid_args",
              `unknown view target ${JSON.stringify(args.target)}. Valid targets: pattern ids (keys of get_context → project.patterns) and track ids (project.tracks[].id): ${known || "(none yet)"}`,
            );
          }
        }
        let range = this.view?.range ?? null;
        if (args.range !== undefined) {
          if (args.range === null) {
            range = null;
          } else {
            const r = args.range as { start?: unknown; end?: unknown };
            if (
              r !== null &&
              typeof r === "object" &&
              typeof r.start === "number" &&
              Number.isInteger(r.start) &&
              typeof r.end === "number" &&
              Number.isInteger(r.end) &&
              r.end > r.start
            ) {
              range = { start: r.start, end: r.end };
            } else {
              return err(
                "invalid_args",
                `range.end must be > range.start (got ${JSON.stringify(args.range)}). One bar is 3840, one step is 240. Example: {"view":"${view}","range":{"start":0,"end":3840}}`,
              );
            }
          }
        }
        this.view = {
          view,
          target,
          range,
          selection: this.view?.selection ?? [],
        };
        return ok({ view: clone(this.view) }, true);
      }
      // Runtime view state (core's `select`): replaces the selection
      // with validated entity ids — view-local like `show`, never
      // undoable, no history entry.
      case "select": {
        const entities = args.entities;
        if (
          !Array.isArray(entities) ||
          entities.some((e) => typeof e !== "string")
        ) {
          return err(
            "invalid_args",
            'entities must be a list of entity ids (track, pattern, slot or note ids). Pass [] to clear the selection. Example: {"entities":["<track_id>"]}',
          );
        }
        const valid = new Set<string>([
          ...this.project.tracks.map((t) => t.id),
          ...Object.keys(this.project.patterns),
          ...Object.keys(this.project.slots),
          ...Object.values(this.project.patterns).flatMap((p) =>
            p.notes.map((n) => n.id),
          ),
        ]);
        const unknown = entities.filter((e) => !valid.has(e));
        if (unknown.length > 0) {
          return err(
            "invalid_args",
            `unknown entity ids ${JSON.stringify(unknown)}. Valid ids: track ids (get_context → project.tracks[].id), pattern ids (keys of project.patterns), slot ids (keys of project.slots) and note ids (get_pattern → notes[].id). Pass an empty entities list to clear the selection`,
          );
        }
        // Core's ViewState always exists (default view "playlist"); the
        // fake only reports a view after the first `show`, so a select
        // arriving first materializes that same default.
        this.view = {
          view: this.view?.view ?? "playlist",
          target: this.view?.target ?? null,
          range: this.view?.range ?? null,
          selection: entities,
        };
        return ok({ view: clone(this.view) }, true);
      }
      case "set_metronome": {
        const enabled = args.enabled;
        if (typeof enabled !== "boolean") {
          return err(
            "invalid_args",
            `enabled must be true or false (got ${JSON.stringify(enabled)}). Example: {"enabled":true}`,
          );
        }
        this.metronome = { enabled };
        return ok({ metronome: { enabled } }, true);
      }
      case "set_audio_device": {
        const id = args.id;
        if (id === null || id === undefined) {
          this.audioDevice = null;
          return ok({ audio_device: null }, false);
        }
        if (typeof id !== "string" || id.trim() === "") {
          return err(
            "invalid_args",
            "id must be a device id from list_audio_devices, or null for the system default",
          );
        }
        if (this.devices.length === 0) {
          return err(
            "invalid_args",
            "no audio output devices are available (the device list is empty); pass null for the system default",
          );
        }
        if (!this.devices.some((d) => d.id === id)) {
          const valid = this.devices
            .map((d) => `${d.id} ("${d.name}")`)
            .join(", ");
          return err(
            "invalid_args",
            `unknown audio device ${JSON.stringify(id)}. Valid devices: ${valid}; pass null for the system default`,
          );
        }
        this.audioDevice = id;
        return ok({ audio_device: id }, false);
      }
      case "set_input_device": {
        const id = args.id;
        if (id === null || id === undefined) {
          this.inputDevice = null;
          return ok({ input_device: null }, false);
        }
        if (typeof id !== "string" || id.trim() === "") {
          return err(
            "invalid_args",
            "id must be an input device id from list_audio_devices, or null for the system default",
          );
        }
        if (this.inputs.length === 0) {
          return err(
            "invalid_args",
            "no audio input devices are available (the device list is empty); pass null for the system default",
          );
        }
        if (!this.inputs.some((d) => d.id === id)) {
          const valid = this.inputs
            .map((d) => `${d.id} ("${d.name}")`)
            .join(", ");
          return err(
            "invalid_args",
            `unknown audio input device ${JSON.stringify(id)}. Valid input devices: ${valid}; pass null for the system default`,
          );
        }
        this.inputDevice = id;
        return ok({ input_device: id }, false);
      }
      case "set_audio_config": {
        // Like the core: both validated before either applies; the
        // fake has no device, so `applied` is always false.
        const rate = args.sample_rate ?? null;
        const frames = args.buffer_size ?? null;
        if (rate !== null && !VALID_SAMPLE_RATES.includes(rate as number)) {
          return err(
            "invalid_args",
            `sample_rate must be one of ${VALID_SAMPLE_RATES.join(", ")} (got ${JSON.stringify(rate)}) — the engine's output rate in Hz. Example: {"sample_rate":48000}`,
          );
        }
        if (frames !== null && !VALID_BUFFER_SIZES.includes(frames as number)) {
          return err(
            "invalid_args",
            `buffer_size must be one of ${VALID_BUFFER_SIZES.join(", ")} frames (got ${JSON.stringify(frames)}). Example: {"buffer_size":256}`,
          );
        }
        if (rate !== null) this.sampleRate = rate as number;
        if (frames !== null) this.bufferSize = frames as number;
        return ok(
          {
            sample_rate: this.sampleRate,
            buffer_size: this.bufferSize,
            applied: false,
          },
          false,
        );
      }
      case "set_mcp_server": {
        // Host runtime state like the device pick: not undoable,
        // changed:false. The fake binds nothing; it mirrors the shape.
        const enabled = args.enabled;
        if (typeof enabled !== "boolean") {
          return err(
            "invalid_args",
            `enabled must be true or false (got ${JSON.stringify(enabled)}). Example: {"enabled":true}`,
          );
        }
        const port = args.port ?? 4848;
        if (
          typeof port !== "number" ||
          !Number.isInteger(port) ||
          port < 0 ||
          port > 65535
        ) {
          return err(
            "invalid_args",
            `port must be an integer 0–65535 (got ${JSON.stringify(args.port)}); omit it for the default 4848`,
          );
        }
        if (!enabled) {
          this.mcpServer = null;
        } else if (this.mcpServer === null) {
          this.mcpServer = {
            url: `http://127.0.0.1:${port === 0 ? 49152 : port}/mcp`,
            token: "f".repeat(64),
          };
        }
        return ok(this.mcpServerReply(), false);
      }
      case "set_latency_offset": {
        // Runtime only like the device pick: never in the doc, not
        // undoable, changed:false. Read back via list_audio_devices.
        const ms = args.ms;
        if (
          typeof ms !== "number" ||
          !Number.isFinite(ms) ||
          ms < 0 ||
          ms > 500
        ) {
          return err(
            "invalid_args",
            `ms must be between 0.0 and 500.0 milliseconds (got ${JSON.stringify(ms)}) — the input-latency compensation recordings apply. Example: {"ms":10.0}`,
          );
        }
        this.latencyOffsetMs = ms;
        return ok({ latency_offset_ms: ms }, false);
      }
      case "run_latency_calibration": {
        // Stand-in for a headless host with a fake loopback (like the
        // normalize/strip stand-ins): the real engine plays a click,
        // records it back and measures the delay; the fake always
        // "measures" 10 ms — 480 frames at a 48 kHz stand-in rate —
        // and applies it like set_latency_offset.
        this.latencyOffsetMs = 10;
        return ok({ offset_ms: 10, delay_frames: 480 }, false);
      }
      case "set_display_name": {
        // Mirrors core's `set_display_name`: runtime settings state
        // (never the doc, not undoable → changed:false), validated the
        // same way — trimmed, no control characters, at most 32
        // Unicode scalar values; an empty name clears it. Read back
        // via list_peers → display_name.
        const name = args.name;
        if (typeof name !== "string") {
          return err(
            "invalid_args",
            'name must be a string — the display name peers see for you. Example: {"name":"Sam"}',
          );
        }
        const trimmed = name.trim();
        if (/[\p{Cc}]/u.test(trimmed)) {
          return err(
            "invalid_args",
            'name must not contain control characters (newlines, tabs) — pass a single-line name. Example: {"name":"Sam"}',
          );
        }
        const chars = [...trimmed].length;
        if (chars > MAX_DISPLAY_NAME_CHARS) {
          return err(
            "invalid_args",
            `name is ${chars} characters; the limit is ${MAX_DISPLAY_NAME_CHARS} — pass a shorter name. Example: {"name":"Sam"}`,
          );
        }
        this.displayName = trimmed === "" ? null : trimmed;
        return ok({ display_name: this.displayName }, false);
      }
      // `export_mix` renders through the real engine's offline path and
      // writes a WAV or MP3 — the fake has neither: it mirrors the
      // contract (arg validation + result shape) without touching the
      // disk. The path extension picks the format; `bit_depth` is
      // WAV-only and `bitrate_kbps` MP3-only, like dispatch.rs.
      case "export_mix": {
        const pathArg = typeof args.path === "string" ? args.path : null;
        const wantsMp3 = pathArg !== null && /\.mp3$/i.test(pathArg);
        if (
          wantsMp3 &&
          args.bit_depth !== undefined &&
          args.bit_depth !== null
        ) {
          return err(
            "invalid_args",
            "bit_depth applies to .wav only; use bitrate_kbps for .mp3",
          );
        }
        if (
          !wantsMp3 &&
          args.bitrate_kbps !== undefined &&
          args.bitrate_kbps !== null
        ) {
          return err(
            "invalid_args",
            "bitrate_kbps applies to .mp3 only; use bit_depth for .wav",
          );
        }
        const bitDepth = args.bit_depth ?? 24;
        if (bitDepth !== 16 && bitDepth !== 24) {
          return err(
            "invalid_args",
            `bit_depth must be 16 or 24 (got ${JSON.stringify(args.bit_depth)})`,
          );
        }
        const bitrate = args.bitrate_kbps ?? 320;
        const BITRATES = [128, 160, 192, 224, 256, 320];
        if (wantsMp3 && !BITRATES.includes(bitrate as number)) {
          return err(
            "invalid_args",
            `bitrate_kbps must be one of 128, 160, 192, 224, 256, 320 (got ${JSON.stringify(bitrate)})`,
          );
        }
        const rate = args.sample_rate ?? 48000;
        if (rate !== 44100 && rate !== 48000) {
          return err(
            "invalid_args",
            `sample_rate must be 44100 or 48000 (got ${JSON.stringify(args.sample_rate)})`,
          );
        }
        const span = args.span ?? "song";
        if (span !== "song" && span !== "loop") {
          return err(
            "invalid_args",
            `unknown span ${JSON.stringify(span)}. Valid spans: "song" (default — tick 0 to the end of the last clip), "loop" (the project loop region) — or pass "range" in ticks`,
          );
        }
        if (
          span === "loop" &&
          args.range === undefined &&
          this.loopRegion === null
        ) {
          return err(
            "invalid_args",
            'span "loop" needs a loop region and the project has none — set one first with set_loop (e.g. {"cmd":"set_loop","args":{"start":0,"end":7680}}) or use span "song"',
          );
        }
        if (pathArg !== null && !/\.(wav|mp3)$/i.test(pathArg)) {
          return err(
            "invalid_args",
            `path ${JSON.stringify(pathArg)} must end in .wav or .mp3 — export_mix writes WAV and MP3 files`,
          );
        }
        const path = pathArg ?? `<project>/exports/${this.project.name}.wav`;
        const frames = Math.round(rate * 2);
        return ok(
          {
            path,
            format: wantsMp3 ? "mp3" : "wav",
            frames,
            seconds: frames / rate,
            sample_rate: rate,
            ...(wantsMp3 ? { bitrate_kbps: bitrate } : { bit_depth: bitDepth }),
            peak_db: -6.0,
          },
          false,
        );
      }
      case "undo": {
        const prev = this.undoStack.pop();
        if (!prev) return ok({ undone: false }, false);
        const label = this.undoLabels.pop() ?? "change";
        this.redoStack.push(clone(this.project));
        this.redoLabels.push(label);
        this.project = prev;
        // Undo is itself a doc commit in core: it clears any preview and
        // lands a new moment (history stays append-only).
        this.previewing = null;
        this.recordMoment("Undo", opts);
        return ok({ undone: true }, true);
      }
      case "redo": {
        const next = this.redoStack.pop();
        if (!next) return ok({ redone: false }, false);
        const label = this.redoLabels.pop() ?? "change";
        this.undoStack.push(clone(this.project));
        this.undoLabels.push(label);
        this.project = next;
        this.previewing = null;
        this.recordMoment("Redo", opts);
        return ok({ redone: true }, true);
      }
      // Transaction markers group undo steps in core; the fake tracks
      // only the open flag so runTurn's begin_tx…end_tx sequence works —
      // undo granularity stays one snapshot per command.
      case "begin_tx": {
        if (this.openTx !== null) {
          return err(
            "tx_open",
            `a transaction is already open: "${this.openTx}". Call end_tx first: {"cmd":"end_tx","args":{}}`,
          );
        }
        const label = typeof args.label === "string" ? args.label.trim() : "";
        if (label === "") {
          return err(
            "invalid_args",
            'label must not be empty. Example: {"label":"Agent: make a beat"}',
          );
        }
        this.openTx = label;
        return ok({ tx: label }, false);
      }
      case "end_tx": {
        if (this.openTx === null) {
          return err(
            "no_tx",
            'no transaction is open. Call begin_tx first: {"cmd":"begin_tx","args":{"label":"my edit"}}',
          );
        }
        const label = this.openTx;
        this.openTx = null;
        return ok({ tx: label }, false);
      }
      case "list_history": {
        const limit =
          args.limit === undefined || args.limit === null
            ? HISTORY_DEFAULT_LIMIT
            : args.limit;
        if (
          typeof limit !== "number" ||
          !Number.isInteger(limit) ||
          limit < 1 ||
          limit > HISTORY_MAX_LIMIT
        ) {
          return err(
            "invalid_args",
            `limit must be between 1 and ${HISTORY_MAX_LIMIT} (got ${JSON.stringify(args.limit)}). Example: {"limit":50}`,
          );
        }
        const entries = this.history
          .slice(-limit)
          .reverse()
          .map(({ snapshot: _snapshot, ...entry }) => entry);
        return ok({ entries }, false);
      }
      case "preview_moment": {
        // View command: sets `get_context`'s top-level `previewing`, no
        // doc write, no history entry, changed:false.
        if (args.moment === undefined || args.moment === null) {
          this.previewing = null;
          return ok({ previewing: null, message: "Live project" }, false);
        }
        const entry = this.history.find((e) => e.id === args.moment);
        if (entry === undefined) {
          return err(
            "invalid_args",
            `unknown history moment ${JSON.stringify(args.moment)} — call list_history for the valid ids ({"cmd":"list_history","args":{}}). Newest: ${this.recentMomentIds()}`,
          );
        }
        this.previewing = entry.id;
        return ok({ previewing: entry.id, message: entry.message }, false);
      }
      case "restore_moment": {
        const entry = this.history.find((e) => e.id === args.moment);
        if (entry === undefined) {
          return err(
            "invalid_args",
            `unknown history moment ${JSON.stringify(args.moment)} — call list_history for the valid ids ({"cmd":"list_history","args":{}}). Newest: ${this.recentMomentIds()}`,
          );
        }
        // One undo step committed as "Restore: <label>": the moment's
        // snapshot becomes the project, history stays append-only. The
        // dispatch-level commit hook records the moment and clears the
        // preview; chat is outside the snapshot, so it survives.
        this.commit();
        this.project = clone(entry.snapshot);
        this.pendingLabel = `Restore: ${entry.message}`;
        this.previewing = null;
        return ok({ restored: entry.id, label: entry.message }, true);
      }
      case "create_branch": {
        // Fork the live project (or a history moment) into a named
        // branch entry — the live project is untouched, so NOT
        // undoable and no history entry, like core.
        const name = typeof args.name === "string" ? args.name.trim() : "";
        const nameLen = [...name].length;
        if (nameLen === 0 || nameLen > BRANCH_NAME_MAX_CHARS) {
          return err(
            "invalid_args",
            `branch name must be 1–${BRANCH_NAME_MAX_CHARS} characters (got ${nameLen}). Example: {"name":"idea-2"}`,
          );
        }
        if (
          name === "." ||
          name === ".." ||
          [...name].some(
            (c) => c === "/" || c === "\\" || c < " " || c === "\x7f",
          )
        ) {
          return err(
            "invalid_args",
            `branch name ${JSON.stringify(name)} must not be a path — no "/", "\\", control characters, "." or "..". Pick a plain name like "idea-2"`,
          );
        }
        if ([...this.branches.values()].some((b) => b.name === name)) {
          return err(
            "invalid_args",
            `branch name ${JSON.stringify(name)} already exists. Existing names: ${this.branchNames().join(", ")}. Pick a different name`,
          );
        }
        let snapshot: Snapshot;
        let history: FakeHistoryEntry[];
        let base: string[];
        if (args.from_moment !== undefined && args.from_moment !== null) {
          const at = this.history.findIndex((e) => e.id === args.from_moment);
          if (at === -1) {
            return err(
              "invalid_args",
              `unknown history moment ${JSON.stringify(args.from_moment)} — call list_history for the valid ids ({"cmd":"list_history","args":{}}). Newest: ${this.recentMomentIds()}`,
            );
          }
          snapshot = clone(this.history[at].snapshot);
          history = clone(this.history.slice(0, at + 1));
          base = [this.history[at].id];
        } else {
          snapshot = clone(this.project);
          history = clone(this.history);
          base =
            this.history.length > 0
              ? [this.history[this.history.length - 1].id]
              : [];
        }
        const id = this.nextId();
        this.branches.set(id, {
          id,
          name,
          snapshot,
          history,
          base,
          baseSnapshot: clone(snapshot),
        });
        return ok({ branch_id: id, name }, false);
      }
      case "switch_branch": {
        const tx = this.requireNoTx("switch_branch");
        if (tx !== null) return tx;
        const id = this.resolveBranch(args.branch);
        if (isErr(id)) return id;
        if (id === this.currentBranch) {
          const name = this.branches.get(id)?.name ?? id;
          return ok({ current: id, name, already_current: true }, false);
        }
        // The outgoing branch stores the live state; the target's
        // stored state becomes live (the docs swap, never copy).
        const outgoing = this.branches.get(this.currentBranch);
        if (outgoing !== undefined) {
          outgoing.snapshot = clone(this.project);
          outgoing.history = this.history;
        }
        const target = this.branches.get(id);
        if (target === undefined) {
          // Unreachable after resolveBranch — kept as a guard, never a panic.
          return err(
            "invalid_args",
            `unknown branch ${JSON.stringify(args.branch)} — pass a branch id or name from list_branches ({"cmd":"list_branches","args":{}}). Valid: ${this.branchList()}`,
          );
        }
        this.project = clone(target.snapshot);
        this.history = target.history;
        this.currentBranch = id;
        // A fresh undo stack binds to the new branch; a preview from
        // the old doc and its open conflicts go stale.
        this.undoStack = [];
        this.redoStack = [];
        this.undoLabels = [];
        this.redoLabels = [];
        this.previewing = null;
        this.conflicts = [];
        // A capture take dies with the doc swap — landing it now would
        // write onto the wrong branch's slot, so it ends with error.
        this.endTakeForDocSwap();
        return ok({ current: id, name: target.name }, true);
      }
      case "list_branches": {
        const branches = [...this.branches.values()].map((b) => {
          const { history } = this.branchState(b.id);
          return {
            id: b.id,
            name: b.name,
            base: [...b.base],
            heads: history.length > 0 ? [history[history.length - 1].id] : [],
          };
        });
        return ok({ current: this.currentBranch, branches }, false);
      }
      case "merge_branch": {
        // Union the two branches' projects three-way (fork base →
        // ours/theirs): entities on either side survive, a note both
        // sides moved differently becomes an open conflict, and one
        // "Merge <from> into <into>" moment lands on `into`.
        const tx = this.requireNoTx("merge_branch");
        if (tx !== null) return tx;
        const fromId = this.resolveBranch(args.from);
        if (isErr(fromId)) return fromId;
        const intoId =
          args.into === undefined || args.into === null
            ? this.currentBranch
            : this.resolveBranch(args.into);
        if (isErr(intoId)) return intoId;
        if (fromId === intoId) {
          return err(
            "invalid_args",
            `cannot merge branch "${fromId}" into itself. Merge a different branch: pick \`from\` and \`into\` from list_branches — valid: ${this.branchList()}`,
          );
        }
        const into = this.branchState(intoId);
        const before = clone(into.snapshot);
        const base = this.mergeBase(fromId, intoId);
        const { merged, conflicts } = this.mergeSnapshots(
          base ?? into.snapshot,
          into.snapshot,
          this.branchState(fromId).snapshot,
          intoId,
        );
        const count = changedEntityCount(before, merged);
        // Earlier conflicts went stale with this merge — the new pass
        // replaces them (they are runtime state, never doc data).
        this.conflicts = conflicts;
        const fromName = this.branches.get(fromId)?.name ?? fromId;
        const intoName = this.branches.get(intoId)?.name ?? intoId;
        const message = `Merge ${fromName} into ${intoName}`;
        if (intoId === this.currentBranch) {
          // Live merge: one undoable commit — the dispatch post-commit
          // hook records the "Merge ..." moment and clears any preview.
          this.commit();
          this.pendingLabel = message;
          this.project = merged;
        } else {
          // A background branch has no undo stack — the merge moment
          // lands on its stored history like core's imported ops do.
          const b = this.branches.get(intoId);
          if (b !== undefined) b.snapshot = merged;
          into.history.push(this.makeMoment(message, merged, opts));
        }
        return ok(
          {
            merged: true,
            from: fromId,
            into: intoId,
            changed_entities: count,
            conflicts: conflicts.map(conflictJson),
          },
          intoId === this.currentBranch,
        );
      }
      case "resolve_conflict": {
        const tx = this.requireNoTx("resolve_conflict");
        if (tx !== null) return tx;
        const pick = args.pick;
        if (pick !== "ours" && pick !== "theirs") {
          return err(
            "invalid_args",
            `unknown pick ${JSON.stringify(pick)}. Valid picks: "ours" (the merge-target branch's value) or "theirs" (the merged-in branch's value). Example: {"conflict_id":${JSON.stringify(args.conflict_id)},"pick":"theirs"}`,
          );
        }
        const idx = this.conflicts.findIndex((c) => c.id === args.conflict_id);
        if (idx === -1) {
          const open = this.conflicts.map((c) => c.id).join(", ");
          return err(
            "invalid_args",
            open === ""
              ? `unknown conflict ${JSON.stringify(args.conflict_id)} — there are no open conflicts (merge_branch reports them and switch_branch clears them)`
              : `unknown conflict ${JSON.stringify(args.conflict_id)}. Open conflicts: ${open} (see get_context → conflicts or merge_branch's returned "conflicts")`,
          );
        }
        const c = this.conflicts[idx];
        const onLive = c.branch === this.currentBranch;
        const message = `Resolve conflict: ${c.entity} ${c.entity_id}`;
        // Live conflicts go through the normal commit path — one
        // undoable history entry; a background branch's resolve lands
        // on its stored doc like a merge's imported ops do.
        const target = this.branchState(c.branch);
        const notes = target.snapshot.patterns[c.pattern]?.notes;
        const side = pick === "ours" ? c.ours : c.theirs;
        const at =
          notes === undefined
            ? -1
            : notes.findIndex((n) => n.id === c.entity_id);
        // A pick that changes nothing still consumes the conflict —
        // no commit, no history entry, changed:false (like core).
        const wouldChange =
          side === null ? at !== -1 : at === -1 || !same(notes?.[at], side);
        if (onLive && wouldChange) this.commit();
        if (notes !== undefined) {
          if (side === null) {
            if (at !== -1) notes.splice(at, 1);
          } else if (at === -1) {
            notes.push(clone(side));
          } else {
            notes[at] = clone(side);
          }
        }
        this.conflicts.splice(idx, 1);
        const value = {
          resolved: c.id,
          pick,
          entity: c.entity,
          entity_id: c.entity_id,
          open_conflicts: this.conflicts.length,
        };
        if (onLive) {
          if (wouldChange) this.pendingLabel = message;
          return ok(value, wouldChange);
        }
        target.history.push(this.makeMoment(message, target.snapshot, opts));
        return ok(value, false);
      }
      case "add_chat_message": {
        const role = args.role;
        if (role !== "user" && role !== "assistant") {
          return err(
            "invalid_args",
            `role must be "user" or "assistant" (got ${JSON.stringify(role)}). Example: {"role":"user","text":"make a beat"}`,
          );
        }
        const text = typeof args.text === "string" ? args.text : "";
        const textLen = [...text].length;
        if (textLen > CHAT_TEXT_MAX_CHARS) {
          return err(
            "invalid_args",
            `text must be at most ${CHAT_TEXT_MAX_CHARS} characters (got ${textLen})`,
          );
        }
        const chips = Array.isArray(args.chips) ? args.chips : [];
        if (chips.length > CHAT_MAX_CHIPS) {
          return err(
            "invalid_args",
            `chips must have at most ${CHAT_MAX_CHIPS} labels (got ${chips.length})`,
          );
        }
        for (let i = 0; i < chips.length; i++) {
          const chip = chips[i];
          const len = typeof chip === "string" ? [...chip].length : 0;
          if (typeof chip !== "string" || len > CHAT_CHIP_MAX_CHARS) {
            return err(
              "invalid_args",
              `chips[${i}] must be a string of at most ${CHAT_CHIP_MAX_CHARS} characters (got ${JSON.stringify(chip)})`,
            );
          }
        }
        const msg: FakeChatMsg = {
          id: this.nextId(),
          role,
          text,
          chips: chips as string[],
          origin: `${opts?.origin ?? "user"}:fake`,
          timestamp: Math.floor(Date.now() / 1000),
        };
        this.chat.push(msg);
        // A chat commit is hidden from list_history in core but still a
        // doc commit — it clears any active preview.
        this.previewing = null;
        return ok({ id: msg.id }, true);
      }
      case "clear_chat": {
        // Mirrors core: hidden from list_history, undo never restores it.
        const removed = this.chat.length;
        this.chat = [];
        return ok({ removed }, removed > 0);
      }
      // The 7 taste tools (core.rs `add_taste_note`…`import_taste`):
      // app memory, not the project — every answer is changed:false,
      // no commit, no undo entry, no history moment. Error texts mirror
      // core so an LLM caller can fix the call the same way.
      case "add_taste_note": {
        const text = typeof args.text === "string" ? args.text.trim() : "";
        const chars = [...text].length;
        if (chars < 1 || chars > TASTE_NOTE_MAX_CHARS) {
          return err(
            "invalid_args",
            `text must be 1–${TASTE_NOTE_MAX_CHARS} characters after trimming (got ${chars}). Example: {"text":"hats ~60% velocity"}`,
          );
        }
        const p = this.tasteProfiles.get(this.activeTaste)!;
        if (p.notes.length >= TASTE_NOTES_MAX) {
          return err(
            "invalid_args",
            `the active profile already has ${TASTE_NOTES_MAX} notes (the max). Remove one first with remove_taste_note — valid indices: 0..${p.notes.length - 1}`,
          );
        }
        p.notes.push(text);
        return ok({ index: p.notes.length - 1 }, false);
      }
      case "edit_taste_note": {
        const p = this.tasteProfiles.get(this.activeTaste)!;
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index >= p.notes.length
        ) {
          const list = p.notes
            .map((n, i) => `${i}: ${JSON.stringify(n)}`)
            .join(", ");
          return err(
            "invalid_args",
            `note index ${JSON.stringify(index)} is out of range — the active profile has ${p.notes.length} note(s). Valid indices: ${p.notes.length === 0 ? "(none)" : `0..${p.notes.length - 1}`}. Notes: ${p.notes.length === 0 ? "(none)" : list}`,
          );
        }
        const text = typeof args.text === "string" ? args.text.trim() : "";
        const chars = [...text].length;
        if (chars < 1 || chars > TASTE_NOTE_MAX_CHARS) {
          return err(
            "invalid_args",
            `text must be 1–${TASTE_NOTE_MAX_CHARS} characters after trimming (got ${chars}). Example: {"text":"hats ~60% velocity"}`,
          );
        }
        p.notes[index] = text;
        return ok({ index, text }, false);
      }
      case "remove_taste_note": {
        const p = this.tasteProfiles.get(this.activeTaste)!;
        const index = args.index;
        if (
          typeof index !== "number" ||
          !Number.isInteger(index) ||
          index < 0 ||
          index >= p.notes.length
        ) {
          const list = p.notes
            .map((n, i) => `${i}: ${JSON.stringify(n)}`)
            .join(", ");
          return err(
            "invalid_args",
            `note index ${JSON.stringify(index)} is out of range — the active profile has ${p.notes.length} note(s). Valid indices: ${p.notes.length === 0 ? "(none)" : `0..${p.notes.length - 1}`}. Notes: ${p.notes.length === 0 ? "(none)" : list}`,
          );
        }
        p.notes.splice(index, 1);
        return ok({ index, count: p.notes.length }, false);
      }
      case "set_active_taste": {
        const profileId = args.profile_id;
        if (
          typeof profileId !== "string" ||
          !this.tasteProfiles.has(profileId)
        ) {
          const valid = [...this.tasteProfiles.keys()]
            .sort()
            .map((id) => `"${id}" (${this.tasteProfiles.get(id)!.name})`)
            .join(", ");
          return err(
            "invalid_args",
            `unknown taste profile id ${JSON.stringify(profileId)}. Valid profiles: ${valid}. Pass one of those ids — get them from get_taste → profiles[].id.`,
          );
        }
        this.activeTaste = profileId;
        return ok(
          {
            profile_id: profileId,
            name: this.tasteProfiles.get(profileId)!.name,
          },
          false,
        );
      }
      case "export_taste": {
        const path = args.path;
        if (typeof path !== "string" || !path.endsWith(".taste")) {
          return err(
            "invalid_args",
            `path must end in .taste (got ${JSON.stringify(path)}). Example: {"path":"/home/ada/my.taste"}`,
          );
        }
        const p = this.tasteProfiles.get(this.activeTaste)!;
        // The fake's "filesystem": the export lands in fakeTasteFiles so
        // import_taste can read it back and tests can pre-seed foreign
        // .taste files.
        this.fakeTasteFiles.set(path, tasteExportJson(p));
        return ok({ path, profile_id: p.id }, false);
      }
      case "import_taste": {
        const path = args.path;
        const json =
          typeof path === "string" ? this.fakeTasteFiles.get(path) : undefined;
        if (json === undefined) {
          return err(
            "invalid_args",
            `cannot read .taste file ${JSON.stringify(path)}: file not found. Pass the path of an existing .taste file written by export_taste.`,
          );
        }
        const parsed = parseTasteProfile(json);
        if ("error" in parsed) return err("invalid_args", parsed.error);
        const p = parsed.profile;
        // `TasteStore::insert`: an empty or taken id gets a fresh one;
        // the profile is added but NOT activated.
        while (p.id.length === 0 || this.tasteProfiles.has(p.id)) {
          p.id = freshTasteId();
        }
        this.tasteProfiles.set(p.id, p);
        return ok({ profile_id: p.id, name: p.name }, false);
      }
      // Plugins: the fake has none installed.
      case "add_plugin_effect":
      case "set_plugin_instrument":
      case "set_plugin_param":
      case "open_plugin":
      case "allow_plugin":
        return err("invalid_args", "no plugins are known on this machine");
      case "scan_plugins":
        return ok({ scanning: true }, false);
      case "set_pandora_code":
        return ok(
          {
            track: args.track ?? "",
            effect: args.effect ?? "",
            name: args.name ?? "Pandora",
            hash: 0,
            params: [],
            values: {},
            compile_us: 10,
            bytecode_ops: 8,
            state_bytes: 0,
          },
          true,
        );
      case "save_pandora_program":
        return ok(
          {
            program_id: "user_program",
            name: args.name ?? "Pandora",
            description: args.description ?? "",
            tags: args.tags ?? [],
            params: [],
          },
          false,
        );
      case "load_pandora_program":
        return ok(
          {
            track: args.track ?? "",
            effect: args.effect ?? "",
            name: "Pandora",
            hash: 0,
            params: [],
            values: {},
            compile_us: 10,
            bytecode_ops: 8,
            state_bytes: 0,
          },
          true,
        );
      case "delete_pandora_program":
        return ok({ program_id: args.program_id ?? "", deleted: true }, false);
      // Multiplayer (M15): host-side commands — the fake stands in
      // for the running host, so no `engine_required` and no real
      // endpoint; the flags model `Net::hosting`/`Net::joined` and
      // `list_peers` reads them. None of these write the doc →
      // changed:false, except `join`, whose project swap reports
      // changed:true like `reset_for_join`.
      case "create_invite": {
        // `net_create_invite`: a joined node must `leave` first;
        // hosting again just mints another ticket (earlier ones keep
        // admitting peers until `revoke_invites` rotates the secret).
        if (this.joined) {
          return err(
            "already_joined",
            "this node is joined to another peer's session — leave {} first (the synced copy stays fully editable), then create_invite",
          );
        }
        this.hosting = true;
        this.joined = false;
        const seq = (++this.ticketSeq).toString().padStart(8, "0");
        return ok({ ticket: `${TICKET_PREFIX}fake${seq}` }, false);
      }
      case "revoke_invites": {
        // `net_revoke_invites`: rotates the secret — every ticket and
        // peer dies; the project and the hosting session itself are
        // untouched (the flag stays up: a fresh invite can be minted).
        if (!this.hosting) {
          return err(
            "not_hosting",
            "not hosting a session — nothing to revoke. create_invite starts hosting and returns the ticket peers join with",
          );
        }
        return ok({ revoked: true }, false);
      }
      case "join": {
        // `net_join`'s order: the ticket parses first (a bad paste
        // costs nothing), then the tx and hosting guards, then the
        // project swap — a refused join leaves the session and the
        // doc exactly as they were.
        if (typeof args.ticket !== "string") {
          return err(
            "invalid_args",
            `ticket must be a string — the whole ${TICKET_PREFIX}… line create_invite returned. Example: {"ticket":"rdaw1abc…"}`,
          );
        }
        const badTicket = this.parseTicket(args.ticket);
        if (badTicket !== null) return err("invalid_ticket", badTicket);
        const tx = this.requireNoTx("join");
        if (tx !== null) return tx;
        if (this.hosting) {
          return err(
            "already_hosting",
            "this node is hosting a session — leave {} first (peers keep their synced copies), then join",
          );
        }
        // `reset_for_join`: the live project swaps for a fresh EMPTY
        // doc — no seedStock; the host's history would sync in next —
        // with the same `*self =` runtime reset new_project runs.
        // Leave-first like `net_join`'s `end_sessions`: a previous
        // session ends with the swap, then this join's flag lands.
        this.endTakeForDocSwap();
        this.project = newDoc();
        this.resetRuntime();
        this.seedMainBranch();
        this.joined = true;
        return ok({ joined: true, peer: FAKE_PEER_ID, syncing: true }, true);
      }
      case "leave": {
        // `net_leave`: drops whichever session runs — hosting or
        // joined — keeping the local copy; the fake just clears the
        // flags (its tickets die with the session).
        if (!this.hosting && !this.joined) {
          return err(
            "not_joined",
            'not in a multiplayer session — nothing to leave. Host with create_invite or join with join {"ticket":"rdaw1…"} first',
          );
        }
        this.hosting = false;
        this.joined = false;
        this.following = null;
        return ok({ left: true }, false);
      }
      case "follow_peer": {
        // `net_follow_peer`: picks the connected peer whose presence
        // the UI mirrors — runtime only, not undoable, no history.
        // The args parse first (like `join`'s ticket), then the
        // session guard, then the peer lookup.
        if (
          args.peer !== undefined &&
          args.peer !== null &&
          typeof args.peer !== "string"
        ) {
          return err(
            "invalid_args",
            'peer must be a string or null — a peer id from list_peers to follow, or null to stop following. Example: {"peer":null}',
          );
        }
        if (!this.hosting && !this.joined) {
          return err(
            "not_in_session",
            "not in a multiplayer session — create_invite or join first",
          );
        }
        // After the guard above `args.peer` is string|null|undefined;
        // a missing arg follows serde's Option<String> → unfollow.
        const peer: string | null =
          typeof args.peer === "string" ? args.peer : null;
        if (peer !== null) {
          // Only connected peers may be followed; the fake's peer
          // list is always empty (no wire), so every id misses —
          // "none" is the empty Connected-peers list.
          return err(
            "invalid_args",
            `unknown peer ${JSON.stringify(peer)}. Connected peers: none`,
          );
        }
        this.following = null;
        return ok({ following: null }, false);
      }
      default:
        return err(
          "unknown_command",
          `unknown command ${JSON.stringify(cmd.cmd)}. Valid commands: ${COMMANDS}`,
        );
    }
  }

  /**
   * `get_slot`, mirroring core: one slot's stack plus the ids of every
   * clip playing it (linked clips share a slot, so a flip changes all
   * of them). Throws on invalid args (queries reject).
   */
  private getSlot(args: Record<string, unknown>): unknown {
    const resolved = this.resolveSlot(args.slot, args.clip);
    if (!("variants" in resolved)) {
      const failure = resolved as {
        ok: false;
        error: { message: string };
      };
      throw new Error(failure.error.message);
    }
    const sl = resolved;
    const clips = this.project.tracks
      .flatMap((t) => t.clips)
      .filter((c) => c.type === "pattern_clip" && c.slot === sl.id)
      .map((c) => c.id);
    const variants = sl.variants.map((pid, i) => {
      const p = this.project.patterns[pid];
      return p === undefined
        ? {
            index: i,
            pattern_id: pid,
            name: null,
            note_count: 0,
            length: 0,
            origin: null,
          }
        : {
            index: i,
            pattern_id: pid,
            name: p.name,
            note_count: p.notes.length,
            length: p.length_ticks,
            origin: p.origin,
          };
    });
    return {
      slot_id: sl.id,
      track: sl.track,
      active: sl.active,
      keeper: sl.keeper,
      clips,
      variants,
    };
  }

  /**
   * `scale_notes`, mirroring core: root/scale default to the project
   * key, `low`/`high` to 36/84 with a span ≤ 48; returns every in-scale
   * MIDI note in range. Throws on invalid args (queries reject).
   */
  private scaleNotes(args: Record<string, unknown>): unknown {
    const parsedRoot =
      args.root === undefined || args.root === null
        ? parseRoot(this.project.key.root)
        : typeof args.root === "string"
          ? parseRoot(args.root)
          : null;
    if (parsedRoot === null) {
      throw new Error(
        `unknown root ${JSON.stringify(args.root)}. Valid roots: ${ROOT_NAMES.join(", ")} (flats like Db, Eb, Gb, Ab, Bb also accepted — stored as sharps). Example: {"root":"A","scale":"minor"}`,
      );
    }
    const parsedScale =
      args.scale === undefined || args.scale === null
        ? parseScale(this.project.key.scale)
        : typeof args.scale === "string"
          ? parseScale(args.scale)
          : null;
    if (parsedScale === null) {
      throw new Error(
        `unknown scale ${JSON.stringify(args.scale)}. Valid scales: ${SCALES.map(([n]) => n).join(", ")}. Example: {"root":"A","scale":"minor"}`,
      );
    }
    const low = args.low ?? SCALE_NOTES_DEFAULT_LOW;
    const high = args.high ?? SCALE_NOTES_DEFAULT_HIGH;
    if (
      typeof low !== "number" ||
      !Number.isInteger(low) ||
      low < 0 ||
      low > 127 ||
      typeof high !== "number" ||
      !Number.isInteger(high) ||
      high < 0 ||
      high > 127
    ) {
      throw new Error(
        `low and high must be MIDI notes 0–127 (got low ${JSON.stringify(low)}, high ${JSON.stringify(high)})`,
      );
    }
    if (low > high) {
      throw new Error(
        `low must be <= high (got low ${low}, high ${high}). Example: {"low":36,"high":84}`,
      );
    }
    if (high - low > SCALE_NOTES_MAX_SPAN) {
      throw new Error(
        `the range high - low must be at most ${SCALE_NOTES_MAX_SPAN} semitones (got ${high - low}). Narrow it, e.g. {"low":36,"high":84}`,
      );
    }
    const [rootPc] = parsedRoot;
    const [scaleId, intervals] = parsedScale;
    const spelling = scaleSpelling(
      rootPc,
      typeof args.root === "string" ? args.root : null,
      scaleId,
      intervals,
    );
    const notes: { key: number; name: string }[] = [];
    for (let k = low; k <= high; k++) {
      if (intervals.includes((k + 12 - rootPc) % 12)) {
        notes.push({ key: k, name: spelling.name(k) });
      }
    }
    return {
      root: spelling.root,
      scale: scaleId,
      notes,
      keys: notes.map((n) => n.key),
    };
  }

  /**
   * `audio_peaks`: deterministic synthetic peaks for a seeded file — a
   * sine envelope over the file (silent edges, ~0.8 mid-file) tests can
   * assert. Validation mirrors core: `audio` must be a `project.audio`
   * key (an unknown id lists the valid ones) and `buckets` an integer
   * 1–4096. Seeded files are always "synced" — no audio_not_synced here.
   */
  private audioPeaks(args: Record<string, unknown>): unknown {
    const file =
      typeof args.audio === "string"
        ? this.project.audio[args.audio]
        : undefined;
    if (file === undefined) {
      throw new Error(this.unknownAudioMessage(args.audio));
    }
    const buckets = args.buckets;
    if (
      typeof buckets !== "number" ||
      !Number.isInteger(buckets) ||
      buckets < 1 ||
      buckets > 4096
    ) {
      throw new Error(
        `buckets must be an integer between 1 and 4096 (got ${JSON.stringify(args.buckets)}). Example: {"audio":"${file.id}","buckets":512}`,
      );
    }
    const peaks: [number, number][] = [];
    for (let i = 0; i < buckets; i++) {
      const env = 0.8 * Math.sin((Math.PI * (i + 0.5)) / buckets);
      peaks.push([-env, env]);
    }
    return { audio: file.id, buckets, peaks };
  }

  /**
   * `search_samples`, mirroring core: every query token must hit a
   * name (exact token, prefix either way, or substring); ties go kit
   * before folder, then shorter name, then alphabetical. The vibe
   * modes need the fake CLAP model (`download_model {"name":"clap"}`)
   * and error like the headless host until it is "downloaded"; after
   * that they answer in contract shape but with no vibe hits — the
   * fake cannot embed audio. Throws on invalid args (queries reject
   * the promise).
   */
  private searchSamples(args: Record<string, unknown>): unknown {
    const queryTokens = nameTokens(
      typeof args.query === "string" ? args.query : "",
    );
    if (queryTokens.length === 0) {
      throw new Error(
        'query is empty: pass a word to match against sample names, e.g. {"query":"kick"}',
      );
    }
    const mode = args.mode ?? "name";
    if (mode !== "name" && mode !== "vibe" && mode !== "both") {
      throw new Error(
        `unknown mode ${JSON.stringify(mode)}. Valid modes: "name" (default), "vibe", "both" — vibe/both need the local CLAP model (download_model {"name":"clap"})`,
      );
    }
    if ((mode === "vibe" || mode === "both") && !this.modelReady("clap")) {
      throw new Error(
        'model "clap" is not downloaded. Run download_model {"name":"clap"} or scripts/fetch-models.sh',
      );
    }
    const kind = args.kind;
    if (
      kind !== undefined &&
      kind !== null &&
      (typeof kind !== "string" || !SAMPLE_KINDS.includes(kind))
    ) {
      throw new Error(
        `unknown kind ${JSON.stringify(kind)}. Valid kinds: ${SAMPLE_KINDS.join(", ")} — omit kind to search all`,
      );
    }
    const limit = args.limit ?? SEARCH_DEFAULT_LIMIT;
    if (
      typeof limit !== "number" ||
      !Number.isInteger(limit) ||
      limit < 1 ||
      limit > SEARCH_MAX_LIMIT
    ) {
      throw new Error(
        `limit must be 1–${SEARCH_MAX_LIMIT} (got ${JSON.stringify(args.limit)}); omit it for the default ${SEARCH_DEFAULT_LIMIT}`,
      );
    }
    interface Hit {
      value: Record<string, unknown>;
      score: number;
      source: number;
      name: string;
    }
    const hits: Hit[] = [];
    for (const [, kitName] of STARTER_KIT) {
      const score = nameScore(queryTokens, kitName);
      if (score === null) continue;
      const k = sampleKind(kitName);
      if (typeof kind === "string" && kind !== k) continue;
      hits.push({
        value: {
          name: kitName,
          source: "kit",
          kind: k,
          sample: `kit:${kitName}`,
        },
        score,
        source: 0,
        name: kitName,
      });
    }
    for (const { stem, path } of this.folderAudioFiles()) {
      const score = nameScore(queryTokens, stem);
      if (score === null) continue;
      const k = sampleKind(stem);
      if (typeof kind === "string" && kind !== k) continue;
      hits.push({
        value: { name: stem, source: "folder", kind: k, path },
        score,
        source: 1,
        name: stem,
      });
    }
    hits.sort(
      (a, b) =>
        b.score - a.score ||
        a.source - b.source ||
        a.name.length - b.name.length ||
        a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
    );
    const total = hits.length;
    if (mode === "vibe") {
      // The fake cannot embed audio: a pure vibe search matches
      // nothing, but the reply keeps the contract's shape.
      return { results: [], total: 0, vibe_status: "ready" };
    }
    const results = hits.slice(0, limit).map((h) => h.value);
    if (mode === "both") {
      // Name hits plus vibe hits deduped by path in core; the fake has
      // no vibe hits to merge, so both = the name results.
      return { results, total, vibe_status: "ready" };
    }
    return { results, total };
  }

  /**
   * `ml_status` stand-in: `runtime_available` is always true (there is
   * no ONNX runtime to fail loading in a test double). `models` is one
   * entry per manifest model — a `download_model` dispatch marks it
   * ready at once with `bytes_done = bytes_total` (the fake's fetch
   * completes inside the call). `indexing` is one entry per library
   * folder: `"idle"` with zero counts while the CLAP model is missing
   * (the headless host reports a no-job folder the same way), `"ready"`
   * after it lands, with `done = total` = the folder's audio file count.
   */
  private mlStatus(): unknown {
    const models = FAKE_MODELS.map((name) => {
      const ready = this.readyModels.has(name);
      return {
        name,
        ready,
        downloading: false,
        bytes_done: ready ? FAKE_MODEL_BYTES : 0,
        bytes_total: ready ? FAKE_MODEL_BYTES : 0,
      };
    });
    const indexed = this.modelReady("clap");
    const files = this.folderAudioFiles();
    const indexing = this.libraryFolders.map((folder) => {
      const prefix = folder.endsWith("/") ? folder : `${folder}/`;
      const total = files.filter(
        (f) => f.path === folder || f.path.startsWith(prefix),
      ).length;
      return indexed
        ? { folder, state: "ready", done: total, total, failed: 0 }
        : { folder, state: "idle", done: 0, total: 0, failed: 0 };
    });
    return { runtime_available: true, models, indexing };
  }

  /** Whether a manifest model's files are "on disk" in the fake. */
  private modelReady(name: string): boolean {
    return this.readyModels.has(name);
  }

  /**
   * `job_status` stand-in: an unknown id rejects naming it (queries
   * reject the promise, like `audio_peaks`). While the job runs, each
   * call advances `polls` — the fake's stand-in for the worker's
   * elapsed time — and the poll that reaches `FAKE_STEM_POLLS` lands
   * the stem tracks via `finishStemJob` (a doc commit + onChange, so
   * the mirror refreshes exactly like the host's landing). Replies
   * keep the contract shape: `{job_id, kind, state, progress}` plus
   * `error` or `result` in the terminal states.
   */
  private jobStatus(args: Record<string, unknown>): unknown {
    const job =
      typeof args.job_id === "string" ? this.jobs.get(args.job_id) : undefined;
    if (job === undefined) {
      throw new Error(this.unknownJobMessage(args.job_id));
    }
    if (job.state === "running") {
      if (job.kind === "split_stems") {
        job.polls += 1;
        job.progress = Math.min(1, job.polls / FAKE_STEM_POLLS);
        if (job.progress >= 1) this.finishStemJob(job);
      } else {
        // One poll = one more recorded bar; the poll AFTER the last
        // bar runs the stand-in transcription and lands the take via
        // `finishCaptureJob` (a doc commit + onChange, exactly like
        // the host's landing).
        job.barsDone += 1;
        job.progress = Math.min(1, job.barsDone / job.barsTotal);
        if (job.barsDone > job.barsTotal) this.finishCaptureJob(job);
      }
    }
    return {
      job_id: job.id,
      kind: job.kind,
      state: job.state,
      progress: job.progress,
      ...(job.kind !== "split_stems"
        ? {
            bars_done: Math.min(job.barsDone, job.barsTotal),
            bars_total: job.barsTotal,
            // A steady, clearly audible stand-in level while the take rolls.
            ...(job.state === "running" ? { input_peak_db: -12 } : {}),
          }
        : {}),
      ...(job.error !== null ? { error: job.error } : {}),
      ...(job.result !== null ? { result: job.result } : {}),
    };
  }

  /**
   * The finished split's landing — `Core::add_stem_tracks` mirrored:
   * one audio entry per stem (`derived_from {audio:<source>,
   * kind:"stem:<stem>"}` — a re-landed split reuses it), one audio
   * track per stem named `"<source name without extension> <stem>"`,
   * and one clip per track at the source's earliest clip start (tick
   * 0 when it has none) covering the file's full length. ALL in ONE
   * commit, one undo step ("Split stems: <source>") — dispatch()'s
   * bookkeeping is replayed by hand because this runs inside a query.
   */
  private finishStemJob(job: FakeStemJob): void {
    const source = this.project.audio[job.audio];
    if (source === undefined) {
      job.state = "error";
      job.error = `the source audio "${job.audio}" no longer exists in project.audio — nothing was landed`;
      return;
    }
    // Track-name base: the source file's basename minus its extension
    // ("song.wav" → "song drums"), like core's file_stem + "audio"
    // fallback.
    const dot = source.name.lastIndexOf(".");
    const base =
      (dot > 0 ? source.name.slice(0, dot) : source.name).trim() || "audio";
    const start = this.project.tracks
      .flatMap((t) => t.clips)
      .flatMap((c) =>
        c.type === "audio_clip" && c.takes.some((t) => t.audio === job.audio)
          ? [c.start]
          : [],
      )
      .reduce((m, s) => Math.min(m, s), Infinity);
    const clipStart = start === Infinity ? 0 : start;
    const trackCount = this.project.tracks.length;
    const tracks: {
      stem: string;
      track_id: string;
      audio_id: string;
      clip_id: string;
    }[] = [];
    this.commit();
    job.stems.forEach((stem, i) => {
      const kind = `stem:${stem}`;
      // "<base> <stem>", trimmed so the stem suffix still fits inside
      // NAME_MAX_CHARS — core's add_stem_tracks rule.
      const keep = Math.max(0, NAME_MAX_CHARS - stem.length - 1);
      const stemTrackName = `${base.slice(0, keep).trimEnd()} ${stem}`;
      // Same-provenance re-landing reuses the entry, like core's
      // hash+derived_from check (the fake derives the hash from the
      // source id, so it dedupes identically).
      let audioEntry = Object.values(this.project.audio).find(
        (a) =>
          a.derived_from !== null &&
          a.derived_from.audio === job.audio &&
          a.derived_from.kind === kind,
      );
      if (audioEntry === undefined) {
        const id = this.nextId();
        audioEntry = {
          id,
          hash: (source.hash + stem).slice(0, 64),
          name: stemTrackName,
          sample_rate: source.sample_rate,
          channels: source.channels,
          frames: source.frames,
          derived_from: { audio: job.audio, kind },
          order: this.nextAudioOrder(),
        };
        this.project.audio[id] = audioEntry;
      }
      const clip_id = this.nextId();
      const track: FakeTrack = {
        id: this.nextId(),
        name: stemTrackName,
        color: (trackCount + i) % TRACK_COLOR_COUNT,
        role: "other",
        kind: { type: "audio", arm: false, monitor: false },
        clips: [
          {
            type: "audio_clip",
            id: clip_id,
            takes: [{ audio: audioEntry.id, src_offset_sec: 0 }],
            active: 0,
            start: clipStart,
            len: Math.max(
              1,
              Math.round(
                (source.frames / source.sample_rate) *
                  this.project.tempo_bpm *
                  16, // 960 ticks/beat ÷ 60 s/min, like add_audio_clip
              ),
            ),
            gain_db: 0,
            fade_in: 0,
            fade_out: 0,
            fade_curve: DEFAULT_FADE_CURVE,
            muted: false,
          },
        ],
        strip: defaultStrip(),
        automation: [],
        mute: false,
        solo: false,
      };
      this.project.tracks.push(track);
      tracks.push({
        stem,
        track_id: track.id,
        audio_id: audioEntry.id,
        clip_id,
      });
    });
    job.state = "done";
    job.result = { tracks };
    // The doc-commit bookkeeping dispatch() would run, replayed for
    // this query-side landing: one undo step + one history moment,
    // then the change notification so the mirror refetches.
    const label = `Split stems: ${base}`;
    this.undoLabels.push(label);
    this.previewing = null;
    this.recordMoment(label);
    this.emit();
  }

  /**
   * The finished capture take's landing — the host transcribes/labels
   * the take when the last bar is in, then lands it through the same
   * `land_capture` write a synchronous `audio` call makes: a NEW
   * active alternative on the take's track in ONE commit, one undo
   * step ("Hum to notes"/"Beatbox to pattern"). The take survives a
   * missing track as a job `error`, never a crash — the record the
   * job keeps is what `job_status` reports.
   */
  private finishCaptureJob(job: FakeCaptureJob): void {
    // The transport goes back the way the arm found it BEFORE the
    // stand-in transcription — a take that started playback stops the
    // moment it is complete.
    this.restoreCaptureTransport(job);
    job.barsDone = job.barsTotal;
    const track = this.project.tracks.find((t) => t.id === job.track);
    if (track === undefined) {
      job.state = "error";
      job.error = `track "${job.track}" no longer exists — the take landed nowhere`;
      return;
    }
    const r = this.landCapture(
      track,
      job.notes,
      job.kind === "hum_to_notes" ? "hum" : "beatbox",
    );
    if (!r.ok) {
      job.state = "error";
      job.error = r.error.message;
      return;
    }
    job.state = "done";
    job.progress = 1;
    const { pattern_id } = r.value as { pattern_id: string };
    job.result =
      job.kind === "beatbox_to_pattern"
        ? { pattern_id, hits: job.notes.length, labeler: "clap+spectral" }
        : { pattern_id };
    // The doc-commit bookkeeping dispatch() would run, replayed for
    // this query-side landing like finishStemJob: the undo label
    // landCapture stashed, one history moment, then the change
    // notification so the mirror refetches.
    const label =
      this.pendingLabel ??
      (job.kind === "hum_to_notes" ? "Hum to notes" : "Beatbox to pattern");
    this.pendingLabel = null;
    this.undoLabels.push(label);
    this.previewing = null;
    this.recordMoment(label);
    this.emit();
  }

  /** `unknown_job_err`: a job id that is not on the table — names the
   * live jobs or says there are none. */
  private unknownJobMessage(id: unknown): string {
    const known = [...this.jobs.keys()].join(", ");
    return known === ""
      ? `unknown job ${JSON.stringify(id)}: no background jobs have run — split_stems and record_bars captures (hum_to_notes, beatbox_to_pattern) return the job_id`
      : `unknown job ${JSON.stringify(id)}. Known jobs: ${known}`;
  }

  /**
   * Audio files (stem, absolute path) under the library folders — the
   * fake's flat stand-in for the core's recursive walk. Only files
   * inside a current library folder with an audio extension count.
   */
  private folderAudioFiles(): { stem: string; path: string }[] {
    const out: { stem: string; path: string }[] = [];
    const seen = new Set<string>();
    for (const path of this.libraryFiles) {
      if (seen.has(path)) continue;
      const under = this.libraryFolders.some(
        (f) => path === f || path.startsWith(f.endsWith("/") ? f : `${f}/`),
      );
      if (!under) continue;
      const base = path.slice(path.lastIndexOf("/") + 1);
      const dot = base.lastIndexOf(".");
      const ext = dot > 0 ? base.slice(dot + 1).toLowerCase() : "";
      if (!AUDIO_EXTS.has(ext)) continue;
      seen.add(path);
      out.push({ stem: dot > 0 ? base.slice(0, dot) : base, path });
    }
    return out;
  }

  /**
   * `check_pad_args`: every provided pad field's range plus the sample
   * ref and mode enum. The free-key and effective start/end checks are
   * per command — like the core they live at the call sites. Returns
   * the error message or null when every provided field is valid.
   */
  private checkPadArgs(args: Record<string, unknown>): string | null {
    const key = args.key;
    if (key !== undefined && key !== null) {
      if (
        typeof key !== "number" ||
        !Number.isInteger(key) ||
        key < 0 ||
        key > 127
      ) {
        return `key must be a MIDI note 0–127 (got ${JSON.stringify(key)}). Example: {"key":36}`;
      }
    }
    const sample = args.sample;
    if (sample !== undefined && sample !== null) {
      const bad =
        typeof sample === "string"
          ? checkPadSample(sample)
          : `unknown sample ${JSON.stringify(sample)}. Valid sample refs: ${kitSampleRefs().join(", ")}. Imported audio refs arrive with import_audio; file paths are never stored`;
      if (bad !== null) return bad;
    }
    const ranges: [string, number, number][] = [
      ["gain_db", -60, 12],
      ["pan", -1, 1],
      ["pitch", -24, 24],
      ["start", 0, 1],
      ["end", 0, 1],
      ["attack_ms", 0, 5000],
      ["decay_ms", 0, 5000],
      ["sustain", 0, 1],
      ["release_ms", 0, 10000],
    ];
    for (const [f, min, max] of ranges) {
      const v = args[f];
      if (v === undefined || v === null) continue;
      if (typeof v !== "number" || !Number.isFinite(v) || v < min || v > max) {
        return `${f} must be between ${min} and ${max} (got ${JSON.stringify(v)})`;
      }
    }
    const choke = args.choke;
    if (
      choke !== undefined &&
      choke !== null &&
      (typeof choke !== "number" ||
        !Number.isInteger(choke) ||
        choke < 0 ||
        choke > 16)
    ) {
      return `choke must be a choke group 0–16, where 0 means none (got ${JSON.stringify(choke)}). Example: {"choke":1}`;
    }
    const mode = args.mode;
    if (
      mode !== undefined &&
      mode !== null &&
      mode !== "one_shot" &&
      mode !== "gated"
    ) {
      return `mode must be "one_shot" or "gated" (got ${JSON.stringify(mode)})`;
    }
    for (const f of ["mute", "solo"] as const) {
      const v = args[f];
      if (v !== undefined && v !== null && typeof v !== "boolean") {
        return `${f} must be a boolean (got ${JSON.stringify(v)})`;
      }
    }
    return null;
  }

  private checkPatternLength(length: unknown): string | null {
    if (
      typeof length !== "number" ||
      !Number.isInteger(length) ||
      length < PATTERN_LEN_MIN ||
      length > PATTERN_LEN_MAX ||
      length % STEP_TICKS !== 0
    ) {
      return `length_ticks must be a multiple of ${STEP_TICKS} between ${PATTERN_LEN_MIN} and ${PATTERN_LEN_MAX} (got ${JSON.stringify(length)}). One bar is 3840, one step is 240. Example: {"length_ticks":7680}`;
    }
    return null;
  }

  /** Push the current state onto the undo stack before an undoable change. */
  private commit(): void {
    this.undoStack.push(clone(this.project));
    this.redoStack = [];
    this.redoLabels = [];
    this.commitCount++;
  }

  /** Build a history moment for `snapshot` (ids stay unique across
   * branches — one counter per transport, like one oplog prefix). */
  private makeMoment(
    message: string,
    snapshot: Snapshot,
    opts?: DispatchOptions,
  ): FakeHistoryEntry {
    const entry = {
      id: `${this.historyCounter}@fake`,
      origin: `${opts?.origin ?? "user"}:fake`,
      message,
      timestamp: Math.floor(Date.now() / 1000),
      peer: "fake",
      snapshot: clone(snapshot),
    };
    this.historyCounter++;
    return entry;
  }

  /** Append a history moment for the project as it is right now. */
  private recordMoment(message: string, opts?: DispatchOptions): void {
    this.history.push(this.makeMoment(message, this.project, opts));
  }

  /** Commands that would corrupt or split an open transaction are
   * refused with a pointer to `end_tx`, like core's `require_no_tx`. */
  private requireNoTx(cmd: string): DispatchResult | null {
    if (this.openTx === null) return null;
    return err(
      "tx_open",
      `${cmd} cannot run while transaction "${this.openTx}" is open. Call end_tx first: {"cmd":"end_tx","args":{}}`,
    );
  }

  /** `Ticket::parse`'s checks, minus the postcard decode the fake
   * can't run: the `rdaw1` prefix, then a base64url body (`rdaw1`
   * alone is the truncated case). Any `rdaw1` + base64url text passes
   * — the fake's own `rdaw1fake…` tickets and real ones alike.
   * Returns the invalid_ticket message or null. */
  private parseTicket(text: string): string | null {
    const t = text.trim();
    if (!t.startsWith(TICKET_PREFIX)) {
      return `ticket must start with "${TICKET_PREFIX}": ${TICKET_PARSE_HINT}`;
    }
    const body = t.slice(TICKET_PREFIX.length);
    if (body === "") {
      return `ticket is truncated or corrupt (unexpected end of input): ${TICKET_PARSE_HINT}`;
    }
    if (!/^[A-Za-z0-9_-]+$/.test(body)) {
      return `ticket is not valid base64url (invalid character): ${TICKET_PARSE_HINT}`;
    }
    return null;
  }

  /** `resolve_branch`: a branch arg is an id or a name (id wins);
   * unknown values error listing every valid `id ("name")` pair. */
  private resolveBranch(branch: unknown): string | DispatchResult {
    if (typeof branch === "string") {
      if (this.branches.has(branch)) return branch;
      const byName = [...this.branches.values()].find((b) => b.name === branch);
      if (byName !== undefined) return byName.id;
    }
    return err(
      "invalid_args",
      `unknown branch ${JSON.stringify(branch)} — pass a branch id or name from list_branches ({"cmd":"list_branches","args":{}}). Valid: ${this.branchList()}`,
    );
  }

  /** The live-or-stored `{snapshot, history}` pair behind a branch id —
   * the class fields for the current branch, the entry's for the rest.
   * Mutating the returned objects writes through to that branch. */
  private branchState(id: string): {
    snapshot: Snapshot;
    history: FakeHistoryEntry[];
  } {
    if (id === this.currentBranch) {
      return { snapshot: this.project, history: this.history };
    }
    const b = this.branches.get(id);
    return {
      snapshot: b?.snapshot ?? this.project,
      history: b?.history ?? [],
    };
  }

  /** `merge_base`: the project at the last history moment both
   * branches share — a linear doc's common ancestor is its shared
   * moment prefix, the fake's version of the vv intersection. Falls
   * back to `from`'s recorded fork snapshot, then `into`'s, like
   * core's stored-frontier fallbacks. */
  private mergeBase(fromId: string, intoId: string): Snapshot | undefined {
    const fromHist = this.branchState(fromId).history;
    const intoHist = this.branchState(intoId).history;
    let base: Snapshot | undefined;
    const n = Math.min(fromHist.length, intoHist.length);
    for (let i = 0; i < n; i++) {
      if (fromHist[i].id !== intoHist[i].id) break;
      base = intoHist[i].snapshot;
    }
    return (
      base ??
      this.branches.get(fromId)?.baseSnapshot ??
      this.branches.get(intoId)?.baseSnapshot
    );
  }

  /** Every branch as `id ("name")`, for error messages. */
  private branchList(): string {
    return [...this.branches.values()]
      .map((b) => `${b.id} ("${b.name}")`)
      .join(", ");
  }

  /** Every branch name quoted, for the duplicate-name error. */
  private branchNames(): string[] {
    return [...this.branches.values()].map((b) => `"${b.name}"`);
  }

  /** One `cf<n>` conflict row for `merge_branch`'s semantic pass. */
  private noteConflict(
    intoId: string,
    patternId: string,
    ours: FakeNote | null,
    theirs: FakeNote | null,
    merged: FakeNote | null,
    fields: string[],
  ): FakeConflict {
    this.conflictSeq++;
    const n = ours ?? theirs;
    return {
      id: `cf${this.conflictSeq}`,
      branch: intoId,
      entity: "note",
      entity_id: n?.id ?? "",
      kind: ours !== null && theirs !== null ? "edit" : "delete_vs_edit",
      fields: [...fields].sort(),
      ours: clone(ours),
      theirs: clone(theirs),
      merged: clone(merged),
      pattern: patternId,
    };
  }

  /**
   * The fake's `merge_doc_states` + `conflict::detect`: a three-way
   * union of `ours` (the merge target) and `theirs` (merged in) against
   * the fork `base`. Entity collections union by id; notes diff
   * field-wise so a both-sides move surfaces as a conflict whose
   * `merged` value is ours.
   */
  private mergeSnapshots(
    base: Snapshot,
    ours: Snapshot,
    theirs: Snapshot,
    intoId: string,
  ): { merged: Snapshot; conflicts: FakeConflict[] } {
    const conflicts: FakeConflict[] = [];
    const pick = <T>(b: T, o: T, t: T): T => (same(o, b) ? clone(t) : clone(o));
    const merged: Snapshot = {
      name: pick(base.name, ours.name, theirs.name),
      tempo_bpm: pick(base.tempo_bpm, ours.tempo_bpm, theirs.tempo_bpm),
      key: pick(base.key, ours.key, theirs.key),
      sections: mergeIdUnion(base.sections, ours.sections, theirs.sections),
      energy: pick(base.energy, ours.energy, theirs.energy),
      tracks: mergeIdUnion(
        base.tracks,
        ours.tracks,
        theirs.tracks,
        (b, o, t) => ({
          ...mergeFields(b, o, t),
          clips: mergeIdUnion(b?.clips ?? [], o.clips, t.clips),
        }),
      ),
      patterns: this.mergePatterns(
        base.patterns,
        ours.patterns,
        theirs.patterns,
        intoId,
        conflicts,
      ),
      slots: mergeMapUnion(base.slots, ours.slots, theirs.slots),
      audio: mergeMapUnion(base.audio, ours.audio, theirs.audio),
      returns: mergeIdUnion(base.returns, ours.returns, theirs.returns),
      master: mergeFields(base.master, ours.master, theirs.master),
    };
    return { merged, conflicts };
  }

  /** Pattern map union: scalar fields field-merge; `notes` unions
   * through `mergeNotes` so clashing moves become conflicts. */
  private mergePatterns(
    base: Record<string, FakePattern>,
    ours: Record<string, FakePattern>,
    theirs: Record<string, FakePattern>,
    intoId: string,
    conflicts: FakeConflict[],
  ): Record<string, FakePattern> {
    const out: Record<string, FakePattern> = {};
    for (const [k, o] of Object.entries(ours)) {
      const t = theirs[k];
      const b = base[k];
      if (t === undefined) {
        if (b === undefined || !same(o, b)) out[k] = clone(o);
        continue;
      }
      const m = mergeFields(b, o, t);
      m.notes = this.mergeNotes(
        k,
        b?.notes ?? [],
        o.notes,
        t.notes,
        intoId,
        conflicts,
      );
      out[k] = m;
    }
    for (const [k, t] of Object.entries(theirs)) {
      if (k in ours) continue;
      const b = base[k];
      if (b !== undefined && same(t, b)) continue;
      out[k] = clone(t);
    }
    return out;
  }

  /**
   * Note union inside one pattern, the entity the fake reports
   * conflicts for: a note both sides moved differently from base →
   * `edit` conflict (merged = ours); a delete racing an edit →
   * `delete_vs_edit` (merged = the surviving edit). Otherwise the
   * field-wise three-way merge or the one side that moved wins.
   */
  private mergeNotes(
    patternId: string,
    base: FakeNote[],
    ours: FakeNote[],
    theirs: FakeNote[],
    intoId: string,
    conflicts: FakeConflict[],
  ): FakeNote[] {
    const bmap = new Map(base.map((n) => [n.id, n]));
    const tmap = new Map(theirs.map((n) => [n.id, n]));
    const out: FakeNote[] = [];
    const clashing = (o: FakeNote, t: FakeNote, b?: FakeNote) =>
      NOTE_FIELDS.filter(
        (f) =>
          !same(o[f], t[f]) &&
          (b === undefined || (!same(o[f], b[f]) && !same(t[f], b[f]))),
      );
    for (const o of ours) {
      const t = tmap.get(o.id);
      const b = bmap.get(o.id);
      if (t === undefined) {
        if (b === undefined) {
          out.push(clone(o));
          continue;
        }
        // Theirs deleted it: drop when ours kept the base value, else
        // the delete races ours' edit — conflict, ours survives.
        if (same(o, b)) continue;
        conflicts.push(
          this.noteConflict(
            intoId,
            patternId,
            o,
            null,
            o,
            NOTE_FIELDS.filter((f) => !same(o[f], b[f])),
          ),
        );
        out.push(clone(o));
        continue;
      }
      if (same(o, t)) {
        out.push(clone(o));
        continue;
      }
      if (b !== undefined && same(o, b)) {
        out.push(clone(t));
        continue;
      }
      if (b !== undefined && same(t, b)) {
        out.push(clone(o));
        continue;
      }
      // Both sides changed it differently (or an id collided on add):
      // clashing fields conflict, the rest field-merge — merged = ours.
      const fields = clashing(o, t, b);
      if (fields.length > 0) {
        conflicts.push(this.noteConflict(intoId, patternId, o, t, o, fields));
        out.push(clone(o));
      } else {
        out.push(mergeFields(b, o, t));
      }
    }
    for (const t of theirs) {
      if (ours.some((o) => o.id === t.id)) continue;
      const b = bmap.get(t.id);
      // Ours deleted it: drop when theirs kept the base value; a race
      // with theirs' edit is a conflict — theirs survives.
      if (b !== undefined && same(t, b)) continue;
      if (b !== undefined) {
        conflicts.push(
          this.noteConflict(
            intoId,
            patternId,
            null,
            t,
            t,
            NOTE_FIELDS.filter((f) => !same(t[f], b[f])),
          ),
        );
      }
      out.push(clone(t));
    }
    return out;
  }

  /** The `id (label)` list `preview_moment`/`restore_moment` errors end
   * with, like core's `recent_moment_ids`. */
  private recentMomentIds(): string {
    const newest = this.history.slice(-HISTORY_ERROR_ID_COUNT).reverse();
    if (newest.length === 0) return "(none)";
    return newest.map((e) => `${e.id} ("${e.message}")`).join(", ");
  }

  /** Auto-label for a history moment: a short label for the common
   * commands, the `cmd` name where there is none. */
  private historyLabel(cmd: unknown): string {
    const name = isWire(cmd, "cmd") ? cmd.cmd : "change";
    const args =
      isWire(cmd, "cmd") && typeof cmd.args === "object" && cmd.args !== null
        ? (cmd.args as Record<string, unknown>)
        : {};
    switch (name) {
      case "set_tempo":
        return `Set tempo: ${args.bpm}`;
      case "set_key":
        return `Set key: ${args.root} ${args.scale}`;
      case "rename_project":
        return `Rename project: ${args.name}`;
      case "add_track":
        return `Add ${args.kind === "audio" ? "audio" : "instrument"} track`;
      case "remove_track":
        return "Remove track";
      case "rename_track":
        return `Rename track: ${args.name}`;
      case "create_pattern":
        return "Create pattern";
      case "toggle_step":
        return "Toggle step";
      case "add_notes":
        return "Add notes";
      case "remove_notes":
        return "Remove notes";
      case "add_pattern_clip":
        return "Add pattern clip";
      case "add_audio_clip":
        return "Add audio clip";
      case "set_clip_gain":
        return `Set clip gain: ${args.gain_db} dB`;
      case "set_clip_fades":
        return "Set clip fades";
      case "set_active_take":
        return `Set clip "${args.clip}" active take to ${args.take}`;
      case "strip_silence":
        return "Strip silence";
      case "add_section":
        return `Add section: ${args.name}`;
      case "undo":
        return "Undo";
      case "redo":
        return "Redo";
      default:
        return name;
    }
  }

  private emit(): void {
    for (const cb of this.listeners) cb();
  }
}

/** Narrow an unknown wire object to `{ [tag]: string, args: object }`. */
function isWire<T extends string>(
  v: unknown,
  tag: T,
): v is Record<T, string> & { args?: Record<string, unknown> } {
  return (
    typeof v === "object" &&
    v !== null &&
    tag in v &&
    typeof (v as Record<string, unknown>)[tag] === "string"
  );
}
