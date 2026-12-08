//! Import ADM Broadcast Wave PCM into managed session tracks and editable automation lanes.

use crate::{EngineError, Result, io, io::adm_link::Channels};
use craft_audio::{AudioBuffer, CodecId, DecodeOptions, Decoder, ReadSeekSource};
use document::MotionBlock;
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_model::{
    AutoParam, ChannelFormat, Clip, FileFormat, Session, SurroundPan, Track, TrackId, TrackKind, object_presentation::HeadphoneRender,
    surround_automation::SurroundLane,
};
use soundcraft_time::{MAX_POSITION, Samples, to_samples};
use std::{
    collections::HashSet,
    io::{Read, Seek},
    path::Path,
};

mod document;
mod downmix;
pub(crate) use downmix::ProgramDownmix;
mod export;
pub(crate) use export::write as export_master;
pub(crate) use export::write_group as render_group;
pub(crate) use export::write_presentations as export_presentations;
pub(crate) use presentations::AudioPresentationPlan;
mod presentations;
mod program;
pub(crate) use program::Source as ProgramMetadataSource;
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

impl ScenePart {
    fn headphone(&self) -> Option<HeadphoneRender> {
        let blocks = self.motion.as_deref()?;
        let setting = blocks.first()?.headphone?;
        blocks.iter().all(|block| block.headphone == Some(setting)).then_some(setting)
    }

    fn has_varying_headphone(&self) -> bool {
        self.motion.as_ref().is_some_and(|blocks| blocks.windows(2).any(|pair| pair[0].headphone != pair[1].headphone))
    }
}

pub(crate) struct Master {
    parts: Vec<ScenePart>,
    programmes: Vec<presentations::Programme>,
    rate: u32,
    frames: u64,
    time_reference: Option<u64>,
    timecode_rate: Option<String>,
    program: Option<ReadResult<program::Metadata>>,
    audio: Option<AudioBuffer>,
}

impl Master {
    pub(crate) fn linked_buffer(&self, channels: &Channels, rate: u32, width: u16, frames: u64) -> Result<AudioBuffer> {
        if self.rate != rate
            || self.frames != frames
            || channels.indices.len() != usize::from(width)
            || !self.parts.iter().any(|part| part.id == channels.object && part.channels == channels.indices)
        {
            return Err(EngineError::Io("the ADM master differs from its saved rate, length or channel assignment".into()));
        }
        let audio = self.audio.as_ref().ok_or_else(|| EngineError::Io("the linked ADM master has no decoded audio".into()))?;
        let channels = channels.indices.iter().map(|&index| audio.channels[index].clone()).collect();
        Ok(AudioBuffer { sample_rate: rate, channels })
    }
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
    let (parts, programmes) = document::parts(&metadata.axml, &metadata.chna, channels)?;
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
    let program = metadata.program.map(|bytes| bytes.and_then(|bytes| program::Metadata::parse(&bytes)));
    Ok(Master { parts, programmes, rate, frames, time_reference, timecode_rate, program, audio })
}

pub(crate) fn preview(path: &Path) -> Result<Value> {
    let master = io::read_adm_master(path, false)?;
    let parts: Vec<_> = master
        .parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            json!({"part":index,"id":part.id,"name":part.name,"kind":if part.motion.is_some() {"object"} else {"bed"},
            "channels":part.channels.iter().map(|channel| channel + 1).collect::<Vec<_>>(),
            "format":part.format.label(),"start_seconds":part.start,"duration_seconds":part.duration,
            "headphone":part.headphone(),"headphone_varies":part.has_varying_headphone()})
        })
        .collect();
    let objects = master.parts.iter().filter(|part| part.motion.is_some()).map(|part| &part.id).collect::<HashSet<_>>().len();
    let beds = master.parts.iter().filter(|part| part.motion.is_none()).count();
    let mut preview = json!({"sample_rate":master.rate,"frames":master.frames,"time_reference":master.time_reference,
        "timecode_rate":master.timecode_rate,"beds":beds,"objects":objects,"tracks":parts,"programmes":master.programmes});
    match master.program {
        Some(Ok(metadata)) => preview["program_metadata"] = json!(metadata),
        Some(Err(error)) => preview["program_metadata_error"] = json!(error.to_string()),
        None => {}
    }
    Ok(preview)
}

pub(crate) fn import(
    session: &Session,
    path: &Path,
    at: Samples,
    use_timestamp: bool,
    link_media: bool,
    programme: Option<&str>,
) -> Result<(Session, Value)> {
    let linked_path = if link_media {
        let absolute = io::canonical_path(path)?;
        Some(absolute.into_os_string().into_string().map_err(|_| EngineError::Io("A linked ADM master needs a Unicode path".into()))?)
    } else {
        None
    };
    let input_path = linked_path.as_deref().map(Path::new).unwrap_or(path);
    let mut master = io::read_adm_master(input_path, true)?;
    if let Some(id) = programme {
        let selected = master.programmes.iter().find(|p| p.id == id).ok_or_else(|| EngineError::Io(format!("No ADM programme matches {id}")))?;
        master.parts.retain(|part| selected.objects.binary_search(&part.id).is_ok());
    } else if master.programmes.len() > 1 {
        return Err(EngineError::Io("Choose an ADM programme before importing a master with separate presentations".into()));
    }
    let rate = session.sample_rate.hz();
    if link_media && rate != master.rate {
        return Err(EngineError::Io("Linked ADM requires the session sample rate. Choose managed copies to resample the master.".into()));
    }
    let mut audio = master.audio.take().ok_or_else(|| EngineError::Io("ADM master contains no audio".into()))?;
    let (base, stamp) = placement(&master, rate, at, use_timestamp)?;
    let total = master.frames as f64 / f64::from(master.rate);
    let part_ranges = master.parts.iter().map(|part| part_span(part, total, master.rate, rate, base)).collect::<Result<Vec<_>>>()?;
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
        let source = io::add_source(&mut output, &format!("{stem}.wav"), buffer, linked_path.as_deref(), FileFormat::Wav);
        if let Some(src) = output.sources.last_mut() {
            src.time_reference = stamp.unwrap_or(0) as u64;
            src.unsaved = linked_path.is_none();
        }
        if link_media {
            io::adm_link::store(&mut output, source, &Channels { object: part.id.clone(), indices: part.channels.clone() })?;
        }
        let track = output.add_track(TrackKind::Audio, part.format, Some(&part.name));
        output.edit.set_flag(&format!("adm.track.{track}={}", part.id), true);
        HeadphoneRender::store(&mut output.edit, track, part.headphone());
        let headphone_varies = part.has_varying_headphone();
        if let Some(motion) = part.motion {
            output.edit.set_flag(&format!("object.{track}"), true);
            if let Some(target) = output.track_mut(track) {
                let [x, y, z] = motion[0].position;
                target.mixer.surround = Some(SurroundPan { x, y, z, ..SurroundPan::from_stereo(0.0) });
                write_motion(target, &motion, rate, base + offset, base + end, false);
            }
        }
        let clip = output.new_clip_id();
        crate::edit::place_clip(&mut output, track, Clip::audio(clip, part.name, source, offset, base + offset, end - offset));
        tracks.push(json!({"track":track,"source":source,"clip":clip,"id":part.id,"headphone_varies":headphone_varies}));
    }
    let mut report = json!({"tracks":tracks,"at":base});
    if let Some(programme) = programme {
        report["programme"] = json!(programme);
    }
    Ok((output, report))
}

#[derive(Deserialize)]
pub(crate) struct MotionTarget {
    part: usize,
    track: TrackId,
}

pub(crate) fn apply_motion(session: &Session, path: &Path, at: Samples, use_timestamp: bool, targets: &[MotionTarget]) -> Result<(Session, Value)> {
    let master = io::read_adm_master(path, false)?;
    let rate = session.sample_rate.hz();
    let (base, _) = placement(&master, rate, at, use_timestamp)?;
    let total = master.frames as f64 / f64::from(master.rate);
    let mut used_tracks = HashSet::new();
    let mut planned = Vec::new();
    for target in targets {
        let Some(part) = master.parts.get(target.part).filter(|part| part.motion.is_some()) else {
            return Err(EngineError::Io(format!("ADM part {} does not contain object motion", target.part + 1)));
        };
        if !session.track(target.track).is_some_and(|track| track.kind == TrackKind::Audio && track.format == part.format)
            || !used_tracks.insert(target.track)
        {
            return Err(EngineError::Io(format!("Choose a distinct {} audio track for {}", part.format.label(), part.name)));
        }
        let (start, end) = part_span(part, total, master.rate, rate, base)?;
        planned.push((target.track, part, base + start, base + end));
    }
    let mut updated = session.clone();
    let mut report = Vec::new();
    for (track, part, start, end) in planned {
        if let Some(motion) = &part.motion
            && let Some(destination) = updated.track_mut(track)
        {
            write_motion(destination, motion, rate, start, end, true);
            report.push(json!({"track":track,"id":part.id,"start":start,"end":end}));
        }
    }
    Ok((updated, json!({"tracks":report,"at":base})))
}

fn placement(master: &Master, rate: u32, at: Samples, use_timestamp: bool) -> Result<(Samples, Option<Samples>)> {
    let stamp = master.time_reference.map(|stamp| to_samples(stamp as f64 * f64::from(rate) / f64::from(master.rate)));
    let base = if use_timestamp { stamp.ok_or_else(|| EngineError::Io("ADM master has no Broadcast Wave timestamp".into()))? } else { at };
    Ok((base, stamp))
}

fn part_span(part: &ScenePart, total: f64, source_rate: u32, rate: u32, base: Samples) -> Result<(Samples, Samples)> {
    let end = part.duration.map_or(total, |duration| part.start + duration);
    let start_at = to_samples(part.start * f64::from(rate));
    let end_at = to_samples(end * f64::from(rate));
    if start_at >= end_at || end > total + 0.5 / f64::from(source_rate) || base.saturating_add(end_at) > MAX_POSITION {
        return Err(EngineError::Io(format!("{}: ADM object timing exceeds the audio or session range", part.id)));
    }
    Ok((start_at, end_at))
}

fn write_motion(target: &mut Track, motion: &[MotionBlock], rate: u32, origin: Samples, end: Samples, preserve_edges: bool) {
    let Some(first) = motion.first() else { return };
    let coordinates = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height];
    let mut static_pan = SurroundLane::static_pan(target);
    let samples = |seconds: f64| to_samples(seconds * f64::from(rate));
    for (axis, axis_lane) in coordinates.into_iter().enumerate() {
        let Some(param) = AutoParam::parse(axis_lane.id()) else { continue };
        let lane = target.lane_mut(&param);
        if preserve_edges {
            let initial = *axis_lane.field(&mut static_pan);
            let before = origin.checked_sub(1).map(|edge| (edge, lane.value_at(edge, initial)));
            let after = lane.value_at(end, initial);
            lane.points.retain(|point| point.at < origin || point.at >= end);
            if let Some((time, value)) = before {
                lane.set_point(time, value);
            }
            lane.set_point(end, after);
        }
        lane.set_point(origin, first.position[axis]);
        let mut previous = first.position[axis];
        for block in &motion[1..] {
            let start = (origin + samples(block.start)).min(end - 1);
            let ramp = block.interpolate.unwrap_or(block.duration).min(block.duration);
            let reach = (start + samples(ramp)).min(end - 1);
            let hold = if reach == start { start.saturating_sub(1).max(origin) } else { start };
            lane.set_point(hold, previous);
            lane.set_point(reach, block.position[axis]);
            previous = block.position[axis];
        }
        if preserve_edges {
            lane.set_point(end - 1, previous);
        }
    }
}
