use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use rdaw_core::Core;
use rdaw_engine::InputSource;
use rdaw_headless::dispatch::{project_core, Dispatcher, OriginKind};
use tokio::sync::Mutex;

const DEFAULT_WS_ADDR: &str = "127.0.0.1:8765";

fn usage() -> &'static str {
    "Usage: rdaw-headless [--dump-schema [--out <dir>]]\n\
     \x20      rdaw-headless [--project <dir>] [--fake-input <wav>] (--ws [addr] | --mcp-stdio)\n\n\
     --dump-schema        write tools.json, schema.json and README.md\n\
     --out <dir>          output directory (default: <repo>/ui/src/gen)\n\
     --ws [addr]          serve the core over WebSocket+JSON for the UI and\n\
     \x20                   tests (default 127.0.0.1:8765; port 0 picks one)\n\
     --mcp-stdio         serve the core as an MCP stdio server for agents\n\
     --project <dir>     open <dir>/project.loro when it exists, else start\n\
     \x20                   a new project that save_project writes into <dir>\n\
     \x20                   (nothing is created on disk until save)\n\
     --fake-input <wav>  use <wav> as the recording input instead of a\n\
     \x20                   live device: every recording replays it from\n\
     \x20                   frame 0, then silence (tests/calibration)\n\
     --fake-loopback-ms <ms>\n\
     \x20                  use a fake loopback as the recording input: the\n\
     \x20                  engine's own output fed back, delayed <ms>\n\
     \x20                  (latency-compensation tests; exclusive with\n\
     \x20                  --fake-input)\n\
     --net-local-only    bind the multiplayer endpoint to 127.0.0.1 only —\n\
     \x20                  no relays or address lookup (tests/LAN; the\n\
     \x20                  endpoint binds lazily on the first create_invite\n\
     \x20                  or join regardless)"
}

enum Mode {
    /// No server: print the crate name like the stub did.
    Print,
    Ws(String),
    McpStdio,
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> ExitCode {
    #[cfg(feature = "vst3")]
    rdaw_headless::vst3::run_probe_if_requested();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        println!("{}", rdaw_headless::crate_name());
        return ExitCode::SUCCESS;
    }

    let mut dump_schema = false;
    let mut out: Option<PathBuf> = None;
    let mut ws: Option<String> = None;
    let mut mcp_stdio = false;
    let mut project: Option<PathBuf> = None;
    let mut fake_input: Option<String> = None;
    let mut fake_loopback_ms: Option<f64> = None;
    let mut net_local_only = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dump-schema" => dump_schema = true,
            "--out" => {
                i += 1;
                let Some(dir) = args.get(i) else {
                    eprintln!("error: --out requires a directory argument\n{}", usage());
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(dir));
            }
            "--ws" => {
                // Optional address: consume the next arg unless it is a flag.
                let take = args.get(i + 1).is_some_and(|a| !a.starts_with('-'));
                let addr = if take {
                    args[i + 1].clone()
                } else {
                    DEFAULT_WS_ADDR.to_owned()
                };
                if take {
                    i += 1;
                }
                ws = Some(addr);
            }
            "--mcp-stdio" => mcp_stdio = true,
            "--net-local-only" => net_local_only = true,
            "--fake-input" => {
                i += 1;
                let Some(wav) = args.get(i) else {
                    eprintln!("error: --fake-input requires a .wav path\n{}", usage());
                    return ExitCode::from(2);
                };
                fake_input = Some(wav.clone());
            }
            "--fake-loopback-ms" => {
                i += 1;
                let parsed = args.get(i).map(|s| s.parse::<f64>());
                match parsed {
                    Some(Ok(ms)) if ms.is_finite() && ms >= 0.0 => fake_loopback_ms = Some(ms),
                    _ => {
                        eprintln!(
                            "error: --fake-loopback-ms requires a non-negative number of milliseconds\n{}",
                            usage()
                        );
                        return ExitCode::from(2);
                    }
                }
            }
            "--project" => {
                i += 1;
                let Some(dir) = args.get(i) else {
                    eprintln!(
                        "error: --project requires a directory argument\n{}",
                        usage()
                    );
                    return ExitCode::from(2);
                };
                project = Some(PathBuf::from(dir));
            }
            "-h" | "--help" => {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("error: unknown argument '{other}'\n{}", usage());
                return ExitCode::from(2);
            }
        }
        i += 1;
    }

    if dump_schema {
        if ws.is_some() || mcp_stdio || project.is_some() {
            eprintln!(
                "error: --dump-schema cannot be combined with --ws/--mcp-stdio/--project\n{}",
                usage()
            );
            return ExitCode::from(2);
        }
        let dir = out.unwrap_or_else(rdaw_headless::schema::default_out_dir);
        if let Err(e) = rdaw_headless::schema::write_schema_dir(&dir) {
            eprintln!("error: failed to write schema to {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
        println!("wrote {}", dir.display());
        return ExitCode::SUCCESS;
    }

    if out.is_some() {
        eprintln!("error: --out is only valid with --dump-schema\n{}", usage());
        return ExitCode::from(2);
    }
    if ws.is_some() && mcp_stdio {
        eprintln!(
            "error: --ws and --mcp-stdio are mutually exclusive\n{}",
            usage()
        );
        return ExitCode::from(2);
    }
    if fake_input.is_some() && fake_loopback_ms.is_some() {
        eprintln!(
            "error: --fake-input and --fake-loopback-ms are mutually exclusive\n{}",
            usage()
        );
        return ExitCode::from(2);
    }

    let mode = match (ws, mcp_stdio) {
        (Some(addr), false) => Mode::Ws(addr),
        (None, true) => Mode::McpStdio,
        (None, false) => {
            if project.is_some() {
                eprintln!("error: --project requires --ws or --mcp-stdio\n{}", usage());
                return ExitCode::from(2);
            }
            if net_local_only {
                eprintln!(
                    "error: --net-local-only requires --ws or --mcp-stdio\n{}",
                    usage()
                );
                return ExitCode::from(2);
            }
            Mode::Print
        }
        (Some(_), true) => unreachable!("mutual exclusion checked above"),
    };

    if let Mode::Print = mode {
        println!("{}", rdaw_headless::crate_name());
        return ExitCode::SUCCESS;
    }

    // --project: open <dir>/project.loro when present; otherwise the dir is
    // only the fallback target for `save_project {}` (never created early).
    let (mut core, save_dir) = match &project {
        Some(dir) => match project_core(dir) {
            Ok(core) => (core, Some(dir.clone())),
            Err(e) => {
                eprintln!("error: cannot open --project \"{}\": {e}", dir.display());
                return ExitCode::FAILURE;
            }
        },
        None => (Core::new(), None),
    };

    // The taste memory lives in <app data>/taste ($RDAW_TASTE_DIR
    // overrides): opens the file-backed store, or warns once and keeps
    // the in-memory one — never fatal.
    rdaw_headless::open_taste_dir(&mut core);

    // App settings live in <app data>/settings.json
    // ($RDAW_SETTINGS_DIR overrides): loaded BEFORE `start_audio` so a
    // saved device selection/rate/buffer steers the first opens.
    let settings_dir = rdaw_headless::settings::settings_dir();
    rdaw_headless::settings::apply(&mut core, &rdaw_headless::settings::load(&settings_dir));

    // Both server modes run a live engine: `start_audio` opens the
    // default device under `audio-out` (else the wall-clock NullOutput,
    // 48 kHz/256-frame blocks), opens the default mic the same way, and
    // the dispatcher keeps the output alive until `serve` returns.
    // `install_input` runs after it on purpose: a --fake-input /
    // --fake-loopback-ms flag must win over the live mic ring.
    match mode {
        Mode::Ws(addr) => {
            let mut dispatcher = Dispatcher::new(core, save_dir, OriginKind::User);
            dispatcher.set_net_local_only(net_local_only);
            dispatcher.set_settings_dir(settings_dir.clone());
            rdaw_headless::audio::start_audio(&mut dispatcher);
            if let Err(e) = install_input(&mut dispatcher, fake_input.as_deref(), fake_loopback_ms)
            {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            let dispatcher = Arc::new(Mutex::new(dispatcher));
            match rdaw_headless::ws::serve(dispatcher, &addr).await {
                // The accept loop never returns Ok.
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: --ws {addr} failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::McpStdio => {
            let mut dispatcher = Dispatcher::new(core, save_dir, OriginKind::Agent);
            dispatcher.set_net_local_only(net_local_only);
            dispatcher.set_settings_dir(settings_dir.clone());
            rdaw_headless::audio::start_audio(&mut dispatcher);
            if let Err(e) = install_input(&mut dispatcher, fake_input.as_deref(), fake_loopback_ms)
            {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            let dispatcher = Arc::new(Mutex::new(dispatcher));
            match rdaw_headless::mcp::serve(dispatcher).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: --mcp-stdio failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::Print => unreachable!("handled above"),
    }
}

/// `--fake-input <wav>`: decode the file mono at the engine rate and
/// install it as the recording input — every capture replays it from
/// frame 0, then silence (Playwright/calibration use).
/// `--fake-loopback-ms <ms>`: install the engine's fake loopback
/// instead — the output fed back as input, delayed `ms` (latency
/// calibration and compensation tests). A no-op without either flag.
/// Either overrides the live mic `start_audio` installed (this runs
/// after it).
fn install_input(
    d: &mut Dispatcher,
    wav: Option<&str>,
    loopback_ms: Option<f64>,
) -> Result<(), String> {
    let rate = d.engine_sample_rate();
    let input = if let Some(ms) = loopback_ms {
        let delay = (ms * f64::from(rate) / 1000.0).round() as u64;
        InputSource::Loopback(rdaw_engine::LoopbackLine::new(delay))
    } else if let Some(wav) = wav {
        let samples = rdaw_engine::decode_mono(Path::new(wav), rate)
            .map_err(|e| format!("cannot decode --fake-input \"{wav}\": {e}"))?;
        InputSource::Buffer(Arc::from(samples.as_slice()))
    } else {
        return Ok(());
    };
    d.set_input(input)
        .map_err(|e| format!("cannot install the recording input: {}", e.message))
}
