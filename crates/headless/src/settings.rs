//! App-level settings persistence: `<app data>/ramiwebdaw/settings.json`
//! (docs/product.md §6.9).
//!
//! The file holds the Settings-panel state that must survive a restart:
//! the output and input device selections, the engine sample rate and
//! buffer size, the latency offset, the display name, and the sample
//! library folders. It is never part of the project doc, never synced
//! to peers, and never in taste exports.
//!
//! [`load`] + [`apply`] run at host startup (before audio attaches so
//! saved devices and the saved rate are honored); every successful
//! settings command rewrites the file through [`save`] — atomically,
//! temp file + rename, so a crash mid-write never leaves a torn file.
//! The file is untrusted: a missing, corrupt or partially invalid file
//! yields defaults instead of panicking.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use rdaw_core::{Command, Core, Origin};

/// The settings file's name inside [`settings_dir`].
const FILE_NAME: &str = "settings.json";

/// The directory `settings.json` lives in: `$RDAW_SETTINGS_DIR` if set
/// and non-empty, else `<app data>/ramiwebdaw` — the same app-data root
/// [`crate::taste_dir`] builds on. Tests inject the dir explicitly
/// (parallel tests never touch the process environment).
pub fn settings_dir() -> PathBuf {
    settings_dir_from(std::env::var_os("RDAW_SETTINGS_DIR"))
}

/// The pure logic behind [`settings_dir`], env injected so tests never
/// touch the process environment — same pattern as `taste_dir_from`.
fn settings_dir_from(env: Option<OsString>) -> PathBuf {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    crate::app_data_root()
}

/// The settings file inside `dir`.
pub fn file_path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// The persisted app settings. Every field is optional in the file:
/// missing or invalid values are dropped on load/apply (the file is
/// untrusted) rather than failing the whole settings set.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AppSettings {
    /// `set_audio_device` selection — an output device id, or null for
    /// the system default.
    pub output_device: Option<String>,
    /// `set_input_device` selection — an input device id, or null for
    /// the system default input.
    pub input_device: Option<String>,
    /// `set_audio_config` rate in Hz (`44100`, `48000`, `96000`).
    pub sample_rate: Option<u32>,
    /// `set_audio_config` buffer size in frames.
    pub buffer_size: Option<u32>,
    /// `set_latency_offset` value in ms (`0.0`–`500.0`).
    pub latency_offset_ms: Option<f64>,
    /// `set_display_name` value (≤ 32 chars, no control characters) —
    /// the name peers see on this node's presence.
    pub display_name: Option<String>,
    /// `add_library_folder`/`remove_library_folder` result — canonical
    /// directory paths.
    pub library_folders: Vec<String>,
}

impl AppSettings {
    /// Snapshot a core's runtime settings for persistence.
    pub fn from_core(core: &Core) -> Self {
        Self {
            output_device: core.audio_device_id().map(str::to_owned),
            input_device: core.input_device_id().map(str::to_owned),
            sample_rate: Some(core.audio_sample_rate()),
            buffer_size: Some(core.audio_buffer_size()),
            latency_offset_ms: Some(core.latency_offset_ms()),
            display_name: core.display_name().map(str::to_owned),
            library_folders: core.library_folders().to_vec(),
        }
    }
}

/// Read `<dir>/settings.json`. A missing file, unparsable JSON or a
/// non-object top level yield [`AppSettings::default`] — never a panic;
/// invalid individual fields are dropped while valid ones keep loading.
pub fn load(dir: &Path) -> AppSettings {
    let Ok(text) = std::fs::read_to_string(file_path(dir)) else {
        return AppSettings::default();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return AppSettings::default();
    };
    let Some(obj) = value.as_object() else {
        return AppSettings::default();
    };
    let get = |key: &str| obj.get(key);
    AppSettings {
        output_device: get("output_device")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        input_device: get("input_device")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        sample_rate: get("sample_rate")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok()),
        buffer_size: get("buffer_size")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok()),
        latency_offset_ms: get("latency_offset_ms").and_then(|v| v.as_f64()),
        display_name: get("display_name")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        library_folders: get("library_folders")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Apply saved settings to `core` through the same commands the tools
/// use — the command validation doubles as the untrusted-file check:
/// a value its command rejects (an out-of-set rate, a library folder
/// that no longer exists) is dropped, not applied.
///
/// The device selections are the exception: `apply` runs BEFORE the
/// host enumerates and injects the device lists, so the commands would
/// reject a saved id against an empty list. They restore through
/// [`Core::restore_device_selection`] instead; the first open still
/// falls back to the system default when the saved device is gone.
pub fn apply(core: &mut Core, settings: &AppSettings) {
    let origin = Origin::User(core.peer_id().to_string());
    core.restore_device_selection(
        settings.output_device.clone(),
        settings.input_device.clone(),
    );
    if settings.sample_rate.is_some() || settings.buffer_size.is_some() {
        let _ = core.dispatch(
            Command::SetAudioConfig {
                sample_rate: settings.sample_rate,
                buffer_size: settings.buffer_size,
            },
            origin.clone(),
        );
    }
    if let Some(ms) = settings.latency_offset_ms {
        let _ = core.dispatch(Command::SetLatencyOffset { ms }, origin.clone());
    }
    // A saved name the command rejects (control chars, over 32 chars)
    // is dropped by the dispatch — the rest already applied.
    if let Some(name) = &settings.display_name {
        let _ = core.dispatch(
            Command::SetDisplayName { name: name.clone() },
            origin.clone(),
        );
    }
    // One dispatch per folder: `add_library_folder` canonicalizes and
    // rejects missing dirs, so a stale entry is dropped rather than
    // poisoning the list.
    for folder in &settings.library_folders {
        let _ = core.dispatch(
            Command::AddLibraryFolder {
                path: folder.clone(),
            },
            origin.clone(),
        );
    }
}

/// Write `core`'s current settings to `<dir>/settings.json`,
/// atomically (temp file + rename) so a crash mid-write never leaves a
/// torn file. A failure is reported as an error string — callers turn
/// it into a `warning` field on the tool reply, never a failure of the
/// setting itself.
pub fn save(dir: &Path, core: &Core) -> Result<(), String> {
    let s = AppSettings::from_core(core);
    let text = serde_json::to_string_pretty(&serde_json::json!({
        "output_device": s.output_device,
        "input_device": s.input_device,
        "sample_rate": s.sample_rate,
        "buffer_size": s.buffer_size,
        "latency_offset_ms": s.latency_offset_ms,
        "display_name": s.display_name,
        "library_folders": s.library_folders,
    }))
    .map_err(|e| format!("cannot serialize settings: {e}"))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".{FILE_NAME}.tmp"));
    std::fs::write(&tmp, &text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file_path(dir))
        .map_err(|e| format!("cannot rename {}: {e}", tmp.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `RDAW_SETTINGS_DIR` wins when non-empty; unset or empty falls
    /// back to `<app data>/ramiwebdaw`. Env is injected — the process
    /// environment is never touched (tests run in parallel).
    #[test]
    fn settings_dir_honors_env() {
        let explicit = PathBuf::from("/some/where/settings-x");
        assert_eq!(settings_dir_from(Some(OsString::from(&explicit))), explicit);
        for env in [None, Some(OsString::new())] {
            let dir = settings_dir_from(env);
            assert_eq!(
                dir.file_name().and_then(|n| n.to_str()),
                Some("ramiwebdaw"),
                "{dir:?}"
            );
        }
    }

    /// A corrupt file loads as defaults — fields individually invalid
    /// are dropped while valid ones survive.
    #[test]
    fn load_drops_invalid_fields() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(load(dir.path()), AppSettings::default());

        std::fs::write(file_path(dir.path()), "{garbage").unwrap();
        assert_eq!(load(dir.path()), AppSettings::default());

        std::fs::write(
            file_path(dir.path()),
            r#"{"sample_rate":44100,"buffer_size":"big","latency_offset_ms":12.5,"display_name":"Sam","library_folders":["/a",7,"/b"],"nope":1}"#,
        )
        .unwrap();
        let s = load(dir.path());
        assert_eq!(s.sample_rate, Some(44_100));
        assert_eq!(s.buffer_size, None);
        assert_eq!(s.latency_offset_ms, Some(12.5));
        assert_eq!(s.display_name.as_deref(), Some("Sam"));
        assert_eq!(s.library_folders, vec!["/a".to_string(), "/b".to_string()]);

        // A non-string name is dropped; the rest still loads.
        std::fs::write(
            file_path(dir.path()),
            r#"{"display_name":7,"latency_offset_ms":5.0}"#,
        )
        .unwrap();
        let s = load(dir.path());
        assert_eq!(s.display_name, None);
        assert_eq!(s.latency_offset_ms, Some(5.0));
    }
}
