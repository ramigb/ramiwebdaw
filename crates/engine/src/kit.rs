//! The bundled starter kit: 12 synthesized drum one-shots (48 kHz, 24-bit
//! mono) embedded with `include_bytes!` so tests, headless and Tauri work
//! from any working directory. `assets/kit/generate` produces the WAVs;
//! the names match `STARTER_KIT` in `rdaw_core::core` (GM key → `kit:<name>`).

use std::sync::{Arc, OnceLock};

use crate::audio_file::mixdown_mono;

/// `(kit name, embedded WAV)` in STARTER_KIT order.
const KIT_WAVS: &[(&str, &[u8])] = &[
    ("kick", include_bytes!("../../../assets/kit/kick.wav")),
    (
        "kick_808",
        include_bytes!("../../../assets/kit/kick_808.wav"),
    ),
    ("snare", include_bytes!("../../../assets/kit/snare.wav")),
    ("clap", include_bytes!("../../../assets/kit/clap.wav")),
    ("rim", include_bytes!("../../../assets/kit/rim.wav")),
    (
        "hat_closed",
        include_bytes!("../../../assets/kit/hat_closed.wav"),
    ),
    (
        "hat_open",
        include_bytes!("../../../assets/kit/hat_open.wav"),
    ),
    ("shaker", include_bytes!("../../../assets/kit/shaker.wav")),
    ("tom", include_bytes!("../../../assets/kit/tom.wav")),
    ("perc_1", include_bytes!("../../../assets/kit/perc_1.wav")),
    ("perc_2", include_bytes!("../../../assets/kit/perc_2.wav")),
    ("crash", include_bytes!("../../../assets/kit/crash.wav")),
];

/// `(kit name, decoded buffer)` lookup table.
type KitTable = Vec<(&'static str, Arc<[f32]>)>;

/// All kit buffers, decoded once on first use. Entries whose WAV fails to
/// decode are simply absent (lookups then skip the pad — never a panic).
fn kit() -> &'static [(&'static str, Arc<[f32]>)] {
    static KIT: OnceLock<KitTable> = OnceLock::new();
    KIT.get_or_init(|| {
        KIT_WAVS
            .iter()
            .filter_map(|(name, bytes)| decode_wav(bytes).map(|(buf, _)| (*name, buf)))
            .collect()
    })
}

/// Look up a decoded kit buffer by name (the part after `kit:`).
/// Linear scan over 12 entries — cheaper than hashing.
pub(crate) fn buffer(name: &str) -> Option<Arc<[f32]>> {
    kit()
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, b)| b.clone())
}

/// Decode a WAV to `(mono f32 in [-1, 1], source sample rate)` —
/// through `rdaw_core::media::decode_bytes`, the same decoder imported
/// files get, so kit WAVs and blobs agree on what "valid WAV" means.
/// Integer samples are scaled by their native bit depth; multi-channel
/// content is averaged to mono.
pub(crate) fn decode_wav(bytes: &[u8]) -> Option<(Arc<[f32]>, u32)> {
    let (sample_rate, channels, interleaved) = rdaw_core::media::decode_bytes(bytes).ok()?;
    Some((
        mixdown_mono(&interleaved, usize::from(channels.max(1))).into(),
        sample_rate,
    ))
}
