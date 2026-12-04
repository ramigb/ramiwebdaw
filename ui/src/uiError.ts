/**
 * Every on-screen error reads the same way: "Couldn't <what the
 * person tried>." plus a plain next step the person can take, plus —
 * when the core's first sentence is already human — that sentence.
 * Core/tool error text is written for agents (ids, `invalid_args`
 * details, "Valid …:" fix lists, JSON examples): it never lands in
 * `text`. It survives only in `detail`, which callers put on the
 * error element's `title` attribute so the raw message is one
 * hover away without ever being rendered on screen.
 */

export interface UiError {
  /** The plain sentence shown on screen. */
  text: string;
  /** The raw core/host message — for the element's `title` only. */
  detail?: string;
}

/**
 * A rejected dispatch carried through a multi-command helper
 * (trackActions.ts, audioDrop.ts, a component's local `send`). Keeps
 * the wire `code` so the catching `uiError` call still maps the right
 * next step. Throw this instead of `new Error(r.error.message)` —
 * a bare Error loses the code.
 */
export class DispatchError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "DispatchError";
  }
}

/**
 * What the person can do next, keyed on the wire `code` — the codes
 * `crates/core` emits (CoreError) plus the headless host's runtime
 * ones. Plain words, no code names.
 */
const NEXT_STEP: Record<string, string> = {
  invalid_args: "Check the value and try again.",
  not_found: "It may have been removed — click it again.",
  tx_open:
    "Another change (maybe the agent) is still in progress — wait a moment and try again.",
  no_tx: "The change was interrupted — try again.",
  no_project_path: "The project has no file yet — save it first.",
  io: "Check the file or folder path and try again.",
  audio_decode: "The file couldn't be read — only WAV and MP3 files work.",
  unsupported_audio: "Only WAV and MP3 files work — pick another file.",
  audio_not_synced: "The file isn't on this computer anymore — import it again.",
  engine_required: "That needs the app's audio engine.",
  engine_busy: "The audio engine is busy — wait a moment and try again.",
  engine: "Check Settings → Output device.",
  no_audio_device: "Check Settings → Output device.",
  audio_device_unavailable: "Check Settings → Output device.",
  job_busy: "Another job is still running — wait for it to finish, then try again.",
  model_missing: "Download the model first — Settings → AI models.",
  ml_error: "The AI model couldn't run — check Settings → AI models.",
  invalid_snapshot: "The project file couldn't be read.",
  invalid_version: "The project was made by another version — update the app.",
  invalid_updates: "Those changes couldn't be merged — reload the project.",
  loro: "Something inside the project document failed — try again.",
  plugin_unavailable: "Check the plugin is installed, then use Find my plugins in the Browser.",
  plugin_blocked: "Click Allow on the plugin first.",
  plugin_window: "Close and reopen the project, then try again.",
  sidechain_cycle:
    "That source would feed the strip back into itself — pick a different one.",
  recording_in_progress: "A recording is already running — stop it first.",
  recording_did_not_stop: "Try stopping the recording again.",
  calibration_no_onset:
    "No click was heard — clap louder near the mic, or type the offset in the field instead.",
  bad_tag: "Try again.",
  unknown_tool: "Try again; if it keeps failing, restart the app.",
};

const FALLBACK =
  "Try again; if it keeps failing, undo the last change (Ctrl+Z).";

interface ErrorParts {
  code?: string;
  message: string;
}

/** `code` + `message` out of a DispatchResult's `error`, a thrown
 * Error (DispatchError/TransportError keep `code`), or a bare string. */
function parts(err: unknown): ErrorParts {
  const field = (v: unknown, name: string): unknown =>
    v !== null && typeof v === "object"
      ? (v as Record<string, unknown>)[name]
      : undefined;
  const asParts = (v: unknown): ErrorParts | null => {
    const message = field(v, "message");
    if (typeof message !== "string") return null;
    const code = field(v, "code");
    return { code: typeof code === "string" ? code : undefined, message };
  };
  if (typeof err === "string") return { message: err };
  if (err instanceof Error) return asParts(err) ?? { message: err.message };
  const nested = asParts(field(err, "error")); // a full DispatchResult
  if (nested !== null) return nested;
  const own = asParts(err);
  if (own !== null) return own;
  return { message: String(err) };
}

/** The core's first sentence when it is already human: no JSON or
 * quoted ids (`{`, `[`, `"`), no snake_case identifiers
 * (`audio_id`, `set_instrument`), no "Valid …:" fix list, ≤ 140
 * chars. Everything else is agent-speak and stays in `detail`. */
function humanSentence(message: string): string | null {
  const line = (message.split("\n", 1)[0] ?? "").trim();
  if (line === "") return null;
  const dot = line.indexOf(". ");
  const s = (dot === -1 ? line : `${line.slice(0, dot)}.`).trim();
  if (s === "" || s.length > 140) return null;
  if (/[{}\[\]"]/.test(s)) return null;
  if (/\w_\w/.test(s)) return null;
  if (/\bvalid\b[^:]{0,60}:/i.test(s)) return null;
  return /[.!?]$/.test(s) ? s : `${s}.`;
}

/**
 * The pair an on-screen error element renders. `text` is "Couldn't
 * <action>." plus the next step the wire `code` maps to — plus the
 * core's first sentence when that is already a human line. `detail`
 * is the raw message, for the `title` tooltip only.
 */
export function uiError(action: string, err: unknown): UiError {
  const { code, message } = parts(err);
  const step = (code !== undefined ? NEXT_STEP[code] : undefined) ?? FALLBACK;
  const extra = humanSentence(message);
  return {
    text: `Couldn't ${action}. ${step}${extra !== null ? ` ${extra}` : ""}`,
    detail: message,
  };
}

/** Wire command name → what the person tried, for the common case
 * where a control's dispatch helper has no better label. */
const CMD_ACTION: Record<string, string> = {
  set_clip_muted: "mute or unmute the clip",
  set_active_alternative: "switch the alternative",
  set_active_take: "switch the take",
  set_keeper: "mark the keeper",
  show: "switch the view",
  select: "update the selection",
  add_chat_message: "save the message",
  clear_chat: "clear the chat",
  make_slot_unique: "make the slot unique",
  dice: "roll the dice",
  fill_from_curve: "fill from the energy curve",
  strip_silence: "strip the silence",
  slicer_to_kit: "turn the slices into a kit",
  hum_to_notes: "turn the hum into notes",
  beatbox_to_pattern: "turn the beatbox into a pattern",
};

const CMD_VERB: Record<string, string> = {
  add: "add",
  remove: "remove",
  set: "set",
  update: "update",
  toggle: "toggle",
  move: "move",
  rename: "rename",
  delete: "delete",
  duplicate: "duplicate",
  split: "split",
  trim: "trim",
  clean: "clean",
  switch: "switch",
  merge: "merge",
  create: "create",
  import: "import",
  export: "export",
  preview: "preview",
  audition: "audition",
  start: "start",
  stop: "stop",
  download: "download",
  cancel: "cancel",
  resolve: "resolve",
  restore: "restore",
  normalize: "normalize",
  run: "run",
  list: "load",
};

export function actionForCmd(cmd: string): string {
  const named = CMD_ACTION[cmd];
  if (named !== undefined) return named;
  const [verb, ...rest] = cmd.split("_");
  const phrase = rest.join(" ");
  const v = CMD_VERB[verb];
  if (v === undefined) return "apply the change";
  return phrase === "" ? `the ${v}` : `${v} the ${phrase}`;
}
