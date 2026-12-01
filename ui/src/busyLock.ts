/**
 * App lock-down while a long job runs (stem split, transcribe, export…).
 * One wrapper around the transport sees every dispatch — Playlist, panels
 * and the in-app agent alike — so each heavy command locks the workspace
 * with a visible banner until its reply lands. A command that answers with
 * a `job_id` (split_stems) stays locked until `job_status` leaves
 * `running`. The lock never sticks: a failed reply or poll releases it.
 *
 * shortcut: only jobs started from this window lock it; a job an external
 * MCP client starts is not announced (the host has no job list to watch).
 */
import { createSignal } from "solid-js";
import type { Transport } from "./transport";

/** Heavy command → what the banner says while it runs. */
export const HEAVY_COMMANDS: Readonly<Record<string, string>> = {
  split_stems: "Splitting stems",
  transcribe_audio: "Transcribing to notes",
  resynthesize_note: "Resynthesizing the note",
  resynth_instrument: "Building the resynth instrument",
  sculpt_resynth: "Sculpting the sound",
  match_synth: "Matching the sound on Osmium",
  export_mix: "Exporting the mix",
  // Renders the whole range offline; a 3-minute song takes ~20 s.
  hear: "Listening to the mix",
  listen: "Rendering an audio clip",
  hum_to_notes: "Turning the hum into notes",
  beatbox_to_pattern: "Turning the beatbox into a pattern",
  // A heavy plugin (Kontakt) blocks the host while it loads.
  set_plugin_instrument: "Loading the plugin",
  add_plugin_effect: "Loading the plugin",
  scan_plugins: "Scanning plugins",
  open_project: "Opening the project",
  // Hashes and copies a font (often 100+ MB) into the project.
  set_soundfont: "Loading the SoundFont",
};

export type BusyLock = {
  id: number;
  label: string;
  /** 0..1 while a background job reports progress. */
  progress?: number;
  /** The background job to cancel (split_stems). */
  jobId?: string;
};

const [locks, setLocks] = createSignal<BusyLock[]>([]);
/** The running locks, oldest first; empty = app is free. */
export const busyLocks = locks;

let nextId = 0;
const release = (id: number) => setLocks((ls) => ls.filter((l) => l.id !== id));
const update = (id: number, patch: Partial<BusyLock>) =>
  setLocks((ls) => ls.map((l) => (l.id === id ? { ...l, ...patch } : l)));

/** `t` with heavy dispatches locking the app. Other calls pass through. */
export function withBusyLock(t: Transport, pollMs = 500): Transport {
  // Running jobs → their lock and fallback timer. The lock reads the
  // job_status replies other code (Playlist) already polls, and only polls
  // itself when nobody did for a while (that view unmounted, say).
  const jobs = new Map<string, { id: number; timer?: ReturnType<typeof setTimeout> }>();
  const selfPoll = (jobId: string) =>
    t.query({ query: "job_status", args: { job_id: jobId } }).then(
      (v) => onStatus(jobId, v),
      () => finish(jobId),
    );
  const finish = (jobId: string) => {
    const j = jobs.get(jobId);
    if (j === undefined) return;
    clearTimeout(j.timer);
    jobs.delete(jobId);
    release(j.id);
  };
  const onStatus = (jobId: string, v: unknown) => {
    const j = jobs.get(jobId);
    if (j === undefined) return;
    const s = v as { state?: unknown; progress?: unknown } | null;
    if (s?.state !== "running") return finish(jobId);
    const p = typeof s.progress === "number" ? Math.min(1, Math.max(0, s.progress)) : undefined;
    update(j.id, { progress: p });
    clearTimeout(j.timer);
    j.timer = setTimeout(() => selfPoll(jobId), pollMs * 3);
  };
  const locked = async (label: string, args: Parameters<Transport["dispatch"]>) => {
    const id = ++nextId;
    setLocks((ls) => [...ls, { id, label }]);
    let polling = false;
    try {
      const r = await t.dispatch(...args);
      const jobId = r.ok ? (r.value as { job_id?: unknown } | null)?.job_id : undefined;
      if (typeof jobId === "string") {
        polling = true;
        update(id, { jobId, progress: 0 });
        jobs.set(jobId, { id, timer: setTimeout(() => selfPoll(jobId), pollMs * 3) });
      }
      return r;
    } finally {
      if (!polling) release(id);
    }
  };
  return {
    // Rest args forward exactly what the caller passed; light commands
    // pass straight through (not async: no extra microtask).
    dispatch: (...args) => {
      const [cmd] = args;
      const label = HEAVY_COMMANDS[cmd.cmd];
      // A live capture take (record_bars) needs the transport: never lock it.
      if (label === undefined || "record_bars" in (cmd.args ?? {})) return t.dispatch(...args);
      return locked(label, args);
    },
    query: (q) => {
      const p = t.query(q);
      if (q.query === "job_status") {
        const jobId = q.args.job_id;
        p.then((v) => onStatus(jobId, v), () => {});
      }
      return p;
    },
    onChange: (cb) => t.onChange(cb),
  };
}
