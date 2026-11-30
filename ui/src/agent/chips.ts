/**
 * One-line chip text for the agent panel: a compact, human description of a
 * tool call ("Added 12 notes"). `chipText(name, args)` describes a call in
 * flight; pass the tool `result` too for the finished line — error results
 * (the `{error:{code,message}}` shape the tool wrapper returns) become
 * `✗ <name>: <message>`.
 */

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj =>
  typeof v === "object" && v !== null ? (v as Obj) : {};

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const plural = (n: number, word: string): string =>
  `${n} ${word}${n === 1 ? "" : "s"}`;

/** The `{error:{code,message}}` result a rejected command/query produces. */
function errorResult(
  result: unknown,
): { code: string; message: string } | null {
  const e = obj(result).error;
  if (typeof e !== "object" || e === null) return null;
  const er = e as Obj;
  return {
    code: str(er.code) ?? "error",
    message: str(er.message) ?? "failed",
  };
}

/** Title-cases a snake_case tool name for the generic fallback chip. */
const humanize = (name: string): string => {
  const words = name.replace(/_/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
};

export function chipText(
  name: string,
  args: unknown,
  result?: unknown,
): string {
  const err = errorResult(result);
  if (err) return `✗ ${name}: ${err.message.slice(0, 60)}`;

  const a = obj(args);
  switch (name) {
    case "set_tempo": {
      const bpm = num(a.bpm);
      return bpm === null ? "Set tempo" : `Set tempo to ${bpm} BPM`;
    }
    case "rename_project": {
      const n = str(a.name);
      return n === null ? "Renamed project" : `Renamed project to "${n}"`;
    }
    case "add_track": {
      const n = str(a.name);
      return n === null ? "Added a track" : `Added track "${n}"`;
    }
    case "create_pattern": {
      const n = str(a.name);
      return n === null ? "Created a pattern" : `Created pattern "${n}"`;
    }
    case "add_notes": {
      const n = Array.isArray(a.notes) ? a.notes.length : null;
      return n === null ? "Added notes" : `Added ${plural(n, "note")}`;
    }
    case "remove_notes": {
      const n = Array.isArray(a.note_ids) ? a.note_ids.length : null;
      return n === null ? "Removed notes" : `Removed ${plural(n, "note")}`;
    }
    case "update_notes": {
      const n = Array.isArray(a.updates) ? a.updates.length : null;
      return n === null ? "Updated notes" : `Updated ${plural(n, "note")}`;
    }
    case "toggle_step": {
      const step = num(a.step);
      const key = num(a.key);
      if (step === null || key === null) return "Toggled a step";
      return `Step ${step + 1} on key ${key} toggled`;
    }
    case "set_swing": {
      const amount = num(a.amount);
      return amount === null
        ? "Set swing"
        : `Set swing to ${Math.round(amount * 100)}%`;
    }
    case "set_pattern_length": {
      const ticks = num(a.length_ticks);
      return ticks === null
        ? "Set pattern length"
        : `Set pattern length to ${ticks} ticks`;
    }
    case "set_row_length": {
      const key = num(a.key);
      const steps = num(a.steps);
      if (key === null || steps === null) return "Set row length";
      return `Set row ${key} to ${plural(steps, "step")}`;
    }
    case "add_pattern_clip":
      return "Placed a clip on the playlist";
    case "add_pad": {
      const key = num(a.key);
      return key === null ? "Added a pad" : `Added a pad on key ${key}`;
    }
    case "update_pad":
      return "Updated a pad";
    case "remove_pad":
      return "Removed a pad";
    case "play":
      return "Playing";
    case "stop":
      return "Stopped playback";
    case "set_playhead":
      return "Moved the playhead";
    case "set_loop":
      return a.clear === true ? "Cleared the loop" : "Set the loop region";
    case "set_metronome":
      return a.enabled === true ? "Metronome on" : "Metronome off";
    case "save_project":
      return "Saved the project";
    case "list_history":
      return "Read history";
    case "get_context":
      return "Read project context";
    case "get_track":
      return "Read track";
    case "get_pattern":
      return "Read pattern";
    case "get_transport":
      return "Read transport state";
    case "list_audio_devices":
      return "Listed audio devices";
    case "list_library_folders":
      return "Listed library folders";
    case "search_samples": {
      const q = str(a.query);
      return q === null ? "Searched samples" : `Searched samples for "${q}"`;
    }
    case "preview_sample":
      return "Previewed a sample";
    case "view_spectrogram": {
      // Never stringify the result: it carries png_base64.
      const r = obj(result);
      const source = str(a.source) ?? str(r.source) ?? "mix";
      const w = num(r.width) ?? num(a.width);
      const h = num(r.height) ?? num(a.height);
      return `Spectrogram ${source}${w !== null && h !== null ? ` ${w}×${h}` : ""}`;
    }
    case "hear": {
      const r = obj(result);
      const summary = str(r.summary);
      const cmp = str(a.compare_moment) ?? str(a.compare_branch);
      if (summary === null) {
        return cmp === null
          ? "Listening to mix (perceptual audit)"
          : `Comparing mix vs ${cmp}`;
      }
      return `Heard mix: ${summary.slice(0, 64)}`;
    }
    case "listen": {
      // Never stringify the result: it carries wav_base64.
      const r = obj(result);
      const dur = num(r.duration_sec);
      const tracks = Array.isArray(a.tracks) ? a.tracks.length : null;
      const scope = tracks !== null ? plural(tracks, "track") : "mix";
      if (dur === null) return `Rendering audio snippet (${scope})`;
      return `Listened to ${scope} (${dur.toFixed(1)}s)`;
    }
    case "audition_note": {
      const key = num(a.key);
      return key === null ? "Auditioned a note" : `Auditioned key ${key}`;
    }
    default: {
      const json = JSON.stringify(a);
      const detail = json === "{}" ? "" : ` ${json.slice(0, 40)}`;
      return `${humanize(name)}${detail}`;
    }
  }
}
