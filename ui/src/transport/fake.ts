/**
 * In-memory Transport for tests. It mirrors the core's command validation
 * and get_context shape so UI tests exercise realistic behavior.
 *
 * It is a test double only: the UI must never treat transport responses —
 * or any local state — as truth. The Loro doc in the Rust core is truth.
 */
import type { DispatchOptions, DispatchResult, Transport } from "./transport";

const TEMPO_MIN = 40;
const TEMPO_MAX = 300;
const NAME_MAX_CHARS = 100;
const SCHEMA_VERSION = 1;
const STEP_TICKS = 240;
const BAR_TICKS = 3840;
const PATTERN_LEN_MIN = STEP_TICKS;
const PATTERN_LEN_MAX = BAR_TICKS * 64;
const DEFAULT_VELOCITY = 0.8;
const TRACK_COLOR_COUNT = 12;

const COMMANDS =
  "set_tempo, set_key, rename_project, undo, redo, begin_tx, end_tx, add_track, create_pattern, add_notes, remove_notes, update_notes, set_swing, set_pattern_length, set_row_length, toggle_step, update_pad, play, stop, set_playhead, set_loop, set_metronome, set_audio_device, add_library_folder, preview_sample, audition_note, add_chat_message, show";
const QUERIES =
  "get_context, get_track, get_pattern, get_transport, list_audio_devices, list_library_folders, search_samples, scale_notes, get_chat";

const DEFAULT_KEY_ROOT = "C";
const DEFAULT_KEY_SCALE = "minor";
const SCALE_NOTES_DEFAULT_LOW = 36;
const SCALE_NOTES_DEFAULT_HIGH = 84;
const SCALE_NOTES_MAX_SPAN = 48;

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
  const base = (
    { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 } as Record<
      string,
      number
    >
  )[t[0].toUpperCase()];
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
const VIEW_NAMES = ["playlist", "steps", "piano", "mixer"];
const DEFAULT_VIEW = "playlist";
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
  origin: { type: "manual" };
}

interface FakeTrack {
  id: string;
  name: string;
  color: number;
  role: "drums";
  kind: {
    type: "instrument";
    instrument: {
      type: "sampler";
      mode: { type: "kit"; pads: FakePad[] };
    };
  };
  clips: unknown[];
  mute: boolean;
  solo: boolean;
}

interface FakeSlot {
  id: string;
  track: string;
  variants: string[];
  active: number;
  keeper: number | null;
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

interface Snapshot {
  name: string;
  tempo_bpm: number;
  key: { root: string; scale: string };
  tracks: FakeTrack[];
  patterns: Record<string, FakePattern>;
  slots: Record<string, FakeSlot>;
}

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

export class FakeTransport implements Transport {
  private project: Snapshot = {
    name: "Untitled",
    tempo_bpm: 90,
    key: { root: DEFAULT_KEY_ROOT, scale: DEFAULT_KEY_SCALE },
    tracks: [],
    patterns: {},
    slots: {},
  };
  // Runtime transport state (playing/playhead/audio device) lives outside
  // the doc — like the core it reports changed:false and fires no onChange.
  // Loop and metronome are doc fields (changed:true) that undo skips.
  private playing = false;
  private playheadTicks = 0;
  private loopRegion: { start: number; end: number } | null = null;
  private metronome = { enabled: false };
  private audioDevice: string | null = null;
  private view: FakeView = {
    view: DEFAULT_VIEW,
    target: null,
    range: null,
    selection: [],
  };
  private devices: FakeAudioDevice[];
  private libraryFolders: string[];
  private libraryFiles: string[];
  private libraryDirs: Set<string> | null;
  private undoStack: Snapshot[] = [];
  private redoStack: Snapshot[] = [];
  private chat: FakeChatMsg[] = [];
  private openTx: string | null = null;
  private listeners = new Set<() => void>();
  private idCounter = 0;

  constructor(
    opts: { devices?: FakeAudioDevice[]; library?: FakeLibrary } = {},
  ) {
    this.devices = opts.devices ?? DEFAULT_DEVICES.map((d) => ({ ...d }));
    this.libraryFolders = [...(opts.library?.folders ?? [])];
    this.libraryFiles = [...(opts.library?.files ?? [])];
    this.libraryDirs =
      opts.library?.dirs === undefined ? null : new Set(opts.library.dirs);
  }

  // `opts` (dispatch origin) only feeds the chat message's origin label:
  // the fake does not model per-peer undo or agent attribution.
  dispatch(cmd: unknown, opts?: DispatchOptions): Promise<DispatchResult> {
    const result = this.apply(cmd, opts);
    if (result.ok && result.changed) this.emit();
    return Promise.resolve(result);
  }

  query(q: unknown): Promise<unknown> {
    const name = isWire(q, "query") ? q.query : undefined;
    const args = isWire(q, "query") ? (q.args ?? {}) : {};
    if (name === "get_context") {
      return Promise.resolve({
        project: {
          name: this.project.name,
          tempo_bpm: this.project.tempo_bpm,
          key: { ...this.project.key },
          schema_version: SCHEMA_VERSION,
          tracks: clone(this.project.tracks),
          patterns: clone(this.project.patterns),
          slots: clone(this.project.slots),
          loop_region: this.loopRegion && { ...this.loopRegion },
          metronome: { ...this.metronome },
        },
        view: clone(this.view),
        can_undo: this.undoStack.length > 0,
        can_redo: this.redoStack.length > 0,
        project_path: null,
        open_tx_label: this.openTx,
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
      return Promise.resolve({ track: clone(track), slots: clone(slots) });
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
    if (name === "get_transport") {
      return Promise.resolve({
        playing: this.playing,
        playhead_ticks: this.playheadTicks,
        loop_region: this.loopRegion && { ...this.loopRegion },
        metronome: { ...this.metronome },
        audio_device: this.audioDevice,
      });
    }
    if (name === "list_audio_devices") {
      return Promise.resolve({
        devices: this.devices.map((d) => ({ ...d })),
        current: this.audioDevice,
      });
    }
    if (name === "list_library_folders") {
      return Promise.resolve({ folders: [...this.libraryFolders] });
    }
    if (name === "search_samples") {
      return Promise.resolve().then(() => this.searchSamples(args));
    }
    if (name === "scale_notes") {
      return Promise.resolve().then(() => this.scaleNotes(args));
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
    return Promise.reject(
      new Error(
        `unknown query ${JSON.stringify(name)}. Valid queries: ${QUERIES}`,
      ),
    );
  }

  onChange(cb: () => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  private nextId(): string {
    return `id${(++this.idCounter).toString(36)}`;
  }

  private unknownTrackMessage(id: unknown): string {
    const known = this.project.tracks
      .map((t) => `${t.id} ("${t.name}")`)
      .join(", ");
    return known === ""
      ? `unknown track ${JSON.stringify(id)}: the project has no tracks yet. Create one first with add_track: {"kind":"instrument"}`
      : `unknown track ${JSON.stringify(id)}. Existing tracks: ${known}`;
  }

  private unknownPatternMessage(id: unknown): string {
    const known = Object.values(this.project.patterns)
      .map((p) => `${p.id} ("${p.name}")`)
      .join(", ");
    return known === ""
      ? `unknown pattern ${JSON.stringify(id)}: the project has no patterns yet. Create one first with create_pattern: {"track":"<track_id>"}`
      : `unknown pattern ${JSON.stringify(id)}. Existing patterns: ${known}`;
  }

  private requirePattern(id: unknown): FakePattern | DispatchResult {
    const pattern =
      typeof id === "string" ? this.project.patterns[id] : undefined;
    return pattern ?? err("invalid_args", this.unknownPatternMessage(id));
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
          return ok(
            { key: { root: canonical_root, scale: scale_id } },
            false,
          );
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
        this.commit();
        this.project = { ...this.project, name };
        return ok({ name }, true);
      }
      case "add_track": {
        if (args.kind !== "instrument") {
          return err(
            "invalid_args",
            `kind must be "instrument" (the only track kind today; audio tracks arrive in a later milestone), got ${JSON.stringify(args.kind)}. Example: {"kind":"instrument"}`,
          );
        }
        let name: string;
        if (args.name === undefined || args.name === null) {
          name = uniqueName(
            new Set(this.project.tracks.map((t) => t.name)),
            "Drums",
          );
        } else {
          const checked = checkName(args.name, "name");
          if (isErr(checked)) return checked;
          name = checked;
        }
        const id = this.nextId();
        const pads: FakePad[] = STARTER_KIT.map(([key, sample, choke]) => ({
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
        }));
        const track: FakeTrack = {
          id,
          name,
          color: this.project.tracks.length % TRACK_COLOR_COUNT,
          role: "drums",
          kind: {
            type: "instrument",
            instrument: {
              type: "sampler",
              mode: { type: "kit", pads },
            },
          },
          clips: [],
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
      case "create_pattern": {
        const track =
          typeof args.track === "string" &&
          this.project.tracks.some((t) => t.id === args.track)
            ? args.track
            : undefined;
        if (track === undefined) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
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
        const badLength = this.checkPatternLength(args.length_ticks);
        if (badLength !== null) return err("invalid_args", badLength);
        this.commit();
        pattern.length_ticks = args.length_ticks as number;
        return ok({ length_ticks: args.length_ticks }, true);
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
      case "update_pad": {
        const track = this.project.tracks.find((t) => t.id === args.track);
        if (!track) {
          return err("invalid_args", this.unknownTrackMessage(args.track));
        }
        const pads = track.kind.instrument.mode.pads;
        const pad = pads.find((p) => p.id === args.pad);
        if (!pad) {
          const known = pads
            .map((p) => `${p.id} (key ${p.key}, ${JSON.stringify(p.sample)})`)
            .join(", ");
          return err(
            "invalid_args",
            `unknown pad ${JSON.stringify(args.pad)} on track ${JSON.stringify(track.id)}. Pads: ${known || "(none)"}`,
          );
        }
        const provided = PAD_FIELDS.filter(
          (f) => args[f] !== undefined && args[f] !== null,
        );
        if (provided.length === 0) {
          return err(
            "invalid_args",
            `update_pad needs at least one field to change: ${PAD_FIELDS.join(", ")}. Example: {"track":"<track_id>","pad":"<pad_id>","pitch":-2}`,
          );
        }
        const bad = this.checkPadArgs(args, track, pad);
        if (bad !== null) return err("invalid_args", bad);
        this.commit();
        const mutable = pad as unknown as Record<string, unknown>;
        for (const f of provided) mutable[f] = args[f];
        return ok({ pad_id: pad.id }, true);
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
      // Runtime-only preview commands: they validate like the core but
      // change nothing (changed:false), matching the real preview voice.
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
        const pads = track.kind.instrument.mode.pads;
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
      case "play": {
        this.playing = true;
        return ok({ playing: true }, false);
      }
      case "stop": {
        this.playing = false;
        return ok({ playing: false }, false);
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
        let target = this.view.target;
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
        let range = this.view.range;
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
        this.view = { ...this.view, view, target, range };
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
        if (this.devices.length > 0 && !this.devices.some((d) => d.id === id)) {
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
      case "undo": {
        const prev = this.undoStack.pop();
        if (!prev) return ok({ undone: false }, false);
        this.redoStack.push(clone(this.project));
        this.project = prev;
        return ok({ undone: true }, true);
      }
      case "redo": {
        const next = this.redoStack.pop();
        if (!next) return ok({ redone: false }, false);
        this.undoStack.push(clone(this.project));
        this.project = next;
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
        return ok({ id: msg.id }, true);
      }
      default:
        return err(
          "unknown_command",
          `unknown command ${JSON.stringify(cmd.cmd)}. Valid commands: ${COMMANDS}`,
        );
    }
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
    const [rootPc, rootName] = parsedRoot;
    const [scaleId, intervals] = parsedScale;
    const notes: { key: number; name: string }[] = [];
    for (let k = low; k <= high; k++) {
      if (intervals.includes((k + 12 - rootPc) % 12)) {
        notes.push({ key: k, name: noteName(k) });
      }
    }
    return { root: rootName, scale: scaleId, notes };
  }

  /**
   * `search_samples` in `"name"` mode, mirroring core: every query
   * token must hit a name (exact token, prefix either way, or
   * substring); ties go kit before folder, then shorter name, then
   * alphabetical. Throws on invalid args (queries reject the promise).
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
    if (mode === "vibe" || mode === "both") {
      throw new Error(
        'vibe search needs the local CLAP model, not available yet; use mode "name"',
      );
    }
    if (mode !== "name") {
      throw new Error(
        `unknown mode ${JSON.stringify(mode)}. Valid modes: "name" (default), "vibe", "both" — vibe/both need the local CLAP model, not available yet; use mode "name"`,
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
    return { results: hits.slice(0, limit).map((h) => h.value), total };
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
   * `update_pad` field validation, mirroring `check_pad_args` plus the
   * free-key and effective start/end pair checks. Returns the error
   * message or null when every provided field is valid.
   */
  private checkPadArgs(
    args: Record<string, unknown>,
    track: FakeTrack,
    pad: FakePad,
  ): string | null {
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
      const pads = track.kind.instrument.mode.pads;
      const owner = pads.find((p) => p.key === key && p.id !== pad.id);
      if (owner) {
        const used = pads.map((p) => p.key).join(", ");
        return `key ${key} is already used by pad ${owner.id} on this kit. Used keys: ${used}. To change that pad's fields instead, call update_pad with "pad":"${owner.id}"`;
      }
    }
    const sample = args.sample;
    if (sample !== undefined && sample !== null) {
      const name =
        typeof sample === "string" && sample.startsWith("kit:")
          ? sample.slice(4)
          : null;
      if (name === null || !STARTER_KIT.some(([, n]) => n === name)) {
        const valid = STARTER_KIT.map(([, n]) => `kit:${n}`).join(", ");
        return `unknown sample ${JSON.stringify(sample)}. Valid sample refs: ${valid}. Imported audio refs arrive with import_audio; file paths are never stored`;
      }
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
    const effStart = typeof args.start === "number" ? args.start : pad.start;
    const effEnd = typeof args.end === "number" ? args.end : pad.end;
    if (effStart >= effEnd) {
      return `start must be < end (effective start ${effStart}, end ${effEnd}); the pad's current values are start ${pad.start}, end ${pad.end} — pass both when shrinking the window`;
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
