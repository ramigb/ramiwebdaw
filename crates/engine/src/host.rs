//! Live output plumbing: a lock-free control channel and the
//! audio-thread renderer every output backend drives.
//!
//! [`channel`] splits the engine in two: an [`EngineHandle`] the UI
//! thread owns (sends transport/project commands, reads the published
//! playhead) and an [`AudioRenderer`] that lives on the audio thread.
//! Commands travel one way through an `rtrb` SPSC ring; retired
//! `EngineProject`s travel back through a second ring so their
//! deallocation never happens on the audio thread. `render` itself does
//! not allocate, lock, do I/O, or log — the same rules as
//! `Engine::process`.
//!
//! [`NullOutput`] is the no-device output (WSL, CI, `--headless`): a
//! thread that calls `render` paced by the wall clock, so the transport
//! and playhead really advance. Real devices use `cpal_out` (feature
//! `audio-out`); both drive the same `render` entry point.

use std::fmt;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rdaw_core::CoreError;

use crate::fx::FxStates;
use crate::meters::SharedMeters;
use crate::{Engine, EngineProject, LiveGraph, LiveParam, Preview};

/// Control ring capacity in messages. A host sends at most a handful
/// per block (project swap + transport), so 64 is generous; a full ring
/// means the audio thread stopped draining — report, never block.
const CONTROL_CAP: usize = 64;

/// Retired-project return ring capacity. `collect_garbage` drains it on
/// every control send, so it takes a long-stalled control thread to
/// fill it; when it is full the renderer leaks instead of deallocating
/// on the audio thread.
const RETIRE_CAP: usize = 8;

/// Stereo scratch size in frames. Callbacks larger than this are
/// chunked — `Engine::process` is block-size independent, so chunking
/// does not change the audio.
const SCRATCH_FRAMES: usize = 8192;

/// One control message, UI thread → audio thread.
enum Control {
    /// Swap the compiled project (keeps the playhead tick — the
    /// renderer re-seeks under the new tempo map). `scratch` is the
    /// project's mixer bus scratch (`mixer.scratch_len()`), `fx`
    /// its per-slot DSP state (`FxStates::for_mixer`) and `live`
    /// its mutable strip-graph copy (`LiveGraph::for_project` —
    /// automation's write target), all allocated here on the
    /// control thread so the swap itself never allocates on the
    /// audio thread.
    SetProject {
        project: Arc<EngineProject>,
        scratch: Vec<f32>,
        fx: FxStates,
        live: LiveGraph,
    },
    /// Swap the compiled project on the next `u64`-tick boundary
    /// (bar/beat) once the playhead reaches it — the engine picks and
    /// splits at the exact frame inside `process`. `scratch`, `fx`
    /// and `live` ride along for the same reason as
    /// [`Control::SetProject`].
    SetProjectQuantized {
        project: Arc<EngineProject>,
        scratch: Vec<f32>,
        fx: FxStates,
        live: LiveGraph,
        quantum: u64,
    },
    Play,
    Stop,
    /// Move the playhead to `tick` (PPQ 960).
    SetPlayhead(u64),
    /// Apply one runtime-only continuous-control value to the live
    /// strip graph (`preview_param`'s engine fast path).
    LiveParam(LiveParam),
    /// Play `Preview` once through the preview voice — over the
    /// transport or while stopped.
    Preview(Preview),
    /// Install the recorder's input source (replaces any current one).
    SetInput(InputSource),
    /// Begin capturing input: every rendered frame pushes one input
    /// frame into this ring, starting with the very next block.
    StartRecording {
        /// Ring the audio thread pushes captured frames into (the
        /// writer thread drains it into the WAV).
        tx: rtrb::Producer<f32>,
        /// Counters + flags shared with the writer and the handle.
        shared: Arc<RecShared>,
        /// Latency compensation: discard this many leading captured
        /// frames (the input is known to arrive that late, so they are
        /// pre-record-start garbage). Fixed at arm time; 0 = keep all.
        skip: u64,
        /// Fire this preview on the FIRST captured frame — the
        /// loopback-calibration click (`None` for normal takes).
        /// Bundled into the same control message so capture-start and
        /// the click always land in ONE drain pass: captured frame 0
        /// pairs with output frame 0 exactly.
        on_start: Option<Preview>,
        /// A take rolls the transport at arm time (`true`) — the stamp
        /// and the first captured frame can then never sit on opposite
        /// sides of a stopped→playing edge: `play` may be queued as a
        /// separate control that drains a block later, and a capture
        /// that armed while still stopped would otherwise hold a chunk
        /// of pre-play dead air the stamp cannot describe. `false`
        /// only for `start_calibration`, which measures the stopped
        /// pipeline on purpose.
        roll: bool,
    },
    /// End the running capture at this frame (no-op when none): the
    /// audio thread acks through `RecShared` and retires the capture.
    /// `take` (`Some`) only ends the capture whose [`RecShared::id`]
    /// matches — a `Recording::abort` sent after a NEWER take already
    /// armed must never stop the wrong take; `None` stops whatever is
    /// running.
    StopRecording {
        take: Option<u64>,
    },
}

/// Deallocation work the audio thread sends home: a project swapped
/// out by `set_project`, or a sample buffer a voice slot let go of —
/// a replaced preview, or a displaced voice buffer (the Dispatcher's
/// decode cache evicts on swaps, so either may hold the last `Arc`
/// and must not drop mid-callback). `EngineHandle::collect_garbage`
/// frees them on the control thread.
// The payload is never read — it exists only to be dropped on the
// control thread instead of the audio thread.
#[allow(dead_code)]
enum Garbage {
    /// The retired [`EngineProject`].
    Project(Arc<EngineProject>),
    /// A buffer a voice slot let go of (a replaced preview, or a
    /// displaced voice buffer the evicting decode cache no longer
    /// backs).
    Buffer(Arc<[f32]>),
    /// A capture retired on stop/replace — the ring producer's drop
    /// can free the ring and the shared counters' drop the
    /// `RecShared` allocation, so the whole thing goes home together.
    Capture(Capture),
    /// An input source `set_input` replaced — a ring consumer's drop
    /// can free the ring.
    Input(InputSource),
    /// Mixer bus scratch a project swap displaced — the backing
    /// `Vec`'s free must not happen on the audio thread.
    Scratch(Vec<f32>),
    /// FX state a project swap displaced (the slots carry-over did
    /// not adopt) — its backing vecs must not free on the audio
    /// thread either.
    FxStates(FxStates),
    /// The live strip-graph copy a project swap displaced — every
    /// bus's lane vec and `BTreeMap` would free on the audio thread
    /// otherwise.
    Live(LiveGraph),
}

/// Readouts the renderer publishes once per `render` call; the handle
/// reads them without touching the audio thread.
struct Shared {
    playhead_ticks: AtomicU64,
    /// Timeline tick a queued quantized alternative switch lands on —
    /// `u64::MAX` stands for "none pending" (an atomic can't hold an
    /// Option). Published next to `playhead_ticks`.
    pending_switch_tick: AtomicU64,
    playing: AtomicBool,
}

/// The control-ring halves owned by [`EngineHandle`]. Bundled under one
/// mutex so every send also gets a turn at draining the return ring.
struct ControlSide {
    tx: rtrb::Producer<Control>,
    retired: rtrb::Consumer<Garbage>,
}

/// Why a control send failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSendError {
    /// The audio thread is not draining the ring (output dead or not
    /// started yet). Retry once output is running; if it keeps failing,
    /// the output must be restarted.
    RingFull,
}

impl fmt::Display for ControlSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RingFull => write!(
                f,
                "control ring full ({CONTROL_CAP} pending messages): \
                 the audio thread is not draining — start or restart the output, then retry"
            ),
        }
    }
}

impl std::error::Error for ControlSendError {}

/// Split an [`Engine`] into a control-side handle and an audio-side
/// renderer for `sample_rate` (the output's real rate — event frames
/// are compiled against it via [`crate::compile`]).
pub fn channel(sample_rate: u32) -> (EngineHandle, AudioRenderer) {
    let (tx, rx) = rtrb::RingBuffer::new(CONTROL_CAP);
    let (retire, retired) = rtrb::RingBuffer::new(RETIRE_CAP);
    let shared = Arc::new(Shared {
        playhead_ticks: AtomicU64::new(0),
        pending_switch_tick: AtomicU64::new(u64::MAX),
        playing: AtomicBool::new(false),
    });
    let engine = Box::new(Engine::new(sample_rate));
    // The meter tap is created inside `Engine::new` — here, off the
    // audio thread — and shared: the renderer's engine publishes per
    // bus, the handle drains it.
    let meters = engine.meters();
    let handle = EngineHandle {
        side: Arc::new(Mutex::new(ControlSide { tx, retired })),
        shared: Arc::clone(&shared),
        meters,
        sample_rate,
    };
    let renderer = AudioRenderer {
        engine,
        rx,
        retire,
        shared,
        input: None,
        recording: None,
        scratch: vec![0.0; SCRATCH_FRAMES * 2],
        input_scratch: vec![0.0; SCRATCH_FRAMES],
    };
    (handle, renderer)
}

/// Control side of [`channel`]: `Send + Sync`, safe to share between UI
/// threads. Sends never block; a full control ring is reported instead.
/// Reads (`playhead_ticks`, `is_playing`) come from atomics the
/// renderer publishes once per rendered block.
pub struct EngineHandle {
    /// Shared with every [`Recording`] so `abort` can queue its
    /// take-targeted stop — one control ring total, cloned cheaply.
    side: Arc<Mutex<ControlSide>>,
    shared: Arc<Shared>,
    /// The audio thread's per-bus peak tap — [`Self::take_meters`]
    /// drains it without touching the audio thread.
    meters: Arc<SharedMeters>,
    /// Output sample rate [`channel`] was built for — the recorder's
    /// ring size and WAV rate.
    sample_rate: u32,
}

impl EngineHandle {
    /// Queue a project swap. Applied at the next `render` call; the
    /// playhead tick is preserved across a tempo change (the renderer
    /// converts the position through the new project's frame↔tick map).
    /// The retired project is freed on this thread by
    /// [`collect_garbage`](Self::collect_garbage). The mixer bus
    /// scratch (`mixer.scratch_len()`), per-slot FX state
    /// (`FxStates::for_mixer`) and live strip-graph copy
    /// (`LiveGraph::for_project`) are allocated here — control-side —
    /// so the audio-thread swap never allocates.
    pub fn set_project(&self, project: Arc<EngineProject>) -> Result<(), ControlSendError> {
        let scratch = vec![0.0; project.mixer.scratch_len()];
        let fx = FxStates::for_mixer(&project.mixer, self.sample_rate);
        let live = LiveGraph::for_project(&project);
        self.send(Control::SetProject {
            project,
            scratch,
            fx,
            live,
        })
    }

    /// Queue a quantized project swap (C-126): while playing, the new
    /// project takes over on the first frame at or after the playhead
    /// whose tick is a multiple of `quantum_ticks` (bar = 3 840,
    /// beat = 960 at PPQ 960, 4/4), or on the loop start when the loop
    /// wraps first. Stopped, it swaps immediately like
    /// [`set_project`](Self::set_project).
    pub fn set_project_quantized(
        &self,
        project: Arc<EngineProject>,
        quantum_ticks: u64,
    ) -> Result<(), ControlSendError> {
        let scratch = vec![0.0; project.mixer.scratch_len()];
        let fx = FxStates::for_mixer(&project.mixer, self.sample_rate);
        let live = LiveGraph::for_project(&project);
        self.send(Control::SetProjectQuantized {
            project,
            scratch,
            fx,
            live,
            quantum: quantum_ticks,
        })
    }

    /// Start (or resume) playback at the current playhead.
    pub fn play(&self) -> Result<(), ControlSendError> {
        self.send(Control::Play)
    }

    /// Stop playback. The playhead stays put.
    pub fn stop(&self) -> Result<(), ControlSendError> {
        self.send(Control::Stop)
    }

    /// Move the playhead to `tick` (PPQ 960).
    pub fn set_playhead(&self, tick: u64) -> Result<(), ControlSendError> {
        self.send(Control::SetPlayhead(tick))
    }

    /// Apply a runtime-only continuous-control value to the live graph
    /// (`preview_param`). The caller resolves document ids to compiled
    /// indices; the audio thread only writes fixed-capacity slots.
    pub fn set_live_param(&self, param: LiveParam) -> Result<(), ControlSendError> {
        self.send(Control::LiveParam(param))
    }

    /// Queue a one-shot preview (`preview_sample`/`audition_note`):
    /// plays immediately through the preview voice, over the transport
    /// or while stopped. A sample preview (`p.cuts`) cuts the one still
    /// sounding; key auditions layer into chords. `p` must
    /// already hold the decoded buffer — build it on this thread with
    /// `rdaw_engine::{kit_sample, wav_file, audition}`.
    pub fn preview(&self, p: Preview) -> Result<(), ControlSendError> {
        self.send(Control::Preview(p))
    }

    /// Latest published playhead position in ticks (PPQ 960). Updated
    /// once per rendered block — reads right after a send can lag one
    /// block behind.
    pub fn playhead_ticks(&self) -> u64 {
        self.shared.playhead_ticks.load(Ordering::Relaxed)
    }

    /// Latest published transport state.
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// Latest published landing tick of a pending quantized
    /// alternative switch (`set_active_alternative` with
    /// `quantize:"bar"|"beat"` while playing), `None` when no switch
    /// is queued. Updated once per rendered block — like
    /// [`playhead_ticks`](Self::playhead_ticks), a read can lag one
    /// block behind the queue/land/cancel.
    pub fn pending_switch_ticks(&self) -> Option<u64> {
        match self.shared.pending_switch_tick.load(Ordering::Relaxed) {
            u64::MAX => None,
            tick => Some(tick),
        }
    }

    /// Drain the per-strip peak meters the audio thread publishes:
    /// `out` is cleared and refilled with `n` linear stereo peaks —
    /// the highest |sample| each bus produced since the last call
    /// ("peak since last read"), L then R. `n` is the compiled mixer's
    /// bus count in [`crate::Mixer::buses`] order (tracks, returns,
    /// master); the caller maps indices to strip ids. Buses beyond
    /// the tap's capacity — and any strip that made no sound — read
    /// `(0.0, 0.0)`. Lock-free: two atomic swaps per bus.
    pub fn take_meters(&self, n: usize, out: &mut Vec<(f32, f32)>) {
        self.meters.take(n, out)
    }

    /// Output sample rate the channel was built for — also the rate
    /// recordings are written at.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Install the input source the recorder captures from and input
    /// monitoring listens to. A live [`InputSource::Ring`] (a cpal mic
    /// pushes from its own thread) is drained every rendered chunk —
    /// recording or not — so queued audio never piles up: a take starts
    /// with what the input just produced, and monitoring hears the same
    /// frames. [`InputSource::Buffer`] and [`InputSource::Loopback`]
    /// keep being pulled only while a recording is armed — a `Buffer`
    /// fake input always plays from frame 0. Replaces any current
    /// input; the old one is freed on this thread.
    pub fn set_input(&self, input: InputSource) -> Result<(), ControlSendError> {
        self.send(Control::SetInput(input))
    }

    /// Begin recording the input into a mono 32-bit-float WAV at
    /// `wav_path` (the engine's sample rate). This is CONTROL-THREAD
    /// work: the recording ring (≥ 2 s) and the writer thread are
    /// created here, then the producer crosses to the audio thread via
    /// [`Control::StartRecording`] — capture starts on the first frame
    /// after that message drains, and the playhead tick of that frame
    /// is what [`RecordingReport::start_tick`] reports. Arming a take
    /// also rolls the transport: a take is timeline material, so
    /// captured frame 0 is always the first ROLLING frame — the
    /// stamped tick and the file then agree even when a separately
    /// queued `play` drains a block later (a stopped capture would
    /// otherwise bank pre-play dead air the stamp cannot describe).
    /// For a stopped-pipeline measurement use
    /// [`start_calibration`](Self::start_calibration).
    ///
    /// `skip_frames` is the input-latency compensation: the first that
    /// many captured frames are discarded before they reach the ring,
    /// so the file's frame 0 is the input as of `skip_frames` into the
    /// take — a recording of the project's own output delayed by
    /// `skip_frames` (e.g. a loopback) lands aligned. Recording audio
    /// is new data, so discarding captures never touches a source.
    ///
    /// Send `play` (or let the transport push send it) AFTER this call
    /// so the drain applies recorder-then-play in order. Stop with
    /// [`stop_recording`](Self::stop_recording); dropping the
    /// [`Recording`] aborts honestly — it queues a take-targeted stop
    /// so the audio side ends the capture promptly, and the writer is
    /// always joined so the file is never left torn.
    pub fn start_recording(
        &self,
        wav_path: &Path,
        skip_frames: u64,
    ) -> Result<Recording, CoreError> {
        self.spawn_recording(wav_path, skip_frames, None, true)
    }

    /// `run_latency_calibration`'s capture: like
    /// [`start_recording`](Self::start_recording) but `click` is fired
    /// through the preview voice on the FIRST captured frame — bundled
    /// into the same control message so both apply in one drain pass
    /// (capture frame 0 pairs with output frame 0 exactly; a separate
    /// `preview` send could drain a block later). With a loopback
    /// input the click returns `delay` frames in, which is the
    /// measured round trip. Unlike a take, a calibration capture does
    /// NOT roll the transport — it measures the stopped pipeline.
    pub fn start_calibration(
        &self,
        wav_path: &Path,
        click: Preview,
    ) -> Result<Recording, CoreError> {
        self.spawn_recording(wav_path, 0, Some(click), false)
    }

    /// The shared body of [`start_recording`](Self::start_recording)
    /// and [`start_calibration`](Self::start_calibration). `roll` is
    /// the control's flag of the same name: a take rolls the transport
    /// at arm time, a calibration capture does not.
    fn spawn_recording(
        &self,
        wav_path: &Path,
        skip: u64,
        on_start: Option<Preview>,
        roll: bool,
    ) -> Result<Recording, CoreError> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let writer_file = hound::WavWriter::create(wav_path, spec).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot start recording: cannot create \"{}\": {e}",
                    wav_path.display()
                ),
            )
        })?;
        // ≥ 2 s of mono at the engine rate (4 s — headroom so a slow
        // writer thread does not cost audio-thread drops).
        let ring_cap = (self.sample_rate as usize * 4).next_power_of_two();
        let (tx, rx) = rtrb::RingBuffer::<f32>::new(ring_cap);
        let shared = Arc::new(RecShared::new());
        let writer = thread::spawn({
            let shared = Arc::clone(&shared);
            move || writer_main(rx, writer_file, shared)
        });
        if let Err(e) = self.send(Control::StartRecording {
            tx,
            shared: Arc::clone(&shared),
            skip,
            on_start,
            roll,
        }) {
            // The audio thread never took it: end the writer honestly
            // so the (empty) file is still finalized.
            shared.stopped.store(true, Ordering::Release);
            let _ = writer.join();
            return Err(CoreError::new(
                "engine_busy",
                format!("cannot start recording: {e}. Retry once the audio output is running"),
            ));
        }
        Ok(Recording {
            shared,
            side: Arc::clone(&self.side),
            writer: Some(writer),
            path: wav_path.to_path_buf(),
        })
    }

    /// Send the stop for `rec` — the capture ends at the frame the
    /// audio thread drains it — then wait (bounded) for the ack and
    /// join the writer, so the returned file is complete.
    ///
    /// A timeout means the output stopped draining controls; the
    /// writer is still finished (the partial take is finalized at
    /// `rec.path()`) and the error says so — the file is never lost.
    pub fn stop_recording(&self, rec: Recording) -> Result<RecordingReport, CoreError> {
        self.request_recording_stop()?;
        self.finish_recording(rec, STOP_ACK_TIMEOUT)
    }

    /// The send half of [`stop_recording`](Self::stop_recording):
    /// queues `Control::StopRecording`. Split out so a test can render
    /// the drain by hand before calling
    /// [`finish_recording`](Self::finish_recording).
    pub fn request_recording_stop(&self) -> Result<(), CoreError> {
        self.send(Control::StopRecording { take: None })
            .map_err(|e| {
                CoreError::new(
                    "engine_busy",
                    format!(
                        "cannot stop the recording: {e}. Retry once the audio output is running"
                    ),
                )
            })
    }

    /// The wait + join half of [`stop_recording`](Self::stop_recording):
    /// polls the audio thread's ack (total frames captured) up to
    /// `timeout`, then joins the writer thread — the WAV at
    /// [`Recording::path`] is complete when this returns. On timeout
    /// the writer is still finished and the partial file kept; the
    /// error explains the output stopped running.
    pub fn finish_recording(
        &self,
        mut rec: Recording,
        timeout: Duration,
    ) -> Result<RecordingReport, CoreError> {
        let deadline = Instant::now() + timeout;
        let acked = loop {
            if rec.shared.stopped.load(Ordering::Acquire) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(1));
        };
        if !acked {
            // Let the writer finish anyway: it drains what the ring
            // holds and finalizes — the take is not lost.
            rec.shared.stopped.store(true, Ordering::Release);
        }
        rec.join_writer();
        if let Some(err) = rec.take_error() {
            return Err(CoreError::new(
                "io",
                format!(
                    "recording failed while writing \"{}\": {err}",
                    rec.path.display()
                ),
            ));
        }
        if !acked {
            return Err(CoreError::new(
                "recording_did_not_stop",
                format!(
                    "recording did not stop: the audio output is not running — \
                     the stop was not processed within {} s. The partial take was \
                     still finalized at \"{}\"; start or restart the audio output \
                     and retry the recording",
                    timeout.as_secs(),
                    rec.path.display()
                ),
            ));
        }
        let start_tick = match rec.shared.start_tick.load(Ordering::Relaxed) {
            u64::MAX => None,
            t => Some(t),
        };
        Ok(RecordingReport {
            start_tick,
            frames: rec.shared.captured.load(Ordering::Relaxed),
            dropped_frames: rec.shared.dropped.load(Ordering::Relaxed),
            path: rec.path.clone(),
            sample_rate: self.sample_rate,
        })
    }

    /// Free what the audio thread retired: projects swapped out by
    /// `set_project` and buffers a replaced preview voice let go of
    /// (deallocation happens here, on the calling thread — never on
    /// the audio thread). Called automatically inside every control
    /// send; also call it periodically when the session idles.
    /// Returns how many items were dropped.
    pub fn collect_garbage(&self) -> usize {
        let mut side = self.lock();
        let mut n = 0;
        while side.retired.pop().is_ok() {
            n += 1;
        }
        n
    }

    fn send(&self, msg: Control) -> Result<(), ControlSendError> {
        let mut side = self.lock();
        // Opportunistic GC on every send (drops retired Arcs here, on
        // the control thread).
        while side.retired.pop().is_ok() {}
        match side.tx.push(msg) {
            Ok(()) => Ok(()),
            // The returned message drops here — one Arc decrement on
            // the control thread, harmless.
            Err(rtrb::PushError::Full(_msg)) => Err(ControlSendError::RingFull),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ControlSide> {
        self.side.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// How long [`EngineHandle::stop_recording`] waits for the audio
/// thread's ack before reporting the take unfinished (~2 s).
const STOP_ACK_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the recorder reads input frames, installed by
/// [`EngineHandle::set_input`]. `Buffer` and `Loopback` are pulled
/// strictly in lockstep with captured frames — input frame k is read
/// on the same rendered frame that becomes file frame k; a missing or
/// exhausted source reads as silence — and only while a capture is
/// armed. `Ring` is live: it is drained every rendered chunk into a
/// scratch the capture (and input monitoring) then reads, so audio
/// pushed while idle never reaches the next take.
///
/// `Send` so it can cross the control ring; a replaced source is
/// retired through the same return ring as projects (its drop may
/// free a ring buffer, which must not happen on the audio thread).
pub enum InputSource {
    /// A live mono ring filled off-thread — the cpal input callback's
    /// producer: `pop`ped once per rendered frame every chunk, an
    /// empty ring reads silence.
    Ring(rtrb::Consumer<f32>),
    /// A fixed buffer (fake input): captured frame k reads `buf[k]`,
    /// frames past the end read silence. Re-reads from frame 0 on
    /// every recording.
    Buffer(Arc<[f32]>),
    /// Fake loopback (C-149): the engine's own mono output mix fed
    /// back as input, delayed by [`LoopbackLine::delay_frames`]. A
    /// stand-in for real round-trip latency — what
    /// `run_latency_calibration` measures on test rigs. The delay
    /// line is allocated on the CONTROL side ([`LoopbackLine::new`])
    /// and only indexed on the audio thread.
    Loopback(LoopbackLine),
}

/// The [`InputSource::Loopback`] delay line: a ring of mono output
/// frames the audio thread `feed`s after each `process` chunk and a
/// capture reads `delay` frames behind. Allocation happens in
/// [`LoopbackLine::new`] on the control side; the audio side only
/// indexes — no allocation, locks, I/O or logging.
///
/// Exact at any delay ≥ 0: the capture trails its own chunk, so a
/// read never asks for output that has not been rendered.
pub struct LoopbackLine {
    /// Ring of fed mono output frames, newest at `fed - 1`.
    line: Vec<f32>,
    /// Mono output frames fed since install — also the next ring
    /// write index (`fed % line.len()`).
    fed: u64,
    /// Frames of feedback delay.
    delay: u64,
}

impl LoopbackLine {
    /// A loopback of `delay_frames`: the ring holds the delay plus one
    /// scratch block of headroom, allocated here on the control side.
    pub fn new(delay_frames: u64) -> Self {
        Self {
            line: vec![0.0; delay_frames as usize + SCRATCH_FRAMES],
            fed: 0,
            delay: delay_frames,
        }
    }

    /// The feedback delay in frames this line applies.
    pub fn delay_frames(&self) -> u64 {
        self.delay
    }

    /// Audio thread: push one chunk of stereo output as mono `(L+R)/2`.
    fn feed(&mut self, stereo: &[f32]) {
        let cap = self.line.len();
        for pair in stereo.chunks_exact(2) {
            self.line[(self.fed as usize) % cap] = (pair[0] + pair[1]) * 0.5;
            self.fed += 1;
        }
    }

    /// Audio thread: the input value paired with output frame
    /// `base + k` (`base` = the chunk's first fed index) — the output
    /// frame `delay` behind it, silence before the line's frame 0.
    /// `base + k` is always < `fed` (the capture trails its own
    /// chunk), so the delayed read is always inside the ring's live
    /// window.
    fn delayed(&self, base: u64, k: u64) -> f32 {
        let out = base + k;
        if out < self.delay {
            return 0.0;
        }
        self.line[((out - self.delay) as usize) % self.line.len()]
    }
}

/// Take ids for [`Control::StopRecording`]'s `take` guard: a stale
/// `Recording::abort` compares by id so it can never end a NEWER
/// capture armed after its own already stopped.
static NEXT_TAKE_ID: AtomicU64 = AtomicU64::new(1);

/// Atomics the recorder's three threads share. The AUDIO thread writes
/// `start_tick` (once, at the first captured frame), `dropped`
/// (ring-full count), the running `captured` count (per captured
/// chunk — the calibration poll watches it live) and the stop ack
/// (a final `captured`, then `stopped` — in that order, so an
/// `Acquire` read of `stopped` sees the total). The WRITER watches
/// `stopped` and reports file errors via `error`. The HANDLE reads it
/// all in `finish_recording`. The audio thread never touches `error`
/// (a lock there would block it).
#[derive(Default)]
struct RecShared {
    /// This take's id — fixed at arm time, read-only afterwards; the
    /// audio side compares it against a take-targeted
    /// [`Control::StopRecording`].
    id: u64,
    /// Playhead tick of the first captured frame (`u64::MAX` = not yet).
    start_tick: AtomicU64,
    /// Frames pushed to the ring — updated by the audio thread after
    /// every captured chunk (the live count `captured_frames` reads),
    /// with a final `Release`-ordered store at stop before `stopped`.
    captured: AtomicU64,
    /// Frames the audio thread lost to a full ring (never blocks).
    dropped: AtomicU64,
    /// Loudest |sample| captured since the last [`Recording::take_input_peak`],
    /// as f32 bits (for non-negative floats bit order is value order, so
    /// `fetch_max` works).
    peak: AtomicU32,
    /// Capture is over: set by the audio thread when the stop drains,
    /// or forced by the control side on timeout/abort so the writer
    /// always finishes.
    stopped: AtomicBool,
    /// Writer-thread failure (create/write/finalize) for `stop` to
    /// report — control/writer threads only.
    error: Mutex<Option<String>>,
}

impl RecShared {
    fn new() -> Self {
        Self {
            id: NEXT_TAKE_ID.fetch_add(1, Ordering::Relaxed),
            start_tick: AtomicU64::new(u64::MAX),
            ..Self::default()
        }
    }

    /// Record a writer-thread failure (first one wins).
    fn fail(&self, err: String) {
        let mut slot = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(err);
        }
    }
}

/// A running capture, the control-side half of
/// [`EngineHandle::start_recording`]: shared counters plus the writer
/// thread draining the recording ring into the WAV. Passed to
/// [`EngineHandle::stop_recording`]. Dropping one aborts honestly —
/// the writer is told to stop and joined, so the file at
/// [`path`](Self::path) is always finalized, never torn, and the
/// audio-side capture is told to end (best effort) instead of
/// capturing into an abandoned ring until a later control.
pub struct Recording {
    shared: Arc<RecShared>,
    /// The control side `abort` sends this take's stop through — a
    /// clone of the handle's (one control ring total). `try_lock`
    /// only there: a drop must never block, or deadlock a caller
    /// holding the lock mid-send.
    side: Arc<Mutex<ControlSide>>,
    writer: Option<JoinHandle<()>>,
    /// The WAV the writer is filling.
    path: PathBuf,
}

impl Recording {
    /// The WAV path this take writes (the scratch the caller passed to
    /// `start_recording`).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Input frames dropped on a full ring so far (0 normally — the
    /// ring is sized for seconds of writer lag).
    pub fn dropped_frames(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Frames written toward the WAV so far — the live count the
    /// calibration poll watches (it never grows past the stop ack).
    pub fn captured_frames(&self) -> u64 {
        self.shared.captured.load(Ordering::Relaxed)
    }

    /// Loudest input sample (linear, 0..) since the last call — the live
    /// level a "can we hear you?" meter polls. Resets on read.
    pub fn take_input_peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.swap(0, Ordering::Relaxed))
    }

    /// End the writer without an audio-side ack (drop, send failure,
    /// engine teardown): queue this take's stop so the audio side
    /// ends the capture promptly, then force `stopped` and join so
    /// the file finalizes. Idempotent.
    ///
    /// The send is best effort — `try_lock` never blocks, and a busy
    /// or full ring or a dead engine just skips it (the force-stop
    /// still finishes the writer). `take` matching by
    /// [`RecShared::id`] means a stale abort — this `Recording`
    /// dropped after a newer take armed — can never end a capture
    /// that is not its own.
    fn abort(&mut self) {
        if let Ok(mut side) = self.side.try_lock() {
            // Same opportunistic GC as `EngineHandle::send` — the
            // lock is held anyway.
            while side.retired.pop().is_ok() {}
            let _ = side.tx.push(Control::StopRecording {
                take: Some(self.shared.id),
            });
        }
        self.shared.stopped.store(true, Ordering::Release);
        self.join_writer();
    }

    fn join_writer(&mut self) {
        if let Some(join) = self.writer.take() {
            let _ = join.join();
        }
    }

    fn take_error(&mut self) -> Option<String> {
        self.shared
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.abort();
    }
}

/// What a finished take reports back to the host.
#[derive(Debug)]
pub struct RecordingReport {
    /// The engine-stamped playhead tick of file frame 0 — where the
    /// take lands on the timeline (`None` when nothing was captured).
    pub start_tick: Option<u64>,
    /// Frames written into the WAV — the audio thread's stop ack.
    pub frames: u64,
    /// Input frames lost to a full recording ring (never blocks the
    /// audio thread; 0 normally).
    pub dropped_frames: u64,
    /// The finalized WAV (the path `start_recording` was given).
    pub path: PathBuf,
    /// Engine output rate the file was written at.
    pub sample_rate: u32,
}

/// The live capture on the audio side, installed by
/// [`Control::StartRecording`]. `pulled` indexes the input (a `Buffer`
/// replays from frame 0 each take); `frames` counts pushes that made
/// the ring — equal while `dropped` stays 0.
struct Capture {
    /// Recording ring producer — pushed once per rendered frame.
    tx: rtrb::Producer<f32>,
    /// Counters/flags shared with the writer and the handle.
    shared: Arc<RecShared>,
    /// Whether `start_tick` was stamped already.
    stamped: bool,
    /// Leading pulled frames to discard before pushing (the
    /// input-latency compensation, fixed at arm time).
    skip: u64,
    /// Input frames read so far (attempted, incl. skipped and dropped
    /// pushes).
    pulled: u64,
    /// Frames pushed into the ring so far — the file's length.
    frames: u64,
}

/// The writer thread: drains the recording ring into the WAV until the
/// audio thread (or a control-side abort) sets `stopped`, then a last
/// drain catches pushes that raced the stop. Yields on an empty ring —
/// the capture is bounded so a spin would burn a core for nothing.
/// Write/finalize errors land in `shared.error` for `stop` to report.
fn writer_main(
    mut rx: rtrb::Consumer<f32>,
    mut wav: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    shared: Arc<RecShared>,
) {
    loop {
        if !drain_recording_ring(&mut rx, &mut wav, &shared) {
            break;
        }
        if shared.stopped.load(Ordering::Acquire) {
            // Final drain — pushes that raced the stop store.
            let _ = drain_recording_ring(&mut rx, &mut wav, &shared);
            break;
        }
        thread::yield_now();
    }
    if let Err(e) = wav.finalize() {
        shared.fail(format!("cannot finalize the recording: {e}"));
    }
}

/// Pop every queued frame into the WAV. `false` on a write error
/// (disk full etc. — the recording is dead, stop early).
fn drain_recording_ring(
    rx: &mut rtrb::Consumer<f32>,
    wav: &mut hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    shared: &RecShared,
) -> bool {
    while let Ok(s) = rx.pop() {
        if let Err(e) = wav.write_sample(s) {
            shared.fail(format!("cannot write a recorded sample: {e}"));
            return false;
        }
    }
    true
}

/// The audio-thread half of [`channel`]. `Send` — move it onto whatever
/// thread runs the audio callback ([`NullOutput`], or `cpal_out` under
/// feature `audio-out`). `render` never allocates, locks, does I/O, or
/// logs; it is safe to call from a real-time callback.
pub struct AudioRenderer {
    // Boxed: the renderer moves by value through startup (open, fallback,
    // Result errors), and each debug-build move of an inline ~30 KB engine
    // is a fresh stack copy, which overflowed Windows' 1 MB main stack.
    engine: Box<Engine>,
    rx: rtrb::Consumer<Control>,
    retire: rtrb::Producer<Garbage>,
    shared: Arc<Shared>,
    /// The recorder's input source (`EngineHandle::set_input`). A
    /// `Ring` is drained into `input_scratch` every chunk; `Buffer`
    /// and `Loopback` are pulled only while a capture is armed, one
    /// frame per captured frame.
    input: Option<InputSource>,
    /// The running capture (`Control::StartRecording`), if any.
    recording: Option<Capture>,
    /// Preallocated interleaved stereo scratch, `SCRATCH_FRAMES` frames.
    scratch: Vec<f32>,
    /// Preallocated mono scratch for the chunk's live input — the
    /// `Ring` frames `pull_input` popped this chunk, read the same
    /// chunk by `capture_input` and the monitor mix. `Buffer` and
    /// `Loopback` never touch it.
    input_scratch: Vec<f32>,
}

impl AudioRenderer {
    /// Output sample rate the channel was built for.
    pub fn sample_rate(&self) -> u32 {
        self.engine.sample_rate()
    }

    /// The timeline frame a pending quantized swap lands on (`None`
    /// when no swap is queued) — diagnostic/test surface for C-126.
    pub fn pending_switch_frame(&self) -> Option<u64> {
        self.engine.pending_switch_frame()
    }

    /// Frames the running capture has pushed to its ring so far
    /// (`None` when no capture is armed) — diagnostic/test surface
    /// for C-162, like
    /// [`pending_switch_frame`](Self::pending_switch_frame): a
    /// dropped `Recording`'s take-targeted stop turns this `None` on
    /// the next drained render.
    pub fn capture_frames(&self) -> Option<u64> {
        self.recording.as_ref().map(|cap| cap.frames)
    }

    /// Render into interleaved f32 `out` with `channels` channels
    /// (`out.len() = frames * channels`). Channel mapping: 1 = stereo
    /// mid mix, 2 = copy, >2 = L/R into the first two and silence in
    /// the rest. Always writes `out` fully; a trailing partial channel
    /// frame is zeroed.
    ///
    /// Allocation/lock/IO-free: controls are drained once, audio is
    /// rendered in `SCRATCH_FRAMES`-sized chunks through the
    /// preallocated scratch, then playhead/playing are published.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        self.render_typed(out, channels, |s| s);
    }

    /// [`render`](Self::render) for i16 output (cpal devices without an
    /// f32 config): clamps to ±1.0 and quantizes. Same guarantees.
    pub fn render_i16(&mut self, out: &mut [i16], channels: usize) {
        self.render_typed(out, channels, |s| {
            (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
        });
    }

    /// Drain pending control messages (at most one pass per block).
    fn drain_controls(&mut self) {
        loop {
            match self.rx.pop() {
                Ok(Control::Play) => self.engine.play(),
                Ok(Control::Stop) => self.engine.stop(),
                Ok(Control::SetPlayhead(tick)) => self.engine.set_playhead(tick),
                Ok(Control::SetProject {
                    project,
                    scratch,
                    fx,
                    live,
                }) => self.swap_project(project, scratch, fx, live),
                Ok(Control::SetProjectQuantized {
                    project,
                    scratch,
                    fx,
                    live,
                    quantum,
                }) => {
                    let old = self
                        .engine
                        .set_project_quantized_with_scratch(project, scratch, fx, live, quantum);
                    self.retire_old(old);
                }
                Ok(Control::LiveParam(param)) => self.engine.apply_live_param(param),
                Ok(Control::Preview(p)) => self.start_preview(p),
                Ok(Control::SetInput(input)) => self.swap_input(input),
                Ok(Control::StartRecording {
                    tx,
                    shared,
                    skip,
                    on_start,
                    roll,
                }) => self.begin_capture(tx, shared, skip, on_start, roll),
                Ok(Control::StopRecording { take }) => self.end_capture(take),
                Err(_) => break,
            }
        }
    }

    /// Apply a queued project swap. `Engine::set_project_with_scratch`
    /// keeps the exact musical position (frame-precise, through the
    /// fractional tick on a tempo change), lets voices ring and
    /// carries matching FX state over; the retired project goes home
    /// through the return ring — and the displaced mixer scratch and
    /// FX state follow it through
    /// [`drain_retired_scratch`](Self::drain_retired_scratch) /
    /// [`drain_retired_fx`](Self::drain_retired_fx) /
    /// [`drain_retired_live`](Self::drain_retired_live) inside the
    /// render loop.
    fn swap_project(
        &mut self,
        project: Arc<EngineProject>,
        scratch: Vec<f32>,
        fx: FxStates,
        live: LiveGraph,
    ) {
        let old = self
            .engine
            .set_project_with_scratch(project, scratch, fx, live);
        self.retire_old(old);
    }

    /// Send a swapped-out project home through the return ring (the
    /// control thread frees it); a full ring leaks instead of
    /// deallocating on the audio thread.
    fn retire_old(&mut self, old: Option<Arc<EngineProject>>) {
        let Some(old) = old else {
            return;
        };
        match self.retire.push(Garbage::Project(old)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(old)) => mem::forget(old),
        }
    }

    /// Send the mixer scratch a project swap displaced home through
    /// the return ring — same leak-instead-of-free policy as
    /// [`retire_old`](Self::retire_old).
    fn drain_retired_scratch(&mut self) {
        let Some(scratch) = self.engine.take_retired_scratch() else {
            return;
        };
        match self.retire.push(Garbage::Scratch(scratch)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(g)) => mem::forget(g),
        }
    }

    /// Send the FX state a project swap displaced home through the
    /// return ring — same leak-instead-of-free policy as
    /// [`drain_retired_scratch`](Self::drain_retired_scratch).
    fn drain_retired_fx(&mut self) {
        let Some(fx) = self.engine.take_retired_fx() else {
            return;
        };
        match self.retire.push(Garbage::FxStates(fx)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(g)) => mem::forget(g),
        }
    }

    /// Send the live strip-graph copy a project swap displaced home
    /// through the return ring — same leak-instead-of-free policy as
    /// [`drain_retired_fx`](Self::drain_retired_fx).
    fn drain_retired_live(&mut self) {
        let Some(live) = self.engine.take_retired_live() else {
            return;
        };
        match self.retire.push(Garbage::Live(live)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(g)) => mem::forget(g),
        }
    }

    /// Send every buffer a voice slot gave up this chunk home through
    /// the return ring — the decode cache evicts on project swaps, so
    /// a displaced `Arc` may hold the last ref and must never free
    /// here. Same leak-instead-of-free policy as
    /// [`drain_retired_live`](Self::drain_retired_live).
    fn drain_retired_buffers(&mut self) {
        while let Some(buffer) = self.engine.take_retired_buffer() {
            match self.retire.push(Garbage::Buffer(buffer)) {
                Ok(()) => {}
                // Bounded leak beats a deallocation on the audio thread.
                Err(rtrb::PushError::Full(g)) => mem::forget(g),
            }
        }
    }

    /// Apply a queued preview. The buffer a replaced preview slot
    /// still referenced goes home through the retire ring — a previewed
    /// folder file is not `OnceLock`-pinned, so dropping it here could
    /// free memory mid-callback.
    fn start_preview(&mut self, p: Preview) {
        let Some(retired) = self.engine.preview(p) else {
            return;
        };
        match self.retire.push(Garbage::Buffer(retired)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(retired)) => mem::forget(retired),
        }
    }

    /// Apply a queued input swap — the replaced source goes home
    /// through the retire ring (dropping a ring consumer can free it).
    fn swap_input(&mut self, input: InputSource) {
        let Some(old) = self.input.replace(input) else {
            return;
        };
        match self.retire.push(Garbage::Input(old)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(old)) => mem::forget(old),
        }
    }

    /// Apply a queued capture start: arm the recorder from the very
    /// next rendered frame — `on_start` (the calibration click) fires
    /// on that same frame, which is what makes captured frame 0 pair
    /// with output frame 0 exactly. A capture already running is
    /// ended first — acked and retired through the return ring — so
    /// its writer always finishes.
    ///
    /// A take (`roll`) also rolls the transport HERE, in the same
    /// drain pass as the arm: a capture armed while stopped would
    /// bank stopped frames a later `play` control cannot retract —
    /// the file's frame 0 would be pre-play dead air while the stamp
    /// names the same tick as the first rolling frame. Rolling at arm
    /// makes that edge impossible inside a take: captured frame 0 is
    /// always the first rolling frame, and a separately queued `play`
    /// drains as a no-op however many blocks later it lands.
    fn begin_capture(
        &mut self,
        tx: rtrb::Producer<f32>,
        shared: Arc<RecShared>,
        skip: u64,
        on_start: Option<Preview>,
        roll: bool,
    ) {
        if roll {
            self.engine.play();
        }
        if self.recording.is_some() {
            self.end_capture(None);
        }
        self.recording = Some(Capture {
            tx,
            shared,
            stamped: false,
            skip,
            pulled: 0,
            frames: 0,
        });
        if let Some(click) = on_start {
            self.start_preview(click);
        }
    }

    /// Apply a queued capture stop: ack the total captured count
    /// (`Release` before `stopped`, so the control side's `Acquire`
    /// read of `stopped` sees it), then retire the WHOLE capture —
    /// the producer's drop can free the ring and the shared
    /// counters' drop the `RecShared` allocation, neither of which
    /// may happen on this thread. `take` (`Some`) only ends the
    /// capture whose [`RecShared::id`] matches: a stale
    /// `Recording::abort`, queued behind a newer take's arm, misses
    /// and leaves the running take alone.
    fn end_capture(&mut self, take: Option<u64>) {
        if let Some(take) = take {
            match &self.recording {
                Some(cap) if cap.shared.id == take => {}
                _ => return,
            }
        }
        let Some(cap) = self.recording.take() else {
            return;
        };
        cap.shared.captured.store(cap.frames, Ordering::Relaxed);
        cap.shared.stopped.store(true, Ordering::Release);
        match self.retire.push(Garbage::Capture(cap)) {
            Ok(()) => {}
            // Bounded leak beats a deallocation on the audio thread.
            Err(rtrb::PushError::Full(g)) => mem::forget(g),
        }
    }

    /// Stamp the armed capture's `start_tick` — called once per chunk
    /// BEFORE `engine.process`, so the first captured frame records
    /// the pre-block playhead tick (the take's landing tick).
    fn stamp_capture(&mut self) {
        let Some(cap) = &mut self.recording else {
            return;
        };
        if !cap.stamped {
            cap.shared
                .start_tick
                .store(self.engine.playhead_ticks(), Ordering::Relaxed);
            cap.stamped = true;
        }
    }

    /// Drain `frames` of a live [`InputSource::Ring`] into
    /// `input_scratch` — called every chunk, recording or not, so mic
    /// audio pushed while idle never piles up (a take then opens on
    /// what the input just produced, and monitoring mixes exactly the
    /// frames the capture would read). `Buffer` and `Loopback` keep
    /// their pull-on-capture semantics and leave the scratch alone.
    fn pull_input(&mut self, frames: usize) {
        let Some(InputSource::Ring(rx)) = self.input.as_mut() else {
            return;
        };
        for dst in &mut self.input_scratch[..frames] {
            *dst = rx.pop().unwrap_or(0.0);
        }
    }

    /// Pull `frames` input frames into the armed capture — called once
    /// per chunk AFTER `engine.process` (and the loopback feed), so
    /// captured frame k pairs with output frame k of the same chunk.
    /// A `Ring` source was already drained into `input_scratch` by
    /// `pull_input` this same chunk. The first `skip` pulled frames
    /// are discarded at write time (input-latency compensation: they
    /// are pre-record garbage); every later frame is pushed into the
    /// ring.
    /// Real-time rules: ring pushes never block (a full ring counts a
    /// drop, never waits), input reads are `pop`/index only, and the
    /// retired producer leaves through the return ring.
    fn capture_input(&mut self, frames: usize) {
        let Some(cap) = &mut self.recording else {
            return;
        };
        let mut peak = 0.0f32;
        for k in 0..frames {
            let sample = match self.input.as_mut() {
                // Already popped into the scratch this chunk —
                // captured frame k is input_scratch[k].
                Some(InputSource::Ring(_)) => self.input_scratch[k],
                Some(InputSource::Buffer(buf)) => {
                    buf.get(cap.pulled as usize).copied().unwrap_or(0.0)
                }
                Some(InputSource::Loopback(line)) => {
                    line.delayed(line.fed - frames as u64, k as u64)
                }
                None => 0.0,
            };
            cap.pulled += 1;
            // Latency skip: the leading `skip` pulled frames never
            // reach the file.
            if cap.pulled <= cap.skip {
                continue;
            }
            peak = peak.max(sample.abs());
            match cap.tx.push(sample) {
                Ok(()) => cap.frames += 1,
                // Ring full: count the loss — never block the callback.
                Err(rtrb::PushError::Full(_)) => {
                    cap.shared.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        // Publish the live count — the calibration poll watches it.
        cap.shared.captured.store(cap.frames, Ordering::Relaxed);
        cap.shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    }

    /// Publish the readouts `EngineHandle` reads. Three relaxed stores
    /// per block — display values, not synchronization data.
    fn publish(&self) {
        self.shared
            .playhead_ticks
            .store(self.engine.playhead_ticks(), Ordering::Relaxed);
        self.shared.pending_switch_tick.store(
            self.engine.pending_switch_tick().unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        self.shared
            .playing
            .store(self.engine.is_playing(), Ordering::Relaxed);
    }

    /// Shared body of `render`/`render_i16`. `convert` maps one stereo
    /// f32 sample to the output format.
    fn render_typed<T: Copy + Default>(
        &mut self,
        out: &mut [T],
        channels: usize,
        convert: impl Fn(f32) -> T,
    ) {
        self.drain_controls();
        if channels > 0 {
            let frames = out.len() / channels;
            let mut done = 0;
            while done < frames {
                let n = (frames - done).min(SCRATCH_FRAMES);
                // The capture stamp must precede `process` — it is the
                // pre-block playhead tick.
                self.stamp_capture();
                // The live ring drains every chunk, idle or armed, so
                // a take starts on fresh input and monitoring hears it.
                self.pull_input(n);
                {
                    let scratch = &mut self.scratch[..n * 2];
                    self.engine.process(scratch);
                    // The loopback input reads this chunk's output
                    // `delay` frames behind, so it is fed right after
                    // it renders — before the capture pulls.
                    if let Some(InputSource::Loopback(line)) = self.input.as_mut() {
                        line.feed(scratch);
                    }
                    // Input monitoring: the chunk's live input into
                    // every armed+monitored audio track's channel,
                    // mono into both sides like the track's clips.
                    if matches!(self.input, Some(InputSource::Ring(_))) {
                        if let Some((gl, gr)) = self.engine.monitor_gain() {
                            for (stereo, &s) in
                                scratch.chunks_exact_mut(2).zip(self.input_scratch.iter())
                            {
                                stereo[0] += s * gl;
                                stereo[1] += s * gr;
                            }
                        }
                    }
                    let dst = &mut out[done * channels..(done + n) * channels];
                    match channels {
                        1 => {
                            for (d, s) in dst.iter_mut().zip(scratch.chunks_exact(2)) {
                                *d = convert((s[0] + s[1]) * 0.5);
                            }
                        }
                        2 => {
                            for (d, &s) in dst.iter_mut().zip(scratch.iter()) {
                                *d = convert(s);
                            }
                        }
                        _ => {
                            for (d, s) in
                                dst.chunks_exact_mut(channels).zip(scratch.chunks_exact(2))
                            {
                                d[0] = convert(s[0]);
                                d[1] = convert(s[1]);
                                for extra in &mut d[2..] {
                                    *extra = T::default();
                                }
                            }
                        }
                    }
                }
                // Capture pulls AFTER the chunk rendered (and fed the
                // loopback line): captured frame `done` pairs with
                // output frame `done` of this chunk.
                self.capture_input(n);
                // A quantized switch may have swapped mid-block: its
                // retired project goes home through the same ring —
                // and so do the mixer scratch and FX state any swap
                // displaced.
                let retired = self.engine.take_retired();
                self.retire_old(retired);
                self.drain_retired_scratch();
                self.drain_retired_fx();
                self.drain_retired_live();
                // Voice slots re-triggered this chunk handed their
                // displaced buffers to the engine's park — send them
                // home with the rest.
                self.drain_retired_buffers();
                done += n;
            }
            for tail in &mut out[frames * channels..] {
                *tail = T::default();
            }
        }
        self.publish();
    }
}

/// A device-free output: drives [`AudioRenderer::render`] in stereo on
/// a wall-clock-paced thread. Headless uses this when no audio device
/// exists (WSL) so transport, scheduling, and the published playhead
/// behave exactly like real output.
///
/// Pacing is anchored to the start instant (`start + n * period`), so
/// a late wake skips its sleep instead of accumulating drift.
pub struct NullOutput {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<AudioRenderer>>,
    sample_rate: u32,
}

impl NullOutput {
    /// Spawn the render thread. `block_frames` sets both the block size
    /// and the period (`block_frames / renderer.sample_rate()`); 0 is
    /// treated as 1.
    pub fn start(renderer: AudioRenderer, block_frames: usize) -> Self {
        let sample_rate = renderer.sample_rate();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            let mut renderer = renderer;
            let frames = block_frames.max(1);
            let mut out = vec![0.0f32; frames * 2];
            let period =
                Duration::from_secs_f64(frames as f64 / f64::from(renderer.sample_rate().max(1)));
            let t0 = Instant::now();
            let mut n = 0u64;
            while !thread_stop.load(Ordering::Relaxed) {
                renderer.render(&mut out, 2);
                n += 1;
                let now = Instant::now();
                if let Some(remaining) = (t0 + period.mul_f64(n as f64)).checked_duration_since(now)
                {
                    thread::sleep(remaining);
                }
            }
            renderer
        });
        Self {
            stop,
            join: Some(join),
            sample_rate,
        }
    }

    /// Stop the thread, join it, and hand the renderer back (e.g. to
    /// reopen on a real device).
    pub fn close(mut self) -> AudioRenderer {
        self.shutdown()
    }

    fn shutdown(&mut self) -> AudioRenderer {
        self.stop.store(true, Ordering::Relaxed);
        match self.join.take() {
            // A panicked render thread loses the renderer; return a
            // usable one rather than panic in close.
            Some(join) => join.join().unwrap_or_else(|_| channel(self.sample_rate).1),
            None => channel(self.sample_rate).1,
        }
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        if self.join.is_some() {
            let _ = self.shutdown();
        }
    }
}
