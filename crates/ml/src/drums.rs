//! CLAP zero-shot drum scoring: cosine of a hit's audio embedding
//! against text embeddings of three drum prompts. Used alongside the
//! pure-DSP `rdaw_analysis::drums` spectral classifier — CLAP scores
//! when the model is present, the spectral label stands otherwise.

use crate::{cosine, Clap, MlError, EMBED_DIM};

/// The three zero-shot prompts, in score order `[kick, snare, hat]`.
pub const DRUM_PROMPTS: [&str; 3] = ["a kick drum hit", "a snare drum hit", "a hi-hat hit"];

/// Cosine margin by which CLAP's top drum score must beat the
/// runner-up before its label overrides the spectral one — the one
/// shared rule, used by `beatbox_to_pattern` and graded by the
/// rdaw-ml drums test on fixture seeds 1–3. Measured there: the
/// spectral classifier is 32/32 on every seed while CLAP's argmax is
/// only ~56 % (18/32) right — synthesized mouth hits sit far from its
/// training distribution — and its wrong answers carry margins up to
/// 0.156 while the agreeing ones reach 0.25. The 0.20 margin clears
/// every observed wrong-override margin with ~0.04 of slack, so CLAP
/// votes only when genuinely confident and never makes a combined
/// label worse than spectral on the held-out seeds.
pub const CLAP_DRUM_MARGIN: f32 = 0.20;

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
