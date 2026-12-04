//! CLI agents: the user's own installed coding-agent CLIs (`claude -p`,
//! `codex exec`) as agent-panel backends. Pattern borrowed from Epoptes'
//! quick-reply adapters.
//!
//! A run never edits the project itself: the CLI gets ONLY this app's MCP
//! server (url + bearer token in a private temp dir, built-in tools off) so
//! every change it makes is a normal `Command` through MCP. The prompt goes
//! on stdin (never argv: Windows `.cmd` shims mangle args). Output lines
//! stream to `on_line` raw; the UI parses them. The host must NOT hold the
//! dispatcher lock while a run is alive — the CLI's MCP calls need it.
//!
//! Not a `Command`: it is host session state like `set_mcp_server`, and
//! keeping it out of the tool list means a CLI agent can never start
//! another one (no recursion burning the user's quota).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// Hard cap per run: a stuck CLI must not keep billing the user's quota.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const STDERR_TAIL: usize = 2000;

/// Tools the in-app agent never sees (ui/src/agent/tools.ts HIDDEN_TOOLS;
/// a vitest drift test keeps them equal): the tx is the panel's, the MCP
/// token must not reach a provider, a peer's plugin needs the user's click.
pub const HIDDEN_TOOLS: [&str; 11] = [
    "begin_tx",
    "end_tx",
    "undo",
    "redo",
    "new_project",
    "open_project",
    "add_chat_message",
    "clear_chat",
    "get_mcp_server",
    "set_mcp_server",
    "allow_plugin",
];

/// (id, label, binary name). The id is what the UI sends.
pub const AGENTS: [(&str, &str, &str); 2] = [
    ("claude", "Claude Code", "claude"),
    ("codex", "Codex CLI", "codex"),
];

fn agent(id: &str) -> Result<(&'static str, &'static str), String> {
    AGENTS
        .iter()
        .find(|a| a.0 == id)
        .map(|a| (a.1, a.2))
        .ok_or_else(|| {
            let ids: Vec<&str> = AGENTS.iter().map(|a| a.0).collect();
            format!(
                "Unknown CLI agent \"{id}\". Valid agents: {}.",
                ids.join(", ")
            )
        })
}

/// Where to look besides PATH: GUI apps on macOS get a bare PATH, so the
/// usual install spots are checked by hand.
fn extra_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(h) = home.map(PathBuf::from) {
        for d in [
            ".local/bin",
            ".claude/local",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
        ] {
            dirs.push(h.join(d));
        }
    }
    if let Some(a) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(a).join("npm"));
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(d));
    }
    dirs.extend(windows_dirs(
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    ));
    dirs
}

/// Windows spots a running app's stale PATH misses: WinGet installs
/// (`Links` + each `Packages\*` dir, added to PATH only for new logins), then
/// last the Claude desktop app's own bundled CLI (`%APPDATA%\Claude\claude-code\<ver>`,
/// newest first). Never `%LOCALAPPDATA%\AnthropicClaude`: that claude.exe is the desktop GUI.
fn windows_dirs(local: Option<PathBuf>, roaming: Option<PathBuf>) -> Vec<PathBuf> {
    let subdirs = |d: PathBuf| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort();
        v
    };
    let mut dirs = Vec::new();
    if let Some(l) = local {
        // Codex's own Windows installer.
        dirs.push(l.join("Programs").join("OpenAI").join("Codex").join("bin"));
        let winget = l.join("Microsoft").join("WinGet");
        dirs.push(winget.join("Links"));
        dirs.extend(subdirs(winget.join("Packages")));
    }
    if let Some(r) = roaming {
        let mut versions = subdirs(r.join("Claude").join("claude-code"));
        let key = |p: &PathBuf| -> Vec<u64> {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            name.split('.').map(|n| n.parse().unwrap_or(0)).collect()
        };
        versions.sort_by_key(|p| std::cmp::Reverse(key(p)));
        dirs.extend(versions);
    }
    dirs
}

/// Finds an agent's binary: `RDAW_CLI_<ID>_BIN` (tests, custom installs),
/// then PATH, then common install dirs. On Windows `.exe`, `.cmd`, `.bat`.
pub fn find_bin(id: &str) -> Option<PathBuf> {
    let (_, bin) = agent(id).ok()?;
    if let Some(p) = std::env::var_os(format!("RDAW_CLI_{}_BIN", id.to_uppercase())) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let path_dirs = std::env::split_paths(&current_path()).collect::<Vec<_>>();
    path_dirs
        .into_iter()
        .chain(extra_dirs())
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{bin}{e}"))))
        .find(|p| p.is_file())
}

/// PATH as it is now, not as it was when the app started: on Windows an
/// installer writes the new PATH to the registry and running apps never see
/// it, so the machine + user registry values are read fresh (then the
/// process PATH). Elsewhere, the process PATH.
pub fn current_path() -> std::ffi::OsString {
    let own = std::env::var_os("PATH").unwrap_or_default();
    if !cfg!(windows) {
        return own;
    }
    let mut parts: Vec<String> = [
        r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        r"HKCU\Environment",
    ]
    .iter()
    .filter_map(|key| reg_path(key))
    .collect();
    parts.push(own.to_string_lossy().into_owned());
    parts.join(";").into()
}

/// One registry PATH value via `reg query` (no extra crate), %VARS% expanded.
fn reg_path(key: &str) -> Option<String> {
    let mut cmd = Command::new("reg");
    cmd.args(["query", key, "/v", "Path"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    parse_reg_path(&text).map(|v| expand_env(&v, |k| std::env::var(k).ok()))
}

/// The data of the `Path` line in `reg query ... /v Path` output.
fn parse_reg_path(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let t = l.trim_start();
        let rest = t.get(4..).filter(|_| t[..4].eq_ignore_ascii_case("path"))?;
        let rest = rest.trim_start().strip_prefix("REG_")?;
        let (_, v) = rest.split_once(char::is_whitespace)?;
        Some(v.trim().to_string())
    })
}

/// Expands `%NAME%` from `get`; unknown names stay as written.
fn expand_env(s: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match get(name) {
                    Some(v) if !name.is_empty() => out.push_str(&v),
                    _ => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `[{id, label, installed, models?, default_model?}]` for the agent picker.
/// Codex's models come from its own cache, so the picker matches what
/// `codex` offers this account.
pub fn list() -> Value {
    Value::Array(
        AGENTS
            .iter()
            .map(|(id, label, _)| {
                let mut v = json!({"id": id, "label": label, "installed": find_bin(id).is_some()});
                if *id == "codex" {
                    let home = codex_home();
                    let models = home
                        .as_ref()
                        .and_then(|h| std::fs::read_to_string(h.join("models_cache.json")).ok())
                        .map(|s| codex_models(&s))
                        .unwrap_or_default();
                    if !models.is_empty() {
                        v["models"] = json!(models);
                    }
                    let default = home
                        .and_then(|h| std::fs::read_to_string(h.join("config.toml")).ok())
                        .and_then(|s| codex_default_model(&s));
                    if let Some(m) = default {
                        v["default_model"] = json!(m);
                    }
                }
                v
            })
            .collect(),
    )
}

/// `$CODEX_HOME`, else `~/.codex`.
fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".codex"))
        })
}

/// Listed model slugs from Codex's `models_cache.json` (untrusted: only
/// ids `check_model` accepts, `visibility:"list"`, by `priority`, max 40).
fn codex_models(cache: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(cache).unwrap_or(Value::Null);
    let mut ms: Vec<(i64, String)> = v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let slug = m["slug"].as_str()?.to_string();
            check_model(&Some(slug.clone())).ok()?;
            Some((m["priority"].as_i64().unwrap_or(i64::MAX), slug))
        })
        .collect();
    ms.sort_by_key(|(p, _)| *p);
    ms.into_iter().map(|(_, s)| s).take(40).collect()
}

/// The top-level `model = "..."` in Codex's `config.toml` (before any
/// `[table]`), if it is a valid id.
fn codex_default_model(config: &str) -> Option<String> {
    config
        .lines()
        .map(str::trim)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "model")
                .then(|| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        })
        .filter(|m| check_model(&Some(m.clone())).is_ok())
}

/// One run request from the UI.
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub agent: String,
    /// The whole prompt (history + new message); sent on stdin.
    pub prompt: String,
    /// The DAW system prompt (ui/src/agent/system.md).
    pub system: String,
    /// Model alias/id; None = the CLI's own default.
    pub model: Option<String>,
    /// Effort level (one of EFFORTS); None = the CLI's own default.
    pub effort: Option<String>,
    pub mcp_url: String,
    pub mcp_token: String,
}

/// Levels both CLIs accept (Claude `--effort`, Codex `model_reasoning_effort`).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

fn check_effort(effort: &Option<String>) -> Result<(), String> {
    match effort {
        Some(e) if !EFFORTS.contains(&e.as_str()) => Err(format!(
            "\"effort\" must be one of {} (or omitted for the CLI's default); got \"{e}\".",
            EFFORTS.join(", ")
        )),
        _ => Ok(()),
    }
}

fn check_model(model: &Option<String>) -> Result<(), String> {
    match model {
        Some(m)
            if m.is_empty()
                || m.len() > 80
                || !m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/-[]".contains(c)) =>
        {
            Err(format!(
                "\"model\" must be 1-80 letters, digits or ._:/-[] (e.g. sonnet, opus, gpt-5.5); got \"{m}\"."
            ))
        }
        _ => Ok(()),
    }
}

/// argv (after the binary), extra env, and the stdin text for one run.
/// Files the CLI needs are written into `dir` (private, removed after).
/// (argv, env, stdin) for one run.
pub type Built = (Vec<String>, Vec<(String, String)>, String);

pub fn build(spec: &RunSpec, dir: &Path) -> Result<Built, String> {
    agent(&spec.agent)?;
    check_model(&spec.model)?;
    check_effort(&spec.effort)?;
    let s = |v: &str| v.to_string();
    let io = |e: std::io::Error| format!("could not write the agent's temp files: {e}");
    // Both clients receive the DAW rules as instructions, not chat history.
    let system = dir.join("system.md");
    std::fs::write(&system, &spec.system).map_err(io)?;
    match spec.agent.as_str() {
        "claude" => {
            let mcp = dir.join("mcp.json");
            std::fs::write(
                &mcp,
                json!({"mcpServers": {"rdaw": {
                    "type": "http",
                    "url": spec.mcp_url,
                    "headers": {"Authorization": format!("Bearer {}", spec.mcp_token)},
                }}})
                .to_string(),
            )
            .map_err(io)?;
            let mut args = vec![
                s("-p"),
                s("--output-format"),
                s("stream-json"),
                s("--verbose"),
                s("--mcp-config"),
                mcp.to_string_lossy().into_owned(),
                s("--strict-mcp-config"),
                // Built-in tools off (no disk, no shell); only our MCP server.
                s("--tools"),
                s(""),
                s("--allowedTools"),
                s("mcp__rdaw"),
                // The UI wraps the run in one undo step; the agent must not close it.
                s("--disallowedTools"),
                HIDDEN_TOOLS.map(|t| format!("mcp__rdaw__{t}")).join(","),
                s("--append-system-prompt-file"),
                system.to_string_lossy().into_owned(),
                // No user hooks/plugins in this nested run.
                s("--setting-sources"),
                s("project"),
                s("--no-session-persistence"),
            ];
            if let Some(m) = &spec.model {
                args.extend([s("--model"), m.clone()]);
            }
            if let Some(e) = &spec.effort {
                args.extend([s("--effort"), e.clone()]);
            }
            Ok((args, vec![], spec.prompt.clone()))
        }
        "codex" => {
            // Values that are not valid TOML are taken as raw strings by -c,
            // so no quotes are needed (quotes break through .cmd shims).
            let mut args = vec![
                s("exec"),
                s("--json"),
                s("--skip-git-repo-check"),
                s("--ephemeral"),
                s("--sandbox"),
                s("read-only"),
                s("-c"),
                s("approval_policy=never"),
                // Give Codex its own DAW-specific base instructions. Using a
                // file rather than a multiline -c value keeps Windows .cmd
                // shims from mangling the prompt or hitting argv length limits.
                s("-c"),
                format!("model_instructions_file={}", system.display()),
                s("-c"),
                format!("mcp_servers.rdaw.url={}", spec.mcp_url),
                s("-c"),
                s("mcp_servers.rdaw.bearer_token_env_var=RDAW_MCP_TOKEN"),
                // approval_policy=never DENIES MCP calls that need approval;
                // our server only exposes DAW commands, so allow them.
                s("-c"),
                s("mcp_servers.rdaw.default_tools_approval_mode=approve"),
                // TOML literal strings ('…'): no double quotes to mangle.
                s("-c"),
                format!(
                    "mcp_servers.rdaw.disabled_tools=[{}]",
                    HIDDEN_TOOLS.map(|t| format!("'{t}'")).join(",")
                ),
            ];
            if let Some(m) = &spec.model {
                args.extend([s("-m"), m.clone()]);
            }
            if let Some(e) = &spec.effort {
                args.extend([s("-c"), format!("model_reasoning_effort={e}")]);
            }
            args.push(s("-"));
            Ok((
                args,
                vec![(s("RDAW_MCP_TOKEN"), spec.mcp_token.clone())],
                spec.prompt.clone(),
            ))
        }
        _ => unreachable!("agent() validated the id"),
    }
}

/// A live run. Dropping it does not stop the child; call [`Run::stop`].
#[derive(Clone)]
pub struct Run {
    child: Arc<Mutex<Option<Child>>>,
}

impl Run {
    /// Kills the CLI (and, on Windows, its child processes).
    pub fn stop(&self) {
        if let Some(c) = self
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            #[cfg(windows)]
            {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &c.id().to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            // Own process group (see start): npm shims spawn a child that
            // would otherwise keep the stdout pipe open after the kill.
            #[cfg(unix)]
            {
                let _ = Command::new("kill")
                    .args(["-KILL", &format!("-{}", c.id())])
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = c.kill();
        }
    }
}

/// Starts `spec` and returns at once. `on_line` gets each stdout line;
/// `on_exit(code, stderr_tail)` fires once at the end (code None = killed
/// or timed out). The temp dir is removed after exit.
pub fn start(
    spec: &RunSpec,
    on_line: impl Fn(String) + Send + 'static,
    on_exit: impl FnOnce(Option<i32>, String) + Send + 'static,
) -> Result<Run, String> {
    let (label, _) = agent(&spec.agent)?;
    let bin = find_bin(&spec.agent).ok_or_else(|| {
        format!("{label} is not installed on this computer (or not on PATH). Install it, sign in once in a terminal, then try again.")
    })?;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rdaw-agent-{}-{n}", std::process::id()));
    let mut mk = std::fs::DirBuilder::new();
    mk.recursive(true);
    #[cfg(unix)]
    {
        // The dir holds the MCP token: owner-only.
        use std::os::unix::fs::DirBuilderExt;
        mk.mode(0o700);
    }
    mk.create(&dir)
        .map_err(|e| format!("could not create a temp dir for the agent: {e}"))?;
    let built = build(spec, &dir);
    let (args, env, stdin_text) = match built {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    let mut cmd = Command::new(&bin);
    // npm/nvm installs are `#!/usr/bin/env node` scripts and a macOS GUI app
    // has a bare PATH: node usually sits next to the CLI, so put its dir first.
    if let Some(bin_dir) = bin.parent() {
        // The fresh PATH: a Node installed after the app started still runs.
        let rest = current_path();
        if let Ok(path) = std::env::join_paths(
            std::iter::once(bin_dir.to_path_buf()).chain(std::env::split_paths(&rest)),
        ) {
            cmd.env("PATH", path);
        }
    }
    cmd.args(&args)
        .envs(env)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash.
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("could not start {label} ({}): {e}", bin.display()));
        }
    };
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    std::thread::spawn(move || {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(stdin_text.as_bytes());
        }
        // Dropping stdin closes it: the CLI sees EOF and starts.
    });
    let tail = Arc::new(Mutex::new(String::new()));
    let tail_w = Arc::clone(&tail);
    let err_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut buf);
        }
        let cut = buf.len().saturating_sub(STDERR_TAIL);
        let cut = (cut..=buf.len())
            .find(|&i| buf.is_char_boundary(i))
            .unwrap_or(buf.len());
        *tail_w.lock().unwrap_or_else(|e| e.into_inner()) = buf[cut..].to_string();
    });
    let run = Run {
        child: Arc::new(Mutex::new(Some(child))),
    };
    let watchdog = run.clone();
    std::thread::spawn(move || {
        // After exit the child is taken, so this stop is a no-op.
        std::thread::sleep(RUN_TIMEOUT);
        watchdog.stop();
    });
    let waiter = run.clone();
    std::thread::spawn(move || {
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if !line.trim().is_empty() {
                    on_line(line);
                }
            }
        }
        let code = loop {
            let mut g = waiter.child.lock().unwrap_or_else(|e| e.into_inner());
            match g.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => {
                    g.take();
                    break status.code();
                }
                Some(Ok(None)) => {}
                _ => break None,
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = err_thread.join();
        let _ = std::fs::remove_dir_all(&dir);
        let t = tail.lock().unwrap_or_else(|e| e.into_inner()).clone();
        on_exit(code, t);
    });
    Ok(run)
}

/// Live runs by UI-chosen id, for hosts (Tauri) to stop them.
#[derive(Default)]
pub struct Runs(Mutex<HashMap<u64, Run>>);

impl Runs {
    pub fn insert(&self, id: u64, run: Run) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, run);
    }
    pub fn remove(&self, id: u64) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }
    /// Stops run `id`; a finished or unknown id is a no-op.
    pub fn stop(&self, id: u64) {
        if let Some(r) = self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
            r.stop();
        }
    }
}

/// Turns MCP on (idempotent) and returns its `(url, token)` for a run.
/// Holds the dispatcher lock only for this call, never during the run.
pub async fn mcp_endpoint(
    dispatcher: &crate::host::SharedDispatcher,
) -> Result<(String, String), String> {
    let mut d = dispatcher.lock().await;
    let v = d
        .call_tagged("cmd", "set_mcp_server", json!({"enabled": true}))
        .map_err(|e| {
            format!(
                "could not start the MCP server the agent needs: {}",
                e.message
            )
        })?
        .value;
    match (v["url"].as_str(), v["token"].as_str()) {
        (Some(u), Some(t)) => Ok((u.to_string(), t.to_string())),
        _ => Err("the MCP server started without a url/token".to_string()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn reads_codex_models_and_default() {
        let cache = r#"{"models":[
            {"slug":"gpt-b","visibility":"list","priority":2},
            {"slug":"hidden","visibility":"hide","priority":0},
            {"slug":"gpt-a","visibility":"list","priority":1},
            {"slug":"bad id;rm","visibility":"list","priority":3}]}"#;
        assert_eq!(super::codex_models(cache), ["gpt-a", "gpt-b"]);
        assert!(super::codex_models("not json").is_empty());
        let cfg = "model = \"gpt-a\"\nmodel_reasoning_effort = \"medium\"\n[profiles.x]\nmodel = \"other\"\n";
        assert_eq!(super::codex_default_model(cfg).as_deref(), Some("gpt-a"));
        assert_eq!(super::codex_default_model("[t]\nmodel = \"x\""), None);
    }

    #[test]
    fn reads_the_registry_path_line() {
        let out = "\r\nHKEY_CURRENT_USER\\Environment\r\n    PathExt    REG_SZ    .COM\r\n    Path    REG_EXPAND_SZ    %LOCALAPPDATA%\\Programs\\OpenAI\\Codex\\bin;C:\\Tools\r\n\r\n";
        let v = super::parse_reg_path(out).unwrap();
        assert_eq!(v, "%LOCALAPPDATA%\\Programs\\OpenAI\\Codex\\bin;C:\\Tools");
        let get =
            |k: &str| (k == "LOCALAPPDATA").then(|| "C:\\Users\\a\\AppData\\Local".to_string());
        assert_eq!(
            super::expand_env(&v, get),
            "C:\\Users\\a\\AppData\\Local\\Programs\\OpenAI\\Codex\\bin;C:\\Tools"
        );
        // Unknown names and a lone % stay as written.
        assert_eq!(super::expand_env("%NOPE%;50%", |_| None), "%NOPE%;50%");
        assert_eq!(super::parse_reg_path("ERROR: not found"), None);
    }

    use super::*;
    use std::sync::mpsc;

    fn spec(agent: &str) -> RunSpec {
        RunSpec {
            agent: agent.into(),
            prompt: "make a beat".into(),
            system: "SYS".into(),
            model: Some("sonnet".into()),
            effort: Some("high".into()),
            mcp_url: "http://127.0.0.1:4848/mcp".into(),
            mcp_token: "tok123".into(),
        }
    }

    #[test]
    fn windows_dirs_find_winget_and_newest_desktop_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let (local, roaming) = (tmp.path().join("Local"), tmp.path().join("Roaming"));
        let pkg = local.join("Microsoft/WinGet/Packages/Anthropic.ClaudeCode_x");
        std::fs::create_dir_all(&pkg).unwrap();
        for v in ["2.1.4", "2.1.32", "2.0.99"] {
            std::fs::create_dir_all(roaming.join("Claude/claude-code").join(v)).unwrap();
        }
        let dirs = windows_dirs(Some(local.clone()), Some(roaming.clone()));
        let names: Vec<String> = dirs
            .iter()
            .map(|d| d.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "bin", // Programs\OpenAI\Codex\bin
                "Links",
                "Anthropic.ClaudeCode_x",
                "2.1.32",
                "2.1.4",
                "2.0.99"
            ]
        );
        assert_eq!(windows_dirs(None, None), Vec::<PathBuf>::new());
    }

    #[test]
    fn claude_args_lock_it_to_our_mcp_server() {
        let dir = std::env::temp_dir().join("rdaw-cli-test-args");
        std::fs::create_dir_all(&dir).unwrap();
        let (args, env, stdin) = build(&spec("claude"), &dir).unwrap();
        assert!(args.windows(2).any(|w| w == ["--tools", ""]));
        assert!(args.contains(&"--strict-mcp-config".to_string()));
        assert!(args
            .windows(2)
            .any(|w| w == ["--allowedTools", "mcp__rdaw"]));
        let deny = &args[args.iter().position(|a| a == "--disallowedTools").unwrap() + 1];
        assert!(deny.contains("mcp__rdaw__set_mcp_server") && deny.contains("mcp__rdaw__end_tx"));
        assert!(args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(
            !args.iter().any(|a| a.contains("tok123")),
            "token never on argv"
        );
        assert!(env.is_empty());
        assert_eq!(stdin, "make a beat");
        assert_eq!(
            std::fs::read_to_string(dir.join("system.md")).unwrap(),
            "SYS"
        );
        let mcp = std::fs::read_to_string(dir.join("mcp.json")).unwrap();
        assert!(mcp.contains("Bearer tok123") && mcp.contains("4848/mcp"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_gets_token_by_env_and_system_from_file() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("rdaw cli test codex");
        std::fs::create_dir_all(&dir).unwrap();
        let spec = RunSpec {
            system: "Make music.\nUse \"rdaw\" only.\n".into(),
            ..spec("codex")
        };
        let (args, env, stdin) = build(&spec, &dir).unwrap();
        assert_eq!(args.last().unwrap(), "-");
        assert!(args
            .iter()
            .any(|a| a == "mcp_servers.rdaw.url=http://127.0.0.1:4848/mcp"));
        assert!(args
            .iter()
            .any(|a| a.starts_with("mcp_servers.rdaw.disabled_tools=['begin_tx','end_tx',")));
        // Without this, approval_policy=never denies every MCP tool call.
        assert!(args
            .iter()
            .any(|a| a == "mcp_servers.rdaw.default_tools_approval_mode=approve"));
        assert!(
            !args.iter().any(|a| a.contains('"')),
            "no double quotes through .cmd shims"
        );
        assert!(!args.iter().any(|a| a.contains("tok123")));
        assert_eq!(
            env,
            vec![("RDAW_MCP_TOKEN".to_string(), "tok123".to_string())]
        );
        assert_eq!(stdin, "make a beat");
        assert!(args
            .windows(2)
            .any(|w| w == ["-c", "model_reasoning_effort=high"]));
        assert!(args.iter().any(|a| a
            == &format!(
                "model_instructions_file={}",
                dir.join("system.md").display()
            )));
        assert_eq!(
            std::fs::read_to_string(dir.join("system.md")).unwrap(),
            spec.system
        );
        assert!(!args.iter().any(|a| a.contains("Make music.")));
    }

    #[test]
    fn bad_agent_and_model_errors_name_the_fix() {
        let dir = std::env::temp_dir();
        let e = build(
            &RunSpec {
                agent: "gpt".into(),
                ..spec("claude")
            },
            &dir,
        )
        .unwrap_err();
        assert!(e.contains("Valid agents: claude, codex"), "{e}");
        let e = build(
            &RunSpec {
                model: Some("x; rm -rf".into()),
                ..spec("claude")
            },
            &dir,
        )
        .unwrap_err();
        assert!(e.contains("\"model\" must be"), "{e}");
        let e = build(
            &RunSpec {
                effort: Some("turbo".into()),
                ..spec("codex")
            },
            &dir,
        )
        .unwrap_err();
        assert!(e.contains("low, medium, high, xhigh, max"), "{e}");
    }

    /// A fake CLI (a shell script) streams lines, reads stdin, and exits.
    #[test]
    fn start_streams_lines_and_cleans_up() {
        let bin = std::env::temp_dir().join("rdaw-fake-claude.sh");
        std::fs::write(&bin, "#!/bin/sh\nread -r p\necho '{\"type\":\"echo\",\"p\":\"'\"$p\"'\"}'\necho done\necho oops >&2\nexit 3\n").unwrap();
        std::process::Command::new("chmod")
            .args(["+x"])
            .arg(&bin)
            .status()
            .unwrap();
        // Safety: tests in this module are the only readers of this var.
        unsafe { std::env::set_var("RDAW_CLI_CLAUDE_BIN", &bin) };
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        let mut s = spec("claude");
        s.prompt = "hello\n".into();
        start(
            &s,
            move |l| tx.send(Some(l)).unwrap(),
            move |code, err| {
                tx2.send(None).unwrap();
                assert_eq!(code, Some(3));
                assert_eq!(err.trim(), "oops");
            },
        )
        .unwrap();
        let mut lines = vec![];
        while let Some(l) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            lines.push(l);
        }
        assert_eq!(
            lines,
            vec![r#"{"type":"echo","p":"hello"}"#.to_string(), "done".into()]
        );

        // Stop kills a CLI that would run for a long time.
        // A grandchild holding stdout (like an npm shim's node) dies too.
        std::fs::write(&bin, "#!/bin/sh\nsleep 30 &\nsleep 30\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let run = start(
            &spec("claude"),
            |_| {},
            move |code, _| tx.send(code).unwrap(),
        )
        .unwrap();
        run.stop();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), None);
        unsafe { std::env::remove_var("RDAW_CLI_CLAUDE_BIN") };
    }
}
