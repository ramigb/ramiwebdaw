//! Reads a SoundFont 2 file's preset list (`phdr`) without loading its
//! samples, so `set_soundfont` / `list_soundfont_presets` stay cheap on a
//! multi-hundred-MB font. Input is untrusted: every size is bounds-checked
//! and errors are readable strings, never a panic.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Same cap as audio blobs.
const MAX_FONT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// `phdr` records are 38 bytes; 65 536 presets is far past any real font.
const MAX_PHDR_BYTES: u32 = 38 * 65_536;

/// One preset in a font.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SfPreset {
    /// 0–127 melodic banks, 128 = drum kits.
    pub bank: u16,
    /// Preset (program) number 0–127.
    pub preset: u8,
    /// The preset's name as stored in the font.
    pub name: String,
}

fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// The presets of the SF2 file at `path`, sorted by (bank, preset).
pub fn read_presets(path: &Path) -> Result<Vec<SfPreset>, String> {
    let bad = |why: &str| {
        format!(
            "\"{}\" is not a SoundFont 2 (.sf2) file: {why}",
            path.display()
        )
    };
    let len = std::fs::metadata(path)
        .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?
        .len();
    if len > MAX_FONT_BYTES {
        return Err(format!(
            "\"{}\" is {len} bytes, over the 2 GB SoundFont limit",
            path.display()
        ));
    }
    let mut f = BufReader::new(
        File::open(path).map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?,
    );
    let mut head = [0u8; 12];
    f.read_exact(&mut head).map_err(|_| bad("too short"))?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"sfbk" {
        return Err(bad("no RIFF sfbk header"));
    }
    let end = (u64::from(u32le(&head[4..8])) + 8).min(len);
    let mut pos = 12u64;
    let mut phdr: Option<Vec<u8>> = None;
    let mut major: Option<u16> = None;
    while pos + 12 <= end {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut ch = [0u8; 12];
        f.read_exact(&mut ch).map_err(|_| bad("truncated chunk"))?;
        let size = u64::from(u32le(&ch[4..8]));
        if &ch[0..4] == b"LIST" && (&ch[8..12] == b"INFO" || &ch[8..12] == b"pdta") {
            // Walk the list's sub-chunks.
            let list_end = (pos + 8 + size).min(end);
            let mut sub = pos + 12;
            while sub + 8 <= list_end {
                f.seek(SeekFrom::Start(sub)).map_err(|e| e.to_string())?;
                let mut sh = [0u8; 8];
                f.read_exact(&mut sh)
                    .map_err(|_| bad("truncated sub-chunk"))?;
                let ssize = u32le(&sh[4..8]);
                if &sh[0..4] == b"ifil" && ssize >= 4 {
                    let mut v = [0u8; 4];
                    f.read_exact(&mut v).map_err(|_| bad("truncated ifil"))?;
                    major = Some(u16::from_le_bytes([v[0], v[1]]));
                } else if &sh[0..4] == b"phdr" {
                    if ssize > MAX_PHDR_BYTES || u64::from(ssize) > list_end - sub - 8 {
                        return Err(bad("preset table size is out of range"));
                    }
                    let mut buf = vec![0u8; ssize as usize];
                    f.read_exact(&mut buf)
                        .map_err(|_| bad("truncated preset table"))?;
                    phdr = Some(buf);
                }
                // Sub-chunks are word-aligned.
                sub += 8 + u64::from(ssize) + u64::from(ssize & 1);
            }
        }
        pos += 8 + size + (size & 1);
    }
    if let Some(m) = major {
        if m >= 3 {
            return Err(format!(
                "\"{}\" is an SF3 (compressed) SoundFont, which is not supported. Use the .sf2 version of the font",
                path.display()
            ));
        }
    }
    let phdr = phdr.ok_or_else(|| bad("no preset table (phdr)"))?;
    let mut out: Vec<SfPreset> = phdr
        .chunks_exact(38)
        // The last record is the "EOP" terminator.
        .take((phdr.len() / 38).saturating_sub(1))
        .filter_map(|r| {
            let preset = u16::from_le_bytes([r[20], r[21]]);
            let bank = u16::from_le_bytes([r[22], r[23]]);
            if preset > 127 || bank > 128 {
                return None;
            }
            let raw = &r[..20];
            let n = raw.iter().position(|&b| b == 0).unwrap_or(20);
            let name = String::from_utf8_lossy(&raw[..n]).trim().to_string();
            Some(SfPreset {
                bank,
                preset: preset as u8,
                name,
            })
        })
        .collect();
    out.sort_by_key(|p| (p.bank, p.preset));
    out.dedup_by_key(|p| (p.bank, p.preset));
    if out.is_empty() {
        return Err(bad("it has no presets"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/gm/Jnsgm2.sf2");

    #[test]
    fn reads_the_bundled_gm_font_presets() {
        let p = read_presets(Path::new(GM)).expect("reads");
        assert!(p.iter().any(|p| p.bank == 0 && p.preset == 0));
        assert!(p.iter().any(|p| p.bank == 128), "has a drum kit");
        assert!(p
            .windows(2)
            .all(|w| (w[0].bank, w[0].preset) < (w[1].bank, w[1].preset)));
    }

    #[test]
    fn garbage_and_truncated_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.sf2");
        std::fs::write(&path, b"hello").unwrap();
        assert!(read_presets(&path).is_err());
        let bytes = std::fs::read(GM).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(
            read_presets(&path).is_err(),
            "pdta is at the end, so half a font has none"
        );
        let mut riff =
            b"RIFF\xff\xff\xff\xffsfbkLIST\xff\xff\xff\xffpdtaphdr\xff\xff\xff\xff".to_vec();
        riff.extend_from_slice(&[0u8; 64]);
        std::fs::write(&path, riff).unwrap();
        assert!(read_presets(&path).is_err());
    }
}
