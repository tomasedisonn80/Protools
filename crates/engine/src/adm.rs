//! Import ADM Broadcast Wave PCM into managed session tracks and editable automation lanes.

use crate::{EngineError, Result, io};
use craft_audio::{AudioBuffer, CodecId, DecodeOptions, Decoder, ReadSeekSource};
use document::MotionBlock;
use serde_json::{Value, json};
use soundcraft_model::{AutoParam, ChannelFormat, Clip, FileFormat, Session, SurroundPan, TrackKind, surround_automation::SurroundLane};
use soundcraft_time::{MAX_POSITION, Samples, to_samples};
use std::{
    io::{Read, Seek},
    path::Path,
};

mod document;
mod wave;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Error(String);

impl Error {
    fn invalid(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<craft_audio::AudioError> for Error {
    fn from(error: craft_audio::AudioError) -> Self {
        Self(error.to_string())
    }
}

type ReadResult<T> = std::result::Result<T, Error>;

struct ScenePart {
    id: String,
    name: String,
    channels: Vec<usize>,
    format: ChannelFormat,
    start: f64,
    duration: Option<f64>,
    motion: Option<Vec<MotionBlock>>,
}

pub(crate) struct Master {
    parts: Vec<ScenePart>,
    rate: u32,
    frames: u64,
    time_reference: Option<u64>,
    timecode_rate: Option<String>,
    audio: Option<AudioBuffer>,
}

pub(crate) fn read(mut file: impl Read + Seek + Send + 'static, decode_audio: bool) -> ReadResult<Master> {
    let metadata = wave::read(&mut file)?;
    let mut decoder = Decoder::open(ReadSeekSource::new(file)?, Some("wav"), &DecodeOptions::default())?;
    let info = decoder.info();
    let (rate, frames, channels) = (info.sample_rate, info.frames, info.channels);
    if !decoder.length_known() || info.codec != CodecId::Pcm || channels == 0 || rate == 0 || frames == 0 {
        return Err(Error::invalid("ADM master requires an intact PCM stream of known length"));
    }
    let time_reference = info.bwf.as_ref().map(|bwf| bwf.time_reference);
    let parts = document::parts(&metadata.axml, &metadata.chna, channels)?;
    let timecode_rate = metadata.ixml.as_deref().and_then(document::timecode_rate);
    let audio = if decode_audio {
        let count = usize::try_from(frames)
            .ok()
            .filter(|count| *count <= io::MAX_IMPORT_SAMPLES / usize::from(channels))
            .ok_or_else(|| Error::invalid("ADM master exceeds the decoded audio memory limit"))?;
        let mut audio = AudioBuffer { sample_rate: rate, channels: vec![Vec::new(); usize::from(channels)] };
        while let Some(block) = decoder.next_block()? {
            if block.num_channels() != channels || block.frames() > count.saturating_sub(audio.frames()) {
                return Err(Error::invalid("ADM audio differs from the format declared in the master"));
            }
            for (target, source) in audio.channels.iter_mut().zip(block.channels) {
                target.try_reserve(source.len()).map_err(|_| Error::invalid("unable to allocate ADM audio"))?;
                target.extend(source);
            }
        }
        if decoder.info().damaged != 0 || audio.frames() != count {
            return Err(Error::invalid("ADM audio is damaged or truncated"));
        }
        Some(audio)
    } else {
        None
    };
    Ok(Master { parts, rate, frames, time_reference, timecode_rate, audio })
}

pub(crate) fn preview(path: &Path) -> Result<Value> {
    let master = io::read_adm_master(path, false)?;
    let parts: Vec<_> = master
        .parts
        .iter()
        .map(|part| {
            json!({"id":part.id,"name":part.name,"kind":if part.motion.is_some() {"object"} else {"bed"},
            "channels":part.channels.iter().map(|channel| channel + 1).collect::<Vec<_>>(),
            "format":part.format.label(),"start_seconds":part.start,"duration_seconds":part.duration})
        })
        .collect();
    let objects = master.parts.iter().filter(|part| part.motion.is_some()).map(|part| &part.id).collect::<std::collections::HashSet<_>>().len();
    let beds = master.parts.iter().filter(|part| part.motion.is_none()).count();
    Ok(json!({"sample_rate":master.rate,"frames":master.frames,"time_reference":master.time_reference,
        "timecode_rate":master.timecode_rate,"beds":beds,"objects":objects,"tracks":parts}))
}

pub(crate) fn import(session: &Session, path: &Path, at: Samples, use_timestamp: bool) -> Result<(Session, Value)> {
    let mut master = io::read_adm_master(path, true)?;
    let mut audio = master.audio.take().ok_or_else(|| EngineError::Io("ADM master contains no audio".into()))?;
    let rate = session.sample_rate.hz();
    let sample = |seconds: f64| to_samples(seconds * f64::from(rate));
    let stamp = master.time_reference.map(|stamp| sample(stamp as f64 / f64::from(master.rate)));
    let base = if use_timestamp { stamp.ok_or_else(|| EngineError::Io("ADM master has no Broadcast Wave timestamp".into()))? } else { at };
    let mut part_ranges = Vec::with_capacity(master.parts.len());
    let total = master.frames as f64 / f64::from(master.rate);
    for part in &master.parts {
        let end = part.duration.map_or(total, |duration| part.start + duration);
        if part.start >= end || end > total + 0.5 / f64::from(master.rate) || base.saturating_add(sample(end)) > MAX_POSITION {
            return Err(EngineError::Io(format!("{}: ADM object timing exceeds the audio or session range", part.id)));
        }
        part_ranges.push((sample(part.start), sample(end)));
    }
    let mut output = session.clone();
    let mut tracks = Vec::new();
    for (part, (offset, end)) in master.parts.into_iter().zip(part_ranges) {
        let stem = io::sanitize_name(&part.name);
        let stem = if stem.trim().is_empty() { &part.id } else { &stem };
        let channels = part.channels.iter().map(|&index| std::mem::take(&mut audio.channels[index])).collect();
        let buffer = io::at_rate(AudioBuffer { sample_rate: master.rate, channels }, rate, io::MAX_IMPORT_SAMPLES)
            .map_err(|error| EngineError::Io(format!("{stem}: {}", error.message("ADM audio exceeds the import limit"))))?;
        let end = end.min(buffer.frames() as Samples);
        if offset >= end {
            return Err(EngineError::Io(format!("{stem}: the ADM track has no audio at the session sample rate")));
        }
        let source = io::add_source(&mut output, &format!("{stem}.wav"), buffer, None, FileFormat::Wav);
        if let Some(src) = output.sources.last_mut() {
            src.time_reference = stamp.unwrap_or(0) as u64;
        }
        let track = output.add_track(TrackKind::Audio, part.format, Some(&part.name));
        output.edit.set_flag(&format!("adm.track.{track}={}", part.id), true);
        if let Some(motion) = part.motion {
            output.edit.set_flag(&format!("object.{track}"), true);
            if let Some(target) = output.track_mut(track) {
                let [x, y, z] = motion[0].position;
                target.mixer.surround = Some(SurroundPan { x, y, z, ..SurroundPan::from_stereo(0.0) });
                let origin = base + offset;
                let limit = base + end - 1;
                let lanes = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height].map(|lane| AutoParam::parse(lane.id()));
                let mut previous = motion[0].position;
                for (index, block) in motion.iter().enumerate() {
                    let start = (origin + sample(block.start)).min(limit);
                    let ramp = block.interpolate.unwrap_or(block.duration).min(block.duration);
                    let reach = (start + sample(ramp)).min(limit);
                    for (axis, param) in lanes.iter().enumerate() {
                        let Some(param) = param else { continue };
                        let lane = target.lane_mut(param);
                        if index == 0 {
                            lane.set_point(origin, block.position[axis]);
                        } else if reach == start {
                            lane.set_point(start.saturating_sub(1).max(origin), previous[axis]);
                            lane.set_point(start, block.position[axis]);
                        } else {
                            lane.set_point(start, previous[axis]);
                            lane.set_point(reach, block.position[axis]);
                        }
                    }
                    previous = block.position;
                }
            }
        }
        let clip = output.new_clip_id();
        crate::edit::place_clip(&mut output, track, Clip::audio(clip, part.name, source, offset, base + offset, end - offset));
        tracks.push(json!({"track":track,"source":source,"clip":clip,"id":part.id}));
    }
    Ok((output, json!({"tracks":tracks,"at":base})))
}
