//! M16-AX1 done-when: "An MCP-only agent story (no UI) builds a
//! drums + 808 + chords beat and exports a WAV in which every track
//! is audible."
//!
//! The test spawns `rdaw-headless --mcp-stdio` (no `--project` — an
//! unsaved session) and uses ONLY `tools/call` after `initialize`,
//! porting `.epoptes/state/first-mcp-beat/make_beat.py` (Rami's first
//! MCP beat) call for call: tempo 88, a 2-bar boom-bap drum pattern,
//! an 808 following the kick in C minor, Cm7 → Abmaj7 keys through
//! the reverb, then `set_loop` over both bars.
//!
//! It then `export_mix`s the loop span to WAV and proves with hound:
//! length is exactly one pass of the 2-bar loop at 88 bpm (the "song"
//! span is the same, all clips being 2 bars), the mix is not silent,
//! and muting each track and re-exporting leaves a sample-by-sample
//! difference loud enough to be audible — measured in the WAV, only
//! through MCP tools.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

const TIMEOUT: Duration = Duration::from_secs(30);
/// One 16th step in ticks (PPQ 960).
const S: u64 = 240;
/// Two bars of 4/4 in ticks.
const TWO_BARS: u64 = 2 * 4 * 960;
const BPM: f64 = 88.0;
const RATE: u32 = 48_000;

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rdaw-headless"));
    // Same as transports.rs: a fresh taste dir per spawn so tests
    // never write into the real user taste dir.
    let taste = TempDir::new().expect("taste tempdir").keep();
    cmd.env("RDAW_TASTE_DIR", taste);
    cmd
}

/// Kills the spawned binary on drop, including on panic — no orphans.
struct ChildGuard(Child);

impl ChildGuard {
    fn spawn(cmd: &mut Command) -> Self {
        let child = cmd.kill_on_drop(true).spawn().expect("spawn rdaw-headless");
        Self(child)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.start_kill();
    }
}

/// A raw JSON-RPC peer on the child's stdin/stdout — the same client
/// shape transports.rs uses against `--mcp-stdio`.
struct Mcp {
    stdin: ChildStdin,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

impl Mcp {
    /// Spawn `--mcp-stdio` (unsaved: no `--project`), run the
    /// `initialize` handshake + `notifications/initialized`.
    async fn connect() -> (ChildGuard, Mcp) {
        let mut cmd = bin();
        cmd.arg("--mcp-stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut guard = ChildGuard::spawn(&mut cmd);
        let stdin = guard.0.stdin.take().expect("stdin piped");
        let lines = BufReader::new(guard.0.stdout.take().expect("stdout piped")).lines();
        let mut mcp = Mcp {
            stdin,
            lines,
            next_id: 0,
        };

        let init = mcp
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "mcp-beat-test", "version": "0.0.0"},
                }),
            )
            .await;
        assert_eq!(
            init["result"]["serverInfo"]["name"],
            json!("rdaw"),
            "server introduces itself as rdaw: {init}"
        );
        mcp.send(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        }))
        .await;
        (guard, mcp)
    }

    async fn send(&mut self, msg: Value) {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .expect("write to child stdin");
        self.stdin.flush().await.expect("flush child stdin");
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let line = timeout(TIMEOUT, self.lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("'{method}' response timed out"))
            .expect("reading child stdout")
            .unwrap_or_else(|| panic!("server closed stdout during '{method}'"));
        let msg: Value =
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("response is JSON: {e}: {line}"));
        assert_eq!(
            msg["id"],
            json!(id),
            "response id must match the request: {msg}"
        );
        msg
    }

    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
            .await
    }
}

/// The `content[0].text` of a `tools/call` result, parsed as JSON.
fn call_text_json(result: &Value) -> Value {
    let text = result["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("tool result has text content: {result}"));
    serde_json::from_str(text).unwrap_or_else(|e| panic!("tool text is JSON: {e}: {text}"))
}

fn is_tool_error(result: &Value) -> bool {
    result["result"]["isError"].as_bool().unwrap_or(false)
}

/// One `tools/call` that must succeed: neither a JSON-RPC error nor a
/// tool `isError`, with the result text in the assert message.
async fn call_ok(mcp: &mut Mcp, name: &str, arguments: Value) -> Value {
    let r = mcp.call(name, arguments).await;
    assert!(
        r["error"].is_null(),
        "{name} must not error at the protocol level: {r}"
    );
    assert!(
        !is_tool_error(&r),
        "{name} must not be a tool error: {}",
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("<no text>")
    );
    call_text_json(&r)
}

/// `make_beat.py`'s `n(key, step, vel, ln)` — one note starting on a
/// 16th step.
fn note(key: u64, step: u64, vel: f64, len: u64) -> Value {
    json!({"key": key, "start": step * S, "len": len, "vel": vel})
}

/// Read a 16/24-bit PCM WAV back as f32 samples normalized to ±1.
fn wav_f32(path: &Path) -> (Vec<f32>, hound::WavSpec) {
    let mut r = hound::WavReader::open(path).expect("open exported wav");
    let spec = r.spec();
    let samples = match spec.bits_per_sample {
        16 => r
            .samples::<i16>()
            .map(|s| f32::from(s.expect("sample")) / 32768.0)
            .collect(),
        24 => r
            .samples::<i32>()
            .map(|s| s.expect("sample") as f32 / 8388608.0)
            .collect(),
        b => panic!("expected 16/24-bit PCM wav, got {b}-bit"),
    };
    (samples, spec)
}

fn peak_dbfs(samples: &[f32]) -> f64 {
    let peak = samples.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
    if peak <= 0.0 {
        f64::NEG_INFINITY
    } else {
        20.0 * f64::from(peak).log10()
    }
}

fn rms_dbfs(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return f64::NEG_INFINITY;
    }
    let mean = samples
        .iter()
        .map(|&s| f64::from(s) * f64::from(s))
        .sum::<f64>()
        / samples.len() as f64;
    20.0 * mean.sqrt().log10()
}

/// `chord_notes`'s `keys` array for a chord symbol at an octave.
async fn chord_keys(mcp: &mut Mcp, chord: &str, octave: i64) -> Vec<Value> {
    call_ok(
        mcp,
        "chord_notes",
        json!({"chord": chord, "octave": octave}),
    )
    .await["keys"]
        .as_array()
        .expect("chord_notes returns keys")
        .clone()
}

/// Absolute-path `export_mix` at 48 kHz / 24-bit into `path`.
async fn export(mcp: &mut Mcp, path: &Path, span: &str) -> Value {
    call_ok(
        mcp,
        "export_mix",
        json!({
            "path": path.to_string_lossy(),
            "span": span,
            "sample_rate": RATE,
            "bit_depth": 24,
        }),
    )
    .await
}

#[tokio::test]
async fn mcp_only_beat_exports_wav_with_every_track_audible() {
    timeout(TIMEOUT * 6, async {
        let (_guard, mut mcp) = Mcp::connect().await;
        let tmp = TempDir::new().expect("export tempdir");

        // ---- the beat, ported 1:1 from make_beat.py ----
        call_ok(&mut mcp, "new_project", json!({})).await;
        call_ok(
            &mut mcp,
            "rename_project",
            json!({"name": "First MCP beat"}),
        )
        .await;
        call_ok(&mut mcp, "set_tempo", json!({"bpm": BPM})).await;

        let ctx = call_ok(&mut mcp, "get_context", json!({"full": true})).await;
        let project = &ctx["project"];
        let drums = project["tracks"][0]["id"]
            .as_str()
            .expect("seeded Drums track id")
            .to_string();
        let pat = project["patterns"]
            .as_object()
            .expect("patterns map")
            .keys()
            .next()
            .expect("seeded pattern")
            .clone();
        let reverb = project["returns"][0]["id"]
            .as_str()
            .expect("seeded Reverb return id")
            .to_string();
        let drum_clip = project["tracks"][0]["clips"][0]["id"]
            .as_str()
            .expect("seeded drum clip id")
            .to_string();

        // Drums: grow the seeded 1-bar pattern to 2 bars, resizing the
        // default clip in the same call (the seed deleted and re-added
        // it; resize_clips does it atomically now).
        let v = call_ok(
            &mut mcp,
            "set_pattern_length",
            json!({"pattern": pat, "length_ticks": TWO_BARS, "resize_clips": true}),
        )
        .await;
        assert!(
            v["resized_clips"]
                .as_array()
                .is_some_and(|c| c.contains(&json!(drum_clip))),
            "default drum clip must grow to 2 bars so bar 2 plays: {v}"
        );
        assert!(
            v["shorter_clips"].as_array().is_none_or(|c| c.is_empty()),
            "no linked clip left shorter than the pattern: {v}"
        );

        let mut notes: Vec<Value> = [0u64, 7, 10, 16, 23, 26, 30]
            .iter()
            .map(|&s| note(36, s, 1.0, S))
            .collect();
        notes.extend([4u64, 12, 20, 28].iter().map(|&s| note(38, s, 0.95, S)));
        notes.extend([12u64, 28].iter().map(|&s| note(39, s, 0.6, S)));
        notes.extend(
            (0..32)
                .step_by(2)
                .filter(|&s| s != 30)
                .map(|s| note(42, s, if s % 4 == 0 { 0.7 } else { 0.45 }, S)),
        );
        notes.extend([15u64, 31].iter().map(|&s| note(42, s, 0.3, S)));
        notes.push(note(46, 30, 0.55, S));
        call_ok(
            &mut mcp,
            "add_notes",
            json!({"pattern": pat, "notes": notes}),
        )
        .await;

        // 808 following the kick, C minor.
        let b = call_ok(
            &mut mcp,
            "add_track",
            json!({"kind": "instrument", "instrument_preset": "808"}),
        )
        .await["track_id"]
            .as_str()
            .expect("add_track returns track_id")
            .to_string();
        let bp = call_ok(
            &mut mcp,
            "create_pattern",
            json!({"track": b, "length_ticks": TWO_BARS}),
        )
        .await["pattern_id"]
            .as_str()
            .expect("create_pattern returns pattern_id")
            .to_string();
        let bass = vec![
            note(36, 0, 0.9, 6 * S),
            note(36, 7, 0.8, 3 * S),
            note(39, 10, 0.85, 5 * S),
            note(32, 16, 0.9, 6 * S),
            note(32, 23, 0.8, 3 * S),
            note(31, 26, 0.85, 4 * S),
            note(34, 30, 0.8, 2 * S),
        ];
        call_ok(&mut mcp, "add_notes", json!({"pattern": bp, "notes": bass})).await;
        call_ok(
            &mut mcp,
            "add_pattern_clip",
            json!({"track": b, "pattern": bp, "start": 0}),
        )
        .await;
        call_ok(
            &mut mcp,
            "set_track_volume",
            json!({"track": b, "volume_db": -13}),
        )
        .await;

        // Soft chords: Cm7 -> Abmaj7, into the reverb.
        let k = call_ok(
            &mut mcp,
            "add_track",
            json!({"kind": "instrument", "instrument_preset": "synth_basic", "name": "Keys"}),
        )
        .await["track_id"]
            .as_str()
            .expect("add_track returns track_id")
            .to_string();
        let kp = call_ok(
            &mut mcp,
            "create_pattern",
            json!({"track": k, "length_ticks": TWO_BARS}),
        )
        .await["pattern_id"]
            .as_str()
            .expect("create_pattern returns pattern_id")
            .to_string();
        let cm7 = chord_keys(&mut mcp, "Cm7", 4).await;
        let ab = chord_keys(&mut mcp, "Abmaj7", 3).await;
        let mut keys: Vec<Value> = cm7
            .iter()
            .map(|m| note(m.as_u64().expect("key"), 0, 0.45, 15 * S))
            .collect();
        keys.extend(
            ab.iter()
                .map(|m| note(m.as_u64().expect("key"), 16, 0.45, 15 * S)),
        );
        call_ok(&mut mcp, "add_notes", json!({"pattern": kp, "notes": keys})).await;
        call_ok(
            &mut mcp,
            "add_pattern_clip",
            json!({"track": k, "pattern": kp, "start": 0}),
        )
        .await;
        call_ok(
            &mut mcp,
            "set_track_volume",
            json!({"track": k, "volume_db": -10}),
        )
        .await;
        call_ok(
            &mut mcp,
            "set_send",
            json!({"track": k, "return_id": reverb, "level_db": -6}),
        )
        .await;
        call_ok(
            &mut mcp,
            "set_send",
            json!({"track": drums, "return_id": reverb, "level_db": -20}),
        )
        .await;
        call_ok(
            &mut mcp,
            "set_track_volume",
            json!({"track": drums, "volume_db": -4}),
        )
        .await;
        call_ok(&mut mcp, "set_loop", json!({"start": 0, "end": TWO_BARS})).await;

        // ---- export the loop span, read the WAV back ----
        let mix_path = tmp.path().join("mix.wav");
        let v = export(&mut mcp, &mix_path, "loop").await;
        assert_eq!(v["path"], json!(mix_path.to_string_lossy()));
        assert_eq!(v["sample_rate"], json!(RATE));
        assert_eq!(v["bit_depth"], json!(24));
        let frames = v["frames"].as_u64().expect("frames") as usize;
        // "length = loops × 2 bars": one pass of the 2-bar loop at
        // 88 bpm — 2 × 4 × 60/88 s — within a frame of rounding.
        let want_frames = (2.0 * 4.0 * 60.0 / BPM * f64::from(RATE)).round() as i64;
        assert!(
            (frames as i64 - want_frames).abs() <= 1,
            "loop export is one 2-bar pass: got {frames} frames, want ~{want_frames} ({v})"
        );
        eprintln!(
            "export: frames={frames} want~{want_frames} peak_db={}",
            v["peak_db"]
        );

        let (mix, spec) = wav_f32(&mix_path);
        assert_eq!(spec.channels, 2, "export is stereo");
        assert_eq!(mix.len(), frames * 2, "WAV length == result.frames");

        // All clips are exactly 2 bars, so the "song" span is the
        // same length.
        let song_path = tmp.path().join("song.wav");
        let vs = export(&mut mcp, &song_path, "song").await;
        assert_eq!(
            vs["frames"].as_u64().expect("frames"),
            frames as u64,
            "song span == loop span when every clip is 2 bars: {vs}"
        );
        assert_eq!(wav_f32(&song_path).0.len(), mix.len());

        // Not silent — measured from the samples, not just peak_db.
        let peak = peak_dbfs(&mix);
        let rms = rms_dbfs(&mix);
        eprintln!("mix from WAV: peak {peak:.2} dBFS, rms {rms:.2} dBFS");
        assert!(peak > -30.0, "mix must not be silent: peak {peak:.1} dBFS");
        assert!(rms > -45.0, "mix must not be quiet: rms {rms:.1} dBFS");

        // Every track audible IN the WAV: mute it, re-export, unmute;
        // the sample-by-sample difference must be loud enough.
        let mut diffs = Vec::new();
        for (name, track) in [("drums", &drums), ("808", &b), ("keys", &k)] {
            call_ok(
                &mut mcp,
                "set_track_mute",
                json!({"track": track, "mute": true}),
            )
            .await;
            let muted_path = tmp.path().join(format!("mix-no-{name}.wav"));
            let vm = export(&mut mcp, &muted_path, "loop").await;
            call_ok(
                &mut mcp,
                "set_track_mute",
                json!({"track": track, "mute": false}),
            )
            .await;
            assert_eq!(
                vm["frames"].as_u64().expect("frames"),
                frames as u64,
                "muted export has the same length: {vm}"
            );
            let (muted, _) = wav_f32(&muted_path);
            let diff: Vec<f32> = mix.iter().zip(&muted).map(|(a, b)| a - b).collect();
            diffs.push((name, rms_dbfs(&diff)));
        }
        eprintln!("per-track mix contribution: {diffs:?}");
        for (name, db) in &diffs {
            assert!(
                *db > -50.0,
                "{name} must be audible in the WAV: its mix contribution is {db:.1} dBFS \
                 (drums {:.1}, 808 {:.1}, keys {:.1})",
                diffs[0].1,
                diffs[1].1,
                diffs[2].1,
            );
        }
    })
    .await
    .expect("mcp_only_beat_exports_wav_with_every_track_audible timed out");
}
