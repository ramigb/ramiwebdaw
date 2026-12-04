//! Semantic three-way conflict detection + resolution for `merge_branch`
//! (architecture §3.2).
//!
//! Loro merges two branches automatically — when both sides changed the
//! same entity's same field differently it picks a winner silently.
//! [`detect`] re-finds those cases by diffing the merge base (the two
//! docs' common-ancestor project) against each side's pre-merge state:
//! an entity whose field(s) moved base→ours AND base→theirs to
//! different values is a [`Conflict`]. The same change on both sides is
//! NOT a conflict; a side that deleted an entity the other side edited
//! is a `delete_vs_edit` conflict.
//!
//! Conflicts live in [`crate::Core`] runtime state only — they are
//! never written to the Loro doc, never saved, and never synced; any
//! branch switch, `new_project` or `open_project` clears them.
//! `resolve_conflict` writes the picked side back through the normal
//! commit path as ONE undoable entry labeled
//! `Resolve conflict: <entity> <id>` — explore-don't-edit: history is
//! append-only.

use std::collections::{BTreeMap, BTreeSet};

use loro::{
    Container, ContainerTrait, LoroList, LoroMap, LoroMovableList, LoroResult, LoroValue,
    ValueOrContainer,
};
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::core::{
    clip_id, clip_position, clips_container, notes_container, pattern_map, track_map,
    write_pattern_map, write_strip,
};
use crate::doc::{insert_forcing_op, key_value, K_KEY, K_PATTERNS, K_SLOTS, K_STRIP, K_TRACKS};
use crate::model::{
    Clip, Instrument, Note, Pattern, Project, SamplerMode, Slot, Strip, Track, TrackKind, TrackRole,
};

/// One open semantic conflict reported by `merge_branch`.
///
/// Runtime state: never in the doc. `id` is a short stable string
/// (`"cf1"`, `"cf2"`, …) assigned in detection order.
#[derive(Debug)]
pub(crate) struct Conflict {
    /// Short id (`"cf<n>"`) — `resolve_conflict`'s `conflict_id` arg.
    pub id: String,
    /// The merge-target (`into`) branch id — the doc `resolve_conflict`
    /// writes the pick to (not necessarily the current branch).
    pub branch: String,
    /// Entity kind: `"note"`, `"clip"`, `"track"` or `"project"`.
    pub entity: &'static str,
    /// The entity's stable id — `"project"` for project scalars.
    pub entity_id: String,
    /// `"edit"` (both sides changed the same fields differently) or
    /// `"delete_vs_edit"` (one side deleted an entity the other edited).
    pub kind: &'static str,
    /// The clashing fields, e.g. `["start"]` or `["name","kind"]`.
    pub fields: Vec<String>,
    /// The merge-target side's entity value — `null` when that side
    /// deleted the entity.
    pub ours: Value,
    /// The merged-in side's entity value — `null` when it deleted it.
    pub theirs: Value,
    /// What the merged doc holds now — `null` when the entity is absent.
    pub merged: Value,
    /// Everything `resolve_conflict` needs to write either side back.
    pub apply: ConflictApply,
}

impl Conflict {
    /// The `get_context` / `merge_branch` JSON shape:
    /// `{id, entity, entity_id, kind, fields, ours, theirs, merged}`.
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "entity": self.entity,
            "entity_id": self.entity_id,
            "kind": self.kind,
            "fields": self.fields,
            "ours": self.ours,
            "theirs": self.theirs,
            "merged": self.merged,
        })
    }
}

/// The write-back payload a resolve needs, per entity kind.
#[derive(Debug)]
pub(crate) enum ConflictApply {
    /// A note's position/props. `None` = that side deleted the note.
    Note {
        /// Pattern the note lives in.
        pattern: String,
        /// The note's id.
        note_id: String,
        /// The into side's note.
        ours: Option<Note>,
        /// The from side's note.
        theirs: Option<Note>,
    },
    /// A clip's placement/props. `None` = that side deleted the clip
    /// (or the track holding it).
    Clip {
        /// The clip's id.
        clip_id: String,
        /// The into side's clip + its track.
        ours: Option<ClipSide>,
        /// The from side's clip + its track.
        theirs: Option<ClipSide>,
    },
    /// A track's scalar fields / instrument. `None` = that side deleted
    /// the track.
    Track {
        /// The track's id.
        track_id: String,
        /// The into side's track bundle.
        ours: Option<Box<TrackBundle>>,
        /// The from side's track bundle.
        theirs: Option<Box<TrackBundle>>,
    },
    /// A project scalar (`name`, `tempo_bpm`, `key`).
    Scalar {
        /// The root-map key.
        key: &'static str,
        /// The into side's value.
        ours: LoroValue,
        /// The from side's value.
        theirs: LoroValue,
    },
}

/// A clip plus the track whose `clips` list holds it — a clip's "track"
/// is where it sits, not a field on its map.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClipSide {
    /// Parent track id.
    pub track: String,
    /// The clip itself.
    pub clip: Clip,
}

impl ClipSide {
    /// The report shape: the clip's fields plus which track holds it.
    fn to_json(&self) -> Value {
        json!({ "track": self.track, "clip": self.clip })
    }
}

/// A track's conflict-relevant fields — everything but `clips` (clips
/// diff on their own, like notes).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct TrackSide {
    /// Display name.
    name: String,
    /// Palette color index.
    color: u8,
    /// Musical role.
    role: TrackRole,
    /// Muted.
    mute: bool,
    /// Soloed.
    solo: bool,
    /// Instrument/audio kind + params.
    kind: TrackKind,
    /// The mixer strip — diffs as one field: a pick rewrites the whole
    /// strip map (its `mute`/`solo` mirror `mute`/`solo` and stay
    /// consistent with them).
    strip: Strip,
}

/// Everything needed to compare or restore a track: its scalar side
/// plus the clips, slots and patterns it owns on that side.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TrackBundle {
    /// Scalar fields (the report + field-diff view).
    side: TrackSide,
    /// Clips on this track.
    clips: Vec<Clip>,
    /// Slots the track owns (`slot.track == track.id`).
    slots: Vec<Slot>,
    /// Patterns only those slots hold.
    patterns: Vec<Pattern>,
}

fn track_side(t: &Track) -> TrackSide {
    TrackSide {
        name: t.name.clone(),
        color: t.color,
        role: t.role,
        mute: t.mute,
        solo: t.solo,
        kind: t.kind.clone(),
        strip: t.strip.clone(),
    }
}

/// The track's full bundle in `project`: scalar side + clips + owned
/// slots + patterns exclusively held by those slots.
fn track_bundle(project: &Project, t: &Track) -> TrackBundle {
    let slots: Vec<Slot> = project
        .slots
        .values()
        .filter(|s| s.track == t.id)
        .cloned()
        .collect();
    let held: BTreeSet<&str> = slots
        .iter()
        .flat_map(|s| s.variants.iter().map(String::as_str))
        .collect();
    let kept: BTreeSet<&str> = project
        .slots
        .values()
        .filter(|s| s.track != t.id)
        .flat_map(|s| s.variants.iter().map(String::as_str))
        .collect();
    let patterns: Vec<Pattern> = held
        .difference(&kept)
        .filter_map(|id| project.patterns.get(*id))
        .cloned()
        .collect();
    TrackBundle {
        side: track_side(t),
        clips: t.clips.clone(),
        slots,
        patterns,
    }
}

/// A side's entity value as a map of conflict-relevant fields — what
/// the three-way diff compares per field.
type FieldMap = Map<String, Value>;

/// The doc write a pick produces — one commit closure.
type PickWrite = Box<dyn FnOnce(&LoroMap) -> LoroResult<()>>;

fn note_fields(n: &Note) -> FieldMap {
    [
        ("key", json!(n.key)),
        ("start", json!(n.start)),
        ("len", json!(n.len)),
        ("vel", json!(n.vel)),
        ("detune", json!(n.detune)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn clip_fields(c: &ClipSide) -> FieldMap {
    let mut m = FieldMap::new();
    m.insert("track".to_string(), json!(c.track));
    match &c.clip {
        Clip::PatternClip {
            slot,
            start,
            len,
            offset,
            muted,
            ..
        } => {
            m.insert("slot".to_string(), json!(slot));
            m.insert("start".to_string(), json!(start));
            m.insert("len".to_string(), json!(len));
            m.insert("offset".to_string(), json!(offset));
            m.insert("muted".to_string(), json!(muted));
        }
        Clip::AudioClip {
            start,
            len,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            muted,
            active,
            ..
        } => {
            m.insert("start".to_string(), json!(start));
            m.insert("len".to_string(), json!(len));
            m.insert("gain_db".to_string(), json!(gain_db));
            m.insert("fade_in".to_string(), json!(fade_in));
            m.insert("fade_out".to_string(), json!(fade_out));
            m.insert("fade_curve".to_string(), json!(fade_curve));
            m.insert("muted".to_string(), json!(muted));
            m.insert("active".to_string(), json!(active));
        }
    }
    m
}

fn track_fields(s: &TrackSide) -> FieldMap {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// The fields that changed base→`side` — for `delete_vs_edit` reports
/// (the fields the editing side touched).
fn changed_fields(base: &FieldMap, side: &FieldMap) -> Vec<String> {
    let mut fields: Vec<String> = side
        .iter()
        .filter(|(f, v)| base.get(*f) != Some(*v))
        .map(|(f, _)| f.clone())
        .collect();
    fields.sort();
    fields
}

/// The fields that clash between two living sides: moved base→ours AND
/// base→theirs to different values. A `None` base map means the entity
/// was added on both sides — every differing field clashes.
fn clashing_fields(base: Option<&FieldMap>, ours: &FieldMap, theirs: &FieldMap) -> Vec<String> {
    let mut fields = Vec::new();
    for (f, ov) in ours {
        let bv = base.and_then(|b| b.get(f));
        let tv = theirs.get(f);
        // Ours did not move this field — no clash it can win. Theirs
        // made the same change or kept the base value — ours' move
        // stands unopposed.
        if bv == Some(ov) || tv == Some(ov) || tv == bv {
            continue;
        }
        fields.push(f.clone());
    }
    for (f, tv) in theirs {
        if ours.contains_key(f) {
            continue;
        }
        let bv = base.and_then(|b| b.get(f));
        if bv == Some(tv) {
            continue;
        }
        fields.push(f.clone());
    }
    fields.sort();
    fields
}

/// Runs the three-way rule for one entity: `Some((kind, fields))` when
/// it is a conflict. `o`/`t` are `None` when the entity is absent on
/// that side.
fn entity_conflict(
    base: Option<&FieldMap>,
    ours: Option<&FieldMap>,
    theirs: Option<&FieldMap>,
) -> Option<(&'static str, Vec<String>)> {
    match (ours, theirs) {
        (None, None) => None,
        (Some(o), Some(t)) => {
            if o == t {
                return None; // same change on both sides
            }
            // One side leaving the entity exactly at base means there
            // is nothing to fight over — Loro took the other side's
            // edit cleanly.
            if base == Some(o) || base == Some(t) {
                return None;
            }
            let fields = clashing_fields(base, o, t);
            (!fields.is_empty()).then_some(("edit", fields))
        }
        // One side dropped it: a conflict only when the entity existed
        // at the base AND the surviving side changed it. Base-absent
        // means the surviving side added it (nothing was deleted), and
        // base-equal means the delete met no edit.
        (None, Some(t)) => match base {
            Some(b) if b != t => Some(("delete_vs_edit", changed_fields(b, t))),
            _ => None,
        },
        (Some(o), None) => match base {
            Some(b) if b != o => Some(("delete_vs_edit", changed_fields(b, o))),
            _ => None,
        },
    }
}

fn id_union<K: Ord + Clone, A>(maps: &[&BTreeMap<K, A>]) -> Vec<K> {
    let mut ids: BTreeSet<K> = BTreeSet::new();
    for m in maps {
        ids.extend(m.keys().cloned());
    }
    ids.into_iter().collect()
}

/// The semantic-conflict pass `merge_branch` runs after Loro's merge:
/// diffs `base` (the two docs' common-ancestor project) against `ours`
/// (the merge target's pre-merge state) and `theirs` (the merged-in
/// branch's state). `branch` is the `into` id each returned conflict is
/// bound to; `seq` is the running conflict counter (`"cf<n>"` ids are
/// assigned in detection order: project scalars, tracks, clips, notes).
pub(crate) fn detect(
    base: &Project,
    ours: &Project,
    theirs: &Project,
    merged: &Project,
    branch: &str,
    seq: &mut u64,
) -> Vec<Conflict> {
    let mut out = Vec::new();
    scalar_conflicts(base, ours, theirs, merged, &mut out);
    entity_conflicts(base, ours, theirs, merged, &mut out);
    for c in &mut out {
        *seq += 1;
        c.id = format!("cf{seq}");
        c.branch = branch.to_string();
    }
    out
}

/// The `name`/`tempo_bpm`/`key` root scalars — one conflict per scalar
/// both sides moved differently.
fn scalar_conflicts(
    base: &Project,
    ours: &Project,
    theirs: &Project,
    merged: &Project,
    out: &mut Vec<Conflict>,
) {
    let scalars: [(&'static str, LoroValue, LoroValue, LoroValue, LoroValue); 3] = [
        (
            "name",
            LoroValue::String(base.name.clone().into()),
            LoroValue::String(ours.name.clone().into()),
            LoroValue::String(theirs.name.clone().into()),
            LoroValue::String(merged.name.clone().into()),
        ),
        (
            "tempo_bpm",
            LoroValue::Double(base.tempo_bpm),
            LoroValue::Double(ours.tempo_bpm),
            LoroValue::Double(theirs.tempo_bpm),
            LoroValue::Double(merged.tempo_bpm),
        ),
        (
            K_KEY,
            key_value(&base.key.root, &base.key.scale),
            key_value(&ours.key.root, &ours.key.scale),
            key_value(&theirs.key.root, &theirs.key.scale),
            key_value(&merged.key.root, &merged.key.scale),
        ),
    ];
    for (key, bv, ov, tv, mv) in scalars {
        if ov == tv || bv == ov || bv == tv {
            continue;
        }
        out.push(Conflict {
            id: String::new(),
            branch: String::new(),
            entity: "project",
            entity_id: "project".to_string(),
            kind: "edit",
            fields: vec![key.to_string()],
            ours: serde_json::to_value(&ov).unwrap_or(Value::Null),
            theirs: serde_json::to_value(&tv).unwrap_or(Value::Null),
            merged: serde_json::to_value(&mv).unwrap_or(Value::Null),
            apply: ConflictApply::Scalar {
                key,
                ours: ov,
                theirs: tv,
            },
        });
    }
}

/// Track/clip/note entity conflicts — detection order tracks, clips,
/// notes. Tracks compare their scalar side (clips diff as their own
/// entities); notes key on `(pattern, note)` so a pattern deleted on
/// one side takes its notes to `delete_vs_edit`.
fn entity_conflicts(
    base: &Project,
    ours: &Project,
    theirs: &Project,
    merged: &Project,
    out: &mut Vec<Conflict>,
) {
    // --- tracks -----------------------------------------------------
    let build_tracks = |p: &Project| {
        p.tracks
            .iter()
            .map(|t| {
                let b = track_bundle(p, t);
                (t.id.clone(), (track_fields(&b.side), b))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let (bm, om, tm, mm) = (
        build_tracks(base),
        build_tracks(ours),
        build_tracks(theirs),
        build_tracks(merged),
    );
    for id in id_union(&[&bm, &om, &tm]) {
        let (b, o, t, m) = (bm.get(&id), om.get(&id), tm.get(&id), mm.get(&id));
        let Some((kind, fields)) =
            entity_conflict(b.map(|(f, _)| f), o.map(|(f, _)| f), t.map(|(f, _)| f))
        else {
            continue;
        };
        out.push(Conflict {
            id: String::new(),
            branch: String::new(),
            entity: "track",
            entity_id: id.clone(),
            kind,
            fields,
            ours: o
                .map(|(_, b)| serde_json::to_value(&b.side).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            theirs: t
                .map(|(_, b)| serde_json::to_value(&b.side).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            merged: m
                .map(|(_, b)| serde_json::to_value(&b.side).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            apply: ConflictApply::Track {
                track_id: id,
                ours: o.map(|(_, b)| Box::new(b.clone())),
                theirs: t.map(|(_, b)| Box::new(b.clone())),
            },
        });
    }

    // --- clips ------------------------------------------------------
    let build_clips = |p: &Project| {
        p.tracks
            .iter()
            .flat_map(|t| {
                t.clips.iter().map(move |c| {
                    let cs = ClipSide {
                        track: t.id.clone(),
                        clip: c.clone(),
                    };
                    let f = clip_fields(&cs);
                    (clip_id(c).to_string(), (f, cs))
                })
            })
            .collect::<BTreeMap<_, _>>()
    };
    let (bm, om, tm, mm) = (
        build_clips(base),
        build_clips(ours),
        build_clips(theirs),
        build_clips(merged),
    );
    for id in id_union(&[&bm, &om, &tm]) {
        let (b, o, t, m) = (bm.get(&id), om.get(&id), tm.get(&id), mm.get(&id));
        let Some((kind, fields)) =
            entity_conflict(b.map(|(f, _)| f), o.map(|(f, _)| f), t.map(|(f, _)| f))
        else {
            continue;
        };
        out.push(Conflict {
            id: String::new(),
            branch: String::new(),
            entity: "clip",
            entity_id: id.clone(),
            kind,
            fields,
            ours: o.map(|(_, cs)| cs.to_json()).unwrap_or(Value::Null),
            theirs: t.map(|(_, cs)| cs.to_json()).unwrap_or(Value::Null),
            merged: m.map(|(_, cs)| cs.to_json()).unwrap_or(Value::Null),
            apply: ConflictApply::Clip {
                clip_id: id,
                ours: o.map(|(_, cs)| cs.clone()),
                theirs: t.map(|(_, cs)| cs.clone()),
            },
        });
    }

    // --- notes ------------------------------------------------------
    let build_notes = |p: &Project| {
        p.patterns
            .values()
            .flat_map(|pat| {
                pat.notes
                    .iter()
                    .map(move |n| ((pat.id.clone(), n.id.clone()), (note_fields(n), n.clone())))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let (bm, om, tm, mm) = (
        build_notes(base),
        build_notes(ours),
        build_notes(theirs),
        build_notes(merged),
    );
    for key in id_union(&[&bm, &om, &tm]) {
        let (b, o, t, m) = (bm.get(&key), om.get(&key), tm.get(&key), mm.get(&key));
        let Some((kind, fields)) =
            entity_conflict(b.map(|(f, _)| f), o.map(|(f, _)| f), t.map(|(f, _)| f))
        else {
            continue;
        };
        let (pattern, note_id) = key;
        out.push(Conflict {
            id: String::new(),
            branch: String::new(),
            entity: "note",
            entity_id: note_id.clone(),
            kind,
            fields,
            ours: o
                .map(|(_, n)| serde_json::to_value(n).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            theirs: t
                .map(|(_, n)| serde_json::to_value(n).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            merged: m
                .map(|(_, n)| serde_json::to_value(n).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
            apply: ConflictApply::Note {
                pattern,
                note_id,
                ours: o.map(|(_, n)| n.clone()),
                theirs: t.map(|(_, n)| n.clone()),
            },
        });
    }
}

/// The write `resolve_conflict` commits: sets the picked side's value
/// for the conflict's entity. `fields` are the clashing fields — only
/// those are written for `edit` conflicts (a pick never reverts the
/// other side's non-clashing moves); restores and deletions write or
/// remove the whole entity. All lookups inside are tolerant — a doc
/// that moved on (entity deleted after the merge) resolves to the
/// still-valid choice or a `LoroError` the caller reports.
pub(crate) fn write_pick(apply: &ConflictApply, fields: &[String], pick: &str) -> PickWrite {
    let fields: Vec<String> = fields.to_vec();
    match apply {
        ConflictApply::Scalar { key, ours, theirs } => {
            let value = if pick == "ours" { ours } else { theirs }.clone();
            let key = *key;
            Box::new(move |root| insert_forcing_op(root, key, value))
        }
        ConflictApply::Note {
            pattern,
            note_id,
            ours,
            theirs,
        } => {
            let (pattern, note_id) = (pattern.clone(), note_id.clone());
            let picked = pick_side(pick, ours, theirs).clone();
            Box::new(move |root| write_note_pick(root, &pattern, &note_id, &fields, picked))
        }
        ConflictApply::Clip {
            clip_id,
            ours,
            theirs,
        } => {
            let clip_id = clip_id.clone();
            let picked = pick_side(pick, ours, theirs).clone();
            Box::new(move |root| write_clip_pick(root, &clip_id, &fields, picked))
        }
        ConflictApply::Track {
            track_id,
            ours,
            theirs,
        } => {
            let track_id = track_id.clone();
            let picked = pick_side(pick, ours, theirs).clone().map(|b| *b);
            Box::new(move |root| write_track_pick(root, &track_id, &fields, picked))
        }
    }
}

fn pick_side<'a, T>(pick: &str, ours: &'a Option<T>, theirs: &'a Option<T>) -> &'a Option<T> {
    if pick == "ours" {
        ours
    } else {
        theirs
    }
}

/// Index of the list element whose map carries `"id" == id`.
fn index_of_id(list: &LoroList, id: &str) -> Option<usize> {
    for i in 0..list.len() {
        if let Some(ValueOrContainer::Container(Container::Map(m))) = list.get(i) {
            let is_it = matches!(
                m.get("id"),
                Some(ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == id
            );
            if is_it {
                return Some(i);
            }
        }
    }
    None
}

/// Writes a full note map — the layout `add_notes` writes.
fn write_note(nm: &LoroMap, n: &Note) -> LoroResult<()> {
    nm.insert("id", n.id.clone())?;
    nm.insert("key", i64::from(n.key))?;
    nm.insert("start", n.start as i64)?;
    nm.insert("len", n.len as i64)?;
    nm.insert("vel", n.vel)?;
    nm.insert("detune", f64::from(n.detune))
}

/// Note pick: `None` deletes the note if it is still there; `Some` sets
/// the clashing fields in place or re-inserts the note when the merge
/// left it deleted. A missing pattern is an error for a restore (the
/// note has nowhere to go) and a no-op for a delete.
fn write_note_pick(
    root: &LoroMap,
    pattern: &str,
    note_id: &str,
    fields: &[String],
    picked: Option<Note>,
) -> LoroResult<()> {
    match picked {
        None => {
            let pm = pattern_map(root, pattern)?;
            if let Some(ValueOrContainer::Container(Container::List(list))) = pm.get("notes") {
                if let Some(i) = index_of_id(&list, note_id) {
                    list.delete(i, 1)?;
                }
            }
        }
        Some(n) => {
            let list = notes_container(root, pattern)?;
            match index_of_id(&list, note_id).and_then(|i| list.get(i)) {
                Some(ValueOrContainer::Container(Container::Map(m))) => {
                    for f in fields {
                        // insert_forcing_op: a pick that equals the
                        // merged value still writes an op, so every
                        // resolve is one history entry + undo step.
                        match f.as_str() {
                            "key" => insert_forcing_op(&m, "key", i64::from(n.key))?,
                            "start" => insert_forcing_op(&m, "start", n.start as i64)?,
                            "len" => insert_forcing_op(&m, "len", n.len as i64)?,
                            "vel" => insert_forcing_op(&m, "vel", n.vel)?,
                            "detune" => insert_forcing_op(&m, "detune", f64::from(n.detune))?,
                            _ => {}
                        }
                    }
                }
                _ => {
                    let nm = list.push_container(LoroMap::new())?;
                    write_note(&nm, &n)?;
                }
            }
        }
    }
    Ok(())
}

/// Writes a full clip map — the layout `add_pattern_clip` /
/// `add_audio_clip` write.
fn write_clip(cm: &LoroMap, c: &Clip) -> LoroResult<()> {
    match c {
        Clip::PatternClip {
            id,
            slot,
            start,
            len,
            offset,
            muted,
        } => {
            cm.insert("type", "pattern_clip")?;
            cm.insert("id", id.clone())?;
            cm.insert("slot", slot.clone())?;
            cm.insert("start", *start as i64)?;
            cm.insert("len", *len as i64)?;
            cm.insert("offset", *offset as i64)?;
            cm.insert("muted", *muted)
        }
        Clip::AudioClip {
            id,
            takes,
            active,
            start,
            len,
            gain_db,
            fade_in,
            fade_out,
            fade_curve,
            muted,
        } => {
            cm.insert("type", "audio_clip")?;
            cm.insert("id", id.clone())?;
            cm.insert("start", *start as i64)?;
            cm.insert("len", *len as i64)?;
            cm.insert("gain_db", f64::from(*gain_db))?;
            cm.insert("fade_in", *fade_in as i64)?;
            cm.insert("fade_out", *fade_out as i64)?;
            cm.insert("fade_curve", fade_curve.clone())?;
            cm.insert("muted", *muted)?;
            cm.insert("active", *active as i64)?;
            let tl = cm.insert_container("takes", LoroList::new())?;
            for take in takes {
                let tm = tl.push_container(LoroMap::new())?;
                tm.insert("audio", take.audio.clone())?;
                tm.insert("src_offset_sec", take.src_offset_sec)?;
            }
            Ok(())
        }
    }
}

/// Clip pick: `None` deletes the clip; `Some` sets the clashing fields
/// in place on its current track, or re-inserts the whole clip on the
/// picked side's track when the merge left it deleted or sitting on a
/// track the pick disagrees with (a `"track"` clash is a move).
fn write_clip_pick(
    root: &LoroMap,
    clip_id: &str,
    fields: &[String],
    picked: Option<ClipSide>,
) -> LoroResult<()> {
    let pos = clip_position(root, clip_id)?;
    match picked {
        None => {
            if let Some((list, i)) = pos {
                list.delete(i, 1)?;
            }
        }
        Some(cs) => {
            // Where the clip sits now vs where the pick wants it.
            let cur_track = pos
                .as_ref()
                .and_then(|(list, _)| track_of_clips_list(root, list));
            if cur_track.as_deref() == Some(cs.track.as_str()) {
                if let Some((list, i)) = pos {
                    if let Some(ValueOrContainer::Container(Container::Map(m))) = list.get(i) {
                        write_clip_fields(&m, &cs.clip, fields)?;
                    }
                }
            } else {
                if let Some((list, i)) = pos {
                    list.delete(i, 1)?;
                }
                let cm = clips_container(root, &cs.track)?.push_container(LoroMap::new())?;
                write_clip(&cm, &cs.clip)?;
            }
        }
    }
    Ok(())
}

/// The track id owning a `clips` list — found by matching container
/// ids across the tracks list (`None` when the list is detached).
fn track_of_clips_list(root: &LoroMap, clips: &LoroList) -> Option<String> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS).ok()?;
    for i in 0..tracks.len() {
        let Some(ValueOrContainer::Container(Container::Map(tm))) = tracks.get(i) else {
            continue;
        };
        let owns = matches!(
            tm.get("clips"),
            Some(ValueOrContainer::Container(Container::List(l))) if l.id() == clips.id()
        );
        if owns {
            if let Some(ValueOrContainer::Value(LoroValue::String(id))) = tm.get("id") {
                return Some(id.to_string());
            }
        }
    }
    None
}

/// In-place clip-field writes for `write_clip_pick` — every field
/// except `"track"` (handled as a list move) maps 1:1 to a doc key.
fn write_clip_fields(m: &LoroMap, c: &Clip, fields: &[String]) -> LoroResult<()> {
    for f in fields {
        match (f.as_str(), c) {
            ("start", Clip::PatternClip { start, .. } | Clip::AudioClip { start, .. }) => {
                insert_forcing_op(m, "start", *start as i64)?
            }
            ("len", Clip::PatternClip { len, .. } | Clip::AudioClip { len, .. }) => {
                insert_forcing_op(m, "len", *len as i64)?
            }
            ("muted", Clip::PatternClip { muted, .. } | Clip::AudioClip { muted, .. }) => {
                insert_forcing_op(m, "muted", *muted)?
            }
            ("slot", Clip::PatternClip { slot, .. }) => {
                insert_forcing_op(m, "slot", slot.as_str())?
            }
            ("offset", Clip::PatternClip { offset, .. }) => {
                insert_forcing_op(m, "offset", *offset as i64)?
            }
            ("active", Clip::AudioClip { active, .. }) => {
                insert_forcing_op(m, "active", *active as i64)?
            }
            ("gain_db", Clip::AudioClip { gain_db, .. }) => {
                insert_forcing_op(m, "gain_db", f64::from(*gain_db))?
            }
            ("fade_in", Clip::AudioClip { fade_in, .. }) => {
                insert_forcing_op(m, "fade_in", *fade_in as i64)?
            }
            ("fade_out", Clip::AudioClip { fade_out, .. }) => {
                insert_forcing_op(m, "fade_out", *fade_out as i64)?
            }
            ("fade_curve", Clip::AudioClip { fade_curve, .. }) => {
                insert_forcing_op(m, "fade_curve", fade_curve.as_str())?
            }
            _ => {}
        }
    }
    Ok(())
}

/// Writes an [`Instrument`] into a fresh `instrument` map — the model
/// counterpart of `write_instrument_body` (which writes presets).
pub(crate) fn write_instrument(im: &LoroMap, instrument: &Instrument) -> LoroResult<()> {
    match instrument {
        Instrument::Synth { params } => {
            im.insert("type", "synth")?;
            let pm = im.insert_container("params", LoroMap::new())?;
            for (id, v) in params {
                pm.insert(id, *v)?;
            }
        }
        Instrument::Sampler {
            mode: SamplerMode::Kit { pads },
        } => {
            im.insert("type", "sampler")?;
            let mode = im.insert_container("mode", LoroMap::new())?;
            mode.insert("type", "kit")?;
            let pl = mode.insert_container("pads", LoroList::new())?;
            for pad in pads {
                let pm = pl.push_container(LoroMap::new())?;
                pm.insert("id", pad.id.clone())?;
                pm.insert("key", i64::from(pad.key))?;
                pm.insert("sample", pad.sample.clone())?;
                pm.insert("gain_db", pad.gain_db)?;
                pm.insert("pan", pad.pan)?;
                pm.insert("pitch", pad.pitch)?;
                pm.insert("start", pad.start)?;
                pm.insert("end", pad.end)?;
                pm.insert("attack_ms", pad.attack_ms)?;
                pm.insert("decay_ms", pad.decay_ms)?;
                pm.insert("sustain", pad.sustain)?;
                pm.insert("release_ms", pad.release_ms)?;
                pm.insert("choke", i64::from(pad.choke))?;
                pm.insert("mode", pad.mode.as_str())?;
                pm.insert("mute", pad.mute)?;
                pm.insert("solo", pad.solo)?;
            }
        }
        Instrument::Sampler {
            mode: SamplerMode::Melodic { sample, root },
        } => {
            im.insert("type", "sampler")?;
            let mode = im.insert_container("mode", LoroMap::new())?;
            mode.insert("type", "melodic")?;
            mode.insert("sample", sample.clone())?;
            mode.insert("root", i64::from(*root))?;
        }
        Instrument::Gm {
            program,
            percussion,
        } => {
            im.insert("type", "gm")?;
            im.insert("program", i64::from(*program))?;
            im.insert("percussion", *percussion)?;
        }
        Instrument::SoundFont {
            font,
            name,
            bank,
            preset,
            preset_name,
        } => {
            im.insert("type", "soundfont")?;
            im.insert("font", font.clone())?;
            im.insert("name", name.clone())?;
            im.insert("bank", i64::from(*bank))?;
            im.insert("preset", i64::from(*preset))?;
            im.insert("preset_name", preset_name.clone())?;
        }
        Instrument::Plugin { plugin, params } => {
            im.insert("type", "plugin")?;
            crate::core::write_plugin_ref(im, plugin)?;
            let pm = im.insert_container("params", LoroMap::new())?;
            for (id, v) in params {
                pm.insert(id, *v)?;
            }
        }
        Instrument::Slicer {
            audio,
            markers_sec,
            root_key,
            params,
        } => {
            im.insert("type", "slicer")?;
            im.insert("audio", audio.clone())?;
            let ml = im.insert_container("markers_sec", LoroList::new())?;
            for m in markers_sec {
                ml.push(*m)?;
            }
            im.insert("root_key", i64::from(*root_key))?;
            let pm = im.insert_container("params", LoroMap::new())?;
            for (id, v) in params {
                pm.insert(id, *v)?;
            }
        }
        Instrument::Resynth { model } => {
            crate::core::write_resynth_instrument(im, model)?;
        }
    }
    Ok(())
}

/// Writes a `TrackKind` onto a track map — `kind` plus the `instrument`
/// map for instrument tracks, `arm`/`monitor` for audio tracks.
fn write_track_kind(tm: &LoroMap, kind: &TrackKind) -> LoroResult<()> {
    match kind {
        TrackKind::Instrument { instrument } => {
            insert_forcing_op(tm, "kind", "instrument")?;
            let im = tm.insert_container("instrument", LoroMap::new())?;
            write_instrument(&im, instrument)
        }
        TrackKind::Audio { arm, monitor } => {
            insert_forcing_op(tm, "kind", "audio")?;
            insert_forcing_op(tm, "arm", *arm)?;
            insert_forcing_op(tm, "monitor", *monitor)
        }
    }
}

/// Writes a full slot map — the layout `create_pattern` writes.
fn write_slot(slots: &LoroMap, s: &Slot) -> LoroResult<()> {
    let sm = slots.insert_container(&s.id, LoroMap::new())?;
    sm.insert("id", s.id.clone())?;
    sm.insert("track", s.track.clone())?;
    let vs = sm.insert_container("variants", LoroList::new())?;
    for v in &s.variants {
        vs.push(v.clone())?;
    }
    sm.insert("active", s.active as i64)?;
    sm.insert(
        "keeper",
        s.keeper
            .map_or(LoroValue::Null, |k| LoroValue::I64(k as i64)),
    )
}

/// Track pick: `None` removes the track element plus its owned slots
/// and exclusively-held patterns (the same delete `remove_track`
/// performs); `Some` sets the clashing scalar fields on the live track
/// map, or re-inserts the track — clips, slots and patterns included —
/// when the merge left it deleted.
fn write_track_pick(
    root: &LoroMap,
    track_id: &str,
    fields: &[String],
    picked: Option<TrackBundle>,
) -> LoroResult<()> {
    match picked {
        None => delete_track(root, track_id),
        Some(bundle) => match track_map(root, track_id) {
            Ok(tm) => {
                for f in fields {
                    match f.as_str() {
                        "name" => insert_forcing_op(&tm, "name", bundle.side.name.as_str())?,
                        "color" => insert_forcing_op(&tm, "color", i64::from(bundle.side.color))?,
                        "role" => insert_forcing_op(&tm, "role", bundle.side.role.as_str())?,
                        "mute" => insert_forcing_op(&tm, "mute", bundle.side.mute)?,
                        "solo" => insert_forcing_op(&tm, "solo", bundle.side.solo)?,
                        "kind" => write_track_kind(&tm, &bundle.side.kind)?,
                        // The strip diffs as one field: a pick
                        // rewrites the whole strip container.
                        "strip" => {
                            tm.delete(K_STRIP)?;
                            let sm = tm.ensure_mergeable_map(K_STRIP)?;
                            write_strip(&sm, &bundle.side.strip, false)?;
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
            Err(_) => restore_track(root, track_id, &bundle),
        },
    }
}

/// Re-inserts a deleted track at the end of the tracks list with its
/// clips, then any of its slots/patterns still missing (a pattern or
/// slot another track also holds is left alone).
fn restore_track(root: &LoroMap, track_id: &str, bundle: &TrackBundle) -> LoroResult<()> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    let tm = tracks.insert_container(tracks.len(), LoroMap::new())?;
    tm.insert("id", track_id.to_string())?;
    tm.insert("name", bundle.side.name.clone())?;
    tm.insert("color", i64::from(bundle.side.color))?;
    tm.insert("role", bundle.side.role.as_str())?;
    match &bundle.side.kind {
        TrackKind::Instrument { instrument } => {
            tm.insert("kind", "instrument")?;
            let im = tm.insert_container("instrument", LoroMap::new())?;
            write_instrument(&im, instrument)?;
        }
        TrackKind::Audio { arm, monitor } => {
            tm.insert("kind", "audio")?;
            tm.insert("arm", *arm)?;
            tm.insert("monitor", *monitor)?;
        }
    }
    let clips = tm.insert_container("clips", LoroList::new())?;
    for c in &bundle.clips {
        let cm = clips.push_container(LoroMap::new())?;
        write_clip(&cm, c)?;
    }
    tm.insert("mute", bundle.side.mute)?;
    tm.insert("solo", bundle.side.solo)?;
    let sm = tm.ensure_mergeable_map(K_STRIP)?;
    write_strip(&sm, &bundle.side.strip, false)?;
    let slots = root.ensure_mergeable_map(K_SLOTS)?;
    for s in &bundle.slots {
        if slots.get(&s.id).is_none() {
            write_slot(&slots, s)?;
        }
    }
    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
    for p in &bundle.patterns {
        if patterns.get(&p.id).is_none() {
            write_pattern_map(&patterns, p)?;
        }
    }
    Ok(())
}

/// The `remove_track` delete for the conflict path: the movable-list
/// element plus the slots it owns and the patterns only those slots
/// hold — all inside the same commit.
fn delete_track(root: &LoroMap, track_id: &str) -> LoroResult<()> {
    let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
    delete_track_element(&tracks, track_id)?;
    let slots = root.ensure_mergeable_map(K_SLOTS)?;
    let mut owned: Vec<String> = Vec::new();
    let mut held: Vec<String> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    slots.for_each(|k, v| {
        if let ValueOrContainer::Container(Container::Map(sm)) = v {
            let variants: Vec<String> = slot_variants(&sm);
            let on_track = matches!(
                sm.get("track"),
                Some(ValueOrContainer::Value(LoroValue::String(t))) if t.as_str() == track_id
            );
            if on_track {
                owned.push(k.to_string());
                held.extend(variants);
            } else {
                kept.extend(variants);
            }
        }
    });
    for id in &owned {
        slots.delete(id)?;
    }
    let kept: BTreeSet<&str> = kept.iter().map(String::as_str).collect();
    let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
    for id in held {
        if !kept.contains(id.as_str()) {
            patterns.delete(&id)?;
        }
    }
    Ok(())
}

/// A slot map's `variants` list as plain ids.
fn slot_variants(sm: &LoroMap) -> Vec<String> {
    match sm.get("variants") {
        Some(ValueOrContainer::Container(Container::List(vs))) => (0..vs.len())
            .filter_map(|i| match vs.get(i) {
                Some(ValueOrContainer::Value(LoroValue::String(v))) => Some(v.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Deletes the movable-list element whose map carries `"id" == id`.
fn delete_track_element(tracks: &LoroMovableList, track_id: &str) -> LoroResult<()> {
    for i in 0..tracks.len() {
        let is_track = matches!(
            tracks.get(i),
            Some(ValueOrContainer::Container(Container::Map(ref tm)))
                if matches!(tm.get("id"), Some(ValueOrContainer::Value(LoroValue::String(ref id))) if id.as_str() == track_id)
        );
        if is_track {
            return tracks.delete(i, 1);
        }
    }
    // Already gone — the pick is a no-op, not an error.
    Ok(())
}
