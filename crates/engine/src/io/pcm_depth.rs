//! Saved PCM width used by explicit substitute relinking. `AudioInfo::sample_format` puts
//! nearby integer widths in the same bucket, so this check keeps the exact header widths.
use craft_audio::BitDepth;
use soundcraft_model::{FileFormat, Session, SourceId};

const PREFIX: &str = "source.native.pcm.";

const COMMIT_PREFIX: &str = "source.commit.precision.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) enum CommitPrecision {
    Int16,
    Int24,
    Float32,
}

impl CommitPrecision {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "16" => Some(Self::Int16),
            "24" => Some(Self::Int24),
            "32f" => Some(Self::Float32),
            _ => None,
        }
    }

    pub(crate) fn bit_depth(self) -> BitDepth {
        match self {
            Self::Int16 => BitDepth::Int16,
            Self::Int24 => BitDepth::Int24,
            Self::Float32 => BitDepth::Float32,
        }
    }

    pub(super) fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Float32 => 32,
        }
    }

    pub(super) fn set(self, session: &mut Session, id: SourceId) {
        let value = match self {
            Self::Int16 => "16",
            Self::Int24 => "24",
            Self::Float32 => "32f",
        };
        session.edit.flags.insert(format!("{COMMIT_PREFIX}{}={value}", id.0));
    }

    pub(super) fn get(session: &Session, id: SourceId) -> Option<Self> {
        let prefix = format!("{COMMIT_PREFIX}{}=", id.0);
        let value = session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?;
        Self::parse(value)
    }

    pub(super) fn clear(session: &mut Session) {
        session.edit.flags.retain(|flag| !flag.starts_with(COMMIT_PREFIX));
    }

    /// Match undithered integer PCM playback immediately, including full-scale clipping.
    pub(super) fn apply(self, audio: &mut [Vec<f32>]) {
        let scale: f64 = match self {
            Self::Int16 => 32_768.0,
            Self::Int24 => 8_388_608.0,
            Self::Float32 => return,
        };
        for sample in audio.iter_mut().flatten() {
            let value = if sample.is_nan() { 0.0 } else { f64::from(*sample) };
            *sample = ((value * scale).clamp(-scale, scale - 1.0).round() / scale) as f32;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Depth {
    storage: u16,
    pub(super) valid: u16,
    float: bool,
}

impl Depth {
    fn checked(storage: u16, valid: u16, float: bool) -> Option<Self> {
        (valid > 0 && valid <= storage && storage <= 64).then_some(Self { storage, valid, float })
    }
}

pub(super) fn for_encoding(bit_depth: BitDepth) -> Option<Depth> {
    let (bits, float) = match bit_depth {
        BitDepth::Int16 => (16, false),
        BitDepth::Int24 => (24, false),
        BitDepth::Int32 => (32, false),
        BitDepth::Float32 => (32, true),
        _ => return None,
    };
    Depth::checked(bits, bits, float)
}

pub(super) fn get(session: &Session, id: SourceId) -> Option<Depth> {
    let prefix = format!("{PREFIX}{}=", id.0);
    let record = session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?;
    let (width, tail) = record.split_once('.')?;
    let (valid, kind) = tail.split_once('.')?;
    let float = match kind {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    Depth::checked(width.parse().ok()?, valid.parse().ok()?, float)
}

pub(super) fn set(session: &mut Session, id: SourceId, depth: Option<Depth>) {
    let prefix = format!("{PREFIX}{}=", id.0);
    while let Some(existing) = session.edit.flags.range(prefix.clone()..).next().filter(|flag| flag.starts_with(&prefix)).cloned() {
        session.edit.flags.remove(&existing);
    }
    if let Some(depth) = depth {
        session.edit.flags.insert(format!("{prefix}{:02}.{:02}.{}", depth.storage, depth.valid, u8::from(depth.float)));
    }
}

/// Read only the format descriptor. The actual file and audio are still validated and decoded
/// by craft-audio; there is no sample decoding here.
pub(super) fn read(bytes: &[u8], format: FileFormat) -> Option<Depth> {
    match format {
        FileFormat::Wav if matches!(bytes.get(..4), Some(b"RIFF" | b"RF64")) && bytes.get(8..12) == Some(b"WAVE") => {
            let fmt = descriptor(bytes, b"fmt ", u32::from_le_bytes)?;
            let word = |offset| fmt.get(offset..offset + 2)?.try_into().ok().map(u16::from_le_bytes);
            let tag = word(0)?;
            let width = word(14)?;
            if tag == 0xfffe {
                let valid = word(18)?;
                riff_depth(word(24)?, width, if valid == 0 { width } else { valid })
            } else {
                riff_depth(tag, width, width)
            }
        }
        FileFormat::Aiff if bytes.get(..4) == Some(b"FORM") && matches!(bytes.get(8..12), Some(b"AIFF" | b"AIFC")) => {
            let comm = descriptor(bytes, b"COMM", u32::from_be_bytes)?;
            let width = u16::from_be_bytes(comm.get(6..8)?.try_into().ok()?);
            let float = if bytes.get(8..12) == Some(b"AIFC") {
                match comm.get(18..22)? {
                    b"fl32" | b"FL32" | b"fl64" | b"FL64" => true,
                    b"NONE" | b"twos" | b"sowt" => false,
                    _ => return None,
                }
            } else {
                false
            };
            Depth::checked(width, width, float)
        }
        _ => None,
    }
}

fn riff_depth(tag: u16, width: u16, valid: u16) -> Option<Depth> {
    match tag {
        1 => Depth::checked(width, valid, false),
        3 => Depth::checked(width, valid, true),
        _ => None,
    }
}

pub(super) fn descriptor<'a>(bytes: &'a [u8], wanted: &[u8; 4], endian: fn([u8; 4]) -> u32) -> Option<&'a [u8]> {
    let mut rest = bytes.get(12..)?;
    for _ in 0..65536 {
        let kind = rest.get(..4)?;
        let length = usize::try_from(endian(rest.get(4..8)?.try_into().ok()?)).ok()?;
        let data = rest.get(8..)?;
        if kind == wanted {
            return data.get(..length);
        }
        rest = data.get(length.checked_add(length & 1)?..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_pcm_depth_distinguishes_container_and_significant_bits() {
        let mut wave = b"RIFF\x00\x00\x00\x00WAVEfmt \x28\x00\x00\x00".to_vec();
        let mut fmt = [0u8; 40];
        fmt[..2].copy_from_slice(&0xfffeu16.to_le_bytes());
        fmt[14..16].copy_from_slice(&24u16.to_le_bytes());
        fmt[18..20].copy_from_slice(&20u16.to_le_bytes());
        fmt[24..26].copy_from_slice(&1u16.to_le_bytes());
        wave.extend(fmt);
        assert_eq!(read(&wave, FileFormat::Wav), Depth::checked(24, 20, false));
        wave[38..40].copy_from_slice(&24u16.to_le_bytes());
        assert_eq!(read(&wave, FileFormat::Wav), Depth::checked(24, 24, false));
        assert_eq!(read(&wave, FileFormat::Aiff), None);
    }
}
