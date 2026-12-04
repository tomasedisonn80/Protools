//! Sound Designer II data forks with an adjacent RFC 1740 AppleDouble resource fork.

use super::{AudioBuffer, EngineError, MAX_IMPORT_SAMPLES, Path, Result, open_checked_file, read_interchange_file};
use soundcraft_time::SampleRate;
use std::io::{BufReader, Read};

const MAX_APPLEDOUBLE_BYTES: u64 = 16 << 20;
const RESOURCE_FORK_ID: u32 = 2;
const STRING_RESOURCE_IDS: [u16; 3] = [1000, 1001, 1002];

pub(super) fn has_extension(path: &Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case("sd2") || ext.eq_ignore_ascii_case("sdii"))
}

pub(super) fn decode(path: &Path) -> Result<AudioBuffer> {
    let invalid = |why: &str| EngineError::Io(format!("{}: {why}", path.display()));
    let mut sibling = std::ffi::OsString::from("._");
    sibling.push(path.file_name().ok_or_else(|| invalid("Expected a Sound Designer II audio file"))?);
    let sidecar = path.with_file_name(sibling);
    let metadata = read_interchange_file(&sidecar, MAX_APPLEDOUBLE_BYTES)
        .map_err(|error| invalid(&format!("Sound Designer II requires its AppleDouble resource fork ({}): {error}", sidecar.display())))?;
    let fork = resource_fork(&metadata).ok_or_else(|| invalid("Invalid AppleDouble header or missing resource fork"))?;
    let [width, rate, channels] =
        sound_info(fork).ok_or_else(|| invalid("The resource fork is missing valid sample size, sample rate or channel count"))?;
    if !(1..=4).contains(&width) || !(1..=32).contains(&channels) || SampleRate::new(rate).is_err() {
        return Err(invalid("Unsupported Sound Designer II sample size, sample rate or channel count"));
    }
    let (file, _) = open_checked_file(path)?;
    let len = file.metadata().map_err(|error| invalid(&error.to_string()))?.len();
    let frame_bytes = u64::from(width * channels);
    if len == 0 || !len.is_multiple_of(frame_bytes) {
        return Err(invalid("The Sound Designer II data fork has no audio or contains a partial PCM frame"));
    }
    let frames = len / frame_bytes;
    if frames * u64::from(channels) > MAX_IMPORT_SAMPLES as u64 {
        return Err(invalid("Sound Designer II audio is too large to import"));
    }
    let mut pcm = Vec::with_capacity(channels as usize);
    for _ in 0..channels {
        let mut channel = Vec::new();
        channel.try_reserve_exact(frames as usize).map_err(|_| invalid("Sound Designer II audio is too large to import"))?;
        pcm.push(channel);
    }
    let mut input = BufReader::new(file);
    let width = width as usize;
    let mut bytes = [0; 4];
    let scale = (1u64 << (width * 8 - 1)) as f32;
    for _ in 0..frames {
        for channel in &mut pcm {
            input.read_exact(&mut bytes[4 - width..]).map_err(|error| invalid(&error.to_string()))?;
            let sample = i32::from_be_bytes(bytes) << ((4 - width) * 8);
            channel.push((sample >> ((4 - width) * 8)) as f32 / scale);
        }
    }
    Ok(AudioBuffer { sample_rate: rate, channels: pcm })
}

fn resource_fork(appledouble: &[u8]) -> Option<&[u8]> {
    if be32(appledouble, 0)? != 0x0005_1607 || !matches!(be32(appledouble, 4)?, 0x0001_0000 | 0x0002_0000) {
        return None;
    }
    let count = usize::from(be16(appledouble, 24)?);
    let table_end = 26 + count * 12;
    let mut forks = appledouble.get(26..table_end)?.chunks_exact(12).filter(|entry| be32(entry, 0) == Some(RESOURCE_FORK_ID));
    let entry = forks.next()?;
    let offset = be32(entry, 4)? as usize;
    if forks.next().is_some() || offset < table_end {
        return None;
    }
    section(appledouble, offset, be32(entry, 8)? as usize)
}

fn sound_info(fork: &[u8]) -> Option<[u32; 3]> {
    let data = section(fork, be32(fork, 0)? as usize, be32(fork, 8)? as usize)?;
    let map = section(fork, be32(fork, 4)? as usize, be32(fork, 12)? as usize)?;
    let type_list = map.get(usize::from(be16(map, 24)?)..)?;
    let count = usize::from(be16(type_list, 0)?) + 1;
    let mut strings = section(type_list, 2, count * 8)?.chunks_exact(8).filter(|entry| &entry[..4] == b"STR ");
    let entry = strings.next()?;
    if strings.next().is_some() {
        return None;
    }
    let count = usize::from(be16(entry, 4)?) + 1;
    let refs = section(type_list, usize::from(be16(entry, 6)?), count * 12)?;
    let mut values = [None; 3];
    for reference in refs.chunks_exact(12) {
        let id = be16(reference, 0)?;
        let Some(index) = STRING_RESOURCE_IDS.iter().position(|wanted| *wanted == id) else { continue };
        let offset = (be32(reference, 4)? & 0x00ff_ffff) as usize;
        let item = section(data, offset.checked_add(4)?, be32(data, offset)? as usize)?;
        let text = std::str::from_utf8(section(item, 1, usize::from(*item.first()?))?).ok()?.trim();
        let integer = if index == 1 {
            // SD II often records rates such as "48000.000000" in its Pascal string.
            match text.split_once('.') {
                Some((integer, frac)) if !frac.is_empty() && frac.bytes().all(|b| b == b'0') => integer,
                _ => text,
            }
        } else {
            text
        };
        if values[index].replace(integer.parse().ok()?).is_some() {
            return None;
        }
    }
    Some([values[0]?, values[1]?, values[2]?])
}

fn section(bytes: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(len)?)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(section(bytes, at, 2)?.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(section(bytes, at, 4)?.try_into().ok()?))
}
