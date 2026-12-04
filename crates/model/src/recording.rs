//! Take file container settings and the exact float PCM headers shared by capture and recovery.
use crate::Session;
use std::io::{self, Cursor};
use std::path::Path;

const SPLIT_FLAG: &str = "recording.split_mono";

pub fn split_mono(session: &Session) -> bool {
    session.edit.flag(SPLIT_FLAG)
}

pub fn set_split_mono(session: &mut Session, split: bool) {
    session.edit.set_flag(SPLIT_FLAG, split);
}

/// Name one file of a split take in track channel order. Stereo uses the conventional L/R
/// suffixes, while wider formats use channel numbers so their on-disk order is unambiguous.
pub fn split_channel_path(base: &Path, channel: usize, channels: usize) -> std::path::PathBuf {
    let mut name = base.file_stem().unwrap_or_default().to_os_string();
    if channels == 2 {
        name.push(if channel == 0 { ".L" } else { ".R" });
    } else {
        name.push(format!(".ch{:02}", channel + 1));
    }
    if let Some(extension) = base.extension() {
        name.push(".");
        name.push(extension);
    }
    base.with_file_name(name)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordingFormat {
    #[default]
    Wav,
    Aiff,
}

const AIFF_FLAG: &str = "recording.aiff";

impl RecordingFormat {
    pub fn of(session: &Session) -> Self {
        if session.edit.flag(AIFF_FLAG) { Self::Aiff } else { Self::Wav }
    }

    pub fn store(self, session: &mut Session) {
        session.edit.set_flag(AIFF_FLAG, self == Self::Aiff);
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "wav" | "wave" => Some(Self::Wav),
            "aiff" | "aif" | "aifc" => Some(Self::Aiff),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Self {
        path.extension().and_then(std::ffi::OsStr::to_str).and_then(Self::parse).unwrap_or_default()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Aiff => "AIFF",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Aiff => "aif",
        }
    }

    pub fn sample_bytes(self, sample: f32) -> [u8; 4] {
        match self {
            Self::Wav => sample.to_le_bytes(),
            Self::Aiff => sample.to_be_bytes(),
        }
    }
}

/// The headers have a fixed byte length in each container, so the recorder can update the
/// frame count while the file remains open and recovery can recognize the exact same layout.
pub struct TakeHeader {
    format: RecordingFormat,
    rate: u32,
    channels: u16,
    empty: Vec<u8>,
    aiff: Option<AiffFields>,
}

struct AiffFields {
    frames: usize,
    sound_size: usize,
}

impl TakeHeader {
    /// Both native take encoders store 32-bit floating-point samples.
    pub const SAMPLE_BYTES: u64 = 4;

    pub fn new(format: RecordingFormat, rate: u32, channels: usize) -> io::Result<Self> {
        let channels = u16::try_from(channels).map_err(io::Error::other)?;
        let (empty, aiff) = match format {
            RecordingFormat::Wav => (craft_audio::wav_float_header(rate, channels, 0).map_err(io::Error::other)?, None),
            RecordingFormat::Aiff => {
                let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Aiff).with_bit_depth(craft_audio::BitDepth::Float32);
                let encoder = craft_audio::FileEncoder::new(Cursor::new(Vec::new()), &opts, rate, channels).map_err(io::Error::other)?;
                let empty = encoder.finish().map_err(io::Error::other)?.into_inner();
                let fields = aiff_fields(&empty).ok_or_else(|| io::Error::other("AIFF encoder did not provide a float PCM header"))?;
                (empty, Some(fields))
            }
        };
        Ok(Self { format, rate, channels, empty, aiff })
    }

    pub fn header_bytes(&self) -> usize {
        self.empty.len()
    }

    pub fn bytes_per_frame(&self) -> u64 {
        u64::from(self.channels) * Self::SAMPLE_BYTES
    }

    pub fn frame_limit(&self) -> u64 {
        // FORM and SSND use 32-bit byte counts. Float frames require no padding, and FORM
        // includes the entire SSND overhead, so the FORM boundary is the tighter of the two.
        match self.format {
            RecordingFormat::Wav => u64::MAX,
            RecordingFormat::Aiff => (u64::from(u32::MAX) - (self.empty.len() as u64 - 8)) / self.bytes_per_frame(),
        }
    }

    pub fn bytes(&self, frames: u64) -> io::Result<Vec<u8>> {
        let Some(fields) = &self.aiff else {
            return craft_audio::wav_float_header(self.rate, self.channels, frames).map_err(io::Error::other);
        };
        if frames > self.frame_limit() {
            return Err(io::Error::other("AIFF take exceeds the container file size limit"));
        }
        let data_bytes = frames * self.bytes_per_frame();
        let mut header = self.empty.clone();
        let form_size = u32::try_from(self.empty.len() as u64 - 8 + data_bytes).map_err(io::Error::other)?;
        let sound_size = u32::try_from(data_bytes + 8).map_err(io::Error::other)?;
        let frames = u32::try_from(frames).map_err(io::Error::other)?;
        header[4..8].copy_from_slice(&form_size.to_be_bytes());
        header[fields.frames..fields.frames + 4].copy_from_slice(&frames.to_be_bytes());
        header[fields.sound_size..fields.sound_size + 4].copy_from_slice(&sound_size.to_be_bytes());
        Ok(header)
    }

    /// Check against exactly the header SoundCraft writes. Other media, including files with
    /// different metadata, must never be changed just because recovery finds them at a take path.
    pub fn matches(&self, candidate: &[u8]) -> bool {
        let frames = if let Some(fields) = &self.aiff {
            read_u32(candidate, fields.frames).map(u64::from)
        } else {
            let data_len = match candidate.get(..4) {
                Some(b"RIFF") => {
                    candidate.len().checked_sub(4).and_then(|at| candidate.get(at..)?.try_into().ok()).map(u32::from_le_bytes).map(u64::from)
                }
                Some(b"RF64") => candidate.get(28..36).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes),
                _ => None,
            };
            let block = self.bytes_per_frame();
            data_len.filter(|n| n % block == 0).map(|n| n / block)
        };
        frames.and_then(|frames| self.bytes(frames).ok()).is_some_and(|expected| expected == candidate)
    }
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at.checked_add(4)?)?.try_into().ok().map(u32::from_be_bytes)
}

fn aiff_fields(header: &[u8]) -> Option<AiffFields> {
    if header.get(..4)? != b"FORM" || header.get(8..12)? != b"AIFC" {
        return None;
    }
    let mut frames = None;
    let mut chunk = 12usize;
    while let Some(id) = header.get(chunk..chunk.checked_add(4)?) {
        let payload = chunk.checked_add(8)?;
        let size = usize::try_from(read_u32(header, chunk + 4)?).ok()?;
        match id {
            b"COMM" if size >= 22 && header.get(payload + 18..payload + 22)? == b"fl32" => {
                frames = Some(payload + 2);
            }
            b"SSND" if size == 8 && payload + size == header.len() => {
                return Some(AiffFields { frames: frames?, sound_size: chunk + 4 });
            }
            _ => {}
        }
        chunk = payload.checked_add(size)?.checked_add(size & 1)?;
    }
    None
}
