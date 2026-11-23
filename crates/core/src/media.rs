//! The one audio decoder for the whole app: WAV via hound, everything
//! else via symphonia (MP3 today). Containers are sniffed by content —
//! media-dir blobs are named by hash and carry no extension.
//!
//! Everything decoded here is untrusted (imported files, synced blobs):
//! files over 2 GB are rejected before reading, decode errors are
//! readable `Err`s, never a panic — the symphonia decode loop runs
//! inside `catch_unwind` as a backstop, and corrupt packets are
//! skipped rather than fatal.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Hard cap on an audio file's on-disk size, checked before reading a
/// byte — the same per-file cap blob sync enforces on the wire
/// (docs/architecture.md §7).
const MAX_AUDIO_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The error text every format-detection failure shares: it names the
/// formats that work so a caller (or an LLM) can fix the file.
const FORMATS: &str = "supported formats: WAV, MP3";

/// What a sniffed audio file header reports: enough for `import_audio`
/// to write the document's `AudioFile` metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    /// Samples per second (e.g. 44100, 48000).
    pub sample_rate: u32,
    /// Channel count (1 = mono, 2 = stereo).
    pub channels: u16,
    /// Total frames (per-channel samples). For MP3 this is counted
    /// from the demuxed packets — headers can lie.
    pub frames: u64,
}

/// Reads `path`'s header without decoding the body: sample rate,
/// channels and frame count. WAV answers from the RIFF header (hound);
/// anything else is demuxed by symphonia, which counts frames by
/// summing packet durations — MP3 headers can lie about length, and a
/// probe must never pay for a full decode.
pub fn probe(path: &Path) -> Result<AudioInfo, String> {
    check_size(path)?;
    match sniff_file(path)? {
        Container::Wav => probe_wav(path),
        Container::Other => {
            let (rate, channels, frames) = probe_symphonia(
                fs::File::open(path)
                    .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?,
            )?;
            Ok(AudioInfo {
                sample_rate: rate,
                channels,
                frames,
            })
        }
    }
}

/// Decodes `path` to interleaved `f32` samples
/// `(sample_rate, channels, samples)` — channel order is the file's
/// own. A whole file can be large; callers that only need metadata use
/// [`probe`].
pub fn decode(path: &Path) -> Result<(u32, u16, Vec<f32>), String> {
    decode_limited(path, None)
}

/// Decodes `path` like [`decode`] but reads only the first `max_secs`
/// seconds of audio — `ceil(max_secs * sample_rate)` frames per
/// channel — so a caller that only needs a clip's head (CLAP embeds
/// the first 10 s) never buffers the body of a long recording. Files
/// shorter than `max_secs` decode whole. The result is always a
/// prefix of what [`decode`] returns: same rate, channels and leading
/// samples.
pub fn decode_prefix(path: &Path, max_secs: f64) -> Result<(u32, u16, Vec<f32>), String> {
    if !max_secs.is_finite() || max_secs <= 0.0 {
        return Err(format!(
            "max_secs must be a positive number of seconds, got {max_secs}"
        ));
    }
    decode_limited(path, Some(max_secs))
}

/// The shared body of [`decode`] (`max_secs` `None`) and
/// [`decode_prefix`]: a frame cap in seconds of source audio.
fn decode_limited(path: &Path, max_secs: Option<f64>) -> Result<(u32, u16, Vec<f32>), String> {
    check_size(path)?;
    match sniff_file(path)? {
        Container::Wav => decode_wav(
            fs::File::open(path).map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?,
            max_secs,
        ),
        Container::Other => {
            let (rate, channels, _, samples) = decode_symphonia(
                fs::File::open(path)
                    .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?,
                max_secs,
            )?;
            Ok((rate, channels, samples))
        }
    }
}

/// Decodes in-memory bytes (embedded kit WAVs) the same way [`decode`]
/// treats a file — content-sniffed, never by name.
pub fn decode_bytes(bytes: &[u8]) -> Result<(u32, u16, Vec<f32>), String> {
    match sniff_bytes(bytes) {
        Container::Wav => decode_wav(io::Cursor::new(bytes), None),
        Container::Other => decode_symphonia(io::Cursor::new(bytes.to_vec()), None)
            .map(|(rate, channels, _, samples)| (rate, channels, samples)),
    }
}

/// Sniffed container kind: WAV is handled by hound (exact int/float
/// PCM), everything else goes to symphonia.
enum Container {
    Wav,
    Other,
}

/// First 12 bytes decide: `RIFF????WAVE` is a WAV.
fn sniff_file(path: &Path) -> Result<Container, String> {
    let mut f =
        fs::File::open(path).map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?;
    let mut head = [0u8; 12];
    let n = f
        .read(&mut head)
        .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?;
    Ok(sniff_bytes(&head[..n]))
}

fn sniff_bytes(b: &[u8]) -> Container {
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        Container::Wav
    } else {
        Container::Other
    }
}

/// Rejects anything over the 2 GB blob cap before it is read.
fn check_size(path: &Path) -> Result<(), String> {
    let len = fs::metadata(path)
        .map_err(|e| format!("cannot stat \"{}\": {e}", path.display()))?
        .len();
    if len > MAX_AUDIO_BYTES {
        return Err(format!(
            "\"{}\" is {} bytes — over the 2 GB audio limit",
            path.display(),
            len
        ));
    }
    Ok(())
}

/// WAV metadata from the RIFF header — cheap, no sample data read.
fn probe_wav(path: &Path) -> Result<AudioInfo, String> {
    let reader =
        hound::WavReader::open(path).map_err(|e| format!("not a readable WAV ({e}); {FORMATS}"))?;
    let spec = reader.spec();
    let frames = u64::from(reader.duration());
    if spec.sample_rate == 0 || spec.channels == 0 {
        return Err(format!("the WAV header is invalid; {FORMATS}"));
    }
    Ok(AudioInfo {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        frames,
    })
}

/// WAV decode → interleaved f32: int 8/16/24/32 scaled by bit
/// depth, float verbatim. `max_secs` caps the read at
/// `ceil(max_secs * sample_rate)` frames ([`decode_prefix`]); `None`
/// decodes the whole file. Corrupt sample data mid-file is an error,
/// not silently skipped.
fn decode_wav<R: Read>(r: R, max_secs: Option<f64>) -> Result<(u32, u16, Vec<f32>), String> {
    let mut reader =
        hound::WavReader::new(r).map_err(|e| format!("not a readable WAV ({e}); {FORMATS}"))?;
    let spec = reader.spec();
    if spec.sample_rate == 0 || spec.channels == 0 {
        return Err(format!("the WAV header is invalid; {FORMATS}"));
    }
    let take = max_secs.map_or(usize::MAX, |s| {
        let samples = (s * f64::from(spec.sample_rate)).ceil() as u64;
        usize::try_from(samples.saturating_mul(u64::from(spec.channels))).unwrap_or(usize::MAX)
    });
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .take(take)
            .collect::<Result<_, _>>()
            .map_err(|e| format!("the WAV sample data is corrupt: {e}"))?,
        hound::SampleFormat::Int => {
            if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                return Err(format!(
                    "{}-bit WAV is not readable; {FORMATS}",
                    spec.bits_per_sample
                ));
            }
            let scale = 1.0f32 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .take(take)
                .collect::<Result<Vec<i32>, _>>()
                .map_err(|e| format!("the WAV sample data is corrupt: {e}"))?
                .into_iter()
                .map(|s| s as f32 * scale)
                .collect()
        }
    };
    if raw.is_empty() {
        return Err(format!("the WAV has no audio samples; {FORMATS}"));
    }
    Ok((spec.sample_rate, spec.channels, raw))
}

/// Symphonia demux walk over `src` for [`probe`]: counts frames by
/// summing each packet's `dur` — never `decode`s — so probing a long
/// MP3 costs one demux pass, not a full decode. `enable_gapless` is
/// on like [`decode_symphonia`]: the MP3 demuxer stamps each packet
/// with `trim_start`/`trim_end` from the Xing/LAME tag and already
/// subtracts them from `dur`, so the sum is the gapless length the
/// decode path reports. Sample rate and channels come from the codec
/// params; the track's `n_frames` is header-derived, so it is trusted
/// only when it agrees with the demuxed sum. A stream with zero
/// packets is an `Err`, and the walk runs inside `catch_unwind` so a
/// demuxer bug on hostile bytes can never take the process down.
fn probe_symphonia<S: MediaSource + 'static>(src: S) -> Result<(u32, u16, u64), String> {
    let mss = MediaSourceStream::new(Box::new(src), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("not a supported audio file ({e}); {FORMATS}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| format!("the file has no audio track; {FORMATS}"))?;
    let track_id = track.id;
    let rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| format!("cannot determine the sample rate; {FORMATS}"))?;
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .filter(|&c| c > 0)
        .ok_or_else(|| format!("cannot determine the channel count; {FORMATS}"))?;
    // Packet `dur`s are in `time_base` units — 1/rate for MP3, so a
    // `dur` already counts frames; convert for any other base.
    let time_base = track.codec_params.time_base;
    let n_frames = track.codec_params.n_frames;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut durs = 0u64;
        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                // End of stream (or a mid-stream format change we do
                // not follow): stop with what was counted so far.
                Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
                Err(e) => return Err(format!("the audio stream is corrupt: {e}")),
            };
            if packet.track_id() != track_id {
                continue;
            }
            durs = durs.saturating_add(packet.dur());
        }
        Ok(durs)
    }));
    let durs =
        result.unwrap_or_else(|_| Err("the audio demuxer crashed on this file".to_string()))?;
    let frames = match time_base {
        Some(tb) if tb.denom != 0 => {
            durs.saturating_mul(u64::from(tb.numer))
                .saturating_mul(u64::from(rate))
                / u64::from(tb.denom)
        }
        // No usable time base: `dur` already counts frames.
        _ => durs,
    };
    // `n_frames` comes from headers and can lie, so it is trusted
    // only when the demuxed sum agrees (then they are the same number
    // anyway).
    let frames = match n_frames {
        Some(n) if n == frames => n,
        _ => frames,
    };
    if frames == 0 {
        return Err(format!("the file has no audio packets; {FORMATS}"));
    }
    Ok((rate, channels as u16, frames))
}

/// Symphonia packet walk over `src` (a file or a byte cursor)
/// gathering interleaved f32 samples. Corrupt packets are skipped, a
/// stream with zero decodable frames is an `Err`, and the whole loop
/// runs inside `catch_unwind` so a decoder bug on hostile bytes can
/// never take the process down.
///
/// `max_secs` caps the walk at `ceil(max_secs * rate)` decoded frames
/// ([`decode_prefix`]): once enough packets are decoded the loop stops
/// pulling them, and the last packet is trimmed so the returned
/// samples are exactly the requested prefix. `None` decodes to the
/// end of the stream.
///
/// `enable_gapless` is on so MP3 encoder delay and end padding are
/// removed: when a Xing/LAME tag is present the demuxer stamps each
/// packet with `trim_start`/`trim_end`, and symphonia's MP3 decoder
/// applies those trims to the decoded buffer itself — so
/// `decoded.frames()` below is already the trimmed count and `probe`'s
/// demuxed sum agrees with `decode`. Files without a tag decode
/// untrimmed.
fn decode_symphonia<S: MediaSource + 'static>(
    src: S,
    max_secs: Option<f64>,
) -> Result<(u32, u16, u64, Vec<f32>), String> {
    let mss = MediaSourceStream::new(Box::new(src), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("not a supported audio file ({e}); {FORMATS}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| format!("the file has no audio track; {FORMATS}"))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("cannot decode this audio ({e}); {FORMATS}"))?;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut rate = 0u32;
        let mut channels = 0usize;
        let mut frames = 0u64;
        let mut frame_cap = u64::MAX;
        let mut samples: Vec<f32> = Vec::new();
        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                // End of stream (or a mid-stream format change we do
                // not follow): stop with what was decoded so far.
                Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
                Err(e) => return Err(format!("the audio stream is corrupt: {e}")),
            };
            if packet.track_id() != track_id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(d) => d,
                // A single bad frame (common in MP3s with junk between
                // frames) is skipped, not fatal.
                Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
                Err(e) => return Err(format!("cannot decode this audio: {e}")),
            };
            let spec = *decoded.spec();
            let ch = spec.channels.count();
            if ch == 0 || spec.rate == 0 {
                continue;
            }
            if rate == 0 {
                rate = spec.rate;
                channels = ch;
                frame_cap = max_secs
                    .map(|s| (s * f64::from(rate)).ceil() as u64)
                    .unwrap_or(u64::MAX);
            } else if spec.rate != rate || ch != channels {
                // Mid-stream format change: keep the first stream's
                // spec so the output stays uniform.
                continue;
            }
            let n = decoded.frames() as u64;
            // The cap lands mid-packet: keep only the prefix frames so
            // `frames`/`samples` are exactly what was asked for.
            let keep = frame_cap.saturating_sub(frames).min(n);
            frames += keep;
            if keep > 0 {
                let mut buf = SampleBuffer::<f32>::new(n, spec);
                buf.copy_interleaved_ref(decoded);
                samples.extend_from_slice(&buf.samples()[..keep as usize * ch]);
            }
            if frames >= frame_cap {
                break;
            }
        }
        if frames == 0 {
            return Err(format!("no decodable audio frames; {FORMATS}"));
        }
        Ok((rate, channels, frames, samples))
    }));
    result
        .unwrap_or_else(|_| Err("the audio decoder crashed on this file".to_string()))
        .map(|(rate, channels, frames, samples)| (rate, channels as u16, frames, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `secs`-long stereo 48 kHz 16-bit WAV (different tones per
    /// channel so the interleave is visible) written into `dir`.
    fn write_long_wav(dir: &Path, secs: u32) -> std::path::PathBuf {
        let path = dir.join("long.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..secs * spec.sample_rate {
            let l = (f64::from(i) * 0.05).sin() * 0.5;
            let r = (f64::from(i) * 0.013).cos() * 0.5;
            w.write_sample((l * f64::from(i16::MAX)) as i16).unwrap();
            w.write_sample((r * f64::from(i16::MAX)) as i16).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    /// C-223: `decode_prefix` reads exactly `ceil(max_secs * rate)`
    /// frames — the first 10 s of a 30 s WAV, samples identical to the
    /// full decode's head — and a cap past the end decodes whole.
    #[test]
    fn decode_prefix_wav_is_exact_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let wav = write_long_wav(dir.path(), 30);

        let (rate, channels, full) = decode(&wav).unwrap();
        assert_eq!((rate, channels), (48_000, 2));
        assert_eq!(full.len(), 30 * 48_000 * 2);

        let (prate, pchannels, prefix) = decode_prefix(&wav, 10.0).unwrap();
        assert_eq!((prate, pchannels), (rate, channels));
        assert_eq!(prefix.len(), 10 * 48_000 * 2, "exactly 10 s × 2 ch");
        assert_eq!(
            prefix.as_slice(),
            &full[..prefix.len()],
            "prefix of the full decode"
        );

        let (_, _, whole) = decode_prefix(&wav, 60.0).unwrap();
        assert_eq!(whole, full, "cap past the end decodes the whole file");

        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let e = decode_prefix(&wav, bad).unwrap_err();
            assert!(e.contains("max_secs"), "names the bad arg: {e}");
        }
    }

    /// C-223: the same bound on the symphonia path — the committed 1 s
    /// 44.1 kHz MP3 fixture caps at exactly `ceil(0.5 * 44100)` frames
    /// (the packet the cap lands in is trimmed), matches the full
    /// decode's head, and a 10 s cap over a 1 s file is unchanged.
    #[test]
    fn decode_prefix_mp3_is_exact_prefix() {
        let mp3 = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.mp3");
        let (rate, channels, full) = decode(&mp3).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(channels, 1);

        let want = (0.5f64 * f64::from(rate)).ceil() as usize * usize::from(channels);
        let (_, _, prefix) = decode_prefix(&mp3, 0.5).unwrap();
        assert_eq!(prefix.len(), want);
        assert_eq!(
            prefix.as_slice(),
            &full[..want],
            "prefix of the full decode"
        );

        let (_, _, whole) = decode_prefix(&mp3, 10.0).unwrap();
        assert_eq!(whole, full, "cap past the end decodes the whole file");
    }

    /// C-121: `probe` counts MP3 frames by demuxing packets, never by
    /// decoding — on the committed fixture its report must equal the
    /// real decode's rate, channels and frame count
    /// (`samples.len() / channels`).
    #[test]
    fn probe_mp3_matches_decode_length() {
        let mp3 = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.mp3");
        let info = probe(&mp3).unwrap();
        let (rate, channels, samples) = decode(&mp3).unwrap();
        assert_eq!(info.sample_rate, rate);
        assert_eq!(info.channels, channels);
        assert_eq!(
            info.frames,
            samples.len() as u64 / u64::from(channels),
            "demuxed frame count must equal the decoded length"
        );
    }
}
