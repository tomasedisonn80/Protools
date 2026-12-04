//! Selected tracks from a single PCM WAV CD image with a text CUE sheet.

use super::{ChannelFormat, Clip, Engine, EngineError, FileFormat, Path, Result, Samples, TrackId, TrackKind};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use std::io::{self, BufReader, Read, Seek, SeekFrom};

const RATE: u32 = 44_100;
const FRAMES_PER_SECTOR: u64 = 588;
const MAX_CUE_BYTES: u64 = 256 * 1024;

#[derive(Default)]
struct CueTrack {
    number: u8,
    sector: Option<u64>,
}

fn checked_sector(time: &str) -> Option<u64> {
    let mut fields = time.split(':');
    let minute: u64 = fields.next()?.parse().ok()?;
    let second: u64 = fields.next()?.parse().ok()?;
    let frame: u64 = fields.next()?.parse().ok()?;
    if fields.next().is_some() || minute > 99 || second >= 60 || frame >= 75 {
        return None;
    }
    Some((minute * 60 + second) * 75 + frame)
}

fn read_cue(text: &str) -> Result<(&str, Vec<CueTrack>)> {
    let invalid = || EngineError::Io("Choose a CUE sheet for one stereo PCM WAV image with ordered AUDIO tracks and INDEX 01 positions".into());
    let mut file = None;
    let mut tracks: Vec<CueTrack> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let (keyword, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if keyword.eq_ignore_ascii_case("FILE") {
            let (name, kind) = rest.rsplit_once(char::is_whitespace).ok_or_else(invalid)?;
            let name = name.trim().trim_matches('"');
            if file.is_some() || name.is_empty() || !kind.eq_ignore_ascii_case("WAVE") {
                return Err(invalid());
            }
            file = Some(name);
        } else if keyword.eq_ignore_ascii_case("TRACK") {
            let mut fields = rest.split_whitespace();
            let number = fields.next().and_then(|word| word.parse::<u8>().ok()).filter(|number| (1..=99).contains(number)).ok_or_else(invalid)?;
            if file.is_none()
                || tracks.last().is_some_and(|last| last.number >= number)
                || !fields.next().is_some_and(|mode| mode.eq_ignore_ascii_case("AUDIO"))
            {
                return Err(invalid());
            }
            tracks.push(CueTrack { number, sector: None });
        } else if keyword.eq_ignore_ascii_case("INDEX") {
            let mut fields = rest.split_whitespace();
            if fields.next() == Some("01") {
                let sector = fields.next().and_then(checked_sector).ok_or_else(invalid)?;
                let current = tracks.last_mut().ok_or_else(invalid)?;
                if current.sector.replace(sector).is_some() {
                    return Err(invalid());
                }
            }
        }
    }
    let file = file.ok_or_else(invalid)?;
    if tracks.is_empty() || tracks.iter().any(|track| track.sector.is_none()) || tracks.windows(2).any(|pair| pair[0].sector >= pair[1].sector) {
        return Err(invalid());
    }
    Ok((file, tracks))
}

fn wave_data(image: &mut (impl Read + Seek)) -> io::Result<(u64, u64)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "CD image must be an intact 44.1 kHz stereo 16-bit PCM WAV");
    let file_end = image.seek(SeekFrom::End(0))?;
    image.rewind()?;
    let mut header = [0; 12];
    image.read_exact(&mut header)?;
    let end = 8 + u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]]));
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || end > file_end {
        return Err(invalid());
    }
    let mut offset = 12;
    let (mut fmt, mut data) = (false, None);
    for _ in 0..4096 {
        if offset + 8 > end {
            break;
        }
        image.seek(SeekFrom::Start(offset))?;
        let mut chunk = [0; 8];
        image.read_exact(&mut chunk)?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let body = offset + 8;
        if body + size > end {
            return Err(invalid());
        }
        match &chunk[..4] {
            b"fmt " if size >= 16 => {
                let mut pcm = [0; 16];
                image.read_exact(&mut pcm)?;
                let word = |at| u16::from_le_bytes([pcm[at], pcm[at + 1]]);
                let rate = u32::from_le_bytes([pcm[4], pcm[5], pcm[6], pcm[7]]);
                fmt = word(0) == 1 && word(2) == 2 && rate == RATE && word(12) == 4 && word(14) == 16;
                if !fmt {
                    return Err(invalid());
                }
            }
            b"data" if size.is_multiple_of(4) => data = Some((body, size / 4)),
            _ => {}
        }
        if let (true, Some(data)) = (fmt, data) {
            return Ok(data);
        }
        offset = body + size + (size & 1);
    }
    Err(invalid())
}

fn extract(image: &mut (impl Read + Seek), tracks: &[CueTrack], number: u8) -> io::Result<AudioBuffer> {
    let (offset, total) = wave_data(image)?;
    let index = tracks
        .iter()
        .position(|track| track.number == number)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("CD track {number:02} is missing from the CUE sheet")))?;
    let frames = |track: &CueTrack| track.sector.unwrap_or(0) * FRAMES_PER_SECTOR;
    let start = frames(&tracks[index]);
    let end = tracks.get(index + 1).map_or(total, frames);
    if start >= end || end > total {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "A CUE track boundary is outside the PCM image"));
    }
    let count = usize::try_from(end - start).map_err(io::Error::other)?;
    image.seek(SeekFrom::Start(offset + 4 * start))?;
    let mut input = BufReader::new(image);
    let (mut left, mut right) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for _ in 0..count {
        let mut one = [0; 4];
        input.read_exact(&mut one)?;
        left.push(f32::from(i16::from_le_bytes([one[0], one[1]])) / 32_768.0);
        right.push(f32::from(i16::from_le_bytes([one[2], one[3]])) / 32_768.0);
    }
    Ok(AudioBuffer { sample_rate: RATE, channels: vec![left, right] })
}

pub(crate) fn import_cd_track(e: &mut Engine, path: &Path, number: u8, at: Samples, target: Option<TrackId>) -> Result<Value> {
    let cue = super::read_interchange_file(path, MAX_CUE_BYTES)?;
    let text = std::str::from_utf8(&cue).map_err(|error| EngineError::Io(format!("CUE sheet: {error}")))?;
    let (reference, tracks) = read_cue(text)?;
    let reference = Path::new(reference);
    if !reference.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
        return Err(EngineError::Io("The WAV image must be inside the CUE sheet folder".into()));
    }
    let directory = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let root = super::canonical_path(directory)?;
    let source = super::canonical_path(root.join(reference))?;
    if !source.starts_with(&root) {
        return Err(EngineError::Io("The WAV image must be inside the CUE sheet folder".into()));
    }
    let (mut image, checked) = super::open_checked_file(&source)?;
    if !checked.starts_with(&root) {
        return Err(EngineError::Io("The WAV image must be inside the CUE sheet folder".into()));
    }

    let s = e.session();
    if let Some(track) = target
        && !s.track(track).is_some_and(|track| track.kind == TrackKind::Audio)
    {
        return Err(EngineError::BadParams("file.import_cd_track".into(), "CD audio belongs on an audio track".into()));
    }
    let audio = extract(&mut image, &tracks, number).map_err(|error| EngineError::Io(format!("{}: {error}", source.display())))?;
    let source_frames = audio.frames();
    let audio = super::at_rate(audio, s.sample_rate.hz(), super::MAX_IMPORT_SAMPLES)
        .map_err(|error| EngineError::Io(error.message("CD track is too large to import")))?;
    let frames = i64::try_from(audio.frames()).unwrap_or(i64::MAX);
    if frames <= 0 || at > soundcraft_time::MAX_POSITION.saturating_sub(frames) {
        return Err(EngineError::BadParams("file.import_cd_track".into(), "the CD track does not fit at that timeline position".into()));
    }
    let name = format!("CD Track {number:02}");
    let s = e.session_mut();
    let source = super::add_source(s, &name, audio, None, FileFormat::Wav);
    let track = target.unwrap_or_else(|| {
        let id = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(&name));
        crate::no_input::assign_first_input(s, id)
    });
    let clip = s.new_clip_id();
    crate::edit::place_clip(s, track, Clip::audio(clip, name, source, 0, at, frames));
    Ok(json!({"track": track, "clip": clip, "source": source, "source_frames": source_frames, "frames": frames, "image_rate": RATE}))
}
