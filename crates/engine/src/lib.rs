//! RamiWebDAW audio engine: DSP, instruments, effects, mixer, transport,
//! scheduler, recorder, offline render.
//!
//! The core materializes a `Project`; [`compile`] freezes it into an
//! [`EngineProject`] (sorted sample-accurate events + decoded buffers);
//! [`Engine::process`] plays it block by block with no allocation on the
//! audio path; [`render_offline`] drives the same `process` for tests,
//! export and `render_and_analyze`.

mod audio_file;
mod click;
mod compile;
mod engine;
mod fx;
mod gm;
pub use gm::load_font;
mod host;
mod kit;
mod meters;
mod osmium;
pub mod perform;
mod plugin;
mod preview;
mod resynth;
mod stream_err;
mod synth;

#[cfg(feature = "audio-out")]
pub mod cpal_in;
#[cfg(feature = "audio-out")]
pub mod cpal_out;

pub use audio_file::{decode_mono, decode_mono_prefix};
pub use compile::{
    compile, compile_with_audio, synth_field, AudioBuffers, AutoLane, AutoTarget, BusStrip,
    EngineProject, Event, FadeCurve, FxSlot, LiveParam, LoopFrames, Mixer, MonitorTrack, Send,
    SynthEvent, SynthField, SynthPatch, DIRECT_BUS, MIX_CHUNK_FRAMES,
};
pub use engine::{
    render_offline, render_offline_stems, render_offline_with_switch, Engine, LiveGraph,
    OfflineStems, StemTap,
};
pub use fx::{FxState, FxStates};
pub use host::{
    channel, AudioRenderer, ControlSendError, EngineHandle, InputSource, LoopbackLine, NullOutput,
    Recording, RecordingReport,
};
pub use meters::{SharedMeters, METER_BUS_CAP};
pub use plugin::{PluginClock, PluginNote, PluginProcessor};
pub use preview::{audition, audition_instrument, kit_sample, wav_file, Preview};
pub use resynth::{ResynthPatch, ResynthPool};
pub use stream_err::{StreamErrorKind, StreamErrorLog, REPORT_INTERVAL};

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-engine"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_stub_works() {
        assert_eq!(crate_name(), "rdaw-engine");
    }
}
