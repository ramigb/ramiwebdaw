//! RT-safe stream-error reporting for the cpal error callbacks.
//!
//! A stream's error callback runs on the audio driver's thread: it
//! must never allocate, lock, do I/O or print. [`StreamErrorLog`] is
//! what it calls instead — two atomics, a kind code plus a count. The
//! cpal worker threads (control-side, allowed to block and print) poll
//! [`take`](StreamErrorLog::take) and log one line per burst.
//!
//! This module is NOT feature-gated: [`StreamErrorKind`] mirrors the
//! cpal error enum as a plain code so the type — and its no-alloc
//! test — compiles in builds without cpal (`audio-out` off).

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Duration;

/// How often the cpal worker threads wake to drain the error log and
/// print a pending report.
pub const REPORT_INTERVAL: Duration = Duration::from_millis(500);

/// What went wrong on a live stream — one code per `cpal::ErrorKind`
/// variant (`Xrun` = a buffer underrun/overrun glitch). Mirrored here
/// instead of re-exported so this type exists without cpal; the
/// `audio-out` build converts with [`From`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamErrorKind {
    /// The device is temporarily busy (another stream owns it).
    DeviceBusy = 0,
    /// The audio route changed; the stream was rerouted.
    DeviceChanged = 1,
    /// The device went away (unplugged, disabled).
    DeviceNotAvailable = 2,
    /// The audio host (daemon/subsystem) is unreachable.
    HostUnavailable = 3,
    /// Invalid input or argument.
    InvalidInput = 4,
    /// The OS denied access (mic permission, audio group).
    PermissionDenied = 5,
    /// Real-time scheduling promotion was refused.
    RealtimeDenied = 6,
    /// An OS resource limit was reached.
    ResourceExhausted = 7,
    /// The stream config is no longer valid; rebuild required.
    StreamInvalidated = 8,
    /// The device does not support the stream config.
    UnsupportedConfig = 9,
    /// The requested operation is unsupported.
    UnsupportedOperation = 10,
    /// A buffer underrun/overrun (audio glitch).
    Xrun = 11,
    /// The backend returned an unclassified error.
    BackendError = 12,
    /// Anything else, including kinds a newer cpal adds.
    Other = 13,
}

impl StreamErrorKind {
    /// One short phrase for the log line — no allocation.
    pub fn describe(self) -> &'static str {
        match self {
            Self::DeviceBusy => "device busy",
            Self::DeviceChanged => "audio route changed",
            Self::DeviceNotAvailable => "device not available",
            Self::HostUnavailable => "audio host unavailable",
            Self::InvalidInput => "invalid input",
            Self::PermissionDenied => "permission denied",
            Self::RealtimeDenied => "real-time scheduling refused",
            Self::ResourceExhausted => "resource exhausted",
            Self::StreamInvalidated => "stream invalidated",
            Self::UnsupportedConfig => "unsupported config",
            Self::UnsupportedOperation => "unsupported operation",
            Self::Xrun => "buffer underrun/overrun",
            Self::BackendError => "backend error",
            Self::Other => "error",
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            0 => Self::DeviceBusy,
            1 => Self::DeviceChanged,
            2 => Self::DeviceNotAvailable,
            3 => Self::HostUnavailable,
            4 => Self::InvalidInput,
            5 => Self::PermissionDenied,
            6 => Self::RealtimeDenied,
            7 => Self::ResourceExhausted,
            8 => Self::StreamInvalidated,
            9 => Self::UnsupportedConfig,
            10 => Self::UnsupportedOperation,
            11 => Self::Xrun,
            12 => Self::BackendError,
            _ => Self::Other,
        }
    }
}

/// Convert a cpal stream error into its kind code — the only part the
/// callback is allowed to keep (an `Error` may carry a heap message).
#[cfg(feature = "audio-out")]
impl From<&cpal::Error> for StreamErrorKind {
    fn from(e: &cpal::Error) -> Self {
        match e.kind() {
            cpal::ErrorKind::DeviceBusy => Self::DeviceBusy,
            cpal::ErrorKind::DeviceChanged => Self::DeviceChanged,
            cpal::ErrorKind::DeviceNotAvailable => Self::DeviceNotAvailable,
            cpal::ErrorKind::HostUnavailable => Self::HostUnavailable,
            cpal::ErrorKind::InvalidInput => Self::InvalidInput,
            cpal::ErrorKind::PermissionDenied => Self::PermissionDenied,
            cpal::ErrorKind::RealtimeDenied => Self::RealtimeDenied,
            cpal::ErrorKind::ResourceExhausted => Self::ResourceExhausted,
            cpal::ErrorKind::StreamInvalidated => Self::StreamInvalidated,
            cpal::ErrorKind::UnsupportedConfig => Self::UnsupportedConfig,
            cpal::ErrorKind::UnsupportedOperation => Self::UnsupportedOperation,
            cpal::ErrorKind::Xrun => Self::Xrun,
            cpal::ErrorKind::BackendError => Self::BackendError,
            cpal::ErrorKind::Other => Self::Other,
            _ => Self::Other, // ErrorKind is non_exhaustive
        }
    }
}

/// The error-callback sink: a count plus the last kind seen, in two
/// atomics. `record` is the whole audio-thread contract — no
/// allocation, no lock, no I/O, no formatting. The control thread
/// drains it with [`take`](Self::take) / [`report`](Self::report).
#[derive(Debug, Default)]
pub struct StreamErrorLog {
    /// Last recorded kind (`StreamErrorKind as u8`); 0 until an error.
    kind: AtomicU8,
    /// Errors recorded since the last `take`.
    count: AtomicU64,
}

impl StreamErrorLog {
    /// An empty log — `const` so the worker can build it before the
    /// stream exists.
    pub const fn new() -> Self {
        Self {
            kind: AtomicU8::new(0),
            count: AtomicU64::new(0),
        }
    }

    /// Record one stream error. Audio-thread safe: two atomic stores,
    /// nothing else. The error value itself is never kept — only the
    /// kind code and the tally (a burst collapses to its last kind).
    pub fn record(&self, err: impl Into<StreamErrorKind>) {
        let kind: StreamErrorKind = err.into();
        self.kind.store(kind as u8, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    /// Drain the log: `Some((last kind, count))` when errors were
    /// recorded since the previous `take`, `None` otherwise.
    pub fn take(&self) -> Option<(StreamErrorKind, u64)> {
        let count = self.count.swap(0, Ordering::AcqRel);
        if count == 0 {
            return None;
        }
        Some((
            StreamErrorKind::from_code(self.kind.load(Ordering::Acquire)),
            count,
        ))
    }

    /// Print a pending report as one line —
    /// `"cpal output stream error: device not available (x3)"`.
    /// Control threads only: this formats and writes to stderr.
    pub fn report(&self, what: &str) {
        if let Some((kind, count)) = self.take() {
            eprintln!("{what} stream error: {} (x{count})", kind.describe());
        }
    }
}
