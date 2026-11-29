/**
 * The docked left Browser panel (never a floating window): Instruments,
 * Starter kit, Your folders, and a `search_samples` box with a
 * Name/Vibe/Both mode switch. The vibe modes need the local CLAP
 * model — while it or the folder index is still warming up the panel
 * polls `ml_status` (~1 s, only while a model downloads or a folder
 * indexes) and shows a one-line indexing readout; a search whose reply
 * says `vibe_status: "indexing"` re-runs when indexing finishes.
 *
 * The panel only reads through `query` and writes through `dispatch`:
 * `list_library_folders`/`add_library_folder` for the folder list,
 * `search_samples` for both the kit listing and live search,
 * `ml_status` for download/index progress, `list_instruments_and_presets`
 * for the Instruments section (clicking a preset dispatches `add_track`
 * with `instrument_preset`), `import_audio`/`add_track`/`add_audio_clip`
 * from the Import audio button (the same transaction `dropAudioFiles`
 * runs for an OS file drop), and `preview_sample` when a kit or folder
 * hit is clicked. Replies are untrusted and parsed defensively, like
 * the step sequencer.
 *
 * There is no list-kit query, so the Starter kit section is filled by a
 * broad name search (one query per vowel covers every bundled sample);
 * the hard-coded name list is deliberately not used. Kit hits are
 * draggable onto a step-sequencer row or a melodic sampler (pointer
 * drag in sampleDrag.ts, value `kit:<name>`). Your folders open as a
 * tree (`list_library_dir`); a folder file (tree entry or search hit)
 * drags as `path:<path>` and a Steps pad row imports it first
 * (`loadFileOnPad`), so local paths are never stored in the doc.
 */
import { startSampleDrag } from "./sampleDrag";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import {
  addInstrumentTrack as addTrackWith,
  addPluginTrack,
  addSlicerTrack,
  addSoundfontTrack,
  focusTrack,
  freePadKey,
  kindOf,
} from "./trackActions";
import { openPatternTarget } from "./openPattern";
import {
  AudioWaveform,
  ChevronDown,
  ChevronRight,
  Drum,
  FileUp,
  FolderPlus,
  KeyboardMusic,
  Plus,
  Scissors,
} from "lucide-solid";
import { createPluginList, type InstalledPlugin } from "./PluginControls";
import { dropAudioFiles, PATH_REF } from "./audioDrop";
import { pickPaths } from "./pickPath";
import { latestAudioId } from "./latestAudio";
import ContextMenu, { type MenuItem, type MenuState } from "./ContextMenu";
import { DispatchError, uiError, type UiError } from "./uiError";

/** One icon per instrument, so the list reads at a glance. */
function InstrumentIcon(props: { preset: string }) {
  if (props.preset === "gm_percussion_standard") {
    return <Drum class="icon browser-icon" />;
  }
  if (props.preset.startsWith("gm_")) {
    return <KeyboardMusic class="icon browser-icon" />;
  }
  switch (props.preset) {
    case "starter_kit":
      return <Drum class="icon browser-icon" />;
    case "sampler_melodic":
      return <KeyboardMusic class="icon browser-icon" />;
    case "slicer":
      return <Scissors class="icon browser-icon" />;
    default:
      return <AudioWaveform class="icon browser-icon" />;
  }
}


const SEARCH_DEBOUNCE_MS = 150;
/** `ml_status` poll interval — the chain only runs while a model is
 * downloading or a folder is indexing, then stops. */
const ML_POLL_MS = 1000;

/** The `search_samples` modes the switch offers, in order. */
type SearchMode = "name" | "vibe" | "both";
const SEARCH_MODES: { id: SearchMode; label: string; tip: string }[] = [
  {
    id: "name",
    label: "Name",
    tip: "Match words against sample file names.",
  },
  {
    id: "vibe",
    label: "Vibe",
    tip: "Match the vibe of the words using the local CLAP model — download it in Settings first.",
  },
  {
    id: "both",
    label: "Both",
    tip: "Name matches plus vibe matches, deduplicated — needs the CLAP model from Settings.",
  },
];

/** One parsed `search_samples` result. */
interface SampleHit {
  name: string;
  source: "kit" | "folder";
  kind: string | null;
  sample: string | null;
  path: string | null;
}

/** `search_samples` reply → hits. The reply is untrusted: keep only
 * well-formed entries. */
function parseHits(reply: unknown): SampleHit[] {
  const results = (reply as { results?: unknown })?.results;
  if (!Array.isArray(results)) return [];
  return results.flatMap((r) => {
    const v = r as Record<string, unknown> | null;
    if (
      v === null ||
      typeof v.name !== "string" ||
      (v.source !== "kit" && v.source !== "folder")
    ) {
      return [];
    }
    return [
      {
        name: v.name,
        source: v.source,
        kind: typeof v.kind === "string" ? v.kind : null,
        sample: typeof v.sample === "string" ? v.sample : null,
        path: typeof v.path === "string" ? v.path : null,
      },
    ];
  });
}

/** One `list_library_dir` entry. */
interface DirEntry {
  name: string;
  path: string;
  kind: "dir" | "file" | "midi" | "soundfont";
}

/** `list_library_dir` reply → entries (untrusted: keep well-formed). */
function parseDirEntries(reply: unknown): DirEntry[] {
  const entries = (reply as { entries?: unknown })?.entries;
  if (!Array.isArray(entries)) return [];
  return entries.flatMap((e) => {
    const v = e as Record<string, unknown> | null;
    return v !== null &&
      typeof v.name === "string" &&
      typeof v.path === "string" &&
      (v.kind === "dir" ||
        v.kind === "file" ||
        v.kind === "midi" ||
        v.kind === "soundfont")
      ? [{ name: v.name, path: v.path, kind: v.kind }]
      : [];
  });
}

/** A library folder's short name: its last two path segments, without
 * Windows' `\\?\` canonical prefix ("Battery 4 Factory Library / Samples"). */
export function folderLabel(path: string): string {
  const parts = path
    .replace(/^\\\\\?\\/, "")
    .split(/[\\/]/)
    .filter((s) => s !== "");
  return parts.length === 0 ? path : parts.slice(-2).join(" / ");
}

/** `list_library_folders` reply → folder paths (untrusted). */
function parseFolders(reply: unknown): string[] {
  const folders = (reply as { folders?: unknown })?.folders;
  if (!Array.isArray(folders)) return [];
  return folders.filter((f): f is string => typeof f === "string");
}

/** One `list_instruments_and_presets` preset row. */
interface PresetRow {
  id: string;
  name: string;
  kind: string;
}

/** `list_instruments_and_presets` reply → presets grouped by kind
 * (untrusted: keep only well-formed entries). */
function parsePresets(
  reply: unknown,
): { kind: string; presets: PresetRow[] }[] {
  const instruments = (reply as { instruments?: unknown })?.instruments;
  if (!Array.isArray(instruments)) return [];
  return instruments.flatMap((i) => {
    const v = i as { kind?: unknown; presets?: unknown } | null;
    if (v === null || typeof v.kind !== "string") return [];
    const presets = Array.isArray(v.presets)
      ? v.presets.flatMap((p) => {
          const row = p as { id?: unknown; name?: unknown } | null;
          return row !== null &&
            typeof row.id === "string" &&
            typeof row.name === "string"
            ? [{ id: row.id, name: row.name, kind: v.kind as string }]
            : [];
        })
      : [];
    return [{ kind: v.kind, presets }];
  });
}

/** A draggable kit hit carries `kit:<name>`; a folder hit never does. */
function kitRef(hit: SampleHit): string | null {
  return hit.source === "kit" &&
    typeof hit.sample === "string" &&
    hit.sample.startsWith("kit:")
    ? hit.sample
    : null;
}

/** One `ml_status` indexing entry the readout can print. */
interface MlIndexingEntry {
  folder: string;
  state: string;
  done: number;
  total: number;
}

/** One free SoundFont `ml_status` offers (`kind: "soundfont"`). */
interface FreeFont {
  name: string;
  description: string;
  license: string;
  homepage: string;
  credit: string;
  size: number;
  ready: boolean;
  downloading: boolean;
  bytesDone: number;
  path: string | null;
  error: string | null;
}

const num = (v: unknown) =>
  typeof v === "number" && Number.isFinite(v) ? v : 0;
const str = (v: unknown) => (typeof v === "string" ? v : "");

/** `ml_status` → what the panel needs (untrusted: keep only
 * well-formed entries). `busy` keeps the poll chain alive — a
 * downloading model or an indexing folder. */
function parseMlStatus(reply: unknown): {
  busy: boolean;
  indexing: MlIndexingEntry[];
  fonts: FreeFont[];
} {
  const v = reply as { models?: unknown; indexing?: unknown } | null;
  const models = Array.isArray(v?.models) ? v.models : [];
  const downloading = models.some(
    (m) =>
      typeof m === "object" &&
      m !== null &&
      (m as { downloading?: unknown }).downloading === true,
  );
  const indexing = (Array.isArray(v?.indexing) ? v.indexing : []).flatMap(
    (e) => {
      const x = e as {
        folder?: unknown;
        state?: unknown;
        done?: unknown;
        total?: unknown;
      } | null;
      if (
        x === null ||
        typeof x.folder !== "string" ||
        typeof x.state !== "string"
      ) {
        return [];
      }
      return [
        {
          folder: x.folder,
          state: x.state,
          done:
            typeof x.done === "number" && Number.isFinite(x.done) ? x.done : 0,
          total:
            typeof x.total === "number" && Number.isFinite(x.total)
              ? x.total
              : 0,
        },
      ];
    },
  );
  const fonts = models.flatMap((m): FreeFont[] => {
    const x = m as Record<string, unknown> | null;
    if (x === null || x.kind !== "soundfont" || typeof x.name !== "string") {
      return [];
    }
    return [
      {
        name: x.name,
        description: str(x.description) || x.name,
        license: str(x.license),
        homepage: str(x.homepage),
        credit: str(x.credit),
        size: num(x.size),
        ready: x.ready === true,
        downloading: x.downloading === true,
        bytesDone: num(x.bytes_done),
        path: typeof x.path === "string" ? x.path : null,
        error: typeof x.error === "string" ? x.error : null,
      },
    ];
  });
  return {
    busy: downloading || indexing.some((e) => e.state === "indexing"),
    indexing,
    fonts,
  };
}

/** A `search_samples` reply's `vibe_status`, or null when absent. */
function vibeStatus(reply: unknown): string | null {
  const s = (reply as { vibe_status?: unknown } | null)?.vibe_status;
  return typeof s === "string" ? s : null;
}

/** Case-insensitive fuzzy match score (higher is better, null = no match).
 * Supports multi-word queries, substring matches, and ordered subsequences. */
export function fuzzyScore(query: string, target: string): number | null {
  const q = query.trim().toLowerCase();
  if (q === "") return 0;
  const t = target.toLowerCase();
  const terms = q.split(/\s+/).filter(Boolean);
  let total = 0;
  for (const term of terms) {
    const idx = t.indexOf(term);
    if (idx !== -1) {
      // Exact substring match: reward start-of-string and word boundaries.
      const boundary =
        idx === 0 || /[\s_\-/]/.test(t[idx - 1]) ? 20 : 0;
      total += 100 + boundary - idx * 0.5;
      continue;
    }
    // Ordered subsequence fallback.
    let qi = 0;
    let run = 0;
    let score = 0;
    for (let ti = 0; ti < t.length && qi < term.length; ti++) {
      if (t[ti] === term[qi]) {
        run++;
        const boundary =
          ti === 0 || /[\s_\-/]/.test(t[ti - 1]) ? 8 : 0;
        score += 5 + run * 3 + boundary;
        qi++;
      } else {
        run = 0;
      }
    }
    if (qi < term.length) return null;
    total += score;
  }
  return total;
}

const PLUGINS_SWEPT_KEY = "rdaw.plugins.swept";
type PluginFilter = "all" | "instruments" | "effects";

/** A path's last segment — a folder's name in the indexing readout,
 * a file's name in the import status/error lines. */
export function baseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const base = trimmed.slice(
    Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\")) + 1,
  );
  return base === "" ? path : base;
}

export default function Browser(props: {
  transport: Transport;
  context?: Accessor<ProjectContext | undefined>;
}) {
  const [kit, setKit] = createSignal<SampleHit[]>([]);
  const [kitLoaded, setKitLoaded] = createSignal(false);
  const [folders, setFolders] = createSignal<string[]>([]);
  const [folderPath, setFolderPath] = createSignal("");
  // `open` flags reveal the docked inline path rows in browser mode
  // (there is no native dialog outside Tauri — pickPaths says
  // "no-dialog"). `text` is the actionable line; `detail` keeps the
  // raw core message for the title tooltip only.
  const [folderFieldOpen, setFolderFieldOpen] = createSignal(false);
  const [folderError, setFolderError] = createSignal<{
    text: string;
    detail?: string;
  } | null>(null);
  const [importPath, setImportPath] = createSignal("");
  const [importFieldOpen, setImportFieldOpen] = createSignal(false);
  const [importStatus, setImportStatus] = createSignal<string | null>(null);
  const [importError, setImportError] = createSignal<{
    text: string;
    detail?: string;
  } | null>(null);
  // The Slicer entry's own "pick an audio file" step: `row` reveals
  // the docked hint + Import… under the entry when there is nothing
  // imported to chop, `field` is the no-dialog inline path field the
  // Import… button toggles. The error line is a slicer-specific copy
  // of IMPORT_ERR — the same friendly text, kept next to the row.
  const [slicerRowOpen, setSlicerRowOpen] = createSignal(false);
  const [slicerImportPath, setSlicerImportPath] = createSignal("");
  const [slicerImportFieldOpen, setSlicerImportFieldOpen] = createSignal(false);
  const [slicerError, setSlicerError] = createSignal<{
    text: string;
    detail?: string;
  } | null>(null);
  const [hits, setHits] = createSignal<SampleHit[] | null>(null);
  const [searchError, setSearchError] = createSignal<UiError | null>(null);
  const [previewError, setPreviewError] = createSignal<UiError | null>(null);
  // `mode` and `searchText` are view state only — the query they shape
  // always goes through the transport.
  const [mode, setMode] = createSignal<SearchMode>("name");
  const [searchText, setSearchText] = createSignal("");
  const [indexingLines, setIndexingLines] = createSignal<string[]>([]);
  const [freeFonts, setFreeFonts] = createSignal<FreeFont[]>([]);
  const [fontError, setFontError] = createSignal<UiError | null>(null);
  const [instruments, setInstruments] = createSignal<
    { kind: string; presets: PresetRow[] }[]
  >([]);
  const [trackError, setTrackError] = createSignal<UiError | null>(null);
  const [pluginFilter, setPluginFilter] = createSignal<PluginFilter>("all");
  const [collapsed, setCollapsed] = createSignal<Record<string, boolean>>({});
  const [pluginsSwept, setPluginsSwept] = createSignal(
    (() => {
      try {
        return localStorage.getItem(PLUGINS_SWEPT_KEY) === "1";
      } catch {
        return false;
      }
    })(),
  );
  const markPluginsSwept = () => {
    setPluginsSwept(true);
    try {
      localStorage.setItem(PLUGINS_SWEPT_KEY, "1");
    } catch {
      // Storage unavailable — stays hidden for this session.
    }
  };
  const toggleSection = (id: string) =>
    setCollapsed((prev) => ({ ...prev, [id]: !prev[id] }));
  const isOpen = (id: string) =>
    searchText().trim() !== "" || !collapsed()[id];

  // A broad name search stands in for a list-kit query: one query per
  // vowel reaches every bundled sample name. Results are deduplicated
  // by sample ref; a failed probe contributes nothing.
  const loadKit = () => {
    const probes = ["a", "e", "i", "o", "u"];
    Promise.all(
      probes.map((q) =>
        props.transport
          .query({
            query: "search_samples",
            args: { query: q, mode: "name", limit: 200 },
          })
          .then(parseHits, () => [] as SampleHit[]),
      ),
    ).then((lists) => {
      const seen = new Set<string>();
      const found: SampleHit[] = [];
      for (const list of lists) {
        for (const hit of list) {
          const ref = kitRef(hit);
          if (ref === null || seen.has(ref)) continue;
          seen.add(ref);
          found.push(hit);
        }
      }
      found.sort((a, b) => a.name.localeCompare(b.name));
      setKit(found);
      setKitLoaded(true);
    });
  };

  const refreshFolders = () => {
    props.transport.query({ query: "list_library_folders", args: {} }).then(
      (v) => setFolders(parseFolders(v)),
      () => {
        // Keep the last good list on transport failure.
      },
    );
  };

  onMount(() => {
    loadKit();
    refreshFolders();
    kickMlPoll();
    props.transport
      .query({ query: "list_instruments_and_presets", args: {} })
      .then(
        (v) => setInstruments(parsePresets(v)),
        () => {
          // Keep the empty list on transport failure.
        },
      );
  });

  // Debounced ~150 ms; an empty box ends the search and the Starter
  // kit section comes back. `searchText` mirrors the box so a mode
  // flip or a finished index job can re-run the current query.
  let timer: ReturnType<typeof setTimeout> | undefined;
  let searchSeq = 0;
  const runSearch = (q: string) => {
    const mine = ++searchSeq;
    props.transport
      .query({
        query: "search_samples",
        args: { query: q, mode: mode(), limit: 50 },
      })
      .then(
        (v) => {
          if (mine !== searchSeq) return;
          setHits(parseHits(v));
          setSearchError(null);
          // Vibe hits may be missing while the folder index warms up —
          // watch ml_status and re-run once it reports ready.
          if (vibeStatus(v) === "indexing") {
            vibeAwaitingIndex = true;
            kickMlPoll();
          }
        },
        (e) => {
          if (mine !== searchSeq) return;
          setSearchError(uiError("search samples", e));
        },
      );
  };
  const onSearchInput = (value: string) => {
    if (timer !== undefined) clearTimeout(timer);
    setSearchText(value);
    const q = value.trim();
    if (q === "") {
      searchSeq++;
      setHits(null);
      setSearchError(null);
      return;
    }
    timer = setTimeout(() => runSearch(q), SEARCH_DEBOUNCE_MS);
  };

  // The mode switch is view state only; flipping it with a live query
  // re-runs the search at once (no debounce on a click).
  const pickMode = (m: SearchMode) => {
    if (m === mode()) return;
    setMode(m);
    const q = searchText().trim();
    if (q === "") {
      setSearchError(null);
      return;
    }
    runSearch(q);
  };

  // `ml_status` is runtime host state, never a doc change — the only
  // way to learn an index job finished is to poll. The chain runs ~1 s
  // apart and only while something is actually busy (a model
  // downloading or a folder indexing); one kick on mount (and after
  // adding a folder) decides whether there is anything to watch.
  let mlTimer: ReturnType<typeof setTimeout> | undefined;
  let mlPolling = false;
  let mlBusy = false;
  let vibeAwaitingIndex = false;
  let disposed = false;
  const pollMlStatus = () => {
    props.transport.query({ query: "ml_status", args: {} }).then(
      (v) => {
        if (disposed) return;
        const st = parseMlStatus(v);
        setFreeFonts(st.fonts);
        setIndexingLines(
          st.indexing
            .filter((e) => e.state === "indexing")
            .map(
              (e) => `Indexing ${e.done}/${e.total} · ${baseName(e.folder)}`,
            ),
        );
        const wasBusy = mlBusy;
        mlBusy = st.busy;
        if (st.busy) {
          mlTimer = setTimeout(pollMlStatus, ML_POLL_MS);
          return;
        }
        mlPolling = false;
        mlTimer = undefined;
        if (wasBusy && vibeAwaitingIndex) {
          vibeAwaitingIndex = false;
          const q = searchText().trim();
          if (mode() !== "name" && q !== "") runSearch(q);
        }
      },
      () => {
        // A failed poll stops the chain rather than guessing; the
        // readout keeps its last value.
        mlPolling = false;
        mlTimer = undefined;
      },
    );
  };
  const kickMlPoll = () => {
    if (mlPolling || disposed) return;
    mlPolling = true;
    pollMlStatus();
  };

  onCleanup(() => {
    disposed = true;
    if (timer !== undefined) clearTimeout(timer);
    if (mlTimer !== undefined) clearTimeout(mlTimer);
  });

  // What a failed folder add reads like: actionable, the raw core
  // message kept only in the line's title tooltip.
  const FOLDER_ERR =
    "Couldn't add that folder: type the full path to an existing folder (e.g. /home/you/Samples or C:\\Samples).";
  const IMPORT_ERR = (name: string) =>
    `Couldn't import ${name}: only WAV and MP3 files work, and the path must be a full path to a file on this computer.`;

  const addFolder = (path: string) => {
    const trimmed = path.trim();
    if (trimmed === "") return;
    props.transport
      .dispatch({ cmd: "add_library_folder", args: { path: trimmed } })
      .then((r) => {
        if (r.ok) {
          setFolderError(null);
          setFolderPath("");
          refreshFolders();
          // A new folder may start indexing — one ml_status check
          // finds out whether there is a job to watch.
          kickMlPoll();
        } else {
          setFolderError({
            text: FOLDER_ERR,
            detail: uiError("add that folder", r.error).detail,
          });
        }
      });
  };

  /** The full-width button: the native folder dialog in Tauri, the
   * docked inline path field everywhere else. */
  const onAddFolderClick = () => {
    pickPaths("folder").then(
      (r) => {
        if (r === "no-dialog") {
          setFolderFieldOpen((v) => !v);
          return;
        }
        for (const path of r) addFolder(path);
      },
      // A dead dialog plugin still leaves the inline field.
      () => setFolderFieldOpen(true),
    );
  };

  /** Import audio files onto a new audio track at bar 1 — the same
   * one-undo-step transaction an OS file drop runs, with the label
   * History should read. */
  const importAudio = (paths: string[]) => {
    if (paths.every((p) => p.trim() === "")) return;
    const files = paths.filter((p) => /\.(wav|mp3)$/i.test(p));
    if (files.length === 0) {
      setImportStatus(null);
      setImportError({
        text: IMPORT_ERR(baseName(paths[0] ?? "that file")),
      });
      return;
    }
    dropAudioFiles(props.transport, files, { tick: 0 }, "Import audio").then(
      () => {
        const name =
          files.length === 1
            ? baseName(files[0])
            : `${baseName(files[0])} and ${files.length - 1} more`;
        setImportError(null);
        setImportStatus(
          `Imported ${name} onto a new audio track. Click Slicer to chop it.`,
        );
        setImportPath("");
        // Audio exists now: any open "the Slicer needs a file" step
        // and its notice are stale — a click chops this import.
        setSlicerRowOpen(false);
        setSlicerError(null);
      },
      (e: unknown) => {
        setImportStatus(null);
        setImportError({
          text: IMPORT_ERR(baseName(files[0])),
          detail: uiError("import the audio", e).detail,
        });
      },
    );
  };

  /** The full-width button: the native audio-file dialog in Tauri,
   * the docked inline path field everywhere else. */
  const onImportClick = () => {
    pickPaths("audio").then(
      (r) => {
        if (r === "no-dialog") {
          setImportFieldOpen((v) => !v);
          return;
        }
        if (r.length > 0) importAudio(r);
      },
      () => setImportFieldOpen(true),
    );
  };

  // Clicking a result plays it once through the engine's preview voice
  // (a kit ref or a folder path — the core validates which).
  const preview = (args: { sample?: string; path?: string }) => {
    props.transport
      .dispatch({ cmd: "preview_sample", args })
      .then((r) =>
        setPreviewError(r.ok ? null : uiError("preview the sample", r.error)),
      );
  };

  /** The Slicer row's path submit: validate like importAudio, then
   * addSlicerTrack — import_audio + add_track + set_instrument +
   * pattern/clip in ONE undo step — and focus the new Slicer track.
   * No raw audio clip ever lands on the playlist. */
  const importForSlicer = (path: string) => {
    const trimmed = path.trim();
    if (trimmed === "") return;
    if (!/\.(wav|mp3)$/i.test(trimmed)) {
      setSlicerError({ text: IMPORT_ERR(baseName(trimmed)) });
      return;
    }
    addSlicerTrack(props.transport, { path: trimmed }).then(
      (id) => {
        setSlicerError(null);
        setSlicerImportPath("");
        setSlicerImportFieldOpen(false);
        setSlicerRowOpen(false);
        setTrackError(null);
        return focusTrack(props.transport, props.context?.(), id);
      },
      (e: unknown) => {
        setSlicerError({
          text: IMPORT_ERR(baseName(trimmed)),
          detail: uiError("import the audio", e).detail,
        });
      },
    );
  };

  /** The row's Import… button: the native audio-file dialog in
   * Tauri, the docked inline path field everywhere else. */
  const onSlicerImportClick = () => {
    pickPaths("audio").then(
      (r) => {
        if (r === "no-dialog") {
          setSlicerImportFieldOpen((v) => !v);
          return;
        }
        const first = r[0];
        if (first !== undefined) importForSlicer(first);
      },
      () => setSlicerImportFieldOpen(true),
    );
  };

  // Clicking an instrument preset adds a track loading it (plus a
  // pattern and its clip, so it plays at once) and focuses it so the
  // instrument panel shows it. The Slicer chops an audio file: it loads
  // the latest imported one (changeable in the panel); with nothing
  // imported it opens its own "pick a file" step under the entry —
  // the next step is right there, never a red tool error.
  const addInstrumentTrack = (preset: string, name: string) => {
    let adding: Promise<string>;
    if (preset === "slicer") {
      const latest = latestAudioId(props.context?.()?.project);
      if (latest === undefined) {
        setTrackError(null);
        setSlicerRowOpen(true);
        return;
      }
      setSlicerRowOpen(false);
      adding = addSlicerTrack(props.transport, { audio: latest });
    } else {
      adding = addTrackWith(props.transport, preset, name);
    }
    adding
      .then((id) => {
        setTrackError(null);
        return focusTrack(props.transport, props.context?.(), id);
      })
      .catch((e: unknown) =>
        setTrackError(uiError(`add the ${name} track`, e)),
      );
  };

  /** A new track playing the `.sf2` at `path` (read first: a bad file
   * errors before any track lands). */
  const addFontTrack = (path: string) => {
    addSoundfontTrack(props.transport, path)
      .then((id) => {
        setFontError(null);
        return focusTrack(props.transport, props.context?.(), id);
      })
      .catch((e: unknown) => setFontError(uiError("load this SoundFont", e)));
  };
  /** Start a free font's download; `ml_status` polling shows progress. */
  const downloadFont = (name: string) => {
    props.transport
      .dispatch({ cmd: "download_model", args: { name } })
      .then((r) => {
        if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
        setFontError(null);
        kickMlPoll();
      })
      .catch((e: unknown) => setFontError(uiError("download this SoundFont", e)));
  };

  const plugins = createPluginList(() => props.transport);
  let scanStartedHere = false;
  createEffect(() => {
    const l = plugins.list();
    if (l.plugins.length > 0) {
      markPluginsSwept();
    } else if (scanStartedHere && !l.scanning) {
      scanStartedHere = false;
      markPluginsSwept();
    }
  });
  const onBrowserPluginScan = () => {
    scanStartedHere = true;
    plugins.scan();
  };
  const showBrowserPluginScan = () =>
    !pluginsSwept() && plugins.list().plugins.length === 0;

  const trimmedQuery = () => searchText().trim();
  const useFuzzy = () => trimmedQuery() !== "" && mode() !== "vibe";

  const isGmPreset = (p: PresetRow) => p.id.startsWith("gm_");
  const filterPresets = (rows: PresetRow[]) => {
    if (!useFuzzy()) return rows;
    const q = trimmedQuery();
    return rows
      .map((p) => ({ p, s: fuzzyScore(q, p.name) }))
      .filter((x): x is { p: PresetRow; s: number } => x.s !== null)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.p);
  };

  /** Non-GM built-ins: the compact instrument picker row. */
  const filteredPresets = createMemo<PresetRow[]>(() =>
    filterPresets(
      instruments()
        .flatMap((g) => g.presets)
        .filter((p) => !isGmPreset(p)),
    ),
  );

  /** The full General MIDI vocabulary gets its own collapsible Browser
   * section, like VST plugins, instead of burying the other instruments. */
  const filteredGmPresets = createMemo<PresetRow[]>(() =>
    filterPresets(
      instruments()
        .flatMap((g) => g.presets)
        .filter((p) => isGmPreset(p)),
    ),
  );

  const filteredPlugins = createMemo<InstalledPlugin[]>(() => {
    const f = pluginFilter();
    const byType = plugins.list().plugins.filter((p) =>
      f === "all" ? true : f === "instruments" ? p.instrument : !p.instrument,
    );
    if (!useFuzzy()) return byType;
    const q = trimmedQuery();
    return byType
      .map((p) => ({ p, s: fuzzyScore(q, `${p.name} ${p.vendor}`) }))
      .filter((x): x is { p: InstalledPlugin; s: number } => x.s !== null)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.p);
  });

  const filteredKit = createMemo<SampleHit[]>(() => {
    const q = trimmedQuery();
    if (q === "") return kit();
    const backendKit = (hits() ?? []).filter((h) => kitRef(h) !== null);
    if (mode() === "vibe") return backendKit;
    const fuzzyKit = kit()
      .map((h) => ({ h, s: fuzzyScore(q, h.name) }))
      .filter((x): x is { h: SampleHit; s: number } => x.s !== null)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.h);
    if (mode() === "name") return fuzzyKit;
    // "both": merge fuzzy kit matches + backend vibe/name kit hits, deduplicated.
    const seen = new Set(fuzzyKit.map((h) => h.sample ?? h.name));
    const merged = [...fuzzyKit];
    for (const h of backendKit) {
      const k = h.sample ?? h.name;
      if (!seen.has(k)) {
        seen.add(k);
        merged.push(h);
      }
    }
    return merged;
  });

  const folderHits = createMemo<SampleHit[]>(() =>
    trimmedQuery() === ""
      ? []
      : (hits() ?? []).filter((h) => h.source === "folder"),
  );

  // An instrument becomes a new track; an effect goes on the selected
  // track (the master when none is), and the Mixer opens to show it.
  const addPlugin = (p: InstalledPlugin) => {
    const ctx = props.context?.();
    const strip = openPatternTarget(ctx).trackId ?? "master";
    const done = p.instrument
      ? addPluginTrack(props.transport, p).then((id) =>
          focusTrack(props.transport, ctx, id),
        )
      : props.transport
          .dispatch({
            cmd: "add_plugin_effect",
            args: { track: strip, plugin: p.uid },
          })
          .then((r) => {
            if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
            return props.transport.dispatch({
              cmd: "show",
              args: { view: "mixer" },
            });
          });
    done
      .then(() => setTrackError(null))
      .catch((e: unknown) => setTrackError(uiError(`add ${p.name}`, e)));
  };

  // ---- Right-click menus: what you can do with this item, given the
  // selected track. Items that don't fit are disabled with a reason.
  const [menu, setMenu] = createSignal<MenuState | null>(null);
  const openMenu = (e: MouseEvent, title: string, items: MenuItem[]) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: e.clientX, y: e.clientY, title, items });
  };
  const selected = () => {
    const ctx = props.context?.();
    const id = openPatternTarget(ctx).trackId;
    return ctx?.project.tracks?.find((t) => t.id === id);
  };
  const latestAudio = (): string | undefined =>
    latestAudioId(props.context?.()?.project);
  /** Run a gesture; a failure lands in the Browser's error line. */
  const act = (p: Promise<unknown>, action: string) =>
    p.then(
      () => setTrackError(null),
      (e: unknown) => setTrackError(uiError(action, e)),
    );
  const send = (cmd: Command) =>
    props.transport.dispatch(cmd).then((r) => {
      if (!r.ok) throw new DispatchError(r.error.code, r.error.message);
      return r.value;
    });
  const selectNew = (p: Promise<string>, action: string) =>
    act(
      p.then((id) => focusTrack(props.transport, props.context?.(), id)),
      action,
    );

  const instrumentMenu = (e: MouseEvent, preset: string, name: string) => {
    const t = selected();
    const audio = latestAudio();
    const why =
      t === undefined
        ? "Select a track first (click its header in the Playlist)."
        : t.kind?.type !== "instrument"
          ? `${t.name} is an audio track — it can't hold an instrument.`
          : preset === "slicer" && audio === undefined
            ? "Pick an audio file first — click the Slicer entry to open its Import… step."
            : undefined;
    openMenu(e, name, [
      {
        label: "Add as a new track",
        disabled:
          preset === "slicer" && audio === undefined
            ? "Pick an audio file first — click the Slicer entry to open its Import… step."
            : undefined,
        run: () => addInstrumentTrack(preset, name),
      },
      {
        label: `Replace the instrument on ${t?.name ?? "the selected track"}`,
        disabled: why,
        run: () =>
          act(
            send({
              cmd: "set_instrument",
              args:
                preset === "slicer"
                  ? { track: t!.id, preset, audio: audio! }
                  : { track: t!.id, preset },
            }),
            "replace the instrument",
          ),
      },
    ]);
  };

  const kitMenu = (e: MouseEvent, ref: string, name: string) => {
    const t = selected();
    const kind = kindOf(t);
    const key = freePadKey(t);
    openMenu(e, name, [
      { label: "Preview", run: () => preview({ sample: ref }) },
      {
        label: `Add as a new pad on ${kind === "kit" ? t!.name : "the selected kit"}`,
        disabled:
          kind !== "kit"
            ? "Select a drum kit track first (click its header in the Playlist)."
            : key === null
              ? `${t!.name} has no free keys left.`
              : undefined,
        run: () =>
          act(
            send({
              cmd: "add_pad",
              args: { track: t!.id, key: key!, sample: ref },
            }),
            "add the pad",
          ),
      },
      {
        label: `Load into ${kind === "melodic" ? t!.name : "the selected sampler"}`,
        disabled:
          kind !== "melodic"
            ? "Select a Melodic Sampler track first."
            : undefined,
        run: () =>
          act(
            send({
              cmd: "set_instrument_param",
              args: {
                track: t!.id,
                param: "sample",
                value: ref,
              },
            }),
            "load the sample",
          ),
      },
      {
        label: "New Melodic Sampler track with this sample",
        run: () =>
          selectNew(
            addTrackWith(props.transport, "sampler_melodic", name, (s, track) =>
              s({
                cmd: "set_instrument_param",
                args: {
                  track,
                  param: "sample",
                  value: ref,
                },
              }),
            ),
            "add the sampler track",
          ),
      },
    ]);
  };

  const folderMenu = (e: MouseEvent, hit: SampleHit) => {
    const path = hit.path;
    const why =
      path === null
        ? "This result has no file path."
        : !/\.(wav|mp3)$/i.test(path)
          ? "Only WAV and MP3 files can be imported for now."
          : undefined;
    openMenu(e, hit.name, [
      {
        label: "Preview",
        disabled: path === null ? "This result has no file path." : undefined,
        run: () => preview({ path: path! }),
      },
      {
        label: "Add to the Playlist (new audio track at bar 1)",
        disabled: why,
        run: () =>
          act(
            dropAudioFiles(props.transport, [path!], { tick: 0 }),
            "import the file",
          ),
      },
      {
        label: "New Slicer track from this file",
        disabled: why,
        run: () =>
          selectNew(
            addSlicerTrack(props.transport, { path: path! }),
            "add the slicer track",
          ),
      },
    ]);
  };

  const kitItem = (hit: SampleHit) => {
    const ref = kitRef(hit);
    if (ref === null) return null;
    return (
      <li
        class="browser-item browser-sample"
        data-testid={`kit-sample-${hit.name}`}
        data-source="kit"
        data-sample-drag=""
        title={`${hit.name}: click previews it; drag onto a step-sequencer row to use this sample on that pad; right-click for more.`}
        onPointerDown={(e) => startSampleDrag(e, ref, hit.name)}
        onClick={() => preview({ sample: ref })}
        onContextMenu={(e) => kitMenu(e, ref, hit.name)}
      >
        {hit.name}
      </li>
    );
  };


  // Folder tree: which dirs are expanded and their list_library_dir
  // listings (fetched on first open; "error" when the query failed).
  const [openDirs, setOpenDirs] = createSignal<ReadonlySet<string>>(new Set());
  const [dirLists, setDirLists] = createSignal<
    Record<string, DirEntry[] | "loading" | "error">
  >({});
  const toggleDir = (path: string) => {
    const next = new Set(openDirs());
    if (next.delete(path)) {
      setOpenDirs(next);
      return;
    }
    next.add(path);
    setOpenDirs(next);
    const cur = dirLists()[path];
    if (cur !== undefined && cur !== "error") return;
    setDirLists({ ...dirLists(), [path]: "loading" });
    props.transport.query({ query: "list_library_dir", args: { path } }).then(
      (v) => setDirLists({ ...dirLists(), [path]: parseDirEntries(v) }),
      () => setDirLists({ ...dirLists(), [path]: "error" }),
    );
  };
  const dirNode = (path: string, label: string, depth: number) => {
    const open = () => openDirs().has(path);
    const list = () => dirLists()[path];
    const indent = { "padding-left": `calc(var(--space-2) + ${depth * 12}px)` };
    return (
      <li class="browser-dir">
        <button
          type="button"
          class="browser-item browser-folder"
          data-testid={`folder-node-${label}`}
          aria-expanded={open()}
          title={`${path} — click to ${open() ? "close" : "open"} this folder.`}
          style={indent}
          onClick={() => toggleDir(path)}
        >
          <Show when={open()} fallback={<ChevronRight class="browser-chevron" />}>
            <ChevronDown class="browser-chevron" />
          </Show>
          <span class="browser-item-name">{label}</span>
        </button>
        <Show when={open()}>
          <Show when={list() === "loading"}>
            <p class="browser-note" style={indent}>Loading…</p>
          </Show>
          <Show when={list() === "error"}>
            <p class="browser-note" style={indent}>
              Couldn't open this folder. It may have moved; click it to try again.
            </p>
          </Show>
          <Show when={Array.isArray(list()) && (list() as DirEntry[]).length === 0}>
            <p class="browser-note" style={indent}>No WAV or MP3 files here.</p>
          </Show>
          <ul class="browser-list">
            <For each={Array.isArray(list()) ? (list() as DirEntry[]) : []}>
              {(e) =>
                e.kind === "dir" ? (
                  dirNode(e.path, e.name, depth + 1)
                ) : e.kind === "soundfont" ? (
                  <li
                    class="browser-item browser-instrument"
                    style={{ "padding-left": `${(depth + 1) * 12}px` }}
                    data-testid={`folder-soundfont-${e.name}`}
                    title={`SoundFont: click adds a track playing ${e.name}; pick its sounds in the instrument panel.`}
                    onClick={() => addFontTrack(e.path)}
                  >
                    <KeyboardMusic class="icon browser-icon" />
                    <span class="browser-item-name">{e.name}</span>
                  </li>
                ) : e.kind === "midi" ? (
                  // MIDI files are for the agent (read_midi_file): no
                  // preview or drag, just a visible next step.
                  <li
                    class="browser-item browser-midi"
                    style={{ "padding-left": `${(depth + 1) * 12}px` }}
                    data-testid={`folder-midi-${e.name}`}
                    title={`MIDI file. Ask the agent (Ctrl+K) to use it, e.g. "recreate the bassline from ${e.name}".`}
                  >
                    {e.name}
                  </li>
                ) : (
                  <div style={{ "padding-left": `${(depth + 1) * 12}px` }}>
                    {folderFile(
                      { name: e.name, source: "folder", kind: null, sample: null, path: e.path },
                      "folder-file",
                    )}
                  </div>
                )
              }
            </For>
          </ul>
        </Show>
      </li>
    );
  };

  const resultItem = (hit: SampleHit) => {
    const ref = kitRef(hit);
    if (ref !== null) {
      return (
        <li
          class="browser-item browser-sample"
          data-testid={`result-kit-${hit.name}`}
          data-source="kit"
          data-sample-drag=""
          title={`${hit.name}: click previews it; drag onto a step-sequencer row to use this sample on that pad; right-click for more.`}
          onPointerDown={(e) => startSampleDrag(e, ref, hit.name)}
          onClick={() => preview({ sample: ref })}
          onContextMenu={(e) => kitMenu(e, ref, hit.name)}
        >
          {hit.name}
        </li>
      );
    }
    return folderFile(hit, "result-folder");
  };

  /** A library file (search hit or folder-tree entry): click previews,
   * drag onto a Steps pad row loads it there (`path:` payload →
   * loadFileOnPad), + adds it to the Playlist, right-click for more. */
  const folderFile = (hit: SampleHit, testPrefix: string) => {
    const path = hit.path;
    const audio = path !== null && /\.(wav|mp3)$/i.test(path);
    return (
      <li
        class="browser-item browser-sample browser-folder-hit"
        data-testid={`${testPrefix}-${hit.name}`}
        data-source="folder"
        data-sample-drag={audio ? "" : undefined}
        title={
          path !== null
            ? `${path} — click previews it; drag onto a Steps pad row to play it there; + adds it to the Playlist; right-click for more.`
            : "Folder samples can be previewed; right-click for more."
        }
        onPointerDown={(e) => {
          if (audio) startSampleDrag(e, PATH_REF + path, hit.name);
        }}
        onClick={() => {
          if (path !== null) preview({ path });
        }}
        onContextMenu={(e) => folderMenu(e, hit)}
      >
        <span class="browser-item-name">{hit.name}</span>
        <Show when={hit.path !== null && /\.(wav|mp3)$/i.test(hit.path)}>
          <button
            type="button"
            class="icon-btn browser-add"
            data-testid={`${testPrefix}-add-${hit.name}`}
            aria-label={`Add ${hit.name} to the Playlist`}
            title="Add to the Playlist as a new audio track at bar 1 (right-click for more)."
            onClick={(e) => {
              e.stopPropagation();
              act(
                dropAudioFiles(props.transport, [hit.path!], { tick: 0 }),
                "import the file",
              );
            }}
          >
            <Plus />
          </button>
        </Show>
      </li>
    );
  };

  const isPresetLoaded = (presetId: string): boolean => {
    const ctx = props.context?.();
    const id = openPatternTarget(ctx).trackId;
    const t = ctx?.project.tracks?.find((tr) => tr.id === id);
    const inst = t?.kind?.instrument;
    if (!inst) return false;
    if (inst.type === "sampler") {
      if (inst.mode?.type === "kit") return presetId === "starter_kit";
      if (inst.mode?.type === "melodic") return presetId === "melodic_sampler";
    }
    if (inst.type === "gm") {
      const program = (inst as { program?: unknown }).program;
      const percussion = (inst as { percussion?: unknown }).percussion === true;
      if (percussion) return presetId === "gm_percussion_standard";
      return typeof program === "number" && presetId === `gm_${String(program).padStart(3, "0")}`;
    }
    if (inst.type === "slicer") return presetId === "slicer";
    if (inst.type === "synth") {
      // Basic and 808 share synth_model 0 (the exact patch differs,
      // but both are compact-model synths); every Osmium preset uses
      // synth_model 1, so its loaded marker can at least mean the
      // right instrument family.
      const osmium = (inst.params?.synth_model ?? 0) >= 0.5;
      return osmium
        ? presetId.startsWith("osmium")
        : presetId === "808" || presetId === "synth_basic";
    }
    return false;
  };

  return (
    <div
      class="browser"
      data-testid="browser"
      onContextMenu={(e) => e.preventDefault()}
    >
      <ContextMenu menu={menu} onClose={() => setMenu(null)} />
      <input
        class="browser-search"
        data-testid="browser-search"
        type="text"
        placeholder="Search instruments, plugins, samples…"
        title="Fuzzy-filter instruments, VST plugins, the starter kit, and your folders — by name, vibe, or both."
        onInput={(e) => onSearchInput(e.currentTarget.value)}
      />
      <div
        class="browser-modes"
        role="radiogroup"
        aria-label="Search mode"
        data-testid="browser-search-mode"
      >
        <For each={SEARCH_MODES}>
          {(m) => (
            <label class="browser-mode" title={m.tip}>
              <input
                type="radio"
                name="browser-search-mode"
                checked={mode() === m.id}
                onChange={() => pickMode(m.id)}
              />
              {m.label}
            </label>
          )}
        </For>
      </div>
      <Show when={indexingLines().length > 0}>
        <p
          class="browser-note"
          role="status"
          aria-label="Indexing progress"
          data-testid="browser-indexing"
        >
          {indexingLines().join(" · ")}
        </p>
      </Show>
      <Show when={searchError() !== null}>
        <p
          class="field-error"
          data-testid="browser-search-error"
          role="alert"
          title={searchError()!.detail}
        >
          {searchError()!.text}
        </p>
      </Show>
      <Show when={previewError() !== null}>
        <p
          class="field-error"
          data-testid="browser-preview-error"
          role="alert"
          title={previewError()!.detail}
        >
          {previewError()!.text}
        </p>
      </Show>

      <section
        class="browser-section"
        data-testid="browser-audio"
        aria-label="Audio"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-audio"
          aria-expanded={isOpen("audio")}
          onClick={() => toggleSection("audio")}
        >
          {isOpen("audio") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">Audio</span>
        </button>
        <Show when={isOpen("audio")}>
          <button
            type="button"
            class="browser-dropzone"
            data-testid="browser-import-audio"
            aria-label="Import audio"
            title="Import a WAV or MP3 file from your computer onto a new audio track in the Playlist."
            onClick={onImportClick}
          >
            <span class="browser-dropzone-title">
              <FileUp />
              Import Audio File
            </span>
            <span class="browser-dropzone-sub">
              WAV or MP3, or drop one on the timeline
            </span>
          </button>
          <Show when={importFieldOpen()}>
            <div class="browser-field" data-testid="browser-import-row">
              <input
                data-testid="browser-import-input"
                type="text"
                placeholder="/path/to/file.wav"
                title="The full path of a WAV or MP3 file on this computer."
                value={importPath()}
                onInput={(e) => {
                  setImportPath(e.currentTarget.value);
                  setImportError(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") importAudio([importPath().trim()]);
                }}
              />
              <button
                type="button"
                data-testid="browser-import-submit"
                title="Import this file onto a new audio track in the Playlist."
                onClick={() => importAudio([importPath().trim()])}
              >
                Import
              </button>
            </div>
          </Show>
          <Show when={importStatus() !== null}>
            <p
              class="browser-note"
              role="status"
              data-testid="browser-import-status"
            >
              {importStatus()}
            </p>
          </Show>
          <Show when={importError() !== null}>
            <p
              class="field-error"
              data-testid="browser-import-error"
              role="alert"
              title={importError()!.detail}
            >
              {importError()!.text}
            </p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-instruments"
        aria-label="Instruments"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-instruments"
          aria-expanded={isOpen("instruments")}
          onClick={() => toggleSection("instruments")}
        >
          {isOpen("instruments") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">Instruments</span>
          <span class="browser-count">{filteredPresets().length}</span>
        </button>
        <Show when={isOpen("instruments")}>
          <ul class="browser-list">
            <For each={filteredPresets()}>
              {(p) => (
                <>
                  <li
                    class="browser-item browser-instrument"
                    classList={{ "is-loaded": isPresetLoaded(p.id) }}
                    data-testid={`browser-instrument-${p.id}`}
                    title={`${p.name}: click adds a track with this instrument; right-click for more.`}
                    onClick={() => addInstrumentTrack(p.id, p.name)}
                    onContextMenu={(e) => instrumentMenu(e, p.id, p.name)}
                  >
                    <InstrumentIcon preset={p.id} />
                    <span class="browser-item-name">{p.name}</span>
                    <Show when={isPresetLoaded(p.id)}>
                      <span class="browser-loaded-pill">LOADED</span>
                    </Show>
                  </li>
                  {/* With nothing imported to chop, the Slicer entry
                      opens its own docked "pick a file" step right
                      here: the next step stays visible where the
                      click happened. */}
                  <Show when={p.id === "slicer" && slicerRowOpen()}>
                    <li
                      ref={(el) =>
                        setTimeout(() => {
                          if (typeof el.scrollIntoView === "function") {
                            el.scrollIntoView({ block: "nearest" });
                          }
                        }, 0)
                      }
                      class="browser-slicer-row"
                      data-testid="browser-slicer-row"
                    >
                      <span class="browser-note">
                        The Slicer chops an audio file. Pick one:
                      </span>
                      <button
                        type="button"
                        class="browser-action"
                        data-testid="browser-slicer-import"
                        title="Pick a WAV or MP3 file — it imports and a new Slicer track opens on it in one undo step."
                        onClick={onSlicerImportClick}
                      >
                        <FileUp />
                        Import…
                      </button>
                      <Show when={slicerImportFieldOpen()}>
                        <div
                          class="browser-field"
                          data-testid="browser-slicer-import-field"
                        >
                          <input
                            data-testid="browser-slicer-import-input"
                            type="text"
                            placeholder="/path/to/file.wav"
                            title="The full path of a WAV or MP3 file on this computer."
                            value={slicerImportPath()}
                            onInput={(e) => {
                              setSlicerImportPath(e.currentTarget.value);
                              setSlicerError(null);
                            }}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") {
                                importForSlicer(slicerImportPath());
                              }
                            }}
                          />
                          <button
                            type="button"
                            data-testid="browser-slicer-import-submit"
                            title="Import this file and open a new Slicer track on it."
                            onClick={() =>
                              importForSlicer(slicerImportPath())
                            }
                          >
                            Import
                          </button>
                        </div>
                      </Show>
                      <Show when={slicerError() !== null}>
                        <p
                          class="field-error"
                          data-testid="browser-slicer-error"
                          role="alert"
                          title={slicerError()!.detail}
                        >
                          {slicerError()!.text}
                        </p>
                      </Show>
                    </li>
                  </Show>
                </>
              )}
            </For>
          </ul>
          <Show when={filteredPresets().length === 0}>
            <p class="browser-note">
              {trimmedQuery() !== ""
                ? "No matching instruments."
                : "No instruments found."}
            </p>
          </Show>
          <Show when={trackError() !== null}>
            <p
              class="field-error"
              data-testid="browser-track-error"
              role="alert"
              title={trackError()!.detail}
            >
              {trackError()!.text}
            </p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-gm"
        aria-label="General MIDI"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-gm"
          aria-expanded={isOpen("gm")}
          onClick={() => toggleSection("gm")}
        >
          {isOpen("gm") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">General MIDI</span>
          <span class="browser-count">{filteredGmPresets().length}</span>
        </button>
        <Show when={isOpen("gm")}>
          <ul class="browser-list">
            <For each={filteredGmPresets()}>
              {(p) => (
                <li
                  class="browser-item browser-instrument"
                  classList={{ "is-loaded": isPresetLoaded(p.id) }}
                  data-testid={`browser-instrument-${p.id}`}
                  title={`${p.name}: click adds a track with this GM instrument; right-click for more.`}
                  onClick={() => addInstrumentTrack(p.id, p.name)}
                  onContextMenu={(e) => instrumentMenu(e, p.id, p.name)}
                >
                  <InstrumentIcon preset={p.id} />
                  <span class="browser-item-name">{p.name}</span>
                  <Show when={isPresetLoaded(p.id)}>
                    <span class="browser-loaded-pill">LOADED</span>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={filteredGmPresets().length === 0}>
            <p class="browser-note">
              {trimmedQuery() !== ""
                ? "No matching GM instruments."
                : "No GM instruments found."}
            </p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-soundfonts"
        aria-label="SoundFonts"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-soundfonts"
          aria-expanded={isOpen("soundfonts")}
          onClick={() => toggleSection("soundfonts")}
        >
          {isOpen("soundfonts") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">SoundFonts</span>
          <span class="browser-count">{freeFonts().length}</span>
        </button>
        <Show when={isOpen("soundfonts")}>
          <p class="browser-note">
            Free instrument sets. Download one, then click it to add a
            track. Your own .sf2 files show up in Your folders.
          </p>
          <ul class="browser-list">
            <For each={freeFonts()}>
              {(f) => (
                <li class="browser-font" data-testid={`browser-font-${f.name}`}>
                  <Show
                    when={f.ready && f.path !== null}
                    fallback={
                      <div class="browser-font-row">
                        <span class="browser-item-name" title={f.description}>
                          {f.description.split(": ")[0]}
                        </span>
                        <button
                          type="button"
                          class="browser-action"
                          data-testid={`browser-font-download-${f.name}`}
                          disabled={f.downloading}
                          aria-busy={f.downloading}
                          title={`Download ${f.description} (${Math.round(f.size / 1e6)} MB) to this computer.`}
                          onClick={() => downloadFont(f.name)}
                        >
                          {f.downloading
                            ? `${f.size > 0 ? Math.floor((f.bytesDone / f.size) * 100) : 0}%`
                            : `Download · ${Math.round(f.size / 1e6)} MB`}
                        </button>
                      </div>
                    }
                  >
                    <button
                      type="button"
                      class="browser-item browser-instrument"
                      data-testid={`browser-font-add-${f.name}`}
                      title={`Click adds a track playing ${f.description}; pick its sounds in the instrument panel.`}
                      onClick={() => addFontTrack(f.path!)}
                    >
                      <KeyboardMusic class="icon browser-icon" />
                      <span class="browser-item-name">
                        {f.description.split(": ")[0]}
                      </span>
                    </button>
                  </Show>
                  <p class="browser-font-credit" title={f.homepage}>
                    {f.license} · {f.credit} · {f.homepage}
                  </p>
                  <Show when={f.error !== null && !f.downloading}>
                    <p class="field-error" role="alert" title={f.error!}>
                      The download didn't finish. Check your internet and try
                      again, or get it from {f.homepage}.
                    </p>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={freeFonts().length === 0}>
            <p class="browser-note">
              Free SoundFont downloads need the desktop app. Add a folder with
              your own .sf2 files under Your folders.
            </p>
          </Show>
          <Show when={fontError() !== null}>
            <p
              class="field-error"
              data-testid="browser-font-error"
              role="alert"
              title={fontError()!.detail}
            >
              {fontError()!.text}
            </p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-plugins"
        aria-label="VST plugins"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-plugins"
          aria-expanded={isOpen("plugins")}
          onClick={() => toggleSection("plugins")}
        >
          {isOpen("plugins") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">VST plugins</span>
          <span class="browser-count">{filteredPlugins().length}</span>
        </button>
        <Show when={isOpen("plugins")}>
          <Show when={plugins.list().plugins.length > 0}>
            <div
              class="browser-filter-bar"
              role="group"
              aria-label="Filter VST plugins"
              data-testid="browser-plugin-filter"
            >
              {(
                [
                  ["all", "All"],
                  ["instruments", "Instruments"],
                  ["effects", "Effects"],
                ] as const
              ).map(([id, label]) => (
                <button
                  type="button"
                  class="browser-filter-btn"
                  data-testid={`browser-plugin-filter-${id}`}
                  aria-pressed={pluginFilter() === id}
                  onClick={() => setPluginFilter(id)}
                >
                  {label}
                </button>
              ))}
            </div>
          </Show>
          <Show when={showBrowserPluginScan()}>
            <button
              type="button"
              class="browser-action"
              data-testid="browser-plugins-scan"
              title="Look for VST3 plugins in this computer's standard plugin folders."
              disabled={plugins.list().scanning}
              onClick={onBrowserPluginScan}
            >
              {plugins.list().scanning
                ? `Looking… ${plugins.list().scanned} of ${plugins.list().total}`
                : "Find my plugins"}
            </button>
          </Show>
          <Show
            when={
              !plugins.list().scanning && plugins.list().plugins.length === 0
            }
          >
            <p class="browser-note" data-testid="browser-plugins-empty">
              {pluginsSwept()
                ? "No VST3 plugins found. Rescan anytime in Settings."
                : "No plugins yet. Click Find my plugins to look for VST3 plugins on this computer."}
            </p>
          </Show>
          <Show when={plugins.list().failed.length > 0}>
            <p class="browser-note" title={plugins.list().failed.join(", ")}>
              Could not read: {plugins.list().failed.join(", ")}
            </p>
          </Show>
          <Show when={plugins.error() !== null}>
            <p
              class="field-error"
              role="alert"
              title={plugins.error()!.detail}
            >
              {plugins.error()!.text}
            </p>
          </Show>
          <ul class="browser-list">
            <For each={filteredPlugins()}>
              {(p) => (
                <li
                  class="browser-item browser-instrument"
                  data-testid={`browser-plugin-${p.uid}`}
                  title={
                    p.instrument
                      ? `${p.name} (${p.vendor}): click adds a track that plays it.`
                      : `${p.name} (${p.vendor}): click adds it to the selected track, or to the master when none is selected.`
                  }
                  onClick={() => addPlugin(p)}
                >
                  <span class="browser-item-name">{p.name}</span>
                  <span
                    class="browser-plugin-badge"
                    classList={{
                      "is-inst": p.instrument,
                      "is-fx": !p.instrument,
                    }}
                  >
                    {p.instrument ? "Inst" : "Effect"}
                  </span>
                </li>
              )}
            </For>
          </ul>
          <Show
            when={
              plugins.list().plugins.length > 0 &&
              filteredPlugins().length === 0
            }
          >
            <p class="browser-note">No matching plugins.</p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-kit"
        aria-label="Starter kit"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-kit"
          aria-expanded={isOpen("kit")}
          onClick={() => toggleSection("kit")}
        >
          {isOpen("kit") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">Starter kit</span>
          <span class="browser-count">{filteredKit().length}</span>
        </button>
        <Show when={isOpen("kit")}>
          <ul class="browser-list">
            <For each={filteredKit()}>{kitItem}</For>
          </ul>
          <Show when={kitLoaded() && filteredKit().length === 0}>
            <p class="browser-note">
              {trimmedQuery() !== ""
                ? "No matching kit samples."
                : "No kit samples found."}
            </p>
          </Show>
        </Show>
      </section>

      <section
        class="browser-section"
        data-testid="browser-folders"
        aria-label="Your folders"
      >
        <button
          type="button"
          class="browser-heading-btn"
          data-testid="browser-toggle-folders"
          aria-expanded={isOpen("folders")}
          onClick={() => toggleSection("folders")}
        >
          {isOpen("folders") ? (
            <ChevronDown class="browser-chevron" />
          ) : (
            <ChevronRight class="browser-chevron" />
          )}
          <span class="browser-heading">Your folders</span>
          <Show when={trimmedQuery() !== ""}>
            <span class="browser-count">{folderHits().length}</span>
          </Show>
        </button>
        <Show when={isOpen("folders")}>
          <Show when={trimmedQuery() !== ""}>
            <ul class="browser-list" data-testid="browser-folder-hits">
              <For each={folderHits()}>{resultItem}</For>
            </ul>
            <Show when={hits() !== null && folderHits().length === 0}>
              <p class="browser-note">No matching folder samples.</p>
            </Show>
          </Show>
          <ul class="browser-list" data-testid="browser-folder-list">
            <For each={folders()}>
              {(folder) => dirNode(folder, folderLabel(folder), 0)}
            </For>
          </ul>
          <Show when={folders().length === 0}>
            <p class="browser-note">
              No folders yet — add one to index its audio files.
            </p>
          </Show>
          <button
            type="button"
            class="browser-action"
            data-testid="browser-add-folder"
            aria-label="Add folder"
            title="Pick a folder of audio files to index so its samples show up in search."
            onClick={onAddFolderClick}
          >
            <FolderPlus />
            Add folder
          </button>
          <Show when={folderFieldOpen()}>
            <div class="browser-field" data-testid="browser-folder-row">
              <input
                data-testid="browser-folder-input"
                type="text"
                placeholder="/path/to/samples"
                title="Absolute path of a folder of audio files to index."
                value={folderPath()}
                onInput={(e) => {
                  setFolderPath(e.currentTarget.value);
                  setFolderError(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addFolder(folderPath());
                }}
              />
              <button
                type="button"
                data-testid="browser-folder-submit"
                title="Index this folder so its audio files show up in search."
                onClick={() => addFolder(folderPath())}
              >
                Add
              </button>
            </div>
          </Show>
          <Show when={folderError() !== null}>
            <p
              class="field-error"
              data-testid="browser-folder-error"
              role="alert"
              title={folderError()!.detail}
            >
              {folderError()!.text}
            </p>
          </Show>
        </Show>
      </section>
    </div>
  );
}
