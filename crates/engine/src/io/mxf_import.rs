//! Import the presented PCM range of a single unambiguous MXF sound track.

use super::{AudioBuffer, EngineError, Path, Result, open_checked_file};
use craft_media::{ByteSource, ReadSeekSource, mxf};
use soundcraft_time::SampleRate;

pub(super) fn has_extension(path: &Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|extension| extension.eq_ignore_ascii_case("mxf"))
}

pub(super) fn decode_file(path: &Path) -> Result<AudioBuffer> {
    let (file, _) = open_checked_file(path)?;
    let source = ReadSeekSource::new(file).map_err(|error| message(&path.display().to_string(), error))?;
    decode(&source, &path.display().to_string())
}

pub(super) fn decode(source: &(impl ByteSource + ?Sized), name: &str) -> Result<AudioBuffer> {
    let invalid = |error: &str| message(name, error);
    let file = mxf::open(source).map_err(|error| message(name, error))?;
    let sound: Vec<_> = file.tracks.iter().enumerate().filter(|(_, track)| track.kind == mxf::TrackKind::Sound).collect();
    let [(index, track)] = sound.as_slice() else {
        return Err(invalid("MXF audio import requires exactly one sound track"));
    };
    decode_track(source, name, &file, *index, track, super::import::MAX_IMPORT_SAMPLES as u64)
}

/// PCM tracks in OP1a share the material package origin. Keep them in source order.
pub(super) fn decode_movie_audio(source: &(impl ByteSource + ?Sized), name: &str) -> Result<AudioBuffer> {
    let invalid = |error: &str| message(name, error);
    let file = mxf::open(source).map_err(|error| message(name, error))?;
    if file.operational_pattern != (mxf::OperationalPattern::Generalized { item: 1, package: 1 }) {
        return Err(invalid("Embedded movie PCM requires OP1a MXF"));
    }
    let mut channels = Vec::new();
    let mut format = None;
    let mut remaining = super::import::MAX_IMPORT_SAMPLES as u64;
    for (index, track) in file.tracks.iter().enumerate().filter(|(_, track)| track.kind == mxf::TrackKind::Sound) {
        let count = track.sound.as_ref().map_or(0, |sound| sound.channels as usize);
        if channels.len().saturating_add(count) > 8 {
            return Err(invalid("OP1a movie audio supports up to eight PCM channels"));
        }
        let audio = decode_track(source, name, &file, index, track, remaining)?;
        let frames = audio.frames();
        let current = (audio.sample_rate, frames);
        if format.is_some_and(|format| format != current) {
            return Err(invalid("OP1a sound tracks must have the same presented duration and sample rate"));
        }
        format = Some(current);
        remaining -= (frames * audio.channels.len()) as u64;
        channels.extend(audio.channels);
    }
    let (sample_rate, _) = format.ok_or_else(|| invalid("The OP1a movie has no sound tracks"))?;
    Ok(AudioBuffer { sample_rate, channels })
}

fn decode_track(
    source: &(impl ByteSource + ?Sized),
    name: &str,
    file: &mxf::MxfFile,
    index: usize,
    track: &mxf::EssenceTrack,
    max_samples: u64,
) -> Result<AudioBuffer> {
    let invalid = |error: &str| message(name, error);
    let info = track.sound.as_ref().ok_or_else(|| invalid("MXF sound metadata is missing"))?;
    if track.codec != mxf::Codec::Pcm
        || track.sound_format != mxf::SoundFormat::Pcm
        || !matches!(info.bits, 16 | 24 | 32)
        || !(1..=32).contains(&info.channels)
    {
        return Err(invalid("MXF audio import requires 16-, 24- or 32-bit integer PCM with 1 to 32 channels"));
    }
    if info.sample_rate.den <= 0 || info.sample_rate.num % info.sample_rate.den != 0 {
        return Err(invalid("MXF PCM needs a whole-number sample rate"));
    }
    let rate = u32::try_from(info.sample_rate.num / info.sample_rate.den)
        .ok()
        .and_then(|rate| SampleRate::new(rate).ok())
        .ok_or_else(|| invalid("MXF PCM sample rate is unsupported"))?;
    if !track.edit_rate.is_valid() {
        return Err(invalid("Invalid MXF sound edit rate"));
    }
    let (num, den) = track.samples_per_edit_unit();
    let frame_at = |units: i64| {
        let count = (i128::from(units) * i128::from(num) + i128::from(den) / 2) / i128::from(den);
        u64::try_from(count).map_err(|_| invalid("MXF sound position exceeds the supported range"))
    };
    let start = frame_at(track.first_edit_unit())?;
    let stored = track.stored_sample_frames();
    let available = stored.checked_sub(start).ok_or_else(|| invalid("MXF audio begins beyond its stored essence"))?;
    let frames = match track.duration {
        Some(duration) if duration >= 0 => {
            let end = track.first_edit_unit().checked_add(duration).ok_or_else(|| invalid("MXF sound range overflows"))?;
            frame_at(end)?.saturating_sub(start)
        }
        _ => available,
    };
    if frames == 0 || frames > available {
        return Err(invalid("The MXF sound range has no audio or extends beyond the stored essence"));
    }
    let pcm_size = u64::from(info.channels) * u64::from(info.bits / 8);
    if info.frame_bytes() as u64 != pcm_size || frames.saturating_mul(pcm_size) > source.len() {
        return Err(invalid("Invalid or truncated MXF PCM essence"));
    }
    if frames.saturating_mul(u64::from(info.channels)) > max_samples {
        return Err(invalid("MXF audio is too large to import"));
    }
    const BLOCK: usize = 8192;
    let mut channels = (0..info.channels).map(|_| Vec::with_capacity(frames as usize)).collect::<Vec<_>>();
    let end = start + frames;
    for offset in (start..end).step_by(BLOCK) {
        let count = (end - offset).min(BLOCK as u64) as usize;
        let block = file.read_pcm(source, index, offset, count).map_err(|error| message(name, error))?;
        for (channel, pcm) in channels.iter_mut().zip(block) {
            channel.extend(pcm);
        }
    }
    Ok(AudioBuffer { channels, sample_rate: rate.hz() })
}

fn message(name: &str, error: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{name}: {error}"))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod movie_tests;
