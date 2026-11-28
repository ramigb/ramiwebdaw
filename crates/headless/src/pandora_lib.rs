//! Reusable Pandora DSP program library (built-in starters + user-saved JSON programs).
//!
//! User programs live in `$RDAW_PANDORA_DIR` if set and non-empty, else
//! `<app data>/ramiwebdaw/pandora/`.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use rdaw_core::CoreError;
use rdaw_pandora::{compile, ParamDecl, BUILTIN_PROGRAMS};
use serde::{Deserialize, Serialize};

/// One saved Pandora DSP program on disk or in the built-in catalog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPandoraProgram {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source: String,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub params: Vec<ParamDecl>,
}

/// Directory where user-saved Pandora DSP programs live.
pub fn pandora_dir() -> PathBuf {
    pandora_dir_from(std::env::var_os("RDAW_PANDORA_DIR"))
}

fn pandora_dir_from(env: Option<OsString>) -> PathBuf {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    crate::app_data_root().join("pandora")
}

/// List all built-in and user-saved Pandora DSP programs.
pub fn list_programs() -> Vec<SavedPandoraProgram> {
    list_programs_in(&pandora_dir())
}

pub fn list_programs_in(dir: &Path) -> Vec<SavedPandoraProgram> {
    let mut out = Vec::new();
    for b in BUILTIN_PROGRAMS {
        let params = compile(b.source)
            .map(|(_, rep)| rep.params)
            .unwrap_or_default();
        out.push(SavedPandoraProgram {
            id: b.id.to_string(),
            name: b.name.to_string(),
            description: b.description.to_string(),
            tags: b.tags.iter().map(|s| (*s).to_string()).collect(),
            source: b.source.to_string(),
            builtin: true,
            params,
        });
    }

    if let Ok(entries) = fs::read_dir(dir) {
        let mut user_progs: Vec<SavedPandoraProgram> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .filter_map(|e| fs::read_to_string(e.path()).ok())
            .filter_map(|txt| serde_json::from_str::<SavedPandoraProgram>(&txt).ok())
            .map(|mut p| {
                p.builtin = false;
                if let Ok((_, rep)) = compile(&p.source) {
                    p.params = rep.params;
                }
                p
            })
            .collect();
        user_progs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out.extend(user_progs);
    }
    out
}

/// Save a Pandora DSP program to the user library directory.
pub fn save_program(
    name: &str,
    description: Option<&str>,
    tags: Option<Vec<String>>,
    source: &str,
) -> Result<SavedPandoraProgram, CoreError> {
    save_program_in(&pandora_dir(), name, description, tags, source)
}

pub fn save_program_in(
    dir: &Path,
    name: &str,
    description: Option<&str>,
    tags: Option<Vec<String>>,
    source: &str,
) -> Result<SavedPandoraProgram, CoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::new(
            "invalid_args",
            "program name must not be empty",
        ));
    }
    let (_, report) = compile(source).map_err(|e| {
        CoreError::new(
            "invalid_args",
            format!("cannot save invalid Pandora DSP program: {e}"),
        )
    })?;
    let slug = slugify(trimmed);
    let id = format!("user_{slug}");

    fs::create_dir_all(dir).map_err(|e| {
        CoreError::new(
            "io_error",
            format!("failed to create Pandora library directory: {e}"),
        )
    })?;

    let entry = SavedPandoraProgram {
        id: id.clone(),
        name: trimmed.to_string(),
        description: description.unwrap_or("").trim().to_string(),
        tags: tags.unwrap_or_default(),
        source: source.to_string(),
        builtin: false,
        params: report.params,
    };

    let path = dir.join(format!("{id}.json"));
    let json = serde_json::to_string_pretty(&entry).map_err(|e| {
        CoreError::new(
            "io_error",
            format!("failed to serialize Pandora program: {e}"),
        )
    })?;
    fs::write(&path, json)
        .map_err(|e| CoreError::new("io_error", format!("failed to write Pandora program: {e}")))?;

    Ok(entry)
}

/// Look up a built-in or user-saved program by id.
pub fn get_program(program_id: &str) -> Result<SavedPandoraProgram, CoreError> {
    get_program_in(&pandora_dir(), program_id)
}

pub fn get_program_in(dir: &Path, program_id: &str) -> Result<SavedPandoraProgram, CoreError> {
    let all = list_programs_in(dir);
    all.into_iter().find(|p| p.id == program_id).ok_or_else(|| {
        let valid: Vec<String> = list_programs_in(dir)
            .into_iter()
            .map(|p| format!("{} ({})", p.id, p.name))
            .collect();
        CoreError::new(
            "invalid_args",
            format!(
                "unknown Pandora program \"{program_id}\". Valid program ids: {}",
                valid.join(", ")
            ),
        )
    })
}

/// Delete a user-saved Pandora program by id.
pub fn delete_program(program_id: &str) -> Result<(), CoreError> {
    delete_program_in(&pandora_dir(), program_id)
}

pub fn delete_program_in(dir: &Path, program_id: &str) -> Result<(), CoreError> {
    if BUILTIN_PROGRAMS.iter().any(|b| b.id == program_id) {
        return Err(CoreError::new(
            "invalid_args",
            format!("cannot delete built-in Pandora program \"{program_id}\""),
        ));
    }
    if !program_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(CoreError::new(
            "invalid_args",
            format!("invalid Pandora program id \"{program_id}\""),
        ));
    }
    let path = dir.join(format!("{program_id}.json"));
    if !path.exists() {
        return Err(CoreError::new(
            "invalid_args",
            format!("user Pandora program \"{program_id}\" does not exist"),
        ));
    }
    fs::remove_file(&path)
        .map_err(|e| CoreError::new("io_error", format!("failed to delete Pandora program: {e}")))
}

fn slugify(name: &str) -> String {
    let mut s = String::new();
    let mut last_us = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us && !s.is_empty() {
            s.push('_');
            last_us = true;
        }
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() {
        "program".to_string()
    } else {
        s.chars().take(48).collect()
    }
}
