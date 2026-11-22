//! CLAP zero-shot drum scoring: cosine of a hit's audio embedding
//! against text embeddings of three drum prompts. Used alongside the
//! pure-DSP `rdaw_analysis::drums` spectral classifier — CLAP scores
//! when the model is present, the spectral label stands otherwise.

use crate::{cosine, Clap, MlError, EMBED_DIM};

/// The three zero-shot prompts, in score order `[kick, snare, hat]`.
pub const DRUM_PROMPTS: [&str; 3] = ["a kick drum hit", "a snare drum hit", "a hi-hat hit"];

/// Cached text embeddings of [`DRUM_PROMPTS`] in the shared CLAP
/// space — build once per [`Clap`] session, then score any number of
/// hits with [`DrumPrompts::scores`]. Requires a `Clap` loaded with
/// both towers ([`Clap::load`]); embedding the prompts on a text-less
/// or audio-less `Clap` is an [`MlError::InvalidInput`] naming the
/// loader to use.
pub struct DrumPrompts {
    embeds: [[f32; EMBED_DIM]; 3],
}

impl DrumPrompts {
    /// Embeds the three [`DRUM_PROMPTS`] once via [`Clap::embed_text`].
    pub fn new(clap: &mut Clap) -> Result<Self, MlError> {
        let mut embeds = [[0.0f32; EMBED_DIM]; 3];
        for (e, prompt) in embeds.iter_mut().zip(DRUM_PROMPTS) {
            *e = clap.embed_text(prompt)?;
        }
        Ok(Self { embeds })
    }

    /// Cosine similarity of `hit_48k`'s audio embedding against each
    /// cached prompt: `[kick, snare, hat]`. `hit_48k` is mono 48 kHz
    /// PCM (see [`Clap::embed_audio`] — a ~0.5 s window from the onset
    /// works well; the model repeat-pads it to 10 s).
    pub fn scores(&self, clap: &mut Clap, hit_48k: &[f32]) -> Result<[f32; 3], MlError> {
        let audio = clap.embed_audio(hit_48k)?;
        Ok(std::array::from_fn(|i| cosine(&audio, &self.embeds[i])))
    }
}

/// Zero-shot scores for one mono 48 kHz hit against the three drum
/// prompts: `[kick, snare, hat]` cosine similarities.
///
/// Convenience wrapper that embeds the prompts on every call — callers
/// scoring several hits should build a [`DrumPrompts`] once and use
/// [`DrumPrompts::scores`] instead.
pub fn zero_shot_drum_scores(clap: &mut Clap, hit_48k: &[f32]) -> Result<[f32; 3], MlError> {
    DrumPrompts::new(clap)?.scores(clap, hit_48k)
}
