//! Hosted plugins: the [`Rack`] keeps one live instance per plugin slot
//! in the project and hands the engine its audio halves. What loads a
//! plugin is behind [`PluginBackend`], so tests use a fake and
//! [`crate::vst3`] holds all the native code.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rdaw_core::{CoreError, PluginInfo, PluginSlot, Project};
use rdaw_engine::{PluginNote, PluginProcessor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Most params `get_plugin` returns at once (big synths have thousands).
const PARAMS_MAX: usize = 64;

/// One plugin param as the host reports it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostParam {
    /// VST3 param id, as a string (the doc and tools use it as a key).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Current normalized value.
    pub value: f64,
    /// The value in the plugin's own units.
    pub display: String,
    /// Default normalized value.
    pub default: f64,
}

/// A loaded plugin: the engine's audio half plus the control half. Every
/// control call may block; none runs on the audio thread.
pub trait HostedPlugin: PluginProcessor {
    /// Writable params whose name contains `filter` (and whose id is in
    /// `ids`, when not empty): `max` of them from `offset`, and how many
    /// matched in all.
    fn params(
        &self,
        filter: &str,
        ids: &[u32],
        offset: usize,
        max: usize,
    ) -> (Vec<HostParam>, usize);
    /// Whether `id` is a writable param.
    fn has_param(&self, id: u32) -> bool;
    /// Set normalized param values.
    fn set_params(&self, values: &[(u32, f64)]);
    /// The plugin's own saved state.
    fn save_state(&self) -> Result<Vec<u8>, String>;
    /// Restore a saved state.
    fn load_state(&self, state: &[u8]) -> Result<(), String>;
    /// Whether the plugin's window changed something since the last call.
    fn take_edited(&self) -> bool;
    /// Whether the plugin has a window.
    fn has_window(&self) -> bool;
    /// Open (or raise) the plugin's window.
    fn open_window(&self) -> Result<(), String>;
    /// Play one note now, over whatever is sounding.
    fn audition(&self, note: PluginNote<'static>);
}

/// Loads plugins. `path` always comes from this machine's scan.
pub trait PluginBackend: Send + Sync {
    /// Load class `uid` from `path`, ready to process.
    fn load(
        &self,
        path: &Path,
        uid: &str,
        sample_rate: u32,
        offline: bool,
    ) -> Result<Arc<dyn HostedPlugin>, String>;
    /// Every plugin file in the standard folders.
    fn files(&self) -> Vec<PathBuf>;
    /// Read what a file holds, without risking this process.
    fn probe(&self, path: &Path) -> Result<Vec<PluginInfo>, String>;
}

/// The machine's scan result, kept in `<settings dir>/plugins.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Installed {
    #[serde(flatten)]
    info: PluginInfo,
    path: PathBuf,
}

/// A running or finished scan.
#[derive(Debug, Default)]
struct Scan {
    running: bool,
    scanned: usize,
    total: usize,
    failed: Vec<String>,
    found: Vec<Installed>,
    /// A finished result [`Rack::poll_scan`] has not picked up yet.
    ready: bool,
}

struct Entry {
    uid: String,
    state: Option<String>,
    params: BTreeMap<String, f64>,
    sample_rate: u32,
    plugin: Result<Arc<dyn HostedPlugin>, String>,
}

/// The audio halves by slot id, as `EngineProject::attach_plugins` takes.
pub type Processors = HashMap<String, Arc<dyn PluginProcessor>>;

/// See the module docs.
pub struct Rack {
    backend: Arc<dyn PluginBackend>,
    installed: Vec<Installed>,
    entries: HashMap<String, Entry>,
    /// Slots a peer added or changed, silent until `allow_plugin`.
    blocked: HashSet<String>,
    scan: Arc<Mutex<Scan>>,
    file: Option<PathBuf>,
}

fn param_values(params: &BTreeMap<String, f64>) -> Vec<(u32, f64)> {
    params
        .iter()
        .filter_map(|(k, v)| Some((k.parse().ok()?, *v)))
        .collect()
}

/// Put `slot`'s stored state and params into a fresh instance.
fn restore(plugin: &dyn HostedPlugin, slot: &PluginSlot) -> Result<(), String> {
    if let Some(state) = &slot.plugin.state {
        let bytes = STANDARD
            .decode(state)
            .map_err(|_| "its saved settings are damaged".to_string())?;
        plugin.load_state(&bytes)?;
    }
    plugin.set_params(&param_values(slot.params));
    Ok(())
}

impl Rack {
    /// A rack loading through `backend`.
    pub fn new(backend: Arc<dyn PluginBackend>) -> Self {
        Self {
            backend,
            installed: Vec::new(),
            entries: HashMap::new(),
            blocked: HashSet::new(),
            scan: Arc::default(),
            file: None,
        }
    }

    /// Load the last scan from `<dir>/plugins.json`; a missing or bad
    /// file is an empty list.
    pub fn load_catalog(&mut self, dir: &Path) {
        let file = dir.join("plugins.json");
        self.installed = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.file = Some(file);
    }

    /// The catalog for [`rdaw_core::Core::set_plugins`].
    pub fn catalog(&self) -> Vec<PluginInfo> {
        self.installed.iter().map(|i| i.info.clone()).collect()
    }

    fn path_of(&self, uid: &str) -> Option<&Path> {
        self.installed
            .iter()
            .find(|i| i.info.uid.eq_ignore_ascii_case(uid))
            .map(|i| i.path.as_path())
    }

    fn load(
        &self,
        slot: &PluginSlot,
        rate: u32,
        offline: bool,
    ) -> Result<Arc<dyn HostedPlugin>, String> {
        let path = self
            .path_of(&slot.plugin.uid)
            .ok_or("it is not installed on this computer")?;
        let plugin = self.backend.load(path, &slot.plugin.uid, rate, offline)?;
        restore(plugin.as_ref(), slot)?;
        Ok(plugin)
    }

    /// Make the loaded instances match `project` and return their audio
    /// halves. Loading is slow the first time; later calls only apply
    /// what changed. Instances the project no longer has are released.
    // shortcut: loads on the calling thread, so a heavy plugin (Kontakt)
    // stalls the next command. Move to a job if that hurts.
    pub fn sync(&mut self, project: &Project, rate: u32) -> Processors {
        let slots = project.plugins();
        self.entries
            .retain(|id, _| slots.iter().any(|s| s.id == id));
        self.blocked.retain(|id| slots.iter().any(|s| s.id == id));
        for slot in &slots {
            if self.blocked.contains(slot.id) {
                self.entries.remove(slot.id);
                continue;
            }
            let reusable = match self.entries.get_mut(slot.id) {
                Some(e) if e.uid == slot.plugin.uid && e.sample_rate == rate => update(e, slot),
                _ => false,
            };
            if !reusable {
                let plugin = self.load(slot, rate, false);
                self.entries.insert(
                    slot.id.to_string(),
                    Entry {
                        uid: slot.plugin.uid.clone(),
                        state: slot.plugin.state.clone(),
                        params: slot.params.clone(),
                        sample_rate: rate,
                        plugin,
                    },
                );
            }
        }
        self.entries
            .iter()
            .filter_map(|(id, e)| {
                let p: Arc<dyn PluginProcessor> = e.plugin.as_ref().ok()?.clone();
                Some((id.clone(), p))
            })
            .collect()
    }

    /// Separate instances for an offline render, so it never touches
    /// what is playing live.
    pub fn offline(&self, project: &Project, rate: u32) -> Processors {
        project
            .plugins()
            .iter()
            .filter(|s| !self.blocked.contains(s.id))
            .filter_map(|s| {
                let p: Arc<dyn PluginProcessor> = self.load(s, rate, true).ok()?;
                Some((s.id.to_string(), p))
            })
            .collect()
    }

    /// Slots whose plugin or state is not what this machine loaded came
    /// from a peer: block them until the user allows them.
    pub fn block_foreign(&mut self, project: &Project) {
        for s in project.plugins() {
            let known = self
                .entries
                .get(s.id)
                .is_some_and(|e| e.uid == s.plugin.uid && e.state == s.plugin.state);
            if !known {
                self.blocked.insert(s.id.to_string());
            }
        }
    }

    /// Lift a block; the next [`Self::sync`] loads the plugin.
    pub fn allow(&mut self, id: &str) {
        self.blocked.remove(id);
    }

    /// `(id, state)` for every plugin its own window changed since the
    /// last call. The caller stores them in the project.
    pub fn harvest(&mut self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (id, e) in &mut self.entries {
            let Ok(plugin) = &e.plugin else { continue };
            if !plugin.take_edited() {
                continue;
            }
            let Ok(bytes) = plugin.save_state() else {
                continue;
            };
            let state = STANDARD.encode(bytes);
            if e.state.as_deref() != Some(&state) {
                e.state = Some(state.clone());
                e.params.clear();
                out.push((id.clone(), state));
            }
        }
        out
    }

    /// The loaded plugin at `id`, or why there is none.
    pub fn get(&self, id: &str) -> Result<&dyn HostedPlugin, CoreError> {
        let fail = |code, m: String| Err(CoreError::new(code, m));
        match self.entries.get(id).map(|e| &e.plugin) {
            Some(Ok(p)) => Ok(p.as_ref()),
            Some(Err(m)) => fail("plugin_unavailable", format!("the plugin cannot run: {m}")),
            None if self.blocked.contains(id) => fail(
                "plugin_blocked",
                format!("another person added or changed this plugin; the user must allow it first: allow_plugin {{\"id\":\"{id}\"}}"),
            ),
            None => fail(
                "invalid_args",
                format!("no plugin at \"{id}\". Pass an effect id, or a track id for an instrument"),
            ),
        }
    }

    /// `get_plugin`'s reply for `slot`.
    pub fn describe(
        &self,
        slot: &PluginSlot,
        filter: &str,
        ids: &[String],
        offset: usize,
    ) -> Result<Value, CoreError> {
        let (status, message) = match self.entries.get(slot.id).map(|e| &e.plugin) {
            Some(Ok(_)) => ("ready", String::new()),
            _ if self.blocked.contains(slot.id) => (
                "blocked",
                "Someone else added or changed this plugin. Allow it to hear it.".into(),
            ),
            _ if self.path_of(&slot.plugin.uid).is_none() => (
                "missing",
                format!("{} is not installed on this computer.", slot.plugin.name),
            ),
            // The plugin's own reason reaches agents through `get`'s error.
            _ => (
                "failed",
                format!("{} could not start on this computer.", slot.plugin.name),
            ),
        };
        let plugin = self.get(slot.id).ok();
        let mut want = Vec::with_capacity(ids.len());
        if let Some(p) = plugin {
            let bad: Vec<&str> = ids
                .iter()
                .filter(|i| !i.parse().is_ok_and(|n| p.has_param(n)))
                .map(String::as_str)
                .collect();
            if !bad.is_empty() {
                return Err(CoreError::new(
                    "invalid_args",
                    format!(
                        "unknown param ids for \"{}\": {}. Find ids with get_plugin {{\"id\":\"{}\",\"filter\":\"<name text>\"}}",
                        slot.id,
                        bad.join(", "),
                        slot.id
                    ),
                ));
            }
            want.extend(ids.iter().filter_map(|i| i.parse::<u32>().ok()));
        }
        let (params, total) = plugin.map_or((Vec::new(), 0), |p| {
            p.params(filter, &want, offset, PARAMS_MAX)
        });
        if offset > 0 && offset >= total {
            return Err(CoreError::new(
                "invalid_args",
                format!(
                    "offset {offset} is past the end: {total} params match. Use offset 0–{}",
                    total.saturating_sub(1)
                ),
            ));
        }
        let next = offset + params.len();
        Ok(json!({
            "id": slot.id,
            "name": slot.plugin.name,
            "status": status,
            "message": message,
            "has_window": plugin.is_some_and(|p| p.has_window()),
            "params": params,
            "total_params": total,
            "offset": offset,
            "next_offset": (next < total).then_some(next),
        }))
    }

    /// `set_plugin_param`'s check that `param` exists, when the plugin
    /// is loaded here (a missing plugin keeps its stored params).
    pub fn check_param(&self, id: &str, param: &str) -> Result<(), CoreError> {
        let Ok(p) = self.get(id) else { return Ok(()) };
        if param.parse().is_ok_and(|n| p.has_param(n)) {
            return Ok(());
        }
        let (some, total) = p.params("", &[], 0, 20);
        let list: Vec<String> = some
            .iter()
            .map(|p| format!("{} ({})", p.id, p.name))
            .collect();
        Err(CoreError::new(
            "invalid_args",
            format!(
                "unknown plugin param \"{param}\". First {} of {total}: {}. Find others with get_plugin {{\"id\":\"{id}\",\"filter\":\"<text>\"}}",
                list.len(),
                list.join(", ")
            ),
        ))
    }

    /// Start a background scan (a no-op while one runs).
    pub fn start_scan(&mut self) {
        {
            let mut s = self.scan.lock().unwrap_or_else(|p| p.into_inner());
            if s.running {
                return;
            }
            *s = Scan {
                running: true,
                ..Scan::default()
            };
        }
        let (scan, backend) = (Arc::clone(&self.scan), Arc::clone(&self.backend));
        std::thread::spawn(move || {
            let lock = || scan.lock().unwrap_or_else(|p| p.into_inner());
            let files = backend.files();
            lock().total = files.len();
            for path in files {
                let res = backend.probe(&path);
                let mut s = lock();
                s.scanned += 1;
                match res {
                    Ok(infos) => s.found.extend(infos.into_iter().map(|info| Installed {
                        info,
                        path: path.clone(),
                    })),
                    Err(_) => s.failed.push(
                        path.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                    ),
                }
            }
            let mut s = lock();
            s.found.sort_by_key(|i| i.info.name.to_lowercase());
            s.running = false;
            s.ready = true;
        });
    }

    fn adopt_scan(&mut self, found: Vec<Installed>) {
        self.installed = found;
        // A plugin that was missing may be there now.
        self.entries.retain(|_, e| e.plugin.is_ok());
        if let Some(file) = &self.file {
            // Losing this cache only costs a rescan.
            let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new("")));
            let _ = std::fs::write(
                file,
                serde_json::to_vec(&self.installed).unwrap_or_default(),
            );
        }
    }

    /// Adopt a finished scan; `true` when the catalog changed.
    pub fn poll_scan(&mut self) -> bool {
        let found = {
            let mut s = self.scan.lock().unwrap_or_else(|p| p.into_inner());
            if !std::mem::take(&mut s.ready) {
                return false;
            }
            std::mem::take(&mut s.found)
        };
        self.adopt_scan(found);
        true
    }

    /// `list_plugins`' reply, plus whether it adopted a finished scan. The
    /// scan state is adopted and sampled under one lock acquisition: a scan
    /// finishing halfway through the reply must not pair `scanning: false`
    /// with the pre-scan catalog.
    pub fn list(&mut self) -> (Value, bool) {
        let mut found = None;
        let (scanning, scanned, total, failed) = {
            let mut s = self.scan.lock().unwrap_or_else(|p| p.into_inner());
            if std::mem::take(&mut s.ready) {
                found = Some(std::mem::take(&mut s.found));
            }
            (s.running, s.scanned, s.total, s.failed.clone())
        };
        let adopted = found.is_some();
        if let Some(found) = found {
            self.adopt_scan(found);
        }
        (
            json!({
                "plugins": self.catalog(),
                "scanning": scanning,
                "scanned": scanned,
                "total": total,
                "failed": failed,
            }),
            adopted,
        )
    }
}

/// Bring a loaded entry to `slot`'s state and params in place; `false`
/// when only a fresh instance can (a reset to the plugin's defaults).
fn update(e: &mut Entry, slot: &PluginSlot) -> bool {
    let Ok(plugin) = &e.plugin else { return true };
    let dropped = e.params.keys().any(|k| !slot.params.contains_key(k));
    if e.state != slot.plugin.state || dropped {
        if slot.plugin.state.is_none() || restore(plugin.as_ref(), slot).is_err() {
            return false;
        }
    } else {
        let changed: Vec<(u32, f64)> = param_values(slot.params)
            .into_iter()
            .filter(|(id, v)| e.params.get(&id.to_string()) != Some(v))
            .collect();
        if !changed.is_empty() {
            plugin.set_params(&changed);
        }
    }
    e.state = slot.plugin.state.clone();
    e.params = slot.params.clone();
    true
}

/// VST3, or nothing in builds without the `vst3` feature.
pub fn default_backend() -> Arc<dyn PluginBackend> {
    #[cfg(feature = "vst3")]
    return Arc::new(crate::vst3::Vst3Backend);
    #[cfg(not(feature = "vst3"))]
    return Arc::new(NoBackend);
}

/// [`default_backend`] without the `vst3` feature.
#[cfg(not(feature = "vst3"))]
struct NoBackend;

#[cfg(not(feature = "vst3"))]
impl PluginBackend for NoBackend {
    fn load(&self, _: &Path, _: &str, _: u32, _: bool) -> Result<Arc<dyn HostedPlugin>, String> {
        Err("this build has no plugin support".into())
    }
    fn files(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn probe(&self, _: &Path) -> Result<Vec<PluginInfo>, String> {
        Err("this build has no plugin support".into())
    }
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
