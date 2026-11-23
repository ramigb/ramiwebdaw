//! Live device input through cpal (feature `audio-out`).
//!
//! `cpal::Stream` is not `Send`, so everything cpal touches — device
//! enumeration, stream creation, the stream itself — lives on one
//! dedicated worker thread, mirroring `cpal_out`. The input callback
//! downmixes the device's interleaved channels to mono and pushes into
//! an rtrb ring; the caller installs the consumer as
//! [`InputSource::Ring`](crate::InputSource) and the audio thread
//! drains it every rendered chunk. The callback never allocates,
//! locks, does I/O or logs: a full ring drops the frame and counts it
//! in an `AtomicU64`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::stream_err::{StreamErrorLog, REPORT_INTERVAL};

/// Preferred input buffer size in frames (same as `cpal_out`).
const PREFERRED_FRAMES: u32 = 256;

/// A running cpal input stream. The stream lives on its worker thread;
/// dropping `CpalInput` signals it and joins — the mic closes.
pub struct CpalInput {
    stop: Option<mpsc::Sender<()>>,
    join: Option<JoinHandle<()>>,
    /// Frames the callback lost to a full ring (jitter/stall backlog it
    /// could not queue — counted, never blocked on).
    dropped: Arc<AtomicU64>,
}

impl CpalInput {
    /// Open `device_name` (a cpal input device name, or `None` for the
    /// system default input) capturing mono into an rtrb ring at
    /// `sample_rate`. The ring holds ≥ 1 s at that rate. On failure the
    /// message names the device and the valid input devices — nothing
    /// was started.
    ///
    /// shortcut: no resampling — the device must run at `sample_rate`
    /// (the engine rate); a device that cannot is an error naming its
    /// supported configs. Add resampling when a fixed-rate mic must
    /// capture into a different engine rate.
    pub fn open(
        device_name: Option<&str>,
        sample_rate: u32,
    ) -> Result<(CpalInput, rtrb::Consumer<f32>), String> {
        // ≥ 1 s of mono at the engine rate — jitter headroom between the
        // input callback and the output-paced drain.
        let ring_cap = (sample_rate as usize).next_power_of_two().max(1024);
        let (tx, rx) = rtrb::RingBuffer::<f32>::new(ring_cap);
        let dropped = Arc::new(AtomicU64::new(0));
        let (init_tx, init_rx) = mpsc::channel::<Result<String, String>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let device_name = device_name.map(str::to_string);
        let join = thread::spawn({
            let dropped = Arc::clone(&dropped);
            move || worker(device_name, sample_rate, tx, dropped, init_tx, stop_rx)
        });
        match init_rx.recv() {
            Ok(Ok(_summary)) => Ok((
                Self {
                    stop: Some(stop_tx),
                    join: Some(join),
                    dropped,
                },
                rx,
            )),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => {
                let _ = join.join();
                Err("audio input thread exited before opening a stream".to_string())
            }
        }
    }

    /// Input frames dropped on a full ring so far (0 normally — the
    /// ring is sized for a second of slack).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for CpalInput {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Input devices on the default host as `(id, name)` pairs. The id IS
/// the device name: cpal gives no portable stable id, and a name is
/// what [`CpalInput::open`] accepts (same convention as `cpal_out`'s
/// `list_output_devices`). Empty when the host is unreachable or has
/// no input devices.
pub fn list_input_devices() -> Vec<(String, String)> {
    let host = cpal::default_host();
    match host.input_devices() {
        Ok(devices) => devices
            .map(|d| {
                let name = device_name(&d);
                (name.clone(), name)
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The system default input device's name — its public id in
/// [`list_input_devices`] terms — or `None` when the host has no
/// default input. Hosts use it to mark `is_default` in the input list
/// they inject into the core.
pub fn default_input_device_name() -> Option<String> {
    cpal::default_host()
        .default_input_device()
        .map(|d| device_name(&d))
}

/// Device name used as the public device id — cpal gives no portable
/// stable id, and a name is what [`CpalInput::open`] accepts (same
/// convention as `cpal_out`).
fn device_name(device: &cpal::Device) -> String {
    device.to_string()
}

/// All input device names, for error messages that must tell the
/// caller what is valid.
fn valid_names(host: &cpal::Host) -> String {
    match host.input_devices() {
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

/// The worker thread: enumerate, configure, build, run — then hold the
/// stream until told to stop. Everything that can touch cpal happens
/// here (`cpal::Stream` is not `Send` and never leaves this thread).
fn worker(
    device_name: Option<String>,
    sample_rate: u32,
    tx: rtrb::Producer<f32>,
    dropped: Arc<AtomicU64>,
    init_tx: mpsc::Sender<Result<String, String>>,
    stop_rx: mpsc::Receiver<()>,
) {
    // The error callback records kind+count here — atomics only, it
    // cannot log from the driver thread; this thread polls and prints.
    let errors = Arc::new(StreamErrorLog::new());
    let built = catch_unwind(AssertUnwindSafe(|| {
        open_stream(
            device_name.as_deref(),
            sample_rate,
            tx,
            dropped,
            Arc::clone(&errors),
        )
    }));
    let stream = match built {
        Ok(Ok((stream, summary))) => {
            let _ = init_tx.send(Ok(summary));
            stream
        }
        Ok(Err(e)) => {
            let _ = init_tx.send(Err(e));
            return;
        }
        Err(_) => {
            let _ = init_tx.send(Err("panic while opening the audio input device".to_string()));
            return;
        }
    };
    // Hold the stream until told to stop (Ok) or the CpalInput was
    // dropped (Disconnected). Each timeout drains the error log the
    // stream's error callback records into — printing happens here on
    // the worker thread, never in the callback.
    loop {
        match stop_rx.recv_timeout(REPORT_INTERVAL) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => errors.report("cpal input"),
        }
    }
    errors.report("cpal input"); // anything recorded since the last poll
    drop(stream);
}

/// Enumerate, pick the device and config, build and start the stream.
/// Runs inside `catch_unwind` on the worker thread.
fn open_stream(
    name: Option<&str>,
    sample_rate: u32,
    tx: rtrb::Producer<f32>,
    dropped: Arc<AtomicU64>,
    errors: Arc<StreamErrorLog>,
) -> Result<(cpal::Stream, String), String> {
    let host = cpal::default_host();
    let device = pick_device(&host, name)?;
    let name = device_name(&device);
    let (config, format, summary) = pick_config(&device, &name, sample_rate)?;
    let stream = match format {
        cpal::SampleFormat::F32 => {
            build_stream::<f32>(&device, &config, tx, dropped, errors, |s| s)
        }
        cpal::SampleFormat::I16 => {
            build_stream::<i16>(&device, &config, tx, dropped, errors, |s| {
                f32::from(s) / 32768.0
            })
        }
        cpal::SampleFormat::U16 => {
            build_stream::<u16>(&device, &config, tx, dropped, errors, |s| {
                (f32::from(s) - 32768.0) / 32768.0
            })
        }
        other => {
            return Err(format!(
                "device \"{name}\" offers only sample format {other:?}; supported: f32, i16, u16"
            ))
        }
    }
    .map_err(|e| format!("cannot open stream on \"{name}\": {e}"))?;
    stream
        .play()
        .map_err(|e| format!("cannot start stream on \"{name}\": {e}"))?;
    eprintln!("cpal input open: {summary}");
    Ok((stream, summary))
}

fn pick_device(host: &cpal::Host, name: Option<&str>) -> Result<cpal::Device, String> {
    match name {
        None => host.default_input_device().ok_or_else(|| {
            format!(
                "no default input device; valid devices: {}",
                valid_names(host)
            )
        }),
        Some(id) => {
            let devices: Vec<cpal::Device> = host
                .input_devices()
                .map_err(|e| format!("cannot list input devices: {e}"))?
                .collect();
            devices
                .into_iter()
                .find(|d| device_name(d) == id)
                .ok_or_else(|| {
                    format!(
                        "unknown input device \"{id}\"; valid devices: {}",
                        valid_names(host)
                    )
                })
        }
    }
}

/// Pick an f32 (then i16, then u16) config running at `sample_rate` —
/// the engine captures at its own rate only. Prefer a 256-frame buffer
/// when the range allows it (same as `cpal_out`).
fn pick_config(
    device: &cpal::Device,
    name: &str,
    sample_rate: u32,
) -> Result<(cpal::StreamConfig, cpal::SampleFormat, String), String> {
    let ranges: Vec<cpal::SupportedStreamConfigRange> = device
        .supported_input_configs()
        .map_err(|e| format!("cannot query configs of \"{name}\": {e}"))?
        .collect();
    let at_rate = |fmt: cpal::SampleFormat| {
        ranges
            .iter()
            .copied()
            .filter(|r| r.sample_format() == fmt)
            .find_map(|r| r.try_with_sample_rate(sample_rate))
    };
    let supported = at_rate(cpal::SampleFormat::F32)
        .or_else(|| at_rate(cpal::SampleFormat::I16))
        .or_else(|| at_rate(cpal::SampleFormat::U16))
        .ok_or_else(|| {
            format!(
                "device \"{name}\" cannot capture at {sample_rate} Hz (the engine rate); \
                 supported configs: {}",
                describe_configs(&ranges)
            )
        })?;
    let format = supported.sample_format();
    let mut config = supported.config();
    if let cpal::SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
        if min <= PREFERRED_FRAMES && PREFERRED_FRAMES <= max {
            config.buffer_size = cpal::BufferSize::Fixed(PREFERRED_FRAMES);
        }
    }
    let summary = format!(
        "device=\"{name}\" rate={} channels={} buffer={:?} format={format:?}",
        config.sample_rate, config.channels, config.buffer_size
    );
    Ok((config, format, summary))
}

/// One-line description of every supported input config range, for the
/// sample-rate error message.
fn describe_configs(ranges: &[cpal::SupportedStreamConfigRange]) -> String {
    if ranges.is_empty() {
        return "(none)".to_string();
    }
    ranges
        .iter()
        .map(|r| {
            format!(
                "{:?} {}ch {}-{}Hz",
                r.sample_format(),
                r.channels(),
                r.min_sample_rate(),
                r.max_sample_rate()
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Build the input stream for one sample format. The callback downmixes
/// interleaved channels to mono and pushes each frame into `tx`; a full
/// ring drops the frame and counts it — it never blocks, allocates,
/// locks or logs. `to_f32` normalizes one device sample to ±1.0.
fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut tx: rtrb::Producer<f32>,
    dropped: Arc<AtomicU64>,
    errors: Arc<StreamErrorLog>,
    to_f32: fn(T) -> f32,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + Copy + 'static,
{
    let channels = (config.channels as usize).max(1);
    device.build_input_stream::<T, _, _>(
        *config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            for frame in data.chunks_exact(channels) {
                let mut sum = 0.0f32;
                for &s in frame {
                    sum += to_f32(s);
                }
                if tx.push(sum / frame.len() as f32).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        },
        move |e| errors.record(&e),
        None,
    )
}
