/**
 * Settings → Taste (M14): the docked view of the app's taste memory,
 * rendered inside the settings dock. `get_taste` replies carry the
 * active profile's learned stats (tempo histogram, swing mean,
 * per-role velocity, dice kept-vs-discarded counts), its notes, and
 * every known profile id. Each row is a dispatch — `add_taste_note`,
 * `remove_taste_note`, `set_active_taste`, `export_taste`,
 * `import_taste` — and the view is re-queried after every one; the
 * section never keeps a UI-local copy of profile state. Replies are
 * untrusted: keep only well-formed fields, never assume the shape.
 */
import { Download, Upload } from "lucide-solid";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import { pickPaths, pickSavePath } from "./pickPath";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

/** Role/focus display order — the same strings core's TrackRole and
 * `DICE_FOCI` accept (crates/core/src/taste.rs). */
const TASTE_ROLE_ORDER = [
  "drums",
  "bass",
  "chords",
  "lead",
  "fx",
  "vocal",
  "other",
] as const;
const TASTE_FOCI_ORDER = ["rhythm", "pitch", "velocity", "all"] as const;

/** `stats.swing` / `dice_*` values: `{n, mean}` running means. */
interface MeanStat {
  n: number;
  mean: number;
}

/** `stats.velocity[role]`: velocities on the 0–127 scale. */
interface VelStat {
  n: number;
  min: number;
  max: number;
  mean: number;
}

interface VelRow {
  role: string;
  stats: VelStat;
}

interface DiceRow {
  focus: string;
  kept: number;
  discarded: number;
}

/** `get_taste` parsed for display. */
interface TasteView {
  activeId: string | null;
  profiles: { id: string; name: string }[];
  tempo: string | null;
  swing: MeanStat | null;
  velocity: VelRow[];
  dice: DiceRow[];
  notes: string[];
}

const EMPTY_TASTE: TasteView = {
  activeId: null,
  profiles: [],
  tempo: null,
  swing: null,
  velocity: [],
  dice: [],
  notes: [],
};

const asRecord = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;

const finiteNum = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const parseMean = (v: unknown): MeanStat | null => {
  const o = asRecord(v);
  if (o === null) return null;
  const n = finiteNum(o.n);
  const mean = finiteNum(o.mean);
  return n !== null && mean !== null ? { n, mean } : null;
};

const parseVel = (v: unknown): VelStat | null => {
  const o = asRecord(v);
  if (o === null) return null;
  const n = finiteNum(o.n);
  const min = finiteNum(o.min);
  const max = finiteNum(o.max);
  const mean = finiteNum(o.mean);
  return n !== null && min !== null && max !== null && mean !== null
    ? { n, min, max, mean }
    : null;
};

/** The `tempo_hist` bucket with the most kept projects, or null. */
const topTempo = (v: unknown): string | null => {
  const o = asRecord(v);
  if (o === null) return null;
  let best: string | null = null;
  let bestN = 0;
  for (const [bpm, count] of Object.entries(o)) {
    const n = finiteNum(count);
    if (n !== null && n > bestN) {
      best = bpm;
      bestN = n;
    }
  }
  return best;
};

/** A stats map's entries, known keys in `order` first, then the rest
 * alphabetically — remote data may carry roles/foci this build predates. */
const orderedEntries = (
  v: unknown,
  order: readonly string[],
): [string, unknown][] => {
  const o = asRecord(v);
  if (o === null) return [];
  const rank = (k: string) =>
    order.includes(k) ? order.indexOf(k) : order.length;
  return Object.entries(o).sort(
    ([a], [b]) => rank(a) - rank(b) || a.localeCompare(b),
  );
};

function parseTaste(reply: unknown): TasteView {
  const v = asRecord(reply);
  if (v === null) return EMPTY_TASTE;
  const profiles = (Array.isArray(v.profiles) ? v.profiles : []).flatMap(
    (p) => {
      const e = asRecord(p);
      if (e === null || typeof e.id !== "string" || typeof e.name !== "string")
        return [];
      return [{ id: e.id, name: e.name }];
    },
  );
  const active = asRecord(v.active);
  const stats = asRecord(active?.stats);
  const velocity = orderedEntries(stats?.velocity, TASTE_ROLE_ORDER).flatMap(
    ([role, x]) => {
      const s = parseVel(x);
      return s === null ? [] : [{ role, stats: s }];
    },
  );
  const kept = asRecord(stats?.dice_kept) ?? {};
  const discarded = asRecord(stats?.dice_discarded) ?? {};
  const dice = orderedEntries(
    { ...kept, ...discarded },
    TASTE_FOCI_ORDER,
  ).flatMap(([focus]) => {
    const k = parseMean(kept[focus]);
    const d = parseMean(discarded[focus]);
    if (k === null && d === null) return [];
    return [{ focus, kept: k?.n ?? 0, discarded: d?.n ?? 0 }];
  });
  const notes = Array.isArray(active?.notes)
    ? active.notes.filter((n): n is string => typeof n === "string")
    : [];
  return {
    activeId: typeof active?.id === "string" ? active.id : null,
    profiles,
    tempo: topTempo(stats?.tempo_hist),
    swing: parseMean(stats?.swing),
    velocity,
    dice,
    notes,
  };
}

export default function TasteSection(props: {
  transport: Transport;
  open: Accessor<boolean>;
}) {
  const [view, setView] = createSignal<TasteView>(EMPTY_TASTE);
  const [noteDraft, setNoteDraft] = createSignal("");
  const [editingNote, setEditingNote] = createSignal<number | null>(null);
  const [editDraft, setEditDraft] = createSignal("");
  const [exportPath, setExportPath] = createSignal("");
  const [importPath, setImportPath] = createSignal("");
  // The inline path fields stay folded away behind the Export…/Import…
  // buttons — they only open where the native dialog can't (no Tauri)
  // or when the dialog plugin is dead.
  const [exportFieldOpen, setExportFieldOpen] = createSignal(false);
  const [importFieldOpen, setImportFieldOpen] = createSignal(false);
  const [error, setError] = createSignal<UiError | null>(null);
  const [exportMsg, setExportMsg] = createSignal<{
    ok: boolean;
    text: string;
    detail?: string;
  } | null>(null);
  const [importMsg, setImportMsg] = createSignal<{
    ok: boolean;
    text: string;
    detail?: string;
  } | null>(null);

  const refresh = () => {
    props.transport.query({ query: "get_taste", args: {} }).then(
      (value) => setView(parseTaste(value)),
      () => {
        // Keep the last good view on transport failure.
      },
    );
  };

  createEffect(() => {
    if (props.open()) refresh();
  });
  onCleanup(
    props.transport.onChange(() => {
      if (props.open()) refresh();
    }),
  );

  const pickProfile = (id: string) => {
    if (id === view().activeId) return;
    props.transport
      .dispatch({ cmd: "set_active_taste", args: { profile_id: id } })
      .then((r) => {
        if (r.ok) {
          cancelEdit();
          setError(null);
          refresh();
        } else {
          setError(uiError("switch the taste profile", r.error));
        }
      });
  };

  const addNote = () => {
    const text = noteDraft().trim();
    if (text === "") return;
    props.transport
      .dispatch({ cmd: "add_taste_note", args: { text } })
      .then((r) => {
        if (r.ok) {
          setNoteDraft("");
          setError(null);
          refresh();
        } else {
          setError(uiError("add the note", r.error));
        }
      });
  };

  const removeNote = (index: number) => {
    props.transport
      .dispatch({ cmd: "remove_taste_note", args: { index } })
      .then((r) => {
        if (r.ok) {
          cancelEdit();
          setError(null);
          refresh();
        } else {
          setError(uiError("remove the note", r.error));
        }
      });
  };

  const startEdit = (index: number) => {
    setEditingNote(index);
    setEditDraft(view().notes[index] ?? "");
  };

  const cancelEdit = () => {
    setEditingNote(null);
    setEditDraft("");
  };

  const saveEdit = () => {
    const index = editingNote();
    if (index === null) return;
    const text = editDraft().trim();
    if (text === "") return;
    // An unchanged save just folds the field back — nothing to send.
    if (text === view().notes[index]) {
      cancelEdit();
      return;
    }
    props.transport
      .dispatch({ cmd: "edit_taste_note", args: { index, text } })
      .then((r) => {
        if (r.ok) {
          cancelEdit();
          setError(null);
          refresh();
        } else {
          setError(uiError("edit the note", r.error));
        }
      });
  };

  const doExport = (path: string) => {
    props.transport
      .dispatch({ cmd: "export_taste", args: { path } })
      .then((r) => {
        if (r.ok) {
          setExportMsg({ ok: true, text: "Exported" });
        } else {
          const ue = uiError("export the taste profile", r.error);
          setExportMsg({ ok: false, text: ue.text, detail: ue.detail });
        }
      });
  };

  /** The Export… button: the native save dialog in Tauri, the docked
   * inline path field everywhere else. */
  const onExportClick = () => {
    const name = view().profiles.find((p) => p.id === view().activeId)?.name;
    pickSavePath(`${name ?? "my-taste"}.taste`).then(
      (path) => {
        if (path === "no-dialog") {
          setExportFieldOpen((v) => !v);
          return;
        }
        if (path !== null) doExport(path);
      },
      // A dead dialog plugin still leaves the inline field.
      () => setExportFieldOpen(true),
    );
  };

  const doImport = (path: string) => {
    props.transport
      .dispatch({ cmd: "import_taste", args: { path } })
      .then((r) => {
        if (r.ok) {
          const v = asRecord(r.value);
          setImportMsg({
            ok: true,
            text: `Imported ${typeof v?.name === "string" ? v.name : "profile"}`,
          });
          refresh();
        } else {
          const ue = uiError("import the taste profile", r.error);
          setImportMsg({ ok: false, text: ue.text, detail: ue.detail });
        }
      });
  };

  /** The Import… button: the native .taste picker in Tauri, the
   * docked inline path field everywhere else. */
  const onImportClick = () => {
    pickPaths("taste").then(
      (r) => {
        if (r === "no-dialog") {
          setImportFieldOpen((v) => !v);
          return;
        }
        const first = r[0];
        if (first !== undefined) doImport(first);
      },
      // A dead dialog plugin still leaves the inline field.
      () => setImportFieldOpen(true),
    );
  };

  /** Anything learned at all — gates the "no taste yet" hint only; the
   * tempo/swing rows always render (with "—") so the stats testids are
   * stable regardless of profile state. */
  const hasStats = () => {
    const v = view();
    return (
      v.tempo !== null ||
      (v.swing !== null && v.swing.n > 0) ||
      v.velocity.length > 0 ||
      v.dice.length > 0
    );
  };

  const tempoText = () => (view().tempo !== null ? `${view().tempo} bpm` : "—");
  const swingText = () => {
    const s = view().swing;
    return s !== null && s.n > 0 ? `${s.mean.toFixed(2)} (n=${s.n})` : "—";
  };

  return (
    <span class="taste-section" data-testid="taste-section">
      <span class="region-label">Taste</span>
      <label class="settings-field">
        Profile
        <select
          data-testid="taste-profile-select"
          title="Which taste profile the agent and Dice lean on by default."
          onChange={(e) => pickProfile(e.currentTarget.value)}
        >
          <For each={view().profiles}>
            {(p) => (
              <option value={p.id} selected={p.id === view().activeId}>
                {p.name}
              </option>
            )}
          </For>
        </select>
      </label>
      <span class="settings-note">
        Tempo: <span data-testid="taste-tempo">{tempoText()}</span>
      </span>
      <span class="settings-note">
        Swing: <span data-testid="taste-swing-mean">{swingText()}</span>
      </span>
      <For each={view().velocity}>
        {(r) => (
          <span class="settings-note" data-testid={`taste-velocity-${r.role}`}>
            {r.role}: mean {r.stats.mean.toFixed(1)}, {r.stats.min}–
            {r.stats.max}
          </span>
        )}
      </For>
      <For each={view().dice}>
        {(r) => (
          <span class="settings-note" data-testid={`taste-dice-${r.focus}`}>
            {r.focus}: kept {r.kept}, discarded {r.discarded}
          </span>
        )}
      </For>
      <Show when={!hasStats()}>
        <p class="settings-note" data-testid="taste-stats-empty">
          No taste learned yet — keep some alternatives
        </p>
      </Show>
      <Show when={view().notes.length > 0}>
        <ul class="taste-notes">
          <For each={view().notes}>
            {(note, i) => (
              <li class="settings-note">
                <Show
                  when={editingNote() === i()}
                  fallback={
                    <>
                      {note}
                      <button
                        type="button"
                        data-testid={`taste-note-edit-${i()}`}
                        aria-label={`Edit note ${i() + 1}`}
                        title="Edit this note."
                        onClick={() => startEdit(i())}
                      >
                        Edit
                      </button>
                      <button
                        type="button"
                        data-testid={`taste-note-remove-${i()}`}
                        title="Remove this note from the active taste profile."
                        onClick={() => removeNote(i())}
                      >
                        Remove
                      </button>
                    </>
                  }
                >
                  <input
                    data-testid={`taste-note-edit-input-${i()}`}
                    type="text"
                    aria-label={`Note ${i() + 1} text`}
                    title="Edit this taste note — Enter saves, Escape cancels."
                    value={editDraft()}
                    // The ref runs before the Show inserts the
                    // input — focus on a detached element is a
                    // no-op, so it waits a microtask.
                    ref={(el) => {
                      queueMicrotask(() => {
                        el.focus();
                        el.select();
                      });
                    }}
                    onInput={(e) => setEditDraft(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") saveEdit();
                      if (e.key === "Escape") cancelEdit();
                    }}
                  />
                  <button
                    type="button"
                    data-testid={`taste-note-save-${i()}`}
                    title="Save the edited note."
                    disabled={editDraft().trim() === ""}
                    onClick={saveEdit}
                  >
                    Save
                  </button>
                  <button
                    type="button"
                    data-testid={`taste-note-cancel-${i()}`}
                    title="Discard the edit."
                    onClick={cancelEdit}
                  >
                    Cancel
                  </button>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <span class="settings-row">
        <input
          data-testid="taste-note-input"
          type="text"
          placeholder="e.g. hats ~60% velocity"
          title="A short taste note for the active profile — the agent reads these."
          value={noteDraft()}
          onInput={(e) => setNoteDraft(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") addNote();
          }}
        />
        <button
          type="button"
          data-testid="taste-note-add"
          title="Add this note to the active taste profile."
          onClick={addNote}
        >
          Add note
        </button>
      </span>
      <span class="settings-row">
        <button
          type="button"
          data-testid="taste-export-pick"
          title="Save the active taste profile as a .taste file — notes and names are anonymized."
          onClick={onExportClick}
        >
          <Download />
          Export…
        </button>
        <button
          type="button"
          data-testid="taste-import-pick"
          title="Pick a .taste file to add as a new profile — it is added but not activated."
          onClick={onImportClick}
        >
          <Upload />
          Import…
        </button>
      </span>
      <Show when={exportFieldOpen()}>
        <span class="settings-row">
          <input
            data-testid="taste-export-path"
            type="text"
            placeholder="/path/to/my.taste"
            title="Where to write the .taste file — the path must end in .taste."
            value={exportPath()}
            onInput={(e) => setExportPath(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") doExport(exportPath().trim());
            }}
          />
          <button
            type="button"
            data-testid="taste-export"
            title="Export the active taste profile to a .taste file — notes and names are anonymized."
            onClick={() => doExport(exportPath().trim())}
          >
            Export
          </button>
        </span>
      </Show>
      <Show when={exportMsg()}>
        {(m) => (
          <p
            data-testid="taste-export-status"
            class={m().ok ? "settings-note" : "field-error"}
            role={m().ok ? "status" : "alert"}
            title={m().ok ? undefined : m().detail}
          >
            {m().text}
          </p>
        )}
      </Show>
      <Show when={importFieldOpen()}>
        <span class="settings-row">
          <input
            data-testid="taste-import-path"
            type="text"
            placeholder="/path/to/shared.taste"
            title="Path of an existing .taste file to add to your profiles."
            value={importPath()}
            onInput={(e) => setImportPath(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") doImport(importPath().trim());
            }}
          />
          <button
            type="button"
            data-testid="taste-import"
            title="Import a .taste file as a new profile — it is added but not activated."
            onClick={() => doImport(importPath().trim())}
          >
            Import
          </button>
        </span>
      </Show>
      <Show when={importMsg()}>
        {(m) => (
          <p
            data-testid="taste-import-status"
            class={m().ok ? "settings-note" : "field-error"}
            role={m().ok ? "status" : "alert"}
            title={m().ok ? undefined : m().detail}
          >
            {m().text}
          </p>
        )}
      </Show>
      <Show when={error()}>
        <p
          class="field-error"
          data-testid="taste-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
    </span>
  );
}
