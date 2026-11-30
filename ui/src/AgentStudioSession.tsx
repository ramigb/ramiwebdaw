import { ArrowLeft, ChevronRight, Music2, Play, Square } from "lucide-solid";
import { createSignal, For, onCleanup, onMount, Show, type Accessor } from "solid-js";
import { agentBusy, humanLine } from "./agentActivity";
import { TICKS_PER_BEAT } from "./position";
import type { ContextMirror } from "./store";
import type { Command, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

interface Moment {
  id: string;
  message: string;
  origin?: string | null;
}
const isMoment = (value: unknown): value is Moment =>
  typeof value === "object" && value !== null &&
  typeof (value as Moment).id === "string" &&
  typeof (value as Moment).message === "string";

export default function AgentStudioSession(props: {
  context: ContextMirror;
  transport: Transport;
  playing: Accessor<boolean>;
  playhead: Accessor<number>;
  onTogglePlay: () => void;
  onOpenDaw: () => void;
}) {
  const [moments, setMoments] = createSignal<Moment[]>([]);
  const [error, setError] = createSignal<UiError | null>(null);
  const [changing, setChanging] = createSignal(false);
  const project = () => props.context()?.project;
  const preview = () => props.context()?.previewing ?? null;
  const tracks = () => project()?.tracks ?? [];
  const totalTicks = () => tracks().reduce((duration, track) =>
    (track.clips ?? []).reduce((end, clip) => Math.max(end, clip.start + clip.len), duration), 0);
  const progress = () => Math.max(0, Math.min(100, props.playhead() / Math.max(1, totalTicks()) * 100));
  const time = (ticks: number) => {
    const seconds = Math.max(0, Math.floor(ticks / TICKS_PER_BEAT * 60 / (project()?.tempo_bpm || 90)));
    return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  };
  const versionLabel = () => moments().find((moment) => moment.id === preview())?.message;
  let seq = 0;
  const refresh = async () => {
    const mine = ++seq;
    try {
      const result = await props.transport.dispatch({ cmd: "list_history", args: { limit: 25 } });
      if (mine !== seq) return;
      if (!result.ok) {
        setError(uiError("load version history", result.error));
        return;
      }
      const value = result.value as { entries?: unknown };
      setMoments(Array.isArray(value.entries) ? value.entries.filter(isMoment) : []);
      setError(null);
    } catch (e) {
      if (mine === seq) setError(uiError("load version history", e));
    }
  };
  onMount(() => void refresh());
  onCleanup(props.transport.onChange(() => void refresh()));
  onCleanup(() => { seq++; });

  const run = async (command: Command) => {
    if (changing() || agentBusy()) return;
    setChanging(true);
    try {
      const result = await props.transport.dispatch(command);
      if (!result.ok) {
        setError(uiError("change the version", result.error));
        return;
      }
      props.context.refresh();
      await refresh();
    } catch (e) {
      setError(uiError("change the version", e));
    } finally {
      setChanging(false);
    }
  };
  const blocked = () => changing() || agentBusy();

  return (
    <aside class="region studio-session" data-testid="studio-session" aria-label="Current session">
      <div class="studio-section-heading">
        <span>YOUR SESSION</span>
        <span class="studio-live-dot" data-preview={preview() !== null || undefined}>
          {preview() !== null ? "Preview" : "Live"}
        </span>
      </div>
      <div class="studio-playback">
        <div class="studio-project-art" aria-hidden="true"><Music2 size={32} /></div>
        <h2>{project()?.name ?? "Your project"}</h2>
        <p>{project()?.tempo_bpm ?? "—"} BPM · {project()?.key?.root ?? "—"} {project()?.key?.scale?.replace(/_/g, " ") ?? ""}</p>
        <p>{tracks().length} {tracks().length === 1 ? "track" : "tracks"} · {props.context()?.branch?.name ?? "main"}</p>
        <button type="button" class="studio-play" data-testid="studio-play"
          title="Listen to the current project (Space)."
          aria-pressed={props.playing()} onClick={props.onTogglePlay}>
          {props.playing() ? <><Square /> Stop</> : <><Play /> Listen</>}
        </button>
        <div class="studio-progress" role="progressbar" aria-label="Playback position" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(progress())}>
          <div style={{ width: `${progress()}%` }} />
        </div>
        <p class="studio-position">{time(props.playhead())} / {time(totalTicks())}</p>
      </div>
      <div class="studio-section-heading"><span>VERSION HISTORY</span></div>
      <div class="studio-versions">
        <button type="button" class="studio-version" aria-pressed={preview() === null}
          disabled={blocked()} title="Return to the latest project state."
          onClick={() => void run({ cmd: "preview_moment", args: { moment: null } })}>
          <span>Current session</span><span>Now</span>
        </button>
        <For each={moments()}>{(moment) =>
          <button type="button" class="studio-version" aria-pressed={preview() === moment.id}
            disabled={blocked()} title="Listen to the project at this moment."
            onClick={() => void run({ cmd: "preview_moment", args: { moment: moment.id } })}>
            <span>{humanLine(moment.message)}</span><ChevronRight />
          </button>
        }</For>
        <Show when={moments().length === 0}><p class="studio-muted">Your musical changes will appear here.</p></Show>
      </div>
      <Show when={preview() !== null}>
        <div class="studio-preview-notice">
          <p>Previewing {versionLabel() ?? "a past moment"}. Restore it to continue creating from here.</p>
          <button type="button" disabled={blocked()} title="Restore this version as a new history entry."
            onClick={() => { const moment = preview(); if (moment !== null) void run({ cmd: "restore_moment", args: { moment } }); }}>Restore this version</button>
          <button type="button" disabled={blocked()} title="Leave the preview without changing the project."
            onClick={() => void run({ cmd: "preview_moment", args: { moment: null } })}>Back to now</button>
        </div>
      </Show>
      <Show when={error()}>{(err) => <p role="alert" class="field-error" title={err().detail}>{err().text}</p>}</Show>
      <button type="button" class="studio-full-daw" title="Switch to the full editable DAW for this same project."
        onClick={props.onOpenDaw}><ArrowLeft /> Open full DAW</button>
    </aside>
  );
}
