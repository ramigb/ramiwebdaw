/**
 * The transport-bar export control: an "Export" button that opens a
 * popover right-anchored under it — the same Portal + position: fixed
 * anchored-menu discipline as SharePanel, so no docked panel clips it.
 * Esc, an outside press, scroll or resize closes it.
 *
 * The one action is a wire command: "Export WAV"/"Export MP3"
 * dispatches ONE `export_mix` with a RELATIVE `<file name>.wav|.mp3`
 * path so the file lands in `<project dir>/exports/` — the extension
 * is the format, and it follows the Format select (a typed wrong
 * extension is replaced). WAV sends `bit_depth`, MP3 sends
 * `bitrate_kbps` — the core rejects the other format's arg. A
 * relative path needs a saved project: when the core refuses with its
 * unsaved-project error the
 * popover shows the fix — "Save the project first — exports go into
 * its exports/ folder" plus a "Save project…" button that runs
 * `save_project` (the native folder dialog in Tauri, the docked inline
 * path field everywhere else — the pickPaths discipline TasteSection
 * follows) and then retries the export itself. The raw wire message
 * never reaches the screen; any other failure renders through
 * `uiError`.
 *
 * On success the popover shows the written path (a PathText: start
 * elided, selectable, full path on the title) plus the rendered
 * seconds and peak dB — or the "mix is silent" note when peak_db is
 * null. The popover chrome reuses the .share-popover styles (fixed
 * dialog, hint/row/input rules) because it IS the same anchored-menu
 * pattern and app.css is shared territory.
 */
import { Download, TriangleAlert } from "lucide-solid";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type JSX,
} from "solid-js";
import { Portal } from "solid-js/web";
import PathText from "./PathText";
import { pickPaths } from "./pickPath";
import type { ContextMirror } from "./store";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

interface ExportResult {
  path: string;
  seconds: number;
  peakDb: number | null;
}

/** `export_mix`'s default file-name slug, mirrored from
 * crates/headless `export_slug`: lowercase ASCII-alnum runs joined by
 * "-", "mix" when nothing survives ("Untitled" → "untitled"). */
function exportSlug(name: string): string {
  const s = name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return s === "" ? "mix" : s;
}

/** The "no saved project" refusal: `export_mix` with a relative path
 * on an unsaved project comes back `invalid_args` naming
 * save_project/`exports dir`; `save_project` itself uses
 * `no_project_path`. */
function unsavedProject(e: { code: string; message: string }): boolean {
  return (
    e.code === "no_project_path" ||
    /save_project|unsaved|exports dir/i.test(e.message)
  );
}

const statsText = (r: ExportResult) =>
  r.peakDb === null
    ? `${r.seconds.toFixed(1)} s`
    : `${r.seconds.toFixed(1)} s · peak ${r.peakDb.toFixed(1)} dB`;

type ExportFormat = "wav" | "mp3";

/** `export_mix`'s MP3 bitrates, from the tool schema (default 320). */
const MP3_BITRATES = [128, 160, 192, 224, 256, 320];

/** The extension IS the format: swap a trailing .wav/.mp3 for the
 * picked one, keep anything else as-is (a ".txt" stays and the
 * format's extension is appended at dispatch, like before). */
const withExt = (name: string, format: ExportFormat) =>
  name.replace(/\.(wav|mp3)$/i, "") + `.${format}`;

export default function ExportPanel(props: {
  transport: Transport;
  context: ContextMirror;
}) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal({ right: 0, y: 0 });
  const [span, setSpan] = createSignal<"song" | "loop">("song");
  const [format, setFormat] = createSignal<ExportFormat>("wav");
  const [rate, setRate] = createSignal<44100 | 48000>(48000);
  const [depth, setDepth] = createSignal<16 | 24>(24);
  const [bitrate, setBitrate] = createSignal(320);
  const [fileName, setFileName] = createSignal("untitled.wav");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<UiError | null>(null);
  const [needsSave, setNeedsSave] = createSignal(false);
  const [saveFieldOpen, setSaveFieldOpen] = createSignal(false);
  const [savePath, setSavePath] = createSignal("");
  const [result, setResult] = createSignal<ExportResult | null>(null);
  let buttonEl: HTMLButtonElement | undefined;
  let popEl: HTMLDivElement | undefined;

  const hasLoop = () => props.context()?.project.loop_region != null;
  const defaultName = () =>
    `${exportSlug(props.context()?.project.name ?? "Untitled")}.${format()}`;

  const toggle = () => {
    if (open()) {
      setOpen(false);
      return;
    }
    const r = buttonEl?.getBoundingClientRect();
    setPos({ right: r?.right ?? 0, y: (r?.bottom ?? 0) + 4 });
    // Every open is the first-time story again: defaults, no leftovers
    // of an earlier attempt.
    setSpan("song");
    setFormat("wav");
    setRate(48000);
    setDepth(24);
    setBitrate(320);
    setFileName(defaultName());
    setError(null);
    setNeedsSave(false);
    setSaveFieldOpen(false);
    setSavePath("");
    setResult(null);
    setOpen(true);
  };

  // While the popover is open: Escape closes (focus returns to the
  // button), a mousedown outside the popover and its toggle closes, and
  // scroll/resize closes — the same rules SharePanel follows.
  createEffect(() => {
    if (!open()) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
        buttonEl?.focus();
      }
    };
    const onDown = (e: MouseEvent) => {
      const t = e.target;
      if (!(t instanceof Node)) return;
      if (popEl?.contains(t) === true || buttonEl?.contains(t) === true) return;
      setOpen(false);
    };
    const close = () => setOpen(false);
    const onScroll = (e: Event) => {
      const t = e.target;
      if (t instanceof Node && popEl?.contains(t) === true) return;
      setOpen(false);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", onScroll, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", onScroll, true);
    });
  });

  /** The single `export_mix` dispatch: a RELATIVE `<name>.<format>`
   * so the file lands in `<project dir>/exports/`. A bare "beat"
   * becomes "beat.wav"; a typed wrong extension is replaced
   * ("beat.mp3" + WAV → "beat.wav"). Only the arg the format takes
   * goes out: `bit_depth` for WAV, `bitrate_kbps` for MP3 — the core
   * rejects the other one. */
  const doExport = () => {
    const typed = fileName().trim() === "" ? defaultName() : fileName().trim();
    const path = /\.(wav|mp3)$/i.test(typed)
      ? withExt(typed, format())
      : `${typed}.${format()}`;
    setBusy(true);
    setError(null);
    props.transport
      .dispatch({
        cmd: "export_mix",
        args: {
          path,
          span: span(),
          sample_rate: rate(),
          ...(format() === "mp3"
            ? { bitrate_kbps: bitrate() }
            : { bit_depth: depth() }),
        },
      })
      .then(
        (r) => {
          setBusy(false);
          if (r.ok) {
            const v = (r.value ?? {}) as Record<string, unknown>;
            setResult({
              path: typeof v.path === "string" ? v.path : path,
              seconds: typeof v.seconds === "number" ? v.seconds : 0,
              peakDb: typeof v.peak_db === "number" ? v.peak_db : null,
            });
            setError(null);
            setNeedsSave(false);
          } else if (unsavedProject(r.error)) {
            setResult(null);
            setNeedsSave(true);
          } else {
            setResult(null);
            setError(uiError("export the mix", r.error));
          }
        },
        (e) => {
          setBusy(false);
          setResult(null);
          setError(uiError("export the mix", e));
        },
      );
  };

  /** `save_project` into the folder the person picked/typed, then
   * straight back into the export they asked for — the popover stays
   * the single place the story happens. */
  const doSave = (dir: string) => {
    const path = dir.trim();
    if (path === "") {
      setError({ text: "Type a folder for the project first." });
      return;
    }
    setBusy(true);
    setError(null);
    props.transport.dispatch({ cmd: "save_project", args: { path } }).then(
      (r) => {
        if (r.ok) {
          setNeedsSave(false);
          setSaveFieldOpen(false);
          doExport();
        } else {
          setBusy(false);
          setError(uiError("save the project", r.error));
        }
      },
      (e) => {
        setBusy(false);
        setError(uiError("save the project", e));
      },
    );
  };

  /** "Save project…": the native folder dialog in Tauri, the docked
   * inline path field everywhere else (a dead dialog plugin still
   * leaves the field). */
  const onSavePick = () => {
    pickPaths("folder").then(
      (picked) => {
        if (picked === "no-dialog") {
          setSaveFieldOpen(true);
          return;
        }
        const first = picked[0];
        if (first !== undefined) doSave(first);
      },
      () => setSaveFieldOpen(true),
    );
  };

  const radioLabel = {
    display: "inline-flex",
    "align-items": "center",
    gap: "var(--space-1)",
  } as const;

  return (
    <>
      <button
        type="button"
        ref={buttonEl}
        aria-label="Export mix"
        aria-expanded={open()}
        aria-controls="export-popover"
        title="Export the mix as a WAV or MP3 file."
        onClick={toggle}
      >
        <Download />
        Export
      </button>
      <Show when={open()}>
        <ExportPopover
          right={pos().right}
          y={pos().y}
          setEl={(el) => (popEl = el)}
        >
          <Show when={error()}>
            {(e) => (
              <p
                class="field-error"
                data-testid="export-error"
                role="alert"
                title={e().detail}
              >
                {e().text}
              </p>
            )}
          </Show>

          <div class="share-section">
            <p class="share-hint">Range</p>
            <div
              class="share-row"
              role="radiogroup"
              aria-label="Range"
              data-testid="export-range"
            >
              <label
                style={radioLabel}
                title="Render from the start to the end of the last clip."
              >
                <input
                  type="radio"
                  name="export-span"
                  checked={span() === "song"}
                  onChange={() => setSpan("song")}
                />
                Song
              </label>
              <label
                style={radioLabel}
                title={
                  hasLoop()
                    ? "Render only the loop region set on the ruler."
                    : "Set a loop on the ruler first"
                }
              >
                <input
                  type="radio"
                  name="export-span"
                  disabled={!hasLoop()}
                  checked={span() === "loop"}
                  onChange={() => setSpan("loop")}
                />
                Loop
              </label>
            </div>
            <Show when={!hasLoop()}>
              <p class="share-hint" data-testid="export-loop-hint">
                Set a loop on the ruler first
              </p>
            </Show>
          </div>

          <div class="share-section">
            <p class="share-hint">Format</p>
            <select
              data-testid="export-format"
              aria-label="Format"
              title="WAV is the lossless master; MP3 is smaller for sharing."
              value={format()}
              onChange={(e) => {
                const f = e.currentTarget.value === "mp3" ? "mp3" : "wav";
                setFormat(f);
                // The extension follows the format — a typed wrong one
                // is replaced so the file and its format never disagree.
                setFileName(withExt(fileName(), f));
              }}
            >
              <option value="wav">WAV</option>
              <option value="mp3">MP3</option>
            </select>
          </div>

          <div class="share-section">
            <p class="share-hint">Sample rate</p>
            <div
              class="share-row"
              role="radiogroup"
              aria-label="Sample rate"
              data-testid="export-rate"
            >
              <label
                style={radioLabel}
                title="44.1 kHz — the CD rate, slightly smaller files."
              >
                <input
                  type="radio"
                  name="export-rate"
                  checked={rate() === 44100}
                  onChange={() => setRate(44100)}
                />
                44.1 kHz
              </label>
              <label
                style={radioLabel}
                title="48 kHz — the rate the engine renders at (default)."
              >
                <input
                  type="radio"
                  name="export-rate"
                  checked={rate() === 48000}
                  onChange={() => setRate(48000)}
                />
                48 kHz
              </label>
            </div>
          </div>

          <Show when={format() === "wav"}>
            <div class="share-section">
              <p class="share-hint">Bit depth</p>
              <div
                class="share-row"
                role="radiogroup"
                aria-label="Bit depth"
                data-testid="export-depth"
              >
                <label
                  style={radioLabel}
                  title="16-bit — the CD depth, smaller files."
                >
                  <input
                    type="radio"
                    name="export-depth"
                    checked={depth() === 16}
                    onChange={() => setDepth(16)}
                  />
                  16-bit
                </label>
                <label
                  style={radioLabel}
                  title="24-bit — more headroom for mastering (default)."
                >
                  <input
                    type="radio"
                    name="export-depth"
                    checked={depth() === 24}
                    onChange={() => setDepth(24)}
                  />
                  24-bit
                </label>
              </div>
            </div>
          </Show>

          <Show when={format() === "mp3"}>
            <div class="share-section">
              <p class="share-hint">Bitrate</p>
              <select
                data-testid="export-bitrate"
                aria-label="Bitrate"
                title="MP3 quality — higher kbps sounds better and makes a bigger file (320 is the default)."
                value={bitrate()}
                onChange={(e) => setBitrate(Number(e.currentTarget.value))}
              >
                <For each={MP3_BITRATES}>
                  {(kbps) => <option value={kbps}>{kbps} kbps</option>}
                </For>
              </select>
            </div>
          </Show>

          <div class="share-section">
            <label class="share-hint" for="export-name">
              File name
            </label>
            <input
              id="export-name"
              type="text"
              data-testid="export-name"
              title="The exported file's name — it lands in the project's exports/ folder."
              value={fileName()}
              onInput={(e) => setFileName(e.currentTarget.value)}
            />
          </div>

          <button
            type="button"
            class="primary"
            data-testid="export-go"
            disabled={busy()}
            title={`Render the mix to a ${format() === "mp3" ? "MP3" : "WAV"} file in the project's exports/ folder.`}
            onClick={doExport}
          >
            {busy()
              ? "Exporting…"
              : `Export ${format() === "mp3" ? "MP3" : "WAV"}`}
          </button>

          <Show when={needsSave()}>
            <div class="share-confirm" data-testid="export-save-first">
              <p class="share-confirm-text">
                Save the project first — exports go into its exports/ folder.
              </p>
              <Show when={!saveFieldOpen()}>
                <button
                  type="button"
                  data-testid="export-save-pick"
                  title="Pick the folder to save the project into — then the export runs."
                  onClick={onSavePick}
                >
                  Save project…
                </button>
              </Show>
              <Show when={saveFieldOpen()}>
                <div class="share-join-row">
                  <input
                    type="text"
                    aria-label="Project folder"
                    data-testid="export-save-path"
                    placeholder="/home/me/beats/song1"
                    title="The folder the project saves into — the WAV lands in its exports/ subfolder."
                    value={savePath()}
                    onInput={(e) => setSavePath(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") doSave(savePath());
                    }}
                  />
                  <button
                    type="button"
                    aria-label="Save project"
                    disabled={busy()}
                    title="Save the project into this folder, then run the export."
                    onClick={() => doSave(savePath())}
                  >
                    Save
                  </button>
                </div>
              </Show>
            </div>
          </Show>

          <Show when={result()}>
            {(r) => (
              <div class="share-section" data-testid="export-result">
                <p class="share-hint">Saved to</p>
                <PathText
                  path={r().path}
                  class="export-path"
                  role="textbox"
                  aria-readonly="true"
                  aria-label="Exported file path"
                />
                <p class="share-hint" data-testid="export-stats">
                  {statsText(r())}
                </p>
                <Show when={r().peakDb === null}>
                  <p
                    class="share-hint export-warning"
                    data-testid="export-silent"
                  >
                    <TriangleAlert />
                    <span>
                      The mix is silent — nothing is playing in this range
                    </span>
                  </p>
                </Show>
              </div>
            )}
          </Show>
        </ExportPopover>
      </Show>
    </>
  );
}

/** The popover shell: a fixed-position dialog whose right edge anchors
 * to the Export button's right edge, clamped back on screen with an
 * 8 px margin and flipped above the button when it would overflow the
 * bottom — the same keep-visible rules SharePopover applies, reusing
 * the .share-popover chrome. */
function ExportPopover(props: {
  right: number;
  y: number;
  setEl: (el: HTMLDivElement | undefined) => void;
  children: JSX.Element;
}) {
  let el: HTMLDivElement | undefined;
  onMount(() => {
    props.setEl(el);
    if (el === undefined) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.min(
      Math.max(8, r.left),
      Math.max(8, window.innerWidth - r.width - 8),
    )}px`;
    el.style.right = "auto";
    if (r.bottom > window.innerHeight - 8) {
      el.style.top = `${Math.max(8, props.y - r.height - 8)}px`;
    }
  });
  onCleanup(() => props.setEl(undefined));
  return (
    <Portal>
      <div
        ref={el}
        id="export-popover"
        class="share-popover"
        data-testid="export-popover"
        role="dialog"
        aria-label="Export mix"
        style={{
          right: `${window.innerWidth - props.right}px`,
          top: `${props.y}px`,
        }}
      >
        {props.children}
      </div>
    </Portal>
  );
}
