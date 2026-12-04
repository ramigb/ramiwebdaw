import {
  Circle,
  Keyboard,
  LoaderCircle,
  Metronome,
  Music,
  Piano,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  Redo2,
  Repeat,
  Settings,
  SlidersHorizontal,
  Square,
  Undo2,
  X,
} from "lucide-solid";
import { createEffect, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { createMirror, createTransportMirror } from "./store";
import { pickTransport } from "./transport";
import type { Command, Transport } from "./transport";
import {
  DEFAULT_BASE,
  noteForCode,
  noteName,
  OCTAVE_DOWN_CODE,
  OCTAVE_UP_CODE,
  shiftOctave,
} from "./keyboard";
import {
  formatPosition,
  formatTime,
  TICKS_PER_BAR,
  TICKS_PER_BEAT,
  TICKS_PER_STEP,
} from "./position";
import AgentPanel from "./AgentPanel";
import AgentStudioSession from "./AgentStudioSession";
import "./agentStudio.css";
import AgentBuddy from "./AgentBuddy";
import SettingsPanel from "./SettingsPanel";
import StepSequencer from "./StepSequencer";
import PianoRoll from "./PianoRoll";
import Playlist from "./Playlist";
import Mixer from "./Mixer";
import Browser from "./Browser";
import InstrumentPanel from "./InstrumentPanel";
import FxPanel, {
  resolveSelectedFxName,
  type SelectedFx,
} from "./FxPanel";
import HistoryScrubber from "./HistoryScrubber";
import BranchPicker from "./BranchPicker";
import SharePanel from "./SharePanel";
import ExportPanel from "./ExportPanel";
import ProjectMenu, { type ProjectMenuApi } from "./ProjectMenu";
import ViewTabs from "./ViewTabs";
import { openPatternTarget, viewState } from "./openPattern";
import { uiError, type UiError } from "./uiError";
import { importStatus } from "./audioDrop";
import { busyLocks, withBusyLock } from "./busyLock";
import { connectMidi, type MidiNote } from "./midiInput";

/**
 * The fixed docked shell: top transport bar, left browser, center main view,
 * bottom detail strip + full-width history scrubber, and a right dock that
 * holds one panel at a time — the Agent panel (button or Ctrl+K) or
 * Settings (gear button); opening one closes the other. No floating
 * windows, ever.
 *
 * The transport bar shows the core's tempo (read-only mirror), edits it
 * through `set_tempo` committed once on Enter/blur, and undoes/redoes via
 * commands — the UI never mutates project state itself.
 */
export default function App(props: { transport?: Transport }) {
  const transport = withBusyLock(props.transport ?? pickTransport());
  const context = createMirror(transport);

  // index.html's splash fades out once the first project state arrives
  // — or after 10 s anyway, so a dead engine shows the app's own
  // messages instead of an endless splash.
  const hideSplash = () => {
    const splash = document.getElementById("splash");
    if (splash === null || splash.classList.contains("is-done")) return;
    splash.classList.add("is-done");
    setTimeout(() => splash.remove(), 250);
  };
  createEffect(() => {
    if (context() !== undefined) hideSplash();
  });
  onMount(() => {
    const t = setTimeout(hideSplash, 10_000);
    onCleanup(() => clearTimeout(t));
  });
  const transportView = createTransportMirror(transport);

  // Right-hand dock holds the Agent panel; Settings docks as a full
  // center view inside the main workspace when open.
  const [agentOpen, setAgentOpen] = createSignal(false);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  // Agent Studio is a layout preference, not a new project or agent.
  // Keep the existing dock mounted so switching mid-turn never restarts it.
  const [studio, setStudio] = createSignal(false);
  const studioVisible = () => studio() && !settingsOpen();
  const agentVisible = () => studioVisible() || agentOpen();
  const toggleStudio = () => {
    const next = !studioVisible();
    setSettingsOpen(false);
    setStudio(next);
  };
  // Bottom detail strip tabs: Instrument (default) and FX Inspector.
  const [detailTab, setDetailTab] = createSignal<"instrument" | "fx">(
    "instrument",
  );
  const [selectedFx, setSelectedFx] = createSignal<SelectedFx | null>(null);
  const activeFxName = () => resolveSelectedFxName(context(), selectedFx());
  const toggleFx = (stripId: string, effectId: string) => {
    const cur = selectedFx();
    if (
      cur?.stripId === stripId &&
      cur?.effectId === effectId &&
      detailTab() === "fx"
    ) {
      setSelectedFx(null);
      setDetailTab("instrument");
    } else {
      setSelectedFx({ stripId, effectId });
      setDetailTab("fx");
    }
  };
  const toggleAgent = () => {
    if (studioVisible()) {
      document.querySelector<HTMLElement>('[data-testid="agent-prompt"]')?.focus();
    } else setAgentOpen((open) => !open);
  };
  // Browser visibility is a UI layout preference (localStorage), not project state.
  const BROWSER_KEY = "rdaw.browser.hidden";
  const [browserOpen, setBrowserOpen] = createSignal(
    (() => {
      try {
        return localStorage.getItem(BROWSER_KEY) !== "1";
      } catch {
        return true;
      }
    })(),
  );
  const toggleBrowser = () => {
    const open = !browserOpen();
    setBrowserOpen(open);
    try {
      localStorage.setItem(BROWSER_KEY, open ? "0" : "1");
    } catch {
      // Storage unavailable: the choice lasts for this session.
    }
  };
  const toggleSettings = () => setSettingsOpen((open) => !open);
  let settingsButton: HTMLButtonElement | undefined;
  // ProjectMenu registers its Save here — Ctrl+S/Cmd+S runs it.
  let projectMenu: ProjectMenuApi | undefined;
  const closeSettings = () => {
    setSettingsOpen(false);
    settingsButton?.focus();
  };

  // Transport state comes from the get_transport mirror; loop and metronome
  // are doc fields read from the get_context mirror's `project`.
  const playing = () => transportView.state()?.playing === true;
  const playheadTicks = () => transportView.state()?.playhead_ticks ?? 0;
  const loopRegion = () => context()?.project.loop_region ?? null;
  const metronomeOn = () => context()?.project.metronome?.enabled === true;
  // A history preview (get_context's `previewing`) makes the main view
  // read-only — the scrubber's banner offers Restore / Back to now.
  const previewing = () => context()?.previewing != null;

  // `play`/`stop` report changed:false, so refresh the mirror ourselves
  // once the dispatch lands.
  const runTransport = (cmd: Command, action: string) => {
    transport.dispatch(cmd).then((r) => {
      if (!r.ok) setCommandError(uiError(action, r.error));
      transportView.refresh();
    });
  };

  const togglePlay = () =>
    runTransport(
      playing() ? { cmd: "stop", args: {} } : { cmd: "play", args: {} },
      playing() ? "stop playback" : "start playback",
    );

  const toggleLoop = () =>
    runTransport(
      loopRegion() !== null
        ? { cmd: "set_loop", args: { clear: true } }
        : {
            cmd: "set_loop",
            args: { start: 0, end: TICKS_PER_BAR },
          },
      "set the loop",
    );

  const toggleMetronome = () =>
    runTransport(
      {
        cmd: "set_metronome",
        args: { enabled: !metronomeOn() },
      },
      "toggle the metronome",
    );

  // Audio recording (M7): with any audio track armed, the Rec button
  // and the R key dispatch start_recording/stop_recording. The running
  // state comes only from the get_transport mirror's `recording` field
  // — never a UI-local signal. With nothing armed, Rec stays the
  // piano-key note-record toggle and R stays a piano key.
  const anyAudioArmed = () =>
    context()?.project.tracks?.some(
      (t) => t.kind?.type === "audio" && t.kind?.arm === true,
    ) === true;
  const recordingNow = () => transportView.state()?.recording != null;
  const toggleAudioRecording = () =>
    runTransport(
      recordingNow()
        ? { cmd: "stop_recording", args: {} }
        : { cmd: "start_recording", args: {} },
      recordingNow() ? "stop the recording" : "start the recording",
    );

  const onRecordClick = () => {
    if (anyAudioArmed()) {
      toggleAudioRecording();
    } else {
      setRecordArmed((on) => !on);
    }
  };

  // Position display mode ("bar" vs "time"): UI display preference only,
  // persisted in localStorage like HINT_KEY, never touching the doc.
  const POS_MODE_KEY = "rdaw.position.mode";
  const [positionMode, setPositionMode] = createSignal<"bar" | "time">(
    (() => {
      try {
        return localStorage.getItem(POS_MODE_KEY) === "time" ? "time" : "bar";
      } catch {
        return "bar";
      }
    })(),
  );
  const togglePositionMode = () => {
    const next = positionMode() === "bar" ? "time" : "bar";
    setPositionMode(next);
    try {
      localStorage.setItem(POS_MODE_KEY, next);
    } catch {
      // Storage unavailable — preference stays for this session.
    }
  };

  const tempoBpm = () => context()?.project.tempo_bpm ?? 120;

  // Song timeline extent for the music-player scrubber: covers every clip,
  // loop end, and current playhead, with a 4-bar floor for empty projects.
  const songTotalTicks = () => {
    let maxEnd = 0;
    const tracks = context()?.project.tracks ?? [];
    for (const tr of tracks) {
      const clips = (tr as { clips?: unknown }).clips;
      if (!Array.isArray(clips)) continue;
      for (const c of clips) {
        const rec = c as { start?: unknown; len?: unknown } | null;
        if (
          rec &&
          typeof rec.start === "number" &&
          typeof rec.len === "number" &&
          Number.isFinite(rec.start) &&
          Number.isFinite(rec.len)
        ) {
          maxEnd = Math.max(maxEnd, rec.start + rec.len);
        }
      }
    }
    const loop = loopRegion();
    if (loop && loop.end > maxEnd) maxEnd = loop.end;
    if (playheadTicks() > maxEnd) maxEnd = playheadTicks();
    const minLen = 4 * TICKS_PER_BAR;
    if (maxEnd <= minLen) return minLen;
    return Math.ceil(maxEnd / TICKS_PER_BAR) * TICKS_PER_BAR;
  };

  // Local gesture preview while dragging the transport scrubber; one
  // `set_playhead` commits on release.
  const [scrubTicks, setScrubTicks] = createSignal<number | null>(null);
  const shownTicks = () => scrubTicks() ?? playheadTicks();
  const seekTo = (ticks: number) => {
    const clamped = Math.max(0, Math.round(ticks));
    runTransport(
      { cmd: "set_playhead", args: { ticks: clamped } },
      "move the playhead",
    );
  };

  const formatReadout = (ticks: number) =>
    positionMode() === "bar"
      ? formatPosition(ticks)
      : formatTime(ticks, tempoBpm());

  const playheadPct = () => {
    const end = songTotalTicks();
    if (end <= 0) return 0;
    const pct = (shownTicks() / end) * 100;
    return Math.min(100, Math.max(0, pct));
  };

  const loopRangePct = () => {
    const loop = loopRegion();
    const end = songTotalTicks();
    if (!loop || loop.end <= loop.start || end <= 0) return null;
    const left = Math.min(100, Math.max(0, (loop.start / end) * 100));
    const right = Math.min(100, Math.max(left, (loop.end / end) * 100));
    return { left, width: right - left };
  };

  const tickFromScrubber = (el: HTMLElement, clientX: number): number => {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return 0;
    const frac = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
    return Math.round(frac * songTotalTicks());
  };

  const onScrubPointerDown = (e: PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    const initial = tickFromScrubber(el, e.clientX);
    setScrubTicks(initial);
    const move = (ev: PointerEvent) => {
      setScrubTicks(tickFromScrubber(el, ev.clientX));
    };
    const finish = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", cancel);
      const finalTicks = tickFromScrubber(el, ev.clientX);
      setScrubTicks(null);
      seekTo(finalTicks);
    };
    const cancel = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", cancel);
      setScrubTicks(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", cancel);
  };

  const onScrubKeyDown = (e: KeyboardEvent) => {
    const step = e.shiftKey ? TICKS_PER_BAR : TICKS_PER_BEAT;
    const cur = shownTicks();
    const max = songTotalTicks();
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      seekTo(Math.max(0, cur - step));
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      seekTo(Math.min(max, cur + step));
    } else if (e.key === "Home") {
      e.preventDefault();
      seekTo(0);
    } else if (e.key === "End") {
      e.preventDefault();
      seekTo(max);
    }
  };

  // Tempo field: `draft` is the gesture preview while the user types; the
  // command is dispatched once on commit, never per keystroke.
  const [draft, setDraft] = createSignal<string | null>(null);
  const [commandError, setCommandError] = createSignal<UiError | null>(null);

  // First-run hint: a slim docked strip naming the three first steps.
  // Dismissal is a UI preference, not project state — it lives in
  // localStorage (read once at mount) and never touches the doc.
  const HINT_KEY = "rdaw.hint.dismissed";
  const [hintDismissed, setHintDismissed] = createSignal(
    (() => {
      try {
        return localStorage.getItem(HINT_KEY) === "1";
      } catch {
        return false;
      }
    })(),
  );
  const dismissHint = () => {
    setHintDismissed(true);
    try {
      localStorage.setItem(HINT_KEY, "1");
    } catch {
      // Storage unavailable — the strip stays hidden for this session.
    }
  };

  const tempoDisplay = () => {
    const d = draft();
    if (d !== null) return d;
    const bpm = context()?.project.tempo_bpm;
    return bpm === undefined ? "" : String(bpm);
  };

  const commitTempo = () => {
    const d = draft();
    if (d === null) return;
    setDraft(null);
    const bpm = d.trim() === "" ? NaN : Number(d);
    if (!Number.isFinite(bpm) || bpm === context()?.project.tempo_bpm) return;
    transport.dispatch({ cmd: "set_tempo", args: { bpm } }).then((r) => {
      setCommandError(r.ok ? null : uiError("set the tempo", r.error));
    });
  };

  const KEY_ROOTS = [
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
  ] as const;
  const KEY_SCALES = [
    ["minor", "min"],
    ["major", "maj"],
    ["dorian", "dor"],
    ["phrygian", "phr"],
    ["lydian", "lyd"],
    ["mixolydian", "mix"],
    ["harmonic_minor", "hmin"],
    ["melodic_minor", "mmin"],
    ["minor_pentatonic", "mpent"],
    ["major_pentatonic", "Mpent"],
    ["blues", "blues"],
    ["chromatic", "chrom"],
  ] as const;

  const keyRoot = () => context()?.project.key?.root ?? "C";
  const keyScale = () => context()?.project.key?.scale ?? "minor";
  const setProjectKey = (root: string, scale: string) => {
    transport.dispatch({ cmd: "set_key", args: { root, scale } }).then((r) => {
      setCommandError(r.ok ? null : uiError("set the project key", r.error));
    });
  };

  const runHistory = (cmd: "undo" | "redo") => {
    transport.dispatch({ cmd, args: {} }).then((r) => {
      if (!r.ok) setCommandError(uiError(cmd, r.error));
    });
  };

  // PC keyboard as piano. The octave base and record arming are UI-local
  // signals (arming is not project state); what record mode writes goes
  // through `add_notes`, so command parity holds.
  const [octaveBase, setOctaveBase] = createSignal(DEFAULT_BASE);
  const [recordArmed, setRecordArmed] = createSignal(false);
  // "PC keyboard" toggle: whether letter keys play notes. A UI
  // preference like the hint above — localStorage, never the doc.
  const PC_KEYS_KEY = "rdaw.pcKeyboard.off";
  const [pcKeys, setPcKeys] = createSignal(
    (() => {
      try {
        return localStorage.getItem(PC_KEYS_KEY) !== "1";
      } catch {
        return true;
      }
    })(),
  );
  // Notes held on the PC keyboard (code → note at press time, so an
  // octave shift mid-hold still releases the right key).
  const [heldCodes, setHeldCodes] = createSignal<Record<string, number>>({});
  const heldKeys = () => new Set(Object.values(heldCodes()));
  const releaseCode = (code: string) =>
    setHeldCodes((h) => {
      if (!(code in h)) return h;
      const rest = { ...h };
      delete rest[code];
      return rest;
    });
  const togglePcKeys = () => {
    const on = !pcKeys();
    setPcKeys(on);
    setHeldCodes({});
    try {
      localStorage.setItem(PC_KEYS_KEY, on ? "0" : "1");
    } catch {
      // Storage unavailable — the choice lasts this session only.
    }
  };

  // The keys audition — and record into — the same target the pattern
  // editors show: `show`'s view.target when it names a pattern, else the
  // first instrument track's active pattern (openPattern.ts).
  const pianoTrackId = () => openPatternTarget(context()).trackId;

  const openPattern = () => {
    const pid = openPatternTarget(context()).patternId;
    const patterns = context()?.project.patterns;
    if (pid === undefined || patterns == null) return undefined;
    return patterns[pid];
  };

  // Record mode writes one note per key press at the playhead, on the
  // 16th grid, at the position inside the open pattern's loop.
  const recordNote = (key: number, vel?: number) => {
    // No writing into a previewed moment — audition still plays.
    if (previewing()) return;
    const pattern = openPattern();
    const len = pattern?.length_ticks;
    if (pattern === undefined || typeof len !== "number" || len <= 0) {
      return;
    }
    const pos = playheadTicks() % len;
    const start = (Math.round(pos / TICKS_PER_STEP) * TICKS_PER_STEP) % len;
    transport
      .dispatch({
        cmd: "add_notes",
        args: {
          pattern: pattern.id,
          notes: [{ key, start, len: TICKS_PER_STEP, ...(vel !== undefined ? { vel } : {}) }],
        },
      })
      .then((r) => {
        if (!r.ok) setCommandError(uiError("record the note", r.error));
      });
  };

  // A kit is the one instrument with unplayable keys — a key with no
  // pad fails its audition and record mode must not write it. Synths,
  // 808s, slicers and melodic samplers play every key, so on those
  // tracks a failed audition (a melodic sampler with no playable
  // sample, say) must not block a note.
  const openTrackIsKit = () => {
    const tid = pianoTrackId();
    const track = context()?.project.tracks?.find((t) => t.id === tid);
    const instrument = track?.kind?.instrument;
    return instrument?.type === "sampler" && instrument.mode?.type === "kit";
  };

  const auditionKey = (key: number, velocity?: number) => {
    const track = pianoTrackId();
    if (track === undefined) return;
    transport
      .dispatch({
        cmd: "audition_note",
        args: { track, key, ...(velocity !== undefined ? { velocity } : {}) },
      })
      .then((r) => {
        // A failed audition is never an error worth showing; on a kit
        // it means "no pad on this key" — record mode writes nothing.
        if (!r.ok && openTrackIsKit()) return;
        if (recordArmed() && playing()) recordNote(key, velocity);
      });
  };

  // MIDI controller (Web MIDI): plays and records exactly like the PC
  // keyboard, with the key's velocity, whatever has focus. Device names
  // feed the top-bar status; null = no Web MIDI in this window.
  const [midiDevices, setMidiDevices] = createSignal<string[] | null | undefined>(undefined);
  const midiTitle = () =>
    midiDevices() === null
      ? "MIDI controllers aren't available in this window (Web MIDI is missing or was blocked). Use the PC keyboard instead."
      : midiDevices()!.length === 0
        ? "No MIDI controller found. Plug one in: it plays and records the open instrument like the PC keyboard."
        : `MIDI: ${midiDevices()!.join(", ")}. Play it to hear the open instrument; with Record armed and playing, notes are written.`;
  const onMidiNote = (n: MidiNote) => {
    const code = `midi:${n.key}`;
    if (!n.on) return releaseCode(code);
    if (busyLocks().length > 0) return;
    setHeldCodes((h) => ({ ...h, [code]: n.key }));
    auditionKey(n.key, n.vel);
  };

  // Ctrl+Z/Ctrl+Y belong to the browser while an editable control has focus.
  const editableTarget = (t: EventTarget | null) =>
    t instanceof HTMLElement &&
    (t instanceof HTMLInputElement ||
      t instanceof HTMLTextAreaElement ||
      t instanceof HTMLSelectElement ||
      t.isContentEditable);

  // The focused main view is core runtime state (`show`), never a local
  // signal: the get_context mirror's `view.view` decides what renders.
  const showView = (view: "playlist" | "steps" | "piano" | "mixer") => {
    transport.dispatch({ cmd: "show", args: { view } }).then((r) => {
      if (!r.ok) setCommandError(uiError("switch the view", r.error));
    });
  };

  const focusTestId = (testid: string) => {
    const el = document.querySelector<HTMLElement>(`[data-testid="${testid}"]`);
    el?.focus();
    // jsdom has no scrollIntoView — a no-op there, real in the browser.
    el?.scrollIntoView?.({ block: "nearest" });
  };

  // The F-keys and the docked view tabs share one path: `show` flips the
  // core view state, closes Settings if open, then grabs focus on the view.
  const showAndFocus = (
    view: "playlist" | "steps" | "piano" | "mixer",
    testid: string,
  ) => {
    setSettingsOpen(false);
    setStudio(false);
    showView(view);
    focusTestId(testid);
    setTimeout(() => focusTestId(testid), 0);
  };

  // F5/F6/F7/F9 switch views through the `show` command — a view-only
  // action, so they also fire while an editable control has focus.
  // They run on a separate CAPTURE-phase listener so a focused child
  // (input, canvas, select) can't swallow the key first, and they
  // always preventDefault + stopPropagation: WebView2 honors
  // preventDefault on keydown for its accelerator keys (F5 reload,
  // F7 caret browsing). The real check is Rami's Windows run.
  // The rest of the keys stay on the bubble-phase handler — Playlist
  // and other views call stopPropagation on keys they own, which a
  // capture listener would have already consumed.
  const onViewKey = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const target =
      event.key === "F5"
        ? (["playlist", "playlist"] as const)
        : event.key === "F6"
          ? (["steps", "step-sequencer"] as const)
          : event.key === "F7"
            ? (["piano", "piano-roll"] as const)
            : event.key === "F9"
              ? (["mixer", "mixer"] as const)
              : null;
    if (target === null) return;
    event.preventDefault();
    event.stopPropagation();
    showAndFocus(target[0], target[1]);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    // Space toggles play/stop unless an editable control (native typing) or
    // a button (native activation) has focus.
    if (
      event.key === " " &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !editableTarget(event.target) &&
      !(event.target instanceof HTMLButtonElement)
    ) {
      event.preventDefault();
      togglePlay();
      return;
    }
    // Ctrl+K toggles the agent panel — except while typing in another
    // editable control; inside the panel's own prompt it still closes.
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      const t = event.target;
      if (
        editableTarget(t) &&
        !(t instanceof HTMLElement && t.dataset.testid === "agent-prompt")
      ) {
        return;
      }
      event.preventDefault();
      toggleAgent();
      return;
    }
    // Ctrl+B shows/hides the browser (not while typing).
    if (
      (event.ctrlKey || event.metaKey) &&
      event.key.toLowerCase() === "b" &&
      !editableTarget(event.target)
    ) {
      event.preventDefault();
      toggleBrowser();
      return;
    }
    // Ctrl+S/Cmd+S saves the project — even while an editable control
    // has focus (the browser's save-page dialog must never appear).
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      projectMenu?.save();
      return;
    }
    // PC keyboard as piano (FL layout): plain unmodified presses only,
    // and never while typing — Ctrl+Z still reaches the undo below even
    // though Z is a piano key. Auto-repeat is ignored: a held key is one
    // note.
    if (
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.repeat &&
      !editableTarget(event.target)
    ) {
      // R is also a piano key (FL layout); while any audio track is
      // armed it toggles audio recording instead and plays no note.
      if (!studioVisible() && event.code === "KeyR" && anyAudioArmed()) {
        event.preventDefault();
        toggleAudioRecording();
        return;
      }
    }
    if (
      !studioVisible() &&
      pcKeys() &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.repeat &&
      !editableTarget(event.target)
    ) {
      if (event.code === OCTAVE_DOWN_CODE) {
        event.preventDefault();
        setOctaveBase((b) => shiftOctave(b, -1));
        return;
      }
      if (event.code === OCTAVE_UP_CODE) {
        event.preventDefault();
        setOctaveBase((b) => shiftOctave(b, 1));
        return;
      }
      const note = noteForCode(event.code, octaveBase());
      if (note !== null) {
        event.preventDefault();
        setHeldCodes((h) => ({ ...h, [event.code]: note }));
        auditionKey(note);
        return;
      }
    }
    // Ctrl+A/Cmd+A must not select the whole DAW chrome outside text fields.
    if (
      (event.ctrlKey || event.metaKey) &&
      event.key.toLowerCase() === "a" &&
      !editableTarget(event.target)
    ) {
      event.preventDefault();
      return;
    }
    if (!(event.ctrlKey || event.metaKey) || editableTarget(event.target))
      return;
    const key = event.key.toLowerCase();
    if (key === "z" && event.shiftKey) {
      event.preventDefault();
      runHistory("redo");
    } else if (key === "z") {
      event.preventDefault();
      runHistory("undo");
    } else if (key === "y") {
      event.preventDefault();
      runHistory("redo");
    }
  };

  const onKeyUp = (event: KeyboardEvent) => releaseCode(event.code);
  const clearHeld = () => setHeldCodes({});

  // While a long job locks the DAW, keys change nothing either (no undo
  // or edits under a running split); only the lock banner keeps them.
  const onLockedKey = (event: KeyboardEvent) => {
    if (busyLocks().length === 0) return;
    if (event.target instanceof Element && event.target.closest(".lock-banner")) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };

  onMount(() => {
    onCleanup(connectMidi(onMidiNote, setMidiDevices));
    // Registered first: capture listeners on window run in order.
    window.addEventListener("keydown", onLockedKey, { capture: true });
    onCleanup(() => window.removeEventListener("keydown", onLockedKey, { capture: true }));
    window.addEventListener("keydown", onViewKey, { capture: true });
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", clearHeld);
  });
  onCleanup(() => {
    window.removeEventListener("keydown", onViewKey, { capture: true });
    window.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("keyup", onKeyUp);
    window.removeEventListener("blur", clearHeld);
  });

  return (
    <div
      class="app"
      data-browser-hidden={browserOpen() ? undefined : ""}
      data-agent-studio={studioVisible() ? "" : undefined}
      onDragStart={(e) => {
        if (
          !(e.target instanceof Element) ||
          e.target.closest('[draggable="true"]') === null
        ) {
          e.preventDefault();
        }
      }}
    >
      <header
        class="region transport-bar"
        data-testid="transport-bar"
        aria-label="Transport"
      >
        <button
          type="button"
          class="icon-btn"
          data-testid="browser-toggle"
          aria-label={browserOpen() ? "Hide browser" : "Show browser"}
          aria-expanded={browserOpen()}
          aria-controls="browser-panel"
          title="Show or hide the browser (Ctrl+B)."
          onClick={toggleBrowser}
        >
          {browserOpen() ? <PanelLeftClose /> : <PanelLeftOpen />}
        </button>
        <div class="transport-brand">
          <span class="brand-logo" aria-hidden="true">
            <svg viewBox="0 0 24 24" width="18" height="18" fill="none">
              <rect x="2" y="10" width="3" height="8" rx="1.5" fill="#22d3ee" />
              <rect x="7" y="5" width="3" height="14" rx="1.5" fill="#818cf8" />
              <rect
                x="12"
                y="2"
                width="3"
                height="20"
                rx="1.5"
                fill="#c084fc"
              />
              <rect
                x="17"
                y="7"
                width="3"
                height="10"
                rx="1.5"
                fill="#22d3ee"
              />
            </svg>
          </span>
          <h1 class="transport-title">RamiWebDAW</h1>
        </div>
        <ProjectMenu
          transport={transport}
          context={context}
          register={(api) => (projectMenu = api)}
        />
        <div class="transport-lcd">
          <div class="transport-lcd-top">
            <button
              type="button"
              class="position-toggle"
              data-testid="position-mode-toggle"
              aria-label={
                positionMode() === "bar"
                  ? "Position in bars — click to switch to time"
                  : "Position in time — click to switch to bars"
              }
              title={
                positionMode() === "bar"
                  ? "Playhead position (bars.beats.sixteenths) — click to switch to time (m:ss.d)."
                  : "Playhead position (minutes:seconds.tenths) — click to switch to bars."
              }
              onClick={togglePositionMode}
            >
              <span class="position-readout" data-testid="position">
                {formatReadout(shownTicks())}
              </span>
              <span class="transport-unit" data-testid="position-unit">
                {positionMode() === "bar" ? "BAR" : "TIME"}
              </span>
            </button>
            <span
              class="position-total"
              data-testid="position-total"
              title="Song timeline length."
            >
              {formatReadout(songTotalTicks())}
            </span>
          </div>
          <div
            class="playhead-lane"
            classList={{ scrubbing: scrubTicks() !== null }}
            data-testid="playhead-lane"
            role="slider"
            tabIndex={0}
            aria-label="Seek timeline"
            aria-valuemin={0}
            aria-valuemax={songTotalTicks()}
            aria-valuenow={shownTicks()}
            aria-valuetext={formatReadout(shownTicks())}
            title="Click or drag to scrub the timeline. Arrow keys step by beat (Shift + arrows by bar)."
            onPointerDown={onScrubPointerDown}
            onKeyDown={onScrubKeyDown}
          >
            <div class="playhead-track">
              <Show when={loopRangePct()}>
                {(lr) => (
                  <div
                    class="playhead-loop"
                    data-testid="scrubber-loop"
                    style={{
                      left: `${lr().left}%`,
                      width: `${lr().width}%`,
                    }}
                  />
                )}
              </Show>
              <div
                class="playhead-fill"
                style={{ width: `${playheadPct()}%` }}
              />
            </div>
            <div
              class="playhead-marker"
              data-testid="playhead"
              style={{ left: `${playheadPct()}%` }}
            />
          </div>
        </div>
        <div class="transport-controls">
          <button
            type="button"
            class="icon-btn transport-play"
            aria-label={playing() ? "Stop" : "Play"}
            aria-pressed={playing()}
            title="Start or stop playback (Space). Stop returns to where play began."
            onClick={togglePlay}
          >
            {playing() ? <Square /> : <Play />}
          </button>
          <button
            type="button"
            aria-label="Record"
            aria-pressed={anyAudioArmed() ? recordingNow() : recordArmed()}
            data-testid="record-toggle"
            title="Record: with an armed audio track it starts and stops audio recording (R does the same); otherwise it arms piano-key recording, writing a note at the playhead while playing."
            class="icon-btn transport-rec"
            onClick={onRecordClick}
          >
            <Circle />
          </button>
          <button
            type="button"
            aria-label="Loop"
            aria-pressed={loopRegion() !== null}
            title="Loop (on/off). Turning it on with no loop set loops one bar; drag on the Playlist ruler to set the range."
            class="icon-btn"
            onClick={toggleLoop}
          >
            <Repeat />
          </button>
          <button
            type="button"
            aria-label="Metronome"
            aria-pressed={metronomeOn()}
            title="Metronome click during playback (on/off)."
            class="icon-btn"
            onClick={toggleMetronome}
          >
            <Metronome />
          </button>
          <button
            type="button"
            aria-label="PC keyboard"
            aria-pressed={pcKeys()}
            data-testid="pc-keys-toggle"
            title="PC keyboard as piano (on/off): letter keys Z–M and Q–U play notes, - and = shift the octave. Turn off to type shortcuts without playing notes."
            class="icon-btn"
            onClick={togglePcKeys}
          >
            <Keyboard />
          </button>
          <Show when={midiDevices() !== undefined}>
            <span
              class="midi-chip"
              data-testid="midi-status"
              data-connected={(midiDevices()?.length ?? 0) > 0 ? "" : undefined}
              role="img"
              aria-label={midiTitle()}
              title={midiTitle()}
            >
              <Piano />
              <Show when={(midiDevices()?.length ?? 0) > 0}>
                <span>{midiDevices()!.length}</span>
              </Show>
            </span>
          </Show>
          <Show when={importStatus()}>
            {(text) => (
              <span class="busy-chip" role="status" data-testid="busy-status">
                <LoaderCircle class="busy-spin" />
                {text()}
              </span>
            )}
          </Show>
        </div>
        <div class="transport-meter-group">
          <label class="tempo-field">
            <span class="transport-micro">Tempo</span>
            <span class="tempo-value-row">
              <input
                data-testid="tempo-input"
                type="number"
                min={40}
                max={300}
                step={1}
                value={tempoDisplay()}
                title="Project tempo in beats per minute (40–300); press Enter to apply."
                onInput={(e) => {
                  setDraft(e.currentTarget.value);
                  setCommandError(null);
                }}
                onKeyDown={(e) => {
                  // Blur commits (focusout) and hands Ctrl+Z back to the app-level undo.
                  if (e.key === "Enter") {
                    commitTempo();
                    e.currentTarget.blur();
                  }
                }}
                onFocusOut={commitTempo}
              />
              <span class="transport-unit">BPM</span>
            </span>
          </label>
          <div class="key-field" title="Project musical key and scale.">
            <span class="transport-micro">Key</span>
            <span class="key-selects">
              <select
                data-testid="key-root"
                aria-label="Key root"
                title="Project key root note."
                value={keyRoot()}
                onChange={(e) =>
                  setProjectKey(e.currentTarget.value, keyScale())
                }
              >
                <For each={KEY_ROOTS}>
                  {(r) => <option value={r}>{r}</option>}
                </For>
              </select>
              <select
                data-testid="key-scale"
                aria-label="Key scale"
                title="Project musical scale."
                value={keyScale()}
                onChange={(e) =>
                  setProjectKey(keyRoot(), e.currentTarget.value)
                }
              >
                <For each={KEY_SCALES}>
                  {([id, short]) => <option value={id}>{short}</option>}
                </For>
              </select>
            </span>
          </div>
          <span
            class="octave-readout"
            data-testid="octave-readout"
            title="PC-keyboard piano octave: the bottom letter row (Z…) plays from this note; - and = shift it."
          >
            Octave {noteName(octaveBase())}
          </span>
        </div>
        {commandError() && (
          <p
            class="field-error"
            data-testid="tempo-error"
            role="alert"
            title={commandError()!.detail}
          >
            {commandError()!.text}
          </p>
        )}
        <div class="transport-spacer" />
        <BranchPicker transport={transport} context={context} />
        <SharePanel transport={transport} />
        <ExportPanel transport={transport} context={context} />
        <div class="transport-history-btns">
          <button
            type="button"
            data-testid="undo-button"
            class="icon-btn"
            aria-label="Undo"
            disabled={!context()?.can_undo}
            title="Undo the last change (Ctrl+Z)."
            onClick={() => runHistory("undo")}
          >
            <Undo2 />
          </button>
          <button
            type="button"
            data-testid="redo-button"
            class="icon-btn"
            aria-label="Redo"
            disabled={!context()?.can_redo}
            title="Redo the last undone change (Ctrl+Y or Ctrl+Shift+Z)."
            onClick={() => runHistory("redo")}
          >
            <Redo2 />
          </button>
          <button
            type="button"
            ref={(el) => (settingsButton = el)}
            aria-label="Settings"
            aria-expanded={settingsOpen()}
            aria-controls="settings-panel"
            title="Open or close the Settings panel."
            class="icon-btn"
            onClick={toggleSettings}
          >
            <Settings />
          </button>
        </div>
        <AgentBuddy
          transport={transport}
          context={context}
          open={agentOpen}
          onToggle={toggleAgent}
        />
      </header>

      <aside
        id="browser-panel"
        class="region browser-panel"
        data-collapsed={browserOpen() ? undefined : ""}
        data-testid="browser-panel"
        aria-label="Browser"
      >
        <Browser transport={transport} context={context} />
      </aside>

      <main
        class="region main-view"
        data-testid="main-view"
        aria-label="Main view"
        data-readonly={previewing() || undefined}
      >
        <Show when={!hintDismissed()}>
          <div class="first-run-hint" data-testid="first-run-hint">
            <p class="first-run-hint-text">
              Open{" "}
              <button
                type="button"
                class="first-run-hint-link"
                data-testid="first-run-hint-steps"
                aria-label="Open the Steps view"
                title="Open the Steps view (F6)"
                onClick={() => showAndFocus("steps", "step-sequencer")}
              >
                Steps
              </button>{" "}
              (F6) and click steps to make a beat · Shift+D to roll the dice ·
              Ctrl+K to ask the agent
            </p>
            <button
              type="button"
              class="icon-btn"
              data-testid="first-run-hint-dismiss"
              aria-label="Dismiss hint"
              title="Dismiss hint"
              onClick={dismissHint}
            >
              <X />
            </button>
          </div>
        </Show>
        <ViewTabs context={context} onActivate={showAndFocus} />
        <section
          id="settings-panel"
          class="settings-panel"
          data-testid="settings-panel"
          data-dock="main"
          data-collapsed={settingsOpen() ? undefined : ""}
          aria-label="Settings"
          onKeyDown={(e) => {
            // Esc closes Settings while focus is inside it.
            if (e.key !== "Escape") return;
            e.preventDefault();
            e.stopPropagation();
            closeSettings();
          }}
        >
          <SettingsPanel
            transport={transport}
            open={settingsOpen}
            onClose={closeSettings}
          />
        </section>
        <Show when={!settingsOpen()}>
          {viewState(context())?.view === "piano" ? (
            <PianoRoll
              transport={transport}
              context={context}
              onAudition={auditionKey}
              heldKeys={heldKeys}
              playing={playing}
              playhead={playheadTicks}
              seek={(ticks) =>
                runTransport(
                  { cmd: "set_playhead", args: { ticks } },
                  "move the playhead",
                )
              }
            />
          ) : viewState(context())?.view === "playlist" ? (
            <Playlist
              transport={transport}
              context={context}
              playhead={playheadTicks}
              seek={(ticks) =>
                runTransport(
                  { cmd: "set_playhead", args: { ticks } },
                  "move the playhead",
                )
              }
            />
          ) : viewState(context())?.view === "mixer" ? (
            <Mixer
              transport={transport}
              context={context}
              playing={playing}
              selectedFx={() => (detailTab() === "fx" ? selectedFx() : null)}
              onToggleFx={toggleFx}
            />
          ) : (
            <StepSequencer
              transport={transport}
              context={context}
              playing={playing}
              playhead={playheadTicks}
              seek={(ticks) =>
                runTransport(
                  { cmd: "set_playhead", args: { ticks } },
                  "move the playhead",
                )
              }
            />
          )}
        </Show>
      </main>

      <section
        class="region detail-strip"
        data-testid="detail-strip"
        data-detail-tab={detailTab()}
        aria-label="Detail strip"
      >
        <div
          class="detail-tabs"
          role="tablist"
          aria-label="Bottom detail tabs"
        >
          <button
            type="button"
            role="tab"
            class="detail-tab"
            data-testid="detail-tab-instrument"
            aria-selected={detailTab() === "instrument"}
            title="Show the selected track's instrument controls."
            onClick={() => setDetailTab("instrument")}
          >
            <Music />
            <span>Instrument</span>
          </button>
          <button
            type="button"
            role="tab"
            class="detail-tab"
            data-testid="detail-tab-fx"
            aria-selected={detailTab() === "fx"}
            title="Show the FX settings inspector for Mixer inserts."
            onClick={() => setDetailTab("fx")}
          >
            <SlidersHorizontal />
            <span>FX</span>
            <Show when={activeFxName()}>
              {(name) => (
                <span class="detail-tab-badge" data-testid="detail-tab-fx-name">
                  {name()}
                </span>
              )}
            </Show>
          </button>
        </div>
        <div class="detail-strip-body">
          <Show
            when={detailTab() === "fx"}
            fallback={
              <InstrumentPanel
                transport={transport}
                context={context}
                onTransportChange={transportView.refresh}
              />
            }
          >
            <FxPanel
              transport={transport}
              context={context}
              selectedFx={selectedFx}
              onSelectFx={(next) => {
                setSelectedFx(next);
                if (next !== null) setDetailTab("fx");
              }}
            />
          </Show>
        </div>
      </section>

      <section
        class="region history-scrubber"
        data-testid="history-scrubber"
        aria-label="History scrubber"
      >
        <HistoryScrubber transport={transport} context={context} />
      </section>

      <Show when={studioVisible()}>
        <AgentStudioSession context={context} transport={transport}
          playing={playing} playhead={playheadTicks} onTogglePlay={togglePlay}
          onOpenDaw={() => setStudio(false)} />
      </Show>

      <Show when={busyLocks()[0]}>
        {(lock) => (
          // Lock-down layer over the workspace (below the top bar): blocks
          // clicks while a long job runs; its banner is the one way out.
          <div class="lock-layer" data-testid="busy-lock">
            <div class="lock-banner" role="status" aria-live="polite">
              <LoaderCircle class="busy-spin" />
              <span class="lock-label" data-testid="busy-lock-label">
                {lock().label}…
              </span>
              <span class="lock-note">
                The DAW is busy until this finishes
                {busyLocks().length > 1 ? ` (+${busyLocks().length - 1} more)` : ""}.
              </span>
              <Show when={lock().progress !== undefined}>
                <span class="lock-progress">
                  <span
                    class="lock-progress-fill"
                    style={{ width: `${Math.round((lock().progress ?? 0) * 100)}%` }}
                  />
                </span>
                <span class="lock-pct">{Math.round((lock().progress ?? 0) * 100)}%</span>
              </Show>
              <Show when={lock().jobId}>
                {(jobId) => (
                  <button
                    type="button"
                    data-testid="busy-lock-cancel"
                    title="Cancel this job and unlock the DAW."
                    onClick={() =>
                      void transport.dispatch({ cmd: "cancel_job", args: { job_id: jobId() } })
                    }
                  >
                    Cancel
                  </button>
                )}
              </Show>
            </div>
          </div>
        )}
      </Show>

      <aside
        id="agent-panel"
        class="region agent-panel"
        data-testid="agent-panel"
        data-dock="side"
        data-collapsed={agentVisible() ? undefined : ""}
        aria-label={studioVisible() ? "Agent Studio" : "Agent panel"}
      >
        <AgentPanel
          transport={transport}
          open={agentVisible}
          studio={studioVisible}
          onToggleStudio={toggleStudio}
          readOnly={previewing}
          studioPlayback={{
            playing,
            projectName: () => context()?.project.name ?? "Your project",
            onToggle: togglePlay,
            onOpenDaw: () => setStudio(false),
          }}
          onOpenSettings={() => {
            setSettingsOpen(true);
            setTimeout(() =>
              document.getElementById("settings-api-keys")?.scrollIntoView?.({ block: "start" }),
            );
          }}
        />
      </aside>
    </div>
  );
}
