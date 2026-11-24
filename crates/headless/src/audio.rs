//! Live audio output wiring shared by `--ws`, `--mcp-stdio` and the
//! Tauri shell.
//!
//! [`start_audio`] is the single entry point every host calls after
//! building a [`Dispatcher`]: under `audio-out` it injects the host's
//! device list into the core and opens the system default device; any
//! failure logs to stderr and falls back to [`NullOutput`], so the
//! engine — and with it transport and project — survives a missing or
//! unplugged device. Without `audio-out` it is the silent
//! [`NullOutput`] only, exactly the pre-device behaviour.
//!
//! [`Output`] is what the [`Dispatcher`] keeps alive: a running output
//! owns the audio-side [`AudioRenderer`] on its own thread (the cpal
//! worker, or NullOutput's wall-clock pacing thread). Device switches
//! go through [`Dispatcher::switch_output`].

use rdaw_engine::{AudioRenderer, NullOutput};

use crate::dispatch::Dispatcher;

#[cfg(feature = "audio-out")]
use rdaw_core::AudioDeviceInfo;
#[cfg(feature = "audio-out")]
use rdaw_engine::cpal_in::{default_input_device_name, list_input_devices};
#[cfg(feature = "audio-out")]
use rdaw_engine::cpal_out::{
    default_output_device_name, host_name, list_output_devices, CpalOutput,
};

/// [`NullOutput`] block size in frames — the preferred device buffer
/// size (256 frames ≈ 5.3 ms at 48 kHz). Tests only: production paths
/// use the core's configured buffer size.
#[cfg(test)]
pub(crate) const NULL_BLOCK: usize = 256;

/// A running output backend. The dispatcher holds exactly one at a
/// time; [`close`](Self::close) stops it and returns the renderer (which
/// may be a fresh, disconnected one — never reuse it on reopen).
pub enum Output {
    /// Silent output on a wall-clock-paced thread (WSL, CI, fallback).
    Null(NullOutput),
    /// Real device output through cpal (feature `audio-out`).
    #[cfg(feature = "audio-out")]
    Cpal(CpalOutput),
}

impl Output {
    /// Stop the output and hand the renderer back. `CpalOutput::close`
    /// can time out on a dead device and return a renderer disconnected
    /// from the old handle, so callers must reopen on a fresh channel.
    pub fn close(self) -> AudioRenderer {
        match self {
            Output::Null(out) => out.close(),
            #[cfg(feature = "audio-out")]
            Output::Cpal(out) => out.close(),
        }
    }

    /// `true` when this backend plays through a real audio device —
    /// only a cpal stream makes sound the user can hear; the silent
    /// [`NullOutput`] renders for pacing/meters only. Feeds the core's
    /// `audible` flag (`play`/`get_transport` report it) and
    /// `set_audio_config`'s `applied` flag.
    pub fn is_audible(&self) -> bool {
        match self {
            Output::Null(_) => false,
            #[cfg(feature = "audio-out")]
            Output::Cpal(_) => true,
        }
    }

    /// The `(rate, buffer)` the device actually negotiated — `Some`
    /// only for a real device stream. A rate different from the
    /// requested one means the device could not run it and the engine
    /// channel must be rebuilt at this rate (else playback runs at the
    /// wrong speed).
    pub fn applied_config(&self) -> Option<(u32, Option<u32>)> {
        match self {
            Output::Null(_) => None,
            #[cfg(feature = "audio-out")]
            Output::Cpal(out) => Some(out.applied_config()),
        }
    }
}

/// Attach a live engine and start output + input on `d`. Under
/// `audio-out` the host's output/input device lists and the cpal host
/// name are injected into the core (so `list_audio_devices` and the
/// `set_*_device` validation work), then the output opens on the
/// core's selection at the core's configured rate/buffer — the
/// settings a host applied before this call (saved settings via
/// [`crate::settings`]) steer the first open. Any open failure logs to
/// stderr and falls back — named device → system default →
/// [`NullOutput`] — so the engine survives a missing device. Without
/// `audio-out` this is [`NullOutput`] only — no cpal code compiles in.
pub fn start_audio(d: &mut Dispatcher) {
    #[cfg(feature = "audio-out")]
    {
        d.set_audio_devices(host_devices());
        d.set_input_devices(host_input_devices());
        d.set_audio_host(host_name());
    }
    if let Err(e) = d.switch_output(open_device_output) {
        eprintln!("audio output: {}; using the silent output", e.message);
    }
    #[cfg(feature = "audio-out")]
    open_device_input(d);
}

/// Open the input the core's selection names (saved settings restore
/// it; `None` = the system default) at the engine's rate and install
/// its mono ring as the recording/monitor input. Any failure (no mic,
/// permission denied, a device that cannot run at the engine rate)
/// logs to stderr and the session continues without a live input — a
/// capture then records silence. Runs after the output opens so the
/// engine is attached; a later `--fake-input`/`--fake-loopback-ms`
/// `set_input` still replaces the ring.
#[cfg(feature = "audio-out")]
fn open_device_input(d: &mut Dispatcher) {
    if let Err(e) = d.switch_input() {
        eprintln!("audio input: {}; recording captures silence", e.message);
    }
}

/// Open `id` (a name from [`list_output_devices`], `None` = the system
/// default) on `renderer`, requesting `frames`-sample buffers. On
/// failure the renderer comes back inside the error so the caller can
/// fall back to [`NullOutput`].
#[cfg(feature = "audio-out")]
#[allow(clippy::result_large_err)] // mirrors CpalOutput::open: the renderer must come back on failure
pub(crate) fn open_device_output(
    id: Option<&str>,
    renderer: AudioRenderer,
    frames: u32,
) -> Result<Output, (String, AudioRenderer)> {
    CpalOutput::open(id, renderer, frames).map(Output::Cpal)
}

/// No-device build: only the null/default selection "opens" — a fresh
/// [`NullOutput`] running `frames`-sample blocks. A named device is an
/// honest failure: the message is what `switch_output` wraps into
/// `audio_device_unavailable`.
#[cfg(not(feature = "audio-out"))]
#[allow(clippy::result_large_err)] // same signature as the audio-out opener
pub(crate) fn open_device_output(
    id: Option<&str>,
    renderer: AudioRenderer,
    frames: u32,
) -> Result<Output, (String, AudioRenderer)> {
    match id {
        None => Ok(Output::Null(NullOutput::start(renderer, frames as usize))),
        Some(id) => Err((
            format!(
                "this build has no device output support (feature audio-out is off); \
                 cannot open \"{id}\""
            ),
            renderer,
        )),
    }
}

/// The host's real output devices for `list_audio_devices`: ids are the
/// cpal device names [`CpalOutput::open`] accepts, and the system
/// default is marked `is_default`.
#[cfg(feature = "audio-out")]
fn host_devices() -> Vec<AudioDeviceInfo> {
    let default = default_output_device_name();
    list_output_devices()
        .into_iter()
        .map(|(id, name)| AudioDeviceInfo {
            is_default: default.as_deref() == Some(id.as_str()),
            id,
            name,
        })
        .collect()
}

/// The host's real input devices for `list_audio_devices`' `inputs`:
/// same id convention as [`host_devices`] — the names
/// `CpalInput::open` accepts, system default marked `is_default`.
#[cfg(feature = "audio-out")]
fn host_input_devices() -> Vec<AudioDeviceInfo> {
    let default = default_input_device_name();
    list_input_devices()
        .into_iter()
        .map(|(id, name)| AudioDeviceInfo {
            is_default: default.as_deref() == Some(id.as_str()),
            id,
            name,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use rdaw_core::{AudioDeviceInfo, Core};
    use serde_json::json;

    use super::*;
    use crate::dispatch::{wait_transport, Dispatcher, OriginKind};

    fn started() -> Dispatcher {
        let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
        start_audio(&mut d);
        d
    }

    /// Let the wall-clock output render a few blocks so the engine
    /// drains the control ring and publishes fresh readouts.
    fn render_a_bit() {
        std::thread::sleep(Duration::from_millis(60));
    }

    #[test]
    fn device_switch_keeps_transport() {
        let mut d = started();
        d.call("set_tempo", json!({"bpm": 150})).unwrap();
        d.call("play", json!({})).unwrap();
        d.call("set_playhead", json!({"ticks": 1920})).unwrap();
        wait_transport(
            &mut d,
            "playhead reached 1920 before the switch",
            Duration::from_secs(3),
            |t| t["playhead_ticks"].as_u64().unwrap_or(0) >= 1920,
        );

        // Injected opener "opens" another silent output successfully.
        d.switch_output(|id, renderer, _frames| {
            assert_eq!(id, None, "no device selected");
            Ok(Output::Null(NullOutput::start(renderer, NULL_BLOCK)))
        })
        .unwrap();

        // Still playing, from (at least) the pre-switch position.
        wait_transport(
            &mut d,
            "still playing from >= the pre-switch position",
            Duration::from_secs(3),
            |t| t["playing"] == json!(true) && t["playhead_ticks"].as_u64().unwrap_or(0) >= 1920,
        );
        // The project was re-sent to the fresh engine: the tempo set
        // before the switch is what the core still reports.
        let ctx = d.call("get_context", json!({})).unwrap();
        assert_eq!(ctx.value["project"]["tempo_bpm"], json!(150.0));
    }

    #[test]
    fn device_switch_failure_falls_back() {
        let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
        d.set_audio_devices(vec![AudioDeviceInfo {
            id: "dev-a".to_string(),
            name: "Device A".to_string(),
            is_default: true,
        }]);
        start_audio(&mut d);
        // Select straight on the core (no reopen): start_audio now
        // opens the saved pick, and this build can't open "dev-a".
        let origin = rdaw_core::Origin::User(d.core_mut().peer_id().to_string());
        d.core_mut()
            .dispatch(
                rdaw_core::Command::SetAudioDevice {
                    id: Some("dev-a".to_string()),
                },
                origin,
            )
            .unwrap();
        d.call("play", json!({})).unwrap();
        render_a_bit();
        let before = d.call("get_transport", json!({})).unwrap().value["playhead_ticks"]
            .as_u64()
            .unwrap();

        // Injected opener fails both opens: the reply names what
        // failed, lists the valid ids, and points at null for the
        // system default.
        let calls = RefCell::new(Vec::new());
        let e = d
            .switch_output(|id, renderer, _frames| {
                calls.borrow_mut().push(id.map(str::to_string));
                Err(("device exploded".to_string(), renderer))
            })
            .unwrap_err();
        assert_eq!(
            calls.into_inner(),
            vec![Some("dev-a".to_string()), None],
            "the named id was tried first, then the system default"
        );
        assert_eq!(e.code, "audio_device_unavailable");
        assert!(e.message.contains("device exploded"), "{}", e.message);
        assert!(e.message.contains("dev-a"), "{}", e.message);
        assert!(e.message.contains("null"), "{}", e.message);
        render_a_bit();

        // Selection reset to the system default; the engine kept
        // playing on the fallback output.
        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["audio_device"], json!(null), "{t:?}");
        assert_eq!(t.value["playing"], json!(true), "{t:?}");
        wait_transport(
            &mut d,
            "engine kept playing after fallback",
            Duration::from_secs(3),
            |t| t["playhead_ticks"].as_u64().unwrap_or(0) > before,
        );
    }

    /// C-295: on the silent [`NullOutput`], `play`/`get_transport` must
    /// report `audible:false` plus a `hint` pointing at
    /// `render_and_analyze` — not a bare `playing:true` an agent would
    /// read as "sound is coming out".
    #[test]
    fn play_on_null_output_is_not_audible() {
        let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
        d.start_output(|renderer| Output::Null(NullOutput::start(renderer, NULL_BLOCK)));

        let p = d.call("play", json!({})).unwrap();
        assert_eq!(p.value["playing"], json!(true), "{p:?}");
        assert_eq!(p.value["audible"], json!(false), "{p:?}");
        assert!(
            p.value["hint"]
                .as_str()
                .unwrap_or_default()
                .contains("render_and_analyze"),
            "{p:?}"
        );

        let t = d.call("get_transport", json!({})).unwrap();
        assert_eq!(t.value["playing"], json!(true), "{t:?}");
        assert_eq!(t.value["audible"], json!(false), "{t:?}");
        assert!(
            t.value["hint"]
                .as_str()
                .unwrap_or_default()
                .contains("render_and_analyze"),
            "{t:?}"
        );
    }
}
