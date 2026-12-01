//! The seam between the engine and a hosted plugin. The engine only
//! knows this trait; the VST3 code lives in the host crate.

use std::fmt::Debug;

/// One note starting inside the current block.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PluginNote<'a> {
    /// Frames into the block.
    pub offset: u32,
    /// Note length in frames. The processor sends its own note-off, so
    /// an edit or loop wrap can never leave a note hanging.
    pub len: u64,
    /// MIDI key 0–127.
    pub key: u8,
    /// Velocity 0–1.
    pub vel: f32,
    /// Borrowed for this block. Copy into voice state to sustain across project swaps.
    pub gestures: Option<&'a crate::perform::Gestures>,
}

/// Transport facts for one block.
#[derive(Debug, Clone, Copy)]
pub struct PluginClock {
    /// Project tempo.
    pub tempo_bpm: f64,
    /// Timeline frame of the block start.
    pub frame: u64,
    /// Whether the transport rolls.
    pub playing: bool,
}

/// A hosted plugin as the audio thread sees it.
pub trait PluginProcessor: Debug + Send + Sync {
    /// Process `buf` (interleaved stereo, at most `MIX_CHUNK_FRAMES`)
    /// in place. `panic` first silences every sounding note. Must not
    /// block or allocate; when the plugin is busy elsewhere it leaves
    /// `buf` as it is.
    fn process(&self, buf: &mut [f32], notes: &[PluginNote<'_>], panic: bool, clock: PluginClock);
}
