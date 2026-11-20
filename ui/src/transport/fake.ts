/**
 * In-memory Transport for tests. It mirrors the core's command validation
 * and get_context shape so UI tests exercise realistic behavior.
 *
 * It is a test double only: the UI must never treat transport responses —
 * or any local state — as truth. The Loro doc in the Rust core is truth.
 */
import type { DispatchResult, Transport } from "./transport";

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
  "set_tempo, rename_project, undo, redo, add_track, create_pattern, add_notes, remove_notes, update_notes, set_swing, set_pattern_length, set_row_length, toggle_step, play, stop, set_playhead, set_loop, set_metronome, set_audio_device";
const QUERIES =
  "get_context, get_track, get_pattern, get_transport, list_audio_devices";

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

interface Snapshot {
  name: string;
  tempo_bpm: number;
  tracks: FakeTrack[];
  patterns: Record<string, FakePattern>;
  slots: Record<string, FakeSlot>;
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
  private devices: FakeAudioDevice[];
  private undoStack: Snapshot[] = [];
  private redoStack: Snapshot[] = [];
  private listeners = new Set<() => void>();
  private idCounter = 0;

  constructor(opts: { devices?: FakeAudioDevice[] } = {}) {
    this.devices = opts.devices ?? DEFAULT_DEVICES.map((d) => ({ ...d }));
  }

  dispatch(cmd: unknown): Promise<DispatchResult> {
    const result = this.apply(cmd);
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
          schema_version: SCHEMA_VERSION,
          tracks: clone(this.project.tracks),
          patterns: clone(this.project.patterns),
          slots: clone(this.project.slots),
          loop_region: this.loopRegion && { ...this.loopRegion },
          metronome: { ...this.metronome },
        },
        can_undo: this.undoStack.length > 0,
        can_redo: this.redoStack.length > 0,
        project_path: null,
        open_tx_label: null,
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

  private apply(cmd: unknown): DispatchResult {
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
      default:
        return err(
          "unknown_command",
          `unknown command ${JSON.stringify(cmd.cmd)}. Valid commands: ${COMMANDS}`,
        );
    }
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
