//! Live device output through cpal (feature `audio-out`).
//!
//! `cpal::Stream` is not `Send`, so everything cpal touches — device
//! enumeration, stream creation, the stream itself — lives on one
//! dedicated worker thread. The caller controls it through a channel;
//! the cpal data callback only receives `AudioRenderer`s (over an rtrb
//! ring), calls `render`, and hands the renderer back the same way on
//! shutdown so [`CpalOutput::close`] can return it.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::host::{channel, AudioRenderer};
use crate::stream_err::{StreamErrorLog, REPORT_INTERVAL};

/// `(sample rate, buffer frames)` the device negotiated; frames is `None` when the host picks.
pub type AppliedConfig = (u32, Option<u32>);
/// The stream thread's init reply: device name + applied config, or the open error.
type InitReply = Result<(String, u32, Option<u32>), String>;

/// Preferred stream rate (docs/architecture.md §4) — the fallback
/// when the device cannot run the requested rate.
const PREFERRED_RATE: u32 = 48_000;

/// How long `close` waits for the data callback to return the renderer
/// before giving up (a dead device may never call back again).
const RETURN_TIMEOUT: Duration = Duration::from_secs(2);

/// Output devices on the default host as `(id, name)` pairs. The id IS
/// the device name: cpal gives no portable stable id, and a name is
/// what [`CpalOutput::open`] accepts. Empty when the host is
/// unreachable or has no output devices.
pub fn list_output_devices() -> Vec<(String, String)> {
    let host = cpal::default_host();
    match host.output_devices() {
        Ok(devices) => devices
            .map(|d| {
                let name = device_name(&d);
                (name.clone(), name)
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Device name used as the public device id (see
/// [`list_output_devices`]).
fn device_name(device: &cpal::Device) -> String {
    device.to_string()
}

/// The system default output device's name — its public id in
/// [`list_output_devices`] terms — or `None` when the host has no
/// default output. Hosts use it to mark `is_default` in the device
/// list they inject into the core.
pub fn default_output_device_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()
        .map(|d| device_name(&d))
}

/// The audio host's name — "WASAPI", "ALSA", "CoreAudio", … — what
/// `list_audio_devices` reports as `host`.
pub fn host_name() -> &'static str {
    cpal::default_host().id().name()
}

/// All output device names, for error messages that must tell the
/// caller what is valid.
fn valid_names(host: &cpal::Host) -> String {
    match host.output_devices() {
        Ok(devices) => {
            let names: Vec<String> = devices.map(|d| device_name(&d)).collect();
            if names.is_empty() {
                "(none)".to_string()
            } else {
                names.join(", ")
            }
        }
        Err(_) => "(unavailable)".to_string(),
    }
}

/// A running cpal output stream. Dropping it without [`close`](Self::close)
/// stops the device but loses the renderer — always prefer `close`.
pub struct CpalOutput {
    stop: Option<mpsc::Sender<()>>,
    join: Option<JoinHandle<AudioRenderer>>,
    sample_rate: u32,
    /// The stream's negotiated rate — the requested rate normally, the
    /// device's nearest supported rate when it could not run it.
    stream_rate: u32,
    /// The stream's negotiated buffer size — `None` when the device
    /// picks it (`BufferSize::Default`).
    stream_buffer: Option<u32>,
}

impl CpalOutput {
    /// Open `device_id` (a name from [`list_output_devices`], or `None`
    /// for the default output) and start streaming stereo audio through
    /// `renderer`, requesting `buffer_frames`-sample buffers. The device
    /// config prefers the renderer's rate and `buffer_frames`; a device
    /// that cannot run them keeps its nearest supported values —
    /// [`applied_config`](Self::applied_config) reports what was
    /// actually negotiated. On failure the renderer comes back inside
    /// the error so the caller can fall back to [`crate::NullOutput`];
    /// the error message lists the valid device names.
    #[allow(clippy::result_large_err)] // called once per device open; the renderer must come back on failure
    pub fn open(
        device_id: Option<&str>,
        renderer: AudioRenderer,
        buffer_frames: u32,
    ) -> Result<CpalOutput, (String, AudioRenderer)> {
        let sample_rate = renderer.sample_rate();
        let (init_tx, init_rx) = mpsc::channel::<InitReply>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let device_id = device_id.map(str::to_string);
        let join =
            thread::spawn(move || worker(device_id, renderer, buffer_frames, init_tx, stop_rx));
        match init_rx.recv() {
            Ok(Ok((_summary, stream_rate, stream_buffer))) => Ok(Self {
                stop: Some(stop_tx),
                join: Some(join),
                sample_rate,
                stream_rate,
                stream_buffer,
            }),
            Ok(Err(e)) => Err((e, join_worker(join, sample_rate))),
            Err(_) => Err((
                "audio output thread exited before opening a stream".to_string(),
                join_worker(join, sample_rate),
            )),
        }
    }

    /// The config the device actually negotiated: `(rate, buffer)` —
    /// `buffer` is `None` when the device picks it. The rate can differ
    /// from the renderer's rate when the device could not run it; the
    /// renderer must then be rebuilt at this rate or playback runs at
    /// the wrong speed.
    pub fn applied_config(&self) -> AppliedConfig {
        (self.stream_rate, self.stream_buffer)
    }

    /// Stop the stream, join the worker, and hand the renderer back so
    /// the caller can reopen on another device or fall back to
    /// [`crate::NullOutput`].
    pub fn close(mut self) -> AudioRenderer {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        match self.join.take() {
            Some(join) => join_worker(join, self.sample_rate),
            None => channel(self.sample_rate).1,
        }
    }
}

impl Drop for CpalOutput {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn join_worker(join: JoinHandle<AudioRenderer>, sample_rate: u32) -> AudioRenderer {
    // A panicked worker loses the renderer; hand back a usable one
    // rather than panic in close/open.
    join.join().unwrap_or_else(|_| channel(sample_rate).1)
}

/// The worker thread: enumerate, configure, build, run — then hold the
/// stream until told to stop and return the renderer. Everything that
/// can touch cpal happens here.
fn worker(
    device_id: Option<String>,
    renderer: AudioRenderer,
    buffer_frames: u32,
    init_tx: mpsc::Sender<InitReply>,
    stop_rx: mpsc::Receiver<()>,
) -> AudioRenderer {
    let sample_rate = renderer.sample_rate();
    let stop_flag = Arc::new(AtomicBool::new(false));
    // The error callback records kind+count here — atomics only, it
    // cannot log from the driver thread; this thread polls and prints.
    let errors = Arc::new(StreamErrorLog::new());
    // The renderer is delivered to the running callback through a ring
    // (only after the stream is confirmed live), and handed back
    // through the return ring on shutdown.
    let (mut delivery_tx, delivery_rx) = rtrb::RingBuffer::<AudioRenderer>::new(1);
    let (return_tx, mut return_rx) = rtrb::RingBuffer::<AudioRenderer>::new(1);

    let built = catch_unwind(AssertUnwindSafe(|| {
        open_stream(
            device_id.as_deref(),
            sample_rate,
            buffer_frames,
            delivery_rx,
            return_tx,
            Arc::clone(&stop_flag),
            Arc::clone(&errors),
        )
    }));
    let stream = match built {
        Ok(Ok((stream, summary, applied))) => {
            let _ = delivery_tx.push(renderer); // capacity 1, first send: cannot fail
            let _ = init_tx.send(Ok((summary, applied.0, applied.1)));
            stream
        }
        Ok(Err(e)) => {
            let _ = init_tx.send(Err(e));
            return renderer;
        }
        Err(_) => {
            let _ = init_tx.send(Err(
                "panic while opening the audio output device".to_string()
            ));
            return renderer;
        }
    };

    // Hold the stream until told to stop (Ok) or the CpalOutput was
    // dropped (Disconnected). Each timeout drains the error log the
    // stream's error callback records into — printing happens here on
    // the worker thread, never in the callback.
    loop {
        match stop_rx.recv_timeout(REPORT_INTERVAL) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => errors.report("cpal output"),
        }
    }
    errors.report("cpal output"); // anything recorded since the last poll
    stop_flag.store(true, Ordering::Relaxed);

    // The callback returns the renderer on its next invocation. A
    // wedged device may never fire again — bound the wait, then drop
    // the stream (which frees the closure and the renderer inside) and
    // return a fresh, disconnected renderer rather than hang close().
    let mut back = None;
    for _ in 0..(RETURN_TIMEOUT.as_millis() as u64 / 5).max(1) {
        match return_rx.pop() {
            Ok(r) => {
                back = Some(r);
                break;
            }
            Err(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
    drop(stream);
    back.unwrap_or_else(|| channel(sample_rate).1)
}

/// Enumerate, pick the device and config, build and start the stream.
/// Runs inside `catch_unwind` on the worker thread; the renderer is not
/// in scope here, so any failure path leaves it untouched for the
/// caller to recover. Returns the stream, a one-line summary and the
/// negotiated `(rate, buffer)`.
fn open_stream(
    device_id: Option<&str>,
    sample_rate: u32,
    buffer_frames: u32,
    delivery: rtrb::Consumer<AudioRenderer>,
    returned: rtrb::Producer<AudioRenderer>,
    stop_flag: Arc<AtomicBool>,
    errors: Arc<StreamErrorLog>,
) -> Result<(cpal::Stream, String, AppliedConfig), String> {
    let host = cpal::default_host();
    let device = pick_device(&host, device_id)?;
    let name = device_name(&device);
    let (config, format, summary) = pick_config(&device, &name, sample_rate, buffer_frames)?;
    let applied = (
        config.sample_rate,
        match &config.buffer_size {
            cpal::BufferSize::Fixed(n) => Some(*n),
            _ => None,
        },
    );
    let stream = match format {
        cpal::SampleFormat::F32 => build_stream(
            &device,
            &config,
            delivery,
            returned,
            stop_flag,
            errors,
            AudioRenderer::render,
        )
        .map_err(|e| format!("cannot open stream on \"{name}\": {e}")),
        cpal::SampleFormat::I16 => build_stream(
            &device,
            &config,
            delivery,
            returned,
            stop_flag,
            errors,
            AudioRenderer::render_i16,
        )
        .map_err(|e| format!("cannot open stream on \"{name}\": {e}")),
        other => Err(format!(
            "device \"{name}\" offers only sample format {other:?}; supported: f32, i16"
        )),
    }?;
    stream
        .play()
        .map_err(|e| format!("cannot start stream on \"{name}\": {e}"))?;
    eprintln!("cpal output open: {summary}");
    Ok((stream, summary, applied))
}

fn pick_device(host: &cpal::Host, device_id: Option<&str>) -> Result<cpal::Device, String> {
    match device_id {
        None => host.default_output_device().ok_or_else(|| {
            format!(
                "no default output device; valid devices: {}",
                valid_names(host)
            )
        }),
        Some(id) => {
            let devices: Vec<cpal::Device> = host
                .output_devices()
                .map_err(|e| format!("cannot list output devices: {e}"))?
                .collect();
            devices
                .into_iter()
                .find(|d| device_name(d) == id)
                .ok_or_else(|| {
                    format!(
                        "unknown output device \"{id}\"; valid devices: {}",
                        valid_names(host)
                    )
                })
        }
    }
}

/// Prefer `rate` (the requested/engine rate) on an f32 (then i16)
/// config, then the preferred 48 kHz, then the device default — the
/// nearest the device supports. The buffer is `frames` when the
/// device allows it, clamped to its supported range — the nearest
/// supported value again.
fn pick_config(
    device: &cpal::Device,
    name: &str,
    rate: u32,
    frames: u32,
) -> Result<(cpal::StreamConfig, cpal::SampleFormat, String), String> {
    let ranges: Vec<cpal::SupportedStreamConfigRange> = device
        .supported_output_configs()
        .map_err(|e| format!("cannot query configs of \"{name}\": {e}"))?
        .collect();
    let at = |want: u32, fmt: cpal::SampleFormat| {
        ranges
            .iter()
            .copied()
            .filter(|r| r.sample_format() == fmt)
            .find_map(|r| r.try_with_sample_rate(want))
    };
    let supported = at(rate, cpal::SampleFormat::F32)
        .or_else(|| at(rate, cpal::SampleFormat::I16))
        .or_else(|| at(PREFERRED_RATE, cpal::SampleFormat::F32))
        .or_else(|| at(PREFERRED_RATE, cpal::SampleFormat::I16))
        .or_else(|| {
            device.default_output_config().ok().filter(|d| {
                matches!(
                    d.sample_format(),
                    cpal::SampleFormat::F32 | cpal::SampleFormat::I16
                )
            })
        })
        .ok_or_else(|| format!("device \"{name}\" supports neither f32 nor i16 output"))?;
    let format = supported.sample_format();
    let mut config = supported.config();
    if let cpal::SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
        config.buffer_size = cpal::BufferSize::Fixed(frames.clamp(min, max));
    }
    let summary = format!(
        "device=\"{name}\" rate={} channels={} buffer={:?} format={format:?}",
        config.sample_rate, config.channels, config.buffer_size
    );
    Ok((config, format, summary))
}

/// Build the output stream for one sample format. The callback owns no
/// renderer at build time: it pops the renderer from `delivery` once it
/// arrives, renders into `data` each call, and on `stop_flag` pushes it
/// back into `returned`. `render_fn` selects f32 or i16 output.
fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut delivery: rtrb::Consumer<AudioRenderer>,
    mut returned: rtrb::Producer<AudioRenderer>,
    stop_flag: Arc<AtomicBool>,
    errors: Arc<StreamErrorLog>,
    render_fn: fn(&mut AudioRenderer, &mut [T], usize),
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + Default + 'static,
{
    let channels = config.channels as usize;
    // The renderer lives in `slot` for the life of the callback —
    // cpal owns the closure, so it goes home over the `returned` ring.
    let mut slot: Option<AudioRenderer> = None;
    device.build_output_stream::<T, _, _>(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            if slot.is_none() {
                if let Ok(r) = delivery.pop() {
                    slot = Some(r);
                }
            }
            if stop_flag.load(Ordering::Relaxed) {
                if let Some(r) = slot.take() {
                    let _ = returned.push(r);
                }
                data.fill(T::default());
            } else if let Some(r) = slot.as_mut() {
                render_fn(r, data, channels);
            } else {
                data.fill(T::default());
            }
        },
        move |e| errors.record(&e),
        None,
    )
}
