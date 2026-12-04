//! Bounded, private essence-stream references in strict AAF audio imports.

use super::{
    CLASS_WAVE_DESCRIPTOR, Obj, PID_CONTENT_ESSENCE, PID_ESSENCE_MOB_ID, Result, Store, WavInfo, descriptor_error, fail, inspect_wav, mob_urn, utf16,
};
use craft_aaf::aaf::linked_audio::DescriptorKind;
use std::{
    collections::HashMap,
    io::{Read, Seek},
};

const CLASS_ESSENCE_DATA: &str = "0d010101-0101-2300-060e-2b3402060101";
pub(super) const PID_ESSENCE_STREAM: u16 = 0x2702;
const PID_QUANTIZATION_BITS: u16 = 0x3D01;
const PID_AUDIO_SAMPLING_RATE: u16 = 0x3D03;
const PID_COMPRESSION: u16 = 0x3D06;
const PID_BLOCK_ALIGN: u16 = 0x3D0A;
pub(super) const SF_DATA_STREAM: u16 = 0x42;
const MAX_ESSENCE_BYTES: u64 = 512 * 1024 * 1024;
const EMBEDDED_PREFIX: &str = "aaf-embedded:";

/// Recognizes a source reference in an AAF plan. This identifier is never a filesystem path.
pub fn embedded_key(path: &str) -> Option<&str> {
    path.strip_prefix(EMBEDDED_PREFIX)
}

pub(super) fn source_path(key: &str) -> String {
    format!("{EMBEDDED_PREFIX}{key}")
}

pub enum Essence {
    Wave(Vec<u8>),
    Pcm { data: Vec<u8>, bits: u16 },
}

pub(super) struct Stream {
    path: String,
    length: u64,
    pcm_bits: Option<u16>,
}

pub(super) fn entries<F: Read + Seek>(store: &mut Store<F>, content: &Obj) -> Result<HashMap<String, Obj>> {
    let mut embedded = HashMap::new();
    for (key, path) in store.set_entries(content, PID_CONTENT_ESSENCE, "essence data")? {
        let id: [u8; 32] = key.try_into().map_err(|_| fail("Invalid EssenceData index MobID"))?;
        if embedded.insert(mob_urn(&id), store.object(&path)?).is_some() {
            return Err(fail("Duplicate EssenceData MobID"));
        }
    }
    Ok(embedded)
}

pub(super) fn inspect<F: Read + Seek>(store: &mut Store<F>, object: &Obj, key: &str, desc: &Obj) -> Result<(WavInfo, Stream)> {
    let id = object.data(PID_ESSENCE_MOB_ID).and_then(|bytes| <&[u8; 32]>::try_from(bytes).ok());
    if !object.is(CLASS_ESSENCE_DATA) || id.is_none_or(|id| mob_urn(id) != key) {
        return Err(fail("Referenced EssenceData has a mismatched MobID or class"));
    }
    let (_, reference) = object
        .props
        .get(&PID_ESSENCE_STREAM)
        .filter(|(form, reference)| *form == SF_DATA_STREAM && matches!(reference.first(), Some(0x4c | 0x55)))
        .ok_or_else(|| fail("Referenced EssenceData lacks a supported data stream"))?;
    let name = utf16(&reference[1..]);
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(fail("Invalid referenced EssenceData stream name"));
    }
    let path = Store::<F>::child_path(object, &name);
    let mut stream = store.cfb.open_stream(&path).map_err(|_| fail("Referenced EssenceData stream is missing"))?;
    let length = stream.len();
    if length == 0 || length > MAX_ESSENCE_BYTES {
        return Err(fail("Referenced EssenceData stream is empty or exceeds 512 MiB"));
    }
    let mut header = [0; 12];
    let wrapped = stream.read_exact(&mut header).is_ok() && &header[..4] == b"RIFF" && &header[8..] == b"WAVE";
    let (info, pcm_bits) = if wrapped || desc.is(CLASS_WAVE_DESCRIPTOR) {
        stream.rewind().map_err(|e| fail(e.to_string()))?;
        let info = inspect_wav(stream, Some(length)).map_err(|e| fail(format!("Invalid embedded PCM WAVE: {e}")))?;
        (info, None)
    } else {
        let (info, bits) = raw_pcm_info(desc, length)?;
        (info, Some(bits))
    };
    Ok((info, Stream { path, length, pcm_bits }))
}

fn raw_pcm_info(desc: &Obj, length: u64) -> Result<(WavInfo, u16)> {
    if !matches!(DescriptorKind::from_auid_le(desc.auid), Some(DescriptorKind::Pcm)) || desc.has(PID_COMPRESSION) {
        return Err(fail("Referenced EssenceData is not supported uncompressed PCM"));
    }
    let fields = desc.audio_descriptor().ok_or_else(|| fail("Missing embedded PCM descriptor"))?;
    let channels = fields
        .pcm_channels()
        .map_err(|e| descriptor_error("Channels", e))?
        .and_then(|channels| u16::try_from(channels).ok())
        .filter(|channels| matches!(channels, 1 | 2))
        .ok_or_else(|| fail("Embedded PCM must be mono or stereo"))?;
    let bits = desc.u32(PID_QUANTIZATION_BITS, "QuantizationBits")?;
    if !matches!(bits, 16 | 24 | 32) {
        return Err(fail("Raw embedded PCM must use 16, 24 or 32 integer bits"));
    }
    let bits = bits as u16;
    let align = u16::from_le_bytes(desc.bytes::<2>(PID_BLOCK_ALIGN, "BlockAlign")?);
    if align != channels * (bits / 8) || !length.is_multiple_of(u64::from(align)) {
        return Err(fail("Embedded PCM bytes do not match the descriptor block alignment"));
    }
    let rate = desc.rational(PID_AUDIO_SAMPLING_RATE, "AudioSamplingRate")?;
    let sample_rate = u32::try_from(rate.n)
        .ok()
        .filter(|hz| rate.d == 1 && soundcraft_time::SampleRate::new(*hz).is_ok())
        .ok_or_else(|| fail("Invalid embedded PCM sample rate"))?;
    Ok((WavInfo { channels, sample_rate, frames: length / u64::from(align) }, bits))
}

impl Stream {
    pub(super) fn read<F: Read + Seek>(&self, store: &mut Store<F>) -> Result<Essence> {
        let mut bytes = Vec::new();
        store.cfb.open_stream(&self.path).and_then(|r| r.take(self.length + 1).read_to_end(&mut bytes)).map_err(|e| fail(e.to_string()))?;
        if bytes.len() as u64 != self.length {
            return Err(fail("Truncated referenced EssenceData stream"));
        }
        Ok(match self.pcm_bits {
            None => Essence::Wave(bytes),
            Some(bits) => Essence::Pcm { data: bytes, bits },
        })
    }
}
