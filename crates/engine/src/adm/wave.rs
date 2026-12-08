//! Checked BW64 and RIFF metadata chunk reading without buffering the interleaved audio.

use super::{Error, ReadResult};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
};

const MAX_XML: u64 = 16 * 1024 * 1024;
const MAX_CHNA: u64 = 4 + 65_535 * 40;
const MAX_CHUNKS: usize = 32_768;

pub(super) struct Metadata {
    pub axml: Vec<u8>,
    pub chna: Vec<u8>,
    pub ixml: Option<Vec<u8>>,
    pub program: Option<ReadResult<Vec<u8>>>,
}

struct Sizes {
    end: u64,
    data: Option<u64>,
    entries: HashMap<[u8; 4], std::collections::VecDeque<u64>>,
}

impl Sizes {
    fn read(file: &mut (impl Read + Seek), total: u64) -> ReadResult<Self> {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let size = u32_at(&chunk, 4) as u64;
        if &chunk[..4] != b"ds64" || !(28..=28 + 12 * MAX_CHUNKS as u64).contains(&size) || 20 + size > total {
            return Err(Error::invalid("BW64 or RF64 requires a valid initial ds64 chunk"));
        }
        let mut bytes = vec![0; size as usize];
        file.read_exact(&mut bytes)?;
        let end = u64_at(&bytes, 0)
            .checked_add(8)
            .filter(|end| *end == total)
            .ok_or_else(|| Error::invalid("BW64 or RF64 size differs from the file length"))?;
        let count = u32_at(&bytes, 24) as usize;
        if 28 + count.saturating_mul(12) != bytes.len() || count > MAX_CHUNKS {
            return Err(Error::invalid("invalid ds64 chunk size table"));
        }
        let mut entries = HashMap::<_, std::collections::VecDeque<_>>::new();
        for entry in bytes[28..].chunks_exact(12) {
            entries.entry(tag(entry)).or_default().push_back(u64_at(entry, 4));
        }
        file.seek(SeekFrom::Start(20 + size + (size & 1)))?;
        Ok(Self { end, data: Some(u64_at(&bytes, 8)), entries })
    }

    fn chunk(&mut self, id: [u8; 4], size: u32) -> ReadResult<u64> {
        if size != u32::MAX {
            return Ok(u64::from(size));
        }
        if id == *b"data"
            && let Some(data) = self.data.take()
        {
            return Ok(data);
        }
        self.entries
            .get_mut(&id)
            .and_then(std::collections::VecDeque::pop_front)
            .ok_or_else(|| Error::invalid("64-bit chunk size is absent from ds64"))
    }
}

pub(super) fn read(file: &mut (impl Read + Seek)) -> ReadResult<Metadata> {
    let total = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if &header[8..] != b"WAVE" {
        return Err(Error::invalid("choose an ADM Broadcast Wave master"));
    }
    let mut sizes = match &header[..4] {
        b"BW64" | b"RF64" if u32_at(&header, 4) == u32::MAX => Sizes::read(file, total)?,
        b"RIFF" if u64::from(u32_at(&header, 4)) + 8 == total => Sizes { end: total, data: None, entries: HashMap::new() },
        _ => return Err(Error::invalid("invalid RIFF, RF64 or BW64 header")),
    };
    let (mut axml, mut chna, mut ixml, mut program) = (None, None, None, None);
    let (mut format, mut audio) = (false, false);
    for _ in 0..MAX_CHUNKS {
        let at = file.stream_position()?;
        if at == sizes.end {
            if !format || !audio {
                return Err(Error::invalid("ADM master has no PCM format or audio data"));
            }
            file.seek(SeekFrom::Start(0))?;
            return Ok(Metadata {
                axml: axml.ok_or_else(|| Error::invalid("ADM master is missing the axml chunk"))?,
                chna: chna.ok_or_else(|| Error::invalid("ADM master is missing the chna chunk"))?,
                ixml,
                program,
            });
        }
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let id = tag(&chunk);
        let size = sizes.chunk(id, u32_at(&chunk, 4))?;
        let end = (at + 8)
            .checked_add(size)
            .and_then(|end| end.checked_add(size & 1))
            .filter(|end| *end <= sizes.end)
            .ok_or_else(|| Error::invalid("truncated ADM Wave chunk"))?;
        match &id {
            tag if *tag == super::program::TAG => {
                program = Some(if program.is_some() || size == 0 || size > super::program::MAX_BYTES {
                    Err(Error::invalid("duplicate, empty or oversized SoundCraft program metadata"))
                } else {
                    let mut data = vec![0; size as usize];
                    file.read_exact(&mut data)?;
                    Ok(data)
                });
            }
            b"axml" => read_once(file, &mut axml, size, MAX_XML)?,
            b"chna" => read_once(file, &mut chna, size, MAX_CHNA)?,
            b"iXML" => read_once(file, &mut ixml, size, 256 * 1024)?,
            b"fmt " => {
                if format || size < 16 {
                    return Err(Error::invalid("invalid ADM Wave format chunk"));
                }
                let mut fmt = [0; 16];
                file.read_exact(&mut fmt)?;
                let tag = u16::from_le_bytes([fmt[0], fmt[1]]);
                let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                let pcm = match tag {
                    1 => matches!(bits, 16 | 24 | 32),
                    0xfffe if size >= 40 => {
                        let mut extension = [0; 24];
                        file.read_exact(&mut extension)?;
                        matches!(bits, 16 | 24 | 32) && extension[8..] == [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]
                    }
                    _ => false,
                };
                if !pcm {
                    return Err(Error::invalid("ADM import requires 16-, 24- or 32-bit integer PCM"));
                }
                format = true;
            }
            b"data" if audio || size == 0 => return Err(Error::invalid("ADM master requires one nonempty data chunk")),
            b"data" => audio = true,
            _ => {}
        }
        file.seek(SeekFrom::Start(end))?;
    }
    Err(Error::invalid("ADM master has too many Wave chunks"))
}

fn read_once(input: &mut impl Read, slot: &mut Option<Vec<u8>>, size: u64, limit: u64) -> ReadResult<()> {
    if slot.is_some() || size == 0 || size > limit {
        return Err(Error::invalid("duplicate, empty or oversized ADM metadata chunk"));
    }
    let mut data = vec![0; size as usize];
    input.read_exact(&mut data)?;
    *slot = Some(data);
    Ok(())
}

fn tag(bytes: &[u8]) -> [u8; 4] {
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(tag(&bytes[at..]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | (u64::from(u32_at(bytes, at + 4)) << 32)
}
