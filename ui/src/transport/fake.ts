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

const COMMANDS =
  "set_tempo, rename_project, undo, redo, play, stop, set_playhead, set_loop, set_metronome, set_audio_device";
const QUERIES = "get_context, get_transport, list_audio_devices";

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

interface Snapshot {
  name: string;
  tempo_bpm: number;
}

function err(code: string, message: string): DispatchResult {
  return { ok: false, error: { code, message } };
}

function ok(value: unknown, changed: boolean): DispatchResult {
  return { ok: true, value, changed };
}

export class FakeTransport implements Transport {
  private project: Snapshot = {
    name: "Untitled",
    tempo_bpm: 90,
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
    if (name === "get_context") {
      return Promise.resolve({
        project: {
          name: this.project.name,
          tempo_bpm: this.project.tempo_bpm,
          schema_version: SCHEMA_VERSION,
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
        const name = typeof args.name === "string" ? args.name.trim() : "";
        if (name.length === 0) {
          return err(
            "invalid_args",
            'name must not be empty or whitespace. Example: {"name":"My Song"}',
          );
        }
        if ([...name].length > NAME_MAX_CHARS) {
          return err(
            "invalid_args",
            `name must be at most ${NAME_MAX_CHARS} characters (got ${[...name].length})`,
          );
        }
        this.commit();
        this.project = { ...this.project, name };
        return ok({ name }, true);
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
        this.redoStack.push(this.project);
        this.project = prev;
        return ok({ undone: true }, true);
      }
      case "redo": {
        const next = this.redoStack.pop();
        if (!next) return ok({ redone: false }, false);
        this.undoStack.push(this.project);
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

  /** Push the current state onto the undo stack before an undoable change. */
  private commit(): void {
    this.undoStack.push(this.project);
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
