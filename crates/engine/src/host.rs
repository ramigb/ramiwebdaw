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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::{Engine, EngineProject, Preview};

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
    /// renderer re-seeks under the new tempo map).
    SetProject(Arc<EngineProject>),
    /// Swap the compiled project on the next `u64`-tick boundary
    /// (bar/beat) once the playhead reaches it — the engine picks and
    /// splits at the exact frame inside `process`.
    SetProjectQuantized(Arc<EngineProject>, u64),
    Play,
    Stop,
    /// Move the playhead to `tick` (PPQ 960).
    SetPlayhead(u64),
    /// Play `Preview` once through the preview voice — over the
    /// transport or while stopped.
    Preview(Preview),
}

/// Deallocation work the audio thread sends home: a project swapped
/// out by `set_project`, or a sample buffer a replaced preview voice
/// still referenced (previewed folder files are not `OnceLock`-pinned
/// like kit buffers, so the last `Arc` must not drop mid-callback).
/// Either may hold the last ref; `EngineHandle::collect_garbage` frees
/// them on the control thread.
// The payload is never read — it exists only to be dropped on the
// control thread instead of the audio thread.
#[allow(dead_code)]
enum Garbage {
    /// The retired [`EngineProject`].
    Project(Arc<EngineProject>),
    /// A preview buffer a voice slot let go of.
    Buffer(Arc<[f32]>),
}

/// Readouts the renderer publishes once per `render` call; the handle
/// reads them without touching the audio thread.
struct Shared {
    playhead_ticks: AtomicU64,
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
        playing: AtomicBool::new(false),
    });
    let handle = EngineHandle {
        side: Mutex::new(ControlSide { tx, retired }),
        shared: Arc::clone(&shared),
    };
    let renderer = AudioRenderer {
        engine: Engine::new(sample_rate),
        rx,
        retire,
        shared,
        scratch: vec![0.0; SCRATCH_FRAMES * 2],
    };
    (handle, renderer)
}

/// Control side of [`channel`]: `Send + Sync`, safe to share between UI
/// threads. Sends never block; a full control ring is reported instead.
/// Reads (`playhead_ticks`, `is_playing`) come from atomics the
/// renderer publishes once per rendered block.
pub struct EngineHandle {
    side: Mutex<ControlSide>,
    shared: Arc<Shared>,
}

impl EngineHandle {
    /// Queue a project swap. Applied at the next `render` call; the
    /// playhead tick is preserved across a tempo change (the renderer
    /// converts the position through the new project's frame↔tick map).
    /// The retired project is freed on this thread by
    /// [`collect_garbage`](Self::collect_garbage).
    pub fn set_project(&self, project: Arc<EngineProject>) -> Result<(), ControlSendError> {
        self.send(Control::SetProject(project))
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
        self.send(Control::SetProjectQuantized(project, quantum_ticks))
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

    /// Queue a one-shot preview (`preview_sample`/`audition_note`):
    /// plays immediately through the preview voice, over the transport
    /// or while stopped, and cuts the preview still sounding. `p` must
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

/// The audio-thread half of [`channel`]. `Send` — move it onto whatever
/// thread runs the audio callback ([`NullOutput`], or `cpal_out` under
/// feature `audio-out`). `render` never allocates, locks, does I/O, or
/// logs; it is safe to call from a real-time callback.
pub struct AudioRenderer {
    engine: Engine,
    rx: rtrb::Consumer<Control>,
    retire: rtrb::Producer<Garbage>,
    shared: Arc<Shared>,
    /// Preallocated interleaved stereo scratch, `SCRATCH_FRAMES` frames.
    scratch: Vec<f32>,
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
                Ok(Control::SetProject(project)) => self.swap_project(project),
                Ok(Control::SetProjectQuantized(project, quantum)) => {
                    let old = self.engine.set_project_quantized(project, quantum);
                    self.retire_old(old);
                }
                Ok(Control::Preview(p)) => self.start_preview(p),
                Err(_) => break,
            }
        }
    }

    /// Apply a queued project swap. `Engine::set_project` keeps the
    /// exact musical position (frame-precise, through the fractional
    /// tick on a tempo change) and lets voices ring; the retired
    /// project goes home through the return ring.
    fn swap_project(&mut self, project: Arc<EngineProject>) {
        let old = self.engine.set_project(project);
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

    /// Publish the readouts `EngineHandle` reads. Two relaxed stores
    /// per block — display values, not synchronization data.
    fn publish(&self) {
        self.shared
            .playhead_ticks
            .store(self.engine.playhead_ticks(), Ordering::Relaxed);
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
                let scratch = &mut self.scratch[..n * 2];
                self.engine.process(scratch);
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
                        for (d, s) in dst.chunks_exact_mut(channels).zip(scratch.chunks_exact(2)) {
                            d[0] = convert(s[0]);
                            d[1] = convert(s[1]);
                            for extra in &mut d[2..] {
                                *extra = T::default();
                            }
                        }
                    }
                }
                // A quantized switch may have swapped mid-block: its
                // retired project goes home through the same ring.
                let retired = self.engine.take_retired();
                self.retire_old(retired);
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
