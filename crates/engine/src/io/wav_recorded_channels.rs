//! Inspect and edit the channel names recorded in a WAV/RF64 iXML track list.

use super::{
    WorkspaceFileVersion,
    field_recorder::{MAX_IXML_BYTES, ixml_channel_index, parse_ixml},
    open_checked_file, rewrite_checked_file,
};
use crate::{EngineError, Result};
use craft_xml::{Doctype, Event, Limits, Options};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

const MAX_CHUNKS: usize = 4096;

#[derive(Debug, Serialize)]
pub(crate) struct RecordedChannelNames {
    channels: BTreeMap<u16, String>,
    revision: WorkspaceFileVersion,
}

struct Wave {
    riff_size: u64,
    size_offset: u64,
    xml: Range<u64>,
    channels: u16,
}

impl Wave {
    fn read(file: &mut (impl Read + Seek)) -> io::Result<Self> {
        let len = file.seek(SeekFrom::End(0))?;
        file.rewind()?;
        let mut header = [0; 12];
        file.read_exact(&mut header)?;
        if &header[8..] != b"WAVE" {
            return Err(io::Error::other("select a Broadcast Wave recording"));
        }
        let (riff_size, size_offset, data_size, start) = match &header[..4] {
            b"RIFF" => (u64::from(u32_le(&header[4..8])?), 4, None, 12),
            b"RF64" => rf64_header(file)?,
            _ => return Err(io::Error::other("select a Broadcast Wave recording")),
        };
        let end = riff_size.checked_add(8).filter(|end| *end <= len && *end > start).ok_or_else(invalid_wave)?;
        let mut at = start;
        let mut xml = None;
        let mut channels = None;
        let mut audio = false;
        for _ in 0..MAX_CHUNKS {
            if at == end {
                let xml = xml.ok_or_else(|| io::Error::other("the recording has no iXML track list"))?;
                if !audio {
                    return Err(invalid_wave());
                }
                return Ok(Self { riff_size, size_offset, xml, channels: channels.ok_or_else(invalid_wave)? });
            }
            if end - at < 8 {
                return Err(invalid_wave());
            }
            file.seek(SeekFrom::Start(at))?;
            let mut header = [0; 8];
            file.read_exact(&mut header)?;
            let id = &header[..4];
            let short = u32_le(&header[4..])?;
            let size = match (short, id) {
                (u32::MAX, b"data") => data_size.ok_or_else(invalid_wave)?,
                (u32::MAX, _) => return Err(invalid_wave()),
                _ => u64::from(short),
            };
            let body = at + 8;
            at = body.checked_add(size).and_then(|stop| stop.checked_add(size % 2)).filter(|stop| *stop <= end).ok_or_else(invalid_wave)?;
            match id {
                b"fmt " if size >= 16 && channels.is_none() => {
                    let mut format = [0; 4];
                    file.read_exact(&mut format)?;
                    channels = Some(u16::from_le_bytes([format[2], format[3]])).filter(|channels| *channels > 0);
                }
                b"iXML" if size != 0 && size <= MAX_IXML_BYTES as u64 && xml.is_none() => xml = Some(body..body + size),
                b"iXML" => return Err(io::Error::other("the recording has ambiguous or oversized iXML metadata")),
                b"data" if size > 0 => audio = true,
                _ => (),
            }
        }
        Err(io::Error::other("the recording has too many WAVE chunks"))
    }

    fn xml(&self, file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
        file.seek(SeekFrom::Start(self.xml.start))?;
        let len = (self.xml.end - self.xml.start) as usize;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn data_after_xml(&self) -> u64 {
        self.xml.end + (self.xml.end - self.xml.start) % 2
    }
}

fn invalid_wave() -> io::Error {
    io::Error::other("invalid or unsupported WAVE chunk layout")
}

fn u32_le(bytes: &[u8]) -> io::Result<u32> {
    Ok(u32::from_le_bytes(bytes.try_into().map_err(|_| invalid_wave())?))
}

fn rf64_header(file: &mut impl Read) -> io::Result<(u64, u64, Option<u64>, u64)> {
    let mut header = [0; 24];
    file.read_exact(&mut header)?;
    if &header[..4] != b"ds64" {
        return Err(invalid_wave());
    }
    let size = u64::from(u32_le(&header[4..8])?);
    if size < 28 {
        return Err(invalid_wave());
    }
    let riff = u64::from_le_bytes(header[8..16].try_into().map_err(|_| invalid_wave())?);
    let data = u64::from_le_bytes(header[16..24].try_into().map_err(|_| invalid_wave())?);
    Ok((riff, 20, Some(data), 20 + size + size % 2))
}

fn err(path: &Path, why: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{}: {why}", path.display()))
}

fn extract(xml: &[u8], channels: u16) -> io::Result<BTreeMap<u16, String>> {
    parse_ixml(xml, channels)
        .map(|tags| tags.channels)
        .filter(|channels| !channels.is_empty())
        .ok_or_else(|| io::Error::other("the recording has no named iXML channels"))
}

pub(crate) fn recorded_channel_names(path: &Path) -> Result<RecordedChannelNames> {
    let (mut file, resolved) = open_checked_file(path)?;
    let initial = file.metadata().map_err(|why| err(path, why))?;
    let revision = WorkspaceFileVersion::from_metadata(&initial);
    let wave = Wave::read(&mut file).map_err(|why| err(path, why))?;
    let xml = wave.xml(&mut file).map_err(|why| err(path, why))?;
    let channels = extract(&xml, wave.channels).map_err(|why| err(path, why))?;
    if WorkspaceFileVersion::read(&resolved)? != revision {
        return Err(err(path, "the recording changed while it was being read"));
    }
    Ok(RecordedChannelNames { channels, revision })
}

pub(crate) fn rename_recorded_channel(path: &Path, channel: u16, expected: &str, name: &str, revision: Option<&WorkspaceFileVersion>) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.len() > 256 || name.chars().any(|ch| ch.is_control() || !craft_xml::is_xml_char(ch)) {
        return Err(err(path, "enter a channel name of up to 256 bytes"));
    }
    rewrite_checked_file(
        path,
        revision,
        |file| {
            let wave = Wave::read(file).map_err(|why| err(path, why))?;
            let mut xml = wave.xml(file).map_err(|why| err(path, why))?;
            let names = extract(&xml, wave.channels).map_err(|why| err(path, why))?;
            if names.get(&channel).map(String::as_str) != Some(expected) {
                return Err(err(path, "the selected channel name changed; reopen the recording before editing"));
            }
            if name == expected {
                return Err(err(path, "enter a different channel name"));
            }
            let range = name_range(&xml, channel).map_err(|why| err(path, why))?;
            drop(xml.splice(range, craft_xml::esc(name).bytes()));
            if xml.len() > MAX_IXML_BYTES {
                return Err(err(path, "the updated iXML exceeds the size limit"));
            }
            Ok((wave, xml))
        },
        |source, staged, (wave, xml)| write_edited(source, staged, wave, xml),
    )?;
    Ok(())
}

fn name_range(xml: &[u8], channel: u16) -> io::Result<Range<usize>> {
    let end = xml.iter().rposition(|&byte| byte != 0).ok_or_else(invalid_wave)? + 1;
    let xml = &xml[..end];
    let bom = usize::from(xml.starts_with(&[0xef, 0xbb, 0xbf])) * 3;
    let utf8 = &xml[bom..];
    std::str::from_utf8(utf8).map_err(io::Error::other)?;
    let options = Options {
        limits: Limits { max_input: MAX_IXML_BYTES, max_depth: 32, max_nodes: 8192, max_attrs: 16, ..Limits::DEFAULT },
        strict: true,
        doctype: Doctype::Reject,
        ..Options::default()
    };
    let root = options.parse(utf8).map_err(io::Error::other)?;
    let list = root.child("TRACK_LIST").ok_or_else(invalid_wave)?;
    let mut matching = list.children("TRACK").enumerate().filter(|(_, track)| ixml_channel_index(track) == Some(channel));
    let (target, track) = matching.next().ok_or_else(invalid_wave)?;
    if matching.next().is_some() || track.children("NAME").count() != 1 || root.children("TRACK_LIST").count() != 1 {
        return Err(io::Error::other("the selected channel index or name is ambiguous"));
    }
    let span = name_content_span(options, utf8, target)?;
    Ok((span.start + bom)..(span.end + bom))
}

fn name_content_span(options: Options<'_>, xml: &[u8], track_index: usize) -> io::Result<Range<usize>> {
    let mut events = options.events(xml);
    let mut parents = Vec::new();
    let mut ordinal = 0;
    let mut selected_track = false;
    let mut text_start = None;
    while let Some(event) = events.next().map_err(io::Error::other)? {
        match event {
            Event::Start { name, .. } => {
                if parents.as_slice() == ["BWFXML", "TRACK_LIST"] && name == "TRACK" {
                    selected_track = ordinal == track_index;
                    ordinal += 1;
                }
                if selected_track && parents.as_slice() == ["BWFXML", "TRACK_LIST", "TRACK"] && name == "NAME" {
                    text_start = Some(events.span().end);
                }
                parents.push(name);
            }
            Event::End { name } => {
                if parents.as_slice() == ["BWFXML", "TRACK_LIST", "TRACK", "NAME"]
                    && let Some(start) = text_start
                    && events.span().start >= start
                {
                    return Ok(start..events.span().start);
                }
                if parents.as_slice() == ["BWFXML", "TRACK_LIST", "TRACK"] && name == "TRACK" {
                    selected_track = false;
                }
                parents.pop();
            }
            _ => (),
        }
    }
    Err(io::Error::other("the recorded channel name is not editable"))
}

fn write_edited(source: &mut (impl Read + Seek), staged: &mut impl Write, wave: &Wave, xml: &[u8]) -> io::Result<()> {
    let old = wave.data_after_xml() - wave.xml.start;
    let new = (xml.len() + xml.len() % 2) as u64;
    let riff_size = wave.riff_size.checked_sub(old).and_then(|size| size.checked_add(new)).ok_or_else(invalid_wave)?;
    let (container_size, width) = if wave.size_offset == 4 {
        let size = u32::try_from(riff_size).map_err(io::Error::other)?;
        (u64::from(size).to_le_bytes(), 4)
    } else {
        (riff_size.to_le_bytes(), 8)
    };
    source.rewind()?;
    copy_bytes(source, staged, wave.size_offset)?;
    staged.write_all(&container_size[..width])?;
    let after_size = wave.size_offset + width as u64;
    source.seek(SeekFrom::Start(after_size))?;
    copy_bytes(source, staged, wave.xml.start - 4 - after_size)?;
    staged.write_all(&(xml.len() as u32).to_le_bytes())?;
    staged.write_all(xml)?;
    if !xml.len().is_multiple_of(2) {
        staged.write_all(&[0])?;
    }
    source.seek(SeekFrom::Start(wave.data_after_xml()))?;
    io::copy(source, staged)?;
    Ok(())
}

fn copy_bytes(source: &mut impl Read, staged: &mut impl Write, count: u64) -> io::Result<()> {
    if io::copy(&mut source.take(count), staged)? != count {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}
