//! The bundled starter kit: 12 synthesized drum one-shots (48 kHz, 24-bit
//! mono) embedded with `include_bytes!` so tests, headless and Tauri work
//! from any working directory. `assets/kit/generate` produces the WAVs;
//! the names match `STARTER_KIT` in `rdaw_core::core` (GM key → `kit:<name>`).

use std::io::Cursor;
use std::sync::{Arc, OnceLock};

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

/// Decode a WAV to `(mono f32 in [-1, 1], source sample rate)`.
/// Integer samples are scaled by their native bit depth; multi-channel
/// content is averaged to mono.
pub(crate) fn decode_wav(bytes: &[u8]) -> Option<(Arc<[f32]>, u32)> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).ok()?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels).max(1);
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                return None;
            }
            let scale = 1.0f32 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 * scale)
                .collect()
        }
    };
    if raw.is_empty() {
        return None;
    }
    if channels == 1 {
        return Some((raw.into(), spec.sample_rate));
    }
    let mono: Vec<f32> = raw
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    Some((mono.into(), spec.sample_rate))
}
