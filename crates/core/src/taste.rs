//! Taste memory: learned preference profiles (docs/product.md §6.17,
//! docs/architecture.md "Taste profile").
//!
//! A [`TasteProfile`] aggregates what the user *keeps* — a tempo
//! histogram, a swing mean, per-role velocity ranges, kept-vs-discarded
//! dice parameters, favored-sound embedding centroids and mix offsets —
//! plus short free-text notes. All [`TasteStats`] updates are pure and
//! incremental (running means; nothing reads or writes).
//!
//! [`TasteStore`] holds every loaded profile plus which one is active:
//! file-backed in the app data dir (`<id>.json` + `active.txt`), or
//! fully in-memory for tests and headless use. Writes are atomic
//! (`<id>.json.tmp` then rename).
//!
//! [`parse_profile`] and [`export_json`] are the untrusted `.taste`
//! boundary: parse never panics and sanitizes aggressively (truncates
//! oversized strings/maps, drops non-finite numbers and malformed
//! entries); export contains only profile fields — never paths, file
//! names, or peer ids.
//!
//! Role-keyed stats use the role wire strings (`"drums"`, `"bass"`, … —
//! the same strings `set_track_role` accepts, [`TrackRole::as_str`]) as
//! plain JSON map keys.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::CoreError;
use crate::model::TrackRole;

/// Maximum notes a profile carries (imports are truncated to this).
pub const TASTE_NOTES_MAX: usize = 64;
/// Maximum characters per note (imports are truncated to this).
pub const TASTE_NOTE_MAX_CHARS: usize = 280;
/// Maximum profile name length in characters (imports are truncated to
/// this; an empty name becomes `"Imported taste"`).
pub const TASTE_NAME_MAX_CHARS: usize = 64;
/// Maximum entries per stats map (imports are truncated to this).
pub const TASTE_MAP_ENTRIES_MAX: usize = 64;
/// Maximum centroid vector length (imports drop longer vectors).
pub const TASTE_CENTROID_LEN_MAX: usize = 1024;
/// The `focus` values `dice` accepts — the only keys `dice_kept` /
/// `dice_discarded` ever hold.
pub const DICE_FOCI: &[&str] = &["rhythm", "pitch", "velocity", "all"];
/// Maximum `.taste` file size `import_taste` reads (1 MiB). Files are
/// untrusted — the cap is checked on metadata before the file is
/// touched, so a huge or growing file is rejected up front.
pub const TASTE_FILE_MAX_BYTES: u64 = 1024 * 1024;

const ACTIVE_FILE: &str = "active.txt";
const DEFAULT_PROFILE_NAME: &str = "My taste";
const IMPORTED_PROFILE_NAME: &str = "Imported taste";
const PROFILE_ID_MAX_CHARS: usize = 40;

/// An incrementally-updated mean: `n` samples folded in so far and
/// their running `mean`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct RunningMean {
    /// Samples folded in so far.
    pub n: u64,
    /// Mean of all samples.
    pub mean: f64,
}

impl RunningMean {
    /// Folds one sample into the mean: `mean += (x - mean) / n`.
    fn push(&mut self, x: f64) {
        self.n += 1;
        self.mean += (x - self.mean) / self.n as f64;
    }
}

/// Velocity statistics for one track role (velocities on the 0–127
/// scale, the same numbers a user reads in the note editor).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VelStats {
    /// Velocities folded in so far.
    pub n: u64,
    /// Lowest velocity seen.
    pub min: u8,
    /// Highest velocity seen.
    pub max: u8,
    /// Running mean velocity.
    pub mean: f64,
}

/// Running mean of a fixed-length embedding vector (CLAP 512-d): the
/// centroid of the sounds the user favors for a role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct Centroid {
    /// Vectors folded in so far.
    pub n: u64,
    /// Per-component mean.
    pub v: Vec<f32>,
}

/// The learned statistics of a taste profile. Every field is a running
/// aggregate updated by the `record_*` methods; all are pure — no I/O,
/// no panics, non-finite or mismatched input is ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct TasteStats {
    /// Tempo histogram: bpm rounded to an integer → project count.
    #[serde(default)]
    pub tempo_hist: BTreeMap<u16, u32>,
    /// Running mean of the swing values the user keeps (0–1).
    #[serde(default)]
    pub swing: RunningMean,
    /// Velocity stats per role, keyed by role wire string.
    #[serde(default)]
    pub velocity: BTreeMap<String, VelStats>,
    /// Mean `strength` of dice rolls the user kept, per focus
    /// (`"rhythm"` | `"pitch"` | `"velocity"` | `"all"`).
    #[serde(default)]
    pub dice_kept: BTreeMap<String, RunningMean>,
    /// Mean `strength` of dice rolls the user discarded, per focus.
    #[serde(default)]
    pub dice_discarded: BTreeMap<String, RunningMean>,
    /// Favored-sound embedding centroids per role (CLAP 512-d).
    #[serde(default)]
    pub sound_centroids: BTreeMap<String, Centroid>,
    /// Running mean of mix level offsets per role, in dB.
    #[serde(default)]
    pub mix_offsets_db: BTreeMap<String, RunningMean>,
}

impl TasteStats {
    /// Folds one project tempo (bpm) into the histogram, rounded to an
    /// integer bucket. Non-finite input is ignored.
    pub fn record_tempo(&mut self, bpm: f64) {
        if !bpm.is_finite() {
            return;
        }
        let bucket = bpm.round() as u16;
        let count = self.tempo_hist.entry(bucket).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Folds one kept swing value (0–1). Non-finite input is ignored.
    pub fn record_swing(&mut self, swing: f64) {
        if swing.is_finite() {
            self.swing.push(swing);
        }
    }

    /// Folds note velocities (0–127 scale) into the role's stats.
    /// An empty slice is a no-op.
    pub fn record_velocities(&mut self, role: TrackRole, vels: &[u8]) {
        if vels.is_empty() {
            return;
        }
        let e = self
            .velocity
            .entry(role.as_str().to_string())
            .or_insert(VelStats {
                n: 0,
                min: u8::MAX,
                max: u8::MIN,
                mean: 0.0,
            });
        for &v in vels {
            e.n += 1;
            e.min = e.min.min(v);
            e.max = e.max.max(v);
            e.mean += (f64::from(v) - e.mean) / e.n as f64;
        }
    }

    /// Folds the `strength` (0–1) of a dice roll the user kept
    /// (`kept = true`) or discarded. Focus must be one of
    /// [`DICE_FOCI`]; unknown foci and non-finite strengths are
    /// ignored.
    pub fn record_dice(&mut self, kept: bool, focus: &str, strength: f64) {
        if !strength.is_finite() || !DICE_FOCI.contains(&focus) {
            return;
        }
        let map = if kept {
            &mut self.dice_kept
        } else {
            &mut self.dice_discarded
        };
        map.entry(focus.to_string()).or_default().push(strength);
    }

    /// Folds one embedding vector into the role's sound centroid. The
    /// first vector sets the dimension; later vectors of a different
    /// length, longer than [`TASTE_CENTROID_LEN_MAX`], or containing
    /// non-finite values are ignored — never a panic.
    pub fn record_sound(&mut self, role: TrackRole, v: &[f32]) {
        if v.is_empty() || v.len() > TASTE_CENTROID_LEN_MAX || v.iter().any(|x| !x.is_finite()) {
            return;
        }
        let key = role.as_str();
        match self.sound_centroids.get_mut(key) {
            Some(c) if c.v.len() == v.len() => {
                c.n += 1;
                let n = c.n as f32;
                for (a, x) in c.v.iter_mut().zip(v) {
                    *a += (*x - *a) / n;
                }
            }
            Some(_) => {}
            None => {
                self.sound_centroids.insert(
                    key.to_string(),
                    Centroid {
                        n: 1,
                        v: v.to_vec(),
                    },
                );
            }
        }
    }

    /// Folds one mix level offset in dB. Non-finite input is ignored.
    pub fn record_mix_offset(&mut self, role: TrackRole, db: f64) {
        if db.is_finite() {
            self.mix_offsets_db
                .entry(role.as_str().to_string())
                .or_default()
                .push(db);
        }
    }
}

/// A learned taste profile: an id, a display name, running stats, and
/// short free-text notes (docs/product.md §6.17). Exported as `.taste`
/// JSON via [`export_json`]; the file contains nothing but these
/// fields — no paths, file names, or peer ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TasteProfile {
    /// Unique id (`"tp"` + 12 hex chars; random, never a peer id).
    pub id: String,
    /// Display name (≤ [`TASTE_NAME_MAX_CHARS`] chars).
    pub name: String,
    /// Incrementally-updated statistics.
    #[serde(default)]
    pub stats: TasteStats,
    /// Short free-text notes written by the user or the agent
    /// (≤ [`TASTE_NOTES_MAX`] entries, ≤ [`TASTE_NOTE_MAX_CHARS`]
    /// chars each).
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Every profile the store knows, plus which is active. File-backed
/// stores live in a dir holding one `<id>.json` per profile and an
/// `active.txt` with the active id; [`TasteStore::in_memory`] never
/// touches the disk. The store always holds at least one profile.
#[derive(Debug)]
pub struct TasteStore {
    /// `Some(dir)` for file-backed stores, `None` for in-memory.
    dir: Option<PathBuf>,
    /// All profiles by id.
    profiles: BTreeMap<String, TasteProfile>,
    /// The active profile's id; always a key of `profiles`.
    active: String,
}

impl TasteStore {
    /// An in-memory store holding one empty profile named "My taste".
    /// Never touches the disk.
    pub fn in_memory() -> Self {
        let p = TasteProfile {
            id: fresh_id(),
            name: DEFAULT_PROFILE_NAME.to_string(),
            stats: TasteStats::default(),
            notes: Vec::new(),
        };
        let active = p.id.clone();
        Self {
            dir: None,
            profiles: BTreeMap::from([(active.clone(), p)]),
            active,
        }
    }

    /// Opens the store dir, creating it if needed: loads every
    /// `<id>.json` (corrupt files are skipped, never fatal) and the
    /// `active.txt` id. If nothing loads, a default "My taste" profile
    /// is created and saved. Fails only on dir-level I/O errors.
    pub fn open(dir: PathBuf) -> Result<Self, CoreError> {
        fs::create_dir_all(&dir).map_err(|e| {
            CoreError::new(
                "io",
                format!("cannot create taste dir \"{}\": {e}", dir.display()),
            )
        })?;
        let mut profiles: BTreeMap<String, TasteProfile> = BTreeMap::new();
        let entries = fs::read_dir(&dir).map_err(|e| {
            CoreError::new(
                "io",
                format!("cannot read taste dir \"{}\": {e}", dir.display()),
            )
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(json) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut p) = parse_profile(&json) else {
                continue;
            };
            if profiles.contains_key(&p.id) {
                p.id = fresh_id();
            }
            profiles.insert(p.id.clone(), p);
        }
        if profiles.is_empty() {
            let p = TasteProfile {
                id: fresh_id(),
                name: DEFAULT_PROFILE_NAME.to_string(),
                stats: TasteStats::default(),
                notes: Vec::new(),
            };
            write_profile(&dir, &p)?;
            write_atomic(&dir.join(ACTIVE_FILE), p.id.as_bytes())?;
            let active = p.id.clone();
            return Ok(Self {
                dir: Some(dir),
                profiles: BTreeMap::from([(active.clone(), p)]),
                active,
            });
        }
        let saved = fs::read_to_string(dir.join(ACTIVE_FILE))
            .ok()
            .map(|s| s.trim().to_string());
        let active = saved
            .filter(|id| profiles.contains_key(id))
            .or_else(|| profiles.keys().next().cloned())
            .unwrap_or_default();
        Ok(Self {
            dir: Some(dir),
            profiles,
            active,
        })
    }

    /// The active profile.
    pub fn active(&self) -> &TasteProfile {
        self.profiles
            .get(&self.active)
            .expect("active id always resolves to a profile")
    }

    /// The active profile, mutably. For a file-backed store, call
    /// [`TasteStore::save_active`] afterwards to persist the change.
    pub fn active_mut(&mut self) -> &mut TasteProfile {
        self.profiles
            .get_mut(&self.active)
            .expect("active id always resolves to a profile")
    }

    /// `(id, name)` of every profile, sorted by id.
    pub fn list(&self) -> Vec<(String, String)> {
        self.profiles
            .values()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect()
    }

    /// Makes `id` the active profile and, for a file-backed store,
    /// persists `active.txt`. Unknown id → `invalid_args` listing the
    /// valid profile ids.
    pub fn set_active(&mut self, id: &str) -> Result<(), CoreError> {
        if !self.profiles.contains_key(id) {
            let valid: Vec<&str> = self.profiles.keys().map(String::as_str).collect();
            return Err(CoreError::new(
                "invalid_args",
                format!(
                    "unknown taste profile id \"{id}\". Valid profile ids: {}. \
                     Example: {{\"profile_id\":\"{}\"}}",
                    valid.join(", "),
                    valid.first().copied().unwrap_or_default()
                ),
            ));
        }
        if let Some(dir) = &self.dir {
            write_atomic(&dir.join(ACTIVE_FILE), id.as_bytes())?;
        }
        self.active = id.to_string();
        Ok(())
    }

    /// Inserts a profile (e.g. an imported one). If its id is empty or
    /// already taken it gets a fresh id; the final id is returned. The
    /// profile is persisted when the store is file-backed. Does not
    /// change the active profile — call [`TasteStore::set_active`] for
    /// that.
    pub fn insert(&mut self, mut p: TasteProfile) -> Result<String, CoreError> {
        while p.id.is_empty() || self.profiles.contains_key(&p.id) {
            p.id = fresh_id();
        }
        if let Some(dir) = &self.dir {
            write_profile(dir, &p)?;
        }
        let id = p.id.clone();
        self.profiles.insert(id.clone(), p);
        Ok(id)
    }

    /// Writes the active profile's `<id>.json` atomically. No-op for
    /// in-memory stores.
    pub fn save_active(&self) -> Result<(), CoreError> {
        if let Some(dir) = &self.dir {
            write_profile(dir, self.active())?;
        }
        Ok(())
    }
}

/// Pretty-prints a profile as `.taste` JSON for the export boundary.
/// The output contains only profile fields with
/// [`redact_for_export`] applied — never paths, file names, or peer
/// ids. (The file-backed store serializes verbatim instead, see
/// [`write_profile`]: notes are the user's own text and must not be
/// mangled on disk.)
///
/// `known` carries the local words an export must never leak: the
/// caller passes the audio-file stems, library-folder names and peer
/// ids the `Core` knows — stems filtered through
/// [`stem_is_sensitive`], peer ids verbatim at any length.
pub fn export_json(p: &TasteProfile, known: &[String]) -> String {
    let mut p = p.clone();
    redact_for_export(&mut p, known);
    serde_json::to_string_pretty(&p).unwrap_or_else(|_| "{}".to_string())
}

/// Redacts path, file-name and id tokens in `name` and `notes`, for
/// the `.taste` export boundary only — the stored profile keeps the
/// full text (call this on a clone made for export).
///
/// A whitespace-separated token becomes `"[file]"` when it contains
/// `'/'` or `'\'` (a path) or ends in `.<2–4 alphanumerics with at
/// least one letter>` (a file name like `kick.wav`; a bare number
/// like `3.14` is not redacted). Inside a token, every run of ≥16
/// ASCII hex chars — which covers all-digit runs, so a Loro u64 peer
/// id (up to 20 digits) or an iroh endpoint id (64 hex) — becomes
/// `"[id]"`, even glued to punctuation (`peer:1844…` → `peer:[id]`,
/// `(abcd…,` → `([id],`). Before that, every `known` string found in
/// the text on word boundaries (bounded by the text's edges or a
/// non-`[0-9A-Za-z_]` char, ASCII case-insensitive — never a
/// substring of a longer word) is replaced by `"[id]"` when it is
/// all hex digits, `"[file]"` otherwise. `known` entries are used
/// verbatim: callers filter file stems through [`stem_is_sensitive`]
/// but pass peer ids at any length. Ids are random and stats carry
/// no strings, so nothing else in the export can leak a path, a
/// file name, or a peer id.
pub fn redact_for_export(p: &mut TasteProfile, known: &[String]) {
    p.name = redact_text(&p.name, known);
    for note in &mut p.notes {
        *note = redact_text(note, known);
    }
}

/// Whether a file stem or folder name is distinctive enough to hide
/// at the export boundary: at least 4 chars AND either containing a
/// digit, `'_'` or `'-'`, or at least 8 chars. Short plain words
/// (`kick`, `amen`, `vocals`, `samples`) stay — they are ordinary
/// vocabulary an exported note should be allowed to say — while
/// stems like `secret_kick_sample`, `kick_01`, `amen-break` or
/// `deepkick808` are unique enough that keeping them would name the
/// user's files.
pub fn stem_is_sensitive(stem: &str) -> bool {
    let n = stem.chars().count();
    n >= 4
        && (n >= 8
            || stem
                .chars()
                .any(|c| c.is_ascii_digit() || c == '_' || c == '-'))
}

fn redact_text(s: &str, known: &[String]) -> String {
    // Known strings match on the whole text first: a stem may hold spaces.
    redact_known(s, known)
        .split_whitespace()
        .map(|tok| {
            if tok.contains('/') || tok.contains('\\') || looks_like_filename(tok) {
                "[file]".to_string()
            } else {
                redact_id_runs(tok)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Replaces every run of ≥16 ASCII hex chars inside a token with
/// `[id]` — in place, so ids glued to punctuation still redact
/// (`peer:1844…` → `peer:[id]`). All-digit runs are hex runs too, so
/// a Loro u64 peer id (up to 20 digits) and an iroh endpoint id (64
/// lowercase hex) are both caught; ≥16 chars made only of `a–f`
/// letters are a rare, acceptable casualty. Byte-safe: non-ASCII
/// chars are never hex digits, so they simply bound a run. Shorter
/// runs — tempos, percentages, `16ths`, `deadbeef-style` — are left
/// alone.
fn redact_id_runs(tok: &str) -> String {
    // Bytes here equal chars: only ASCII hex digits join a run.
    if tok.len() < 16 {
        return tok.to_string();
    }
    let mut out = String::with_capacity(tok.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.len() >= 16 {
            out.push_str("[id]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in tok.chars() {
        if c.is_ascii_hexdigit() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Replaces every `known` string found inside `tok` on word
/// boundaries — bounded by the text's edges or a
/// non-`[0-9A-Za-z_]` character, ASCII case-insensitive — with
/// `"[id]"` when the match is all ASCII hex digits (a peer id),
/// `"[file]"` otherwise (a file stem or folder name). Never a
/// substring of a longer word: `x_secret_kick_sample` stays (the
/// `_` makes it one word), while `secret_kick_sample,` and
/// `(the_secret)` redact.
fn redact_known(tok: &str, known: &[String]) -> String {
    let mut needles: Vec<&str> = known
        .iter()
        .map(String::as_str)
        .filter(|k| !k.is_empty())
        .collect();
    if needles.is_empty() {
        return tok.to_string();
    }
    // Longest first so overlapping stems resolve deterministically.
    needles.sort_by_key(|k| std::cmp::Reverse(k.len()));
    needles.dedup();
    let word_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(tok.len());
    let mut i = 0;
    // `i` only ever advances over a whole char or a match whose end
    // `str::get` proved a boundary, so `tok[..i]`/`tok[i..]` never
    // slice mid-char.
    while i < tok.len() {
        let hit = needles.iter().find(|k| {
            tok.get(i..i + k.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(k))
                && tok[..i].chars().next_back().is_none_or(|c| !word_char(c))
                && tok[i + k.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !word_char(c))
        });
        if let Some(k) = hit {
            out.push_str(if k.bytes().all(|b| b.is_ascii_hexdigit()) {
                "[id]"
            } else {
                "[file]"
            });
            i += k.len();
        } else {
            let c = tok[i..].chars().next().expect("i < tok.len()");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// `name.ext` where `ext` is 2–4 ASCII alphanumerics including at
/// least one letter: `kick.wav`, `amen.AIF` — trailing punctuation
/// (`kick.mp3,`) is ignored so a comma after a file name still
/// redacts. Numbers like `3.14` and dotted abbreviations without a
/// letter in the tail are kept.
fn looks_like_filename(tok: &str) -> bool {
    let tok = tok.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    let Some(dot) = tok.rfind('.') else {
        return false;
    };
    let ext = &tok[dot + 1..];
    (2..=4).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && ext.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Parses an untrusted `.taste` JSON document into a [`TasteProfile`].
/// Never panics: non-JSON input and a non-object root are an
/// `invalid_args` error; over-long strings are truncated, oversized
/// maps are capped at [`TASTE_MAP_ENTRIES_MAX`] entries, malformed or
/// non-finite entries are dropped, and a missing/dirty id is replaced
/// with a fresh one. A missing or empty name becomes
/// `"Imported taste"`.
pub fn parse_profile(json: &str) -> Result<TasteProfile, CoreError> {
    let v: Value = serde_json::from_str(json).map_err(|e| {
        CoreError::new(
            "invalid_args",
            format!(
                "not a valid .taste file: {e}. Expected a JSON object like \
                 {{\"name\":\"My taste\",\"stats\":{{\"swing\":{{\"n\":0,\"mean\":0}}}},\"notes\":[]}}"
            ),
        )
    })?;
    let Some(obj) = v.as_object() else {
        return Err(CoreError::new(
            "invalid_args",
            format!(
                "not a valid .taste file: root must be a JSON object, got {}",
                kind_str(&v)
            ),
        ));
    };
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .and_then(clean_id)
        .unwrap_or_else(fresh_id);
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(|s| truncate_chars(s.trim(), TASTE_NAME_MAX_CHARS))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| IMPORTED_PROFILE_NAME.to_string());
    let notes = obj
        .get("notes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(TASTE_NOTES_MAX)
                .map(|s| truncate_chars(s, TASTE_NOTE_MAX_CHARS))
                .collect()
        })
        .unwrap_or_default();
    let stats = obj.get("stats").map(parse_stats).unwrap_or_default();
    Ok(TasteProfile {
        id,
        name,
        stats,
        notes,
    })
}

/// A fresh random profile id: `"tp"` + the first 12 hex chars of a
/// blake3 hash over (time nanos, process id, a static counter). Random,
/// never a peer id, and safe as a `<id>.json` filename.
fn fresh_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h = blake3::Hasher::new();
    h.update(&nanos.to_le_bytes());
    h.update(&std::process::id().to_le_bytes());
    h.update(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    let hex = h.finalize().to_hex();
    format!("tp{}", &hex[..12])
}

/// An imported id is kept only if it is filename-safe: non-empty,
/// short, and made of `[a-zA-Z0-9_-]` only. Anything else (path
/// separators, dots, length) gets a fresh id instead.
fn clean_id(s: &str) -> Option<String> {
    let s = s.trim();
    if !s.is_empty()
        && s.len() <= PROFILE_ID_MAX_CHARS
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(s.to_string())
    } else {
        None
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn kind_str(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn parse_stats(v: &Value) -> TasteStats {
    let mut st = TasteStats::default();
    let Some(obj) = v.as_object() else {
        return st;
    };
    st.tempo_hist = parse_tempo_hist(obj.get("tempo_hist"));
    st.swing = obj
        .get("swing")
        .and_then(parse_running_mean)
        .unwrap_or_default();
    st.velocity = parse_role_map(obj.get("velocity"), parse_vel_stats);
    st.dice_kept = parse_focus_map(obj.get("dice_kept"));
    st.dice_discarded = parse_focus_map(obj.get("dice_discarded"));
    st.sound_centroids = parse_role_map(obj.get("sound_centroids"), parse_centroid);
    st.mix_offsets_db = parse_role_map(obj.get("mix_offsets_db"), parse_running_mean);
    st
}

fn parse_running_mean(v: &Value) -> Option<RunningMean> {
    let n = v.get("n")?.as_u64()?;
    let mean = v.get("mean")?.as_f64()?;
    if !mean.is_finite() {
        return None;
    }
    Some(RunningMean { n, mean })
}

/// `{"120": 3, ...}` → `BTreeMap<u16, u32>`; keys that do not parse to
/// a non-negative number and non-integer values are dropped.
fn parse_tempo_hist(v: Option<&Value>) -> BTreeMap<u16, u32> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.and_then(Value::as_object) {
        for (k, val) in obj.iter().take(TASTE_MAP_ENTRIES_MAX) {
            let bucket = k.parse::<u16>().ok().or_else(|| {
                k.parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f.round() as u16)
            });
            let (Some(bucket), Some(n)) = (bucket, val.as_u64()) else {
                continue;
            };
            out.insert(bucket, n.min(u64::from(u32::MAX)) as u32);
        }
    }
    out
}

/// A stats object keyed by role wire strings; unknown roles and
/// malformed values are dropped.
fn parse_role_map<T>(v: Option<&Value>, f: fn(&Value) -> Option<T>) -> BTreeMap<String, T> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.and_then(Value::as_object) {
        for (k, val) in obj.iter().take(TASTE_MAP_ENTRIES_MAX) {
            if TrackRole::parse(k).is_none() {
                continue;
            }
            if let Some(x) = f(val) {
                out.insert(k.clone(), x);
            }
        }
    }
    out
}

/// A stats object keyed by dice focus; unknown foci and malformed
/// values are dropped.
fn parse_focus_map(v: Option<&Value>) -> BTreeMap<String, RunningMean> {
    parse_obj_map(v, DICE_FOCI, parse_running_mean)
}

fn parse_obj_map(
    v: Option<&Value>,
    valid_keys: &[&str],
    f: fn(&Value) -> Option<RunningMean>,
) -> BTreeMap<String, RunningMean> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.and_then(Value::as_object) {
        for (k, val) in obj.iter().take(TASTE_MAP_ENTRIES_MAX) {
            if !valid_keys.contains(&k.as_str()) {
                continue;
            }
            if let Some(rm) = f(val) {
                out.insert(k.clone(), rm);
            }
        }
    }
    out
}

fn parse_vel_stats(v: &Value) -> Option<VelStats> {
    let n = v.get("n")?.as_u64()?;
    let min = u8::try_from(v.get("min")?.as_u64()?).ok()?;
    let max = u8::try_from(v.get("max")?.as_u64()?).ok()?;
    let mean = v.get("mean")?.as_f64()?;
    if n == 0 || min > max || !mean.is_finite() {
        return None;
    }
    Some(VelStats { n, min, max, mean })
}

fn parse_centroid(v: &Value) -> Option<Centroid> {
    let n = v.get("n")?.as_u64()?;
    let arr = v.get("v")?.as_array()?;
    if n == 0 || arr.is_empty() || arr.len() > TASTE_CENTROID_LEN_MAX {
        return None;
    }
    let mut vec = Vec::with_capacity(arr.len());
    for x in arr {
        // f64 → f32 can overflow to ±inf even when the f64 is finite;
        // the post-cast check catches both.
        let f = x.as_f64()? as f32;
        if !f.is_finite() {
            return None;
        }
        vec.push(f);
    }
    Some(Centroid { n, v: vec })
}

/// Writes the profile's `<id>.json` verbatim — NOT [`export_json`]:
/// the store keeps the full note text; redaction is only for the
/// `.taste` file a user shares.
fn write_profile(dir: &Path, p: &TasteProfile) -> Result<(), CoreError> {
    write_atomic(
        &dir.join(format!("{}.json", p.id)),
        serde_json::to_string_pretty(p)
            .unwrap_or_else(|_| "{}".to_string())
            .as_bytes(),
    )
}

/// Writes `bytes` to `target` via `<target>.tmp` + rename so a crash
/// mid-write cannot leave a half-written profile.
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let mut tmp = target.to_path_buf().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)
        .map_err(|e| CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display())))?;
    fs::rename(&tmp, target).map_err(|e| {
        CoreError::new(
            "io",
            format!(
                "cannot rename \"{}\" to \"{}\": {e}",
                tmp.display(),
                target.display()
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taste_running_means_update_incrementally() {
        let mut s = TasteStats::default();

        s.record_swing(0.5);
        s.record_swing(0.7);
        s.record_swing(f64::NAN);
        s.record_swing(f64::INFINITY);
        assert_eq!(s.swing.n, 2);
        assert!((s.swing.mean - 0.6).abs() < 1e-12);

        s.record_velocities(TrackRole::Drums, &[60, 80, 100]);
        s.record_velocities(TrackRole::Drums, &[]);
        let v = &s.velocity["drums"];
        assert_eq!((v.n, v.min, v.max), (3, 60, 100));
        assert!((v.mean - 80.0).abs() < 1e-9);

        s.record_sound(TrackRole::Bass, &[1.0, 3.0]);
        s.record_sound(TrackRole::Bass, &[3.0, 5.0]);
        s.record_sound(TrackRole::Bass, &[9.0]); // wrong length vs first vector
        s.record_sound(TrackRole::Bass, &[1.0, f32::NAN]); // non-finite
        let c = &s.sound_centroids["bass"];
        assert_eq!(c.n, 2);
        assert!((c.v[0] - 2.0).abs() < 1e-6);
        assert!((c.v[1] - 4.0).abs() < 1e-6);

        s.record_mix_offset(TrackRole::Lead, -3.0);
        s.record_mix_offset(TrackRole::Lead, -1.0);
        s.record_mix_offset(TrackRole::Lead, f64::NAN);
        let m = &s.mix_offsets_db["lead"];
        assert_eq!(m.n, 2);
        assert!((m.mean + 2.0).abs() < 1e-12);

        s.record_dice(true, "rhythm", 0.8);
        s.record_dice(false, "rhythm", 0.2);
        s.record_dice(true, "bogus", 0.5); // unknown focus ignored
        s.record_dice(true, "pitch", f64::NAN); // non-finite ignored
        assert_eq!(s.dice_kept["rhythm"].n, 1);
        assert!((s.dice_kept["rhythm"].mean - 0.8).abs() < 1e-12);
        assert_eq!(s.dice_discarded["rhythm"].n, 1);
        assert!(!s.dice_kept.contains_key("bogus"));
        assert!(!s.dice_kept.contains_key("pitch"));

        s.record_tempo(120.4);
        s.record_tempo(120.6);
        s.record_tempo(f64::NEG_INFINITY);
        assert_eq!(s.tempo_hist.get(&120), Some(&1));
        assert_eq!(s.tempo_hist.get(&121), Some(&1));
        assert_eq!(s.tempo_hist.len(), 2);
    }

    #[test]
    fn taste_store_persists_and_reloads_active() {
        let dir = tempfile::tempdir().unwrap();
        let id2;
        {
            let mut store = TasteStore::open(dir.path().to_path_buf()).unwrap();
            assert_eq!(store.active().name, "My taste");
            store.active_mut().stats.record_swing(0.65);
            store.save_active().unwrap();
            let mut p2 = store.active().clone();
            p2.id = "tpduplicate1".to_string();
            p2.name = "Rami".to_string();
            id2 = store.insert(p2).unwrap();
            store.set_active(&id2).unwrap();
        }
        let store = TasteStore::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.active().id, id2);
        assert_eq!(store.active().name, "Rami");
        assert!((store.active().stats.swing.mean - 0.65).abs() < 1e-12);
        assert_eq!(store.list().len(), 2);
        // no stray temp files left behind
        let files: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(files.iter().all(|f| !f.ends_with(".tmp")), "{files:?}");
    }

    #[test]
    fn taste_store_unknown_active_lists_valid_ids() {
        let mut store = TasteStore::in_memory();
        let valid: Vec<String> = store.list().into_iter().map(|(id, _)| id).collect();
        let err = store.set_active("nope").unwrap_err();
        assert_eq!(err.code, "invalid_args");
        assert!(err.message.contains("nope"));
        for id in &valid {
            assert!(err.message.contains(id), "message lists {id}: {err:?}");
        }
    }

    #[test]
    fn taste_parse_rejects_garbage_without_panic() {
        for bad in [
            "",
            "not json",
            "{",
            "[1,2,3]",
            "\"hi\"",
            "42",
            "null",
            "{{{{",
            "\u{1f600}",
        ] {
            let res = parse_profile(bad);
            assert!(res.is_err(), "expected error for {bad:?}");
            assert_eq!(res.unwrap_err().code, "invalid_args");
        }
        // a dir of junk loads as a fresh default store — nothing fatal
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("broken.json"), b"\xff\xfe not json").unwrap();
        fs::write(dir.path().join("also-bad.json"), "[1,2]").unwrap();
        fs::write(dir.path().join("stale.json.tmp"), "{}").unwrap();
        let store = TasteStore::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.active().name, "My taste");
    }

    #[test]
    fn taste_parse_sanitizes_oversized_fields() {
        let big_vec = (0..2000).map(|_| "0.1").collect::<Vec<_>>().join(",");
        let tempo_entries = (0..100u16)
            .map(|i| format!("\"{i}\":1"))
            .collect::<Vec<_>>()
            .join(",");
        let notes = std::iter::repeat_n("y".repeat(500), 100)
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            r#"{{"id":"tpABCDEF123456","name":"{long_name}é","notes":[{notes}],"stats":{{
                "tempo_hist":{{{tempo_entries}}},
                "swing":{{"n":3,"mean":null}},
                "velocity":{{"drums":{{"n":2,"min":60,"max":90,"mean":75}},
                    "not_a_role":{{"n":1,"min":1,"max":1,"mean":1}},
                    "bass":{{"n":1,"min":9,"max":1,"mean":5}}}},
                "dice_kept":{{"rhythm":{{"n":1,"mean":0.5}},"../../etc":{{"n":1,"mean":0.5}}}},
                "sound_centroids":{{"lead":{{"n":1,"v":[0.1,0.2]}},"vocal":{{"n":1,"v":[{big_vec}]}}}},
                "mix_offsets_db":{{"fx":{{"n":2,"mean":-2.5}},"weird":{{"n":1,"mean":0}}}}
            }}}}"#,
            long_name = "x".repeat(200),
        );
        let p = parse_profile(&json).unwrap();
        assert_eq!(p.id, "tpABCDEF123456");
        assert_eq!(p.name.chars().count(), TASTE_NAME_MAX_CHARS);
        assert_eq!(p.notes.len(), TASTE_NOTES_MAX);
        assert!(p
            .notes
            .iter()
            .all(|n| n.chars().count() == TASTE_NOTE_MAX_CHARS));
        assert_eq!(p.stats.tempo_hist.len(), TASTE_MAP_ENTRIES_MAX);
        // serde_json writes non-finite floats as null → entry dropped
        assert_eq!(p.stats.swing, RunningMean::default());
        let v = &p.stats.velocity["drums"];
        assert_eq!((v.n, v.min, v.max), (2, 60, 90));
        assert!(!p.stats.velocity.contains_key("not_a_role"));
        assert!(!p.stats.velocity.contains_key("bass")); // min > max dropped
        assert_eq!(p.stats.dice_kept.len(), 1);
        assert!(p.stats.dice_kept.contains_key("rhythm"));
        assert_eq!(p.stats.sound_centroids.len(), 1);
        assert_eq!(p.stats.sound_centroids["lead"].v.len(), 2);
        assert_eq!(p.stats.mix_offsets_db.len(), 1);
        // missing/empty/dirty names and ids get defaults
        let p = parse_profile(r#"{"id":"../../etc/evil","name":"  "}"#).unwrap();
        assert_eq!(p.name, "Imported taste");
        assert!(p.id.starts_with("tp"));
        assert!(p
            .id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == 'p' || c == 't'));
    }

    #[test]
    fn taste_import_duplicate_id_gets_fresh_id() {
        let mut store = TasteStore::in_memory();
        let original_id = store.active().id.clone();
        let dup = parse_profile(&export_json(store.active(), &[])).unwrap();
        assert_eq!(dup.id, original_id);
        let new_id = store.insert(dup).unwrap();
        assert_ne!(new_id, original_id);
        assert!(new_id.starts_with("tp"));
        assert_eq!(store.list().len(), 2);
        store.set_active(&new_id).unwrap();
        assert_eq!(store.active().id, new_id);
    }

    #[test]
    fn taste_export_has_no_path_separators() {
        let mut s = TasteStats::default();
        s.record_tempo(128.0);
        s.record_swing(0.62);
        s.record_velocities(TrackRole::Drums, &[90, 110]);
        s.record_dice(true, "rhythm", 0.7);
        s.record_dice(false, "all", 0.1);
        s.record_sound(TrackRole::Bass, &[0.1, 0.2, 0.3]);
        s.record_mix_offset(TrackRole::Lead, -2.0);
        let p = TasteProfile {
            id: fresh_id(),
            name: "Rami".to_string(),
            stats: s,
            notes: vec!["hats at ~60% velocity".to_string()],
        };
        let out = export_json(&p, &[]);
        assert!(!out.contains('/'), "{out}");
        assert!(!out.contains('\\'), "{out}");
        let back = parse_profile(&out).unwrap();
        assert_eq!(back.id, p.id);
        assert_eq!(back.stats.sound_centroids["bass"].v.len(), 3);
        assert_eq!(back.stats.dice_discarded["all"].n, 1);
        assert_eq!(back.notes, p.notes);
    }

    #[test]
    fn taste_export_redacts_paths_and_file_names() {
        let mut p = TasteProfile {
            id: fresh_id(),
            name: "from /home/ada".to_string(),
            stats: TasteStats::default(),
            notes: vec![
                "hats ~60% velocity, see /home/ada/secret_kick.wav".to_string(),
                "win path C:\\samples\\loop.wav and bare kick.mp3, keep 3.14".to_string(),
            ],
        };
        let stored = serde_json::to_string_pretty(&p).unwrap();
        assert!(stored.contains("/home/ada/secret_kick.wav"));
        let out = export_json(&p, &[]);
        assert!(!out.contains('/'), "{out}");
        assert!(!out.contains('\\'), "{out}");
        assert!(!out.contains("secret_kick"), "{out}");
        assert!(!out.contains(".wav"), "{out}");
        assert!(!out.contains("kick.mp3"), "{out}");
        assert!(out.contains("hats ~60% velocity"), "{out}");
        assert!(out.contains("3.14"), "{out}");
        // Redaction works on a clone — the source profile is untouched.
        assert_eq!(p.name, "from /home/ada");
        redact_for_export(&mut p, &[]);
        assert_eq!(p.name, "from [file]");
        let back = parse_profile(&out).unwrap();
        assert!(back.notes[0].contains("[file]"));
    }

    #[test]
    fn taste_export_redacts_ids_and_known_stems() {
        let endpoint = "0123456789abcdef".repeat(4); // 64 hex, iroh-shaped
        let peer = "18446744073709551615"; // u64 max, Loro-peer-shaped
        let mut p = TasteProfile {
            id: fresh_id(),
            name: format!("peer {peer}"),
            stats: TasteStats::default(),
            notes: vec![
                format!("endpoint {endpoint} and peer:{peer}"),
                format!("glued ({endpoint},) next"),
                "stem kick_01, and the_secret here".to_string(),
                "x_the_secret is one longer word — it stays".to_string(),
                "ordinary: 97 bpm, deadbeef-style decade, 16ths, ~60% velocity, 3.14".to_string(),
                "café 42".to_string(),
                "like My Kick Loop, ok".to_string(),
            ],
        };
        let known = vec![
            "my kick loop".to_string(),
            "kick_01".to_string(),
            "the_secret".to_string(),
            peer.to_string(),
        ];
        let out = export_json(&p, &known);
        for leak in [peer, &endpoint, "kick_01"] {
            assert!(!out.contains(leak), "export leaks {leak:?}:\n{out}");
        }
        // The bare-stem and boundary cases redact to [file]…
        assert!(out.contains("stem [file], and [file] here"), "{out}");
        // …inside punctuation, too.
        assert!(out.contains("peer:[id]"), "{out}");
        assert!(out.contains("([id],)"), "{out}");
        assert!(out.contains("like [file], ok"), "{out}");
        // …while ordinary text and a longer word containing a stem
        // survive verbatim.
        for keep in [
            "97 bpm",
            "deadbeef-style decade",
            "16ths",
            "~60% velocity",
            "3.14",
            "x_the_secret",
            "café 42",
        ] {
            assert!(out.contains(keep), "export mangled {keep:?}:\n{out}");
        }
        assert_eq!(parse_profile(&out).unwrap().notes.len(), p.notes.len());
        // export_json cloned — the stored profile is untouched.
        assert!(p.notes[0].contains(&endpoint));
        // Weird input (multi-byte, empty) never panics.
        redact_for_export(&mut p, &[]);
        assert_eq!(p.notes[5], "café 42");
    }

    #[test]
    fn stem_is_sensitive_rule() {
        for yes in [
            "secret_kick_sample",
            "kick_01",
            "amen-break",
            "beat99",
            "mysamples",
            "deepkick808",
        ] {
            assert!(stem_is_sensitive(yes), "{yes}");
        }
        for no in ["", "808", "kick", "amen", "vocals", "samples"] {
            assert!(!stem_is_sensitive(no), "{no}");
        }
    }
}
