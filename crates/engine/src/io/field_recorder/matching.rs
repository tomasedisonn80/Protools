//! Select and place a field-recording channel using the original source clocks.

use super::{FieldRecorderMetadata, field_recorder_metadata, store};
use crate::{EngineError, Result};
use craft_audio::AudioBuffer;
use serde::Serialize;
use soundcraft_model::{Clip, ClipContent, ClipId, FileFormat, Session, Source, SourceAudio, SourceId, TrackId};

#[derive(Debug, Clone, Serialize)]
pub struct FieldRecorderMatches {
    pub clip: ClipId,
    pub scene: String,
    pub take: String,
    pub recordings: Vec<FieldRecorderRecording>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldRecorderRecording {
    pub source: SourceId,
    pub name: String,
    pub source_offset: i64,
    pub channels: Vec<FieldRecorderChannel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldRecorderChannel {
    pub index: u16,
    pub name: Option<String>,
}

pub(super) struct Guide<'a> {
    pub(super) track: TrackId,
    pub(super) clip: &'a Clip,
    source: SourceId,
    scene: String,
    take: String,
    /// Original clock of the first sample in the trimmed guide edit.
    first_sample: i128,
}

pub(super) struct Synchronized<'a> {
    pub(super) source: &'a Source,
    audio: &'a SourceAudio,
    metadata: FieldRecorderMetadata,
    pub(super) offset: i64,
    end: usize,
}

fn bad(message: &'static str) -> EngineError {
    EngineError::BadParams("clip.replace_field_recorder_channel".into(), message.into())
}

pub(super) fn guide(session: &Session, id: ClipId) -> Result<Guide<'_>> {
    let (track, clip) = session.find_clip(id).ok_or_else(|| bad("guide clip is not on an active playlist"))?;
    if clip.edit_locked || clip.length <= 0 || clip.stretch != 1.0 || clip.source_offset() < 0 {
        return Err(bad("choose an unlocked, unstretched guide edit"));
    }
    let source = clip.source().and_then(|id| session.source(id)).ok_or_else(|| bad("guide clip must reference audio media"))?;
    if source.sample_rate != session.sample_rate.hz() {
        return Err(bad("guide audio must be at the session sample rate"));
    }
    let metadata = field_recorder_metadata(session, source.id).ok_or_else(|| bad("guide source has no field recorder metadata"))?;
    let reference = source_reference(source, &metadata).ok_or_else(|| bad("guide source has no original synchronization time reference"))?;
    let (Some(scene), Some(take)) = (metadata.scene, metadata.take) else { return Err(bad("guide source needs both a scene and a take tag")) };
    Ok(Guide { track, clip, source: source.id, scene, take, first_sample: reference + i128::from(clip.source_offset()) })
}

fn source_reference(source: &Source, metadata: &FieldRecorderMetadata) -> Option<i128> {
    // Older native sessions may already have a nonzero BWF stamp but predate the presence bit.
    (metadata.has_sync_reference || source.time_reference != 0).then_some(i128::from(source.time_reference))
}

pub(super) fn synchronized<'a>(session: &'a Session, guide: &Guide<'_>, source: &'a Source) -> Option<Synchronized<'a>> {
    if source.id == guide.source || source.sample_rate != session.sample_rate.hz() {
        return None;
    }
    let metadata = field_recorder_metadata(session, source.id)?;
    if metadata.extracted_channel || metadata.scene.as_ref() != Some(&guide.scene) || metadata.take.as_ref() != Some(&guide.take) {
        return None;
    }
    let offset = i64::try_from(guide.first_sample - source_reference(source, &metadata)?).ok()?;
    let end = usize::try_from(offset.checked_add(guide.clip.length)?).ok()?;
    if offset < 0 || end as u64 > source.frames {
        return None;
    }
    let audio = session.pool.get(source.id).filter(|audio| audio.buffer.sample_rate == source.sample_rate)?;
    Some(Synchronized { source, audio, metadata, offset, end })
}

impl Synchronized<'_> {
    fn channel(&self, index: u16) -> Option<&[f32]> {
        let zero_based = index.checked_sub(1)?.into();
        (index <= self.source.channels).then_some(())?;
        self.audio.channel(zero_based).filter(|samples| samples.len() >= self.end)
    }

    pub(super) fn recording(&self) -> Option<FieldRecorderRecording> {
        let channels: Vec<_> = (1..=self.source.channels)
            .filter(|index| self.channel(*index).is_some())
            .map(|index| FieldRecorderChannel { index, name: self.metadata.channels.get(&index).cloned() })
            .collect();
        (!channels.is_empty()).then(|| FieldRecorderRecording {
            source: self.source.id,
            name: self.source.name.clone(),
            source_offset: self.offset,
            channels,
        })
    }
}

/// Recordings with exactly matching scene and take that cover the complete synchronized edit.
pub fn field_recorder_matches(session: &Session, clip: ClipId) -> Result<FieldRecorderMatches> {
    let guide = guide(session, clip)?;
    let recordings =
        session.sources.iter().filter_map(|source| synchronized(session, &guide, source).and_then(|candidate| candidate.recording())).collect();
    Ok(FieldRecorderMatches { clip, scene: guide.scene, take: guide.take, recordings })
}

pub(crate) fn replace_field_recorder_channel(session: &mut Session, clip: ClipId, source: SourceId, channel: u16) -> Result<(SourceId, i64)> {
    let guide = guide(session, clip)?;
    let candidate = session
        .source(source)
        .and_then(|source| synchronized(session, &guide, source))
        .ok_or_else(|| bad("recording must match the guide scene and take and cover the complete synchronized edit"))?;
    candidate.channel(channel).ok_or_else(|| bad("recording channel is unavailable over the complete synchronized edit"))?;
    let offset = candidate.offset;
    let source = materialize_channel(session, source, channel)?;
    let clip = session.find_clip_mut(clip).ok_or_else(|| bad("guide clip disappeared before replacement"))?;
    clip.content = ClipContent::Audio { source, offset };
    Ok((source, offset))
}

/// Materialize the entire verified channel, so subsequent trims can reveal original handles.
pub(super) fn materialize_channel(session: &mut Session, source: SourceId, channel: u16) -> Result<SourceId> {
    let recording = session.source(source).ok_or_else(|| bad("recording source is unavailable"))?;
    if recording.channels == 1 && channel == 1 {
        return Ok(source);
    }
    let index = usize::from(channel.checked_sub(1).ok_or_else(|| bad("invalid recorder channel"))?);
    let samples = session.pool.get(source).and_then(|audio| audio.channel(index)).ok_or_else(|| bad("recording channel is unavailable"))?;
    let mut metadata = field_recorder_metadata(session, source).ok_or_else(|| bad("recording metadata is unavailable"))?;
    let channel_name = metadata.channels.get(&channel).cloned();
    let suffix = channel_name.as_ref().map_or_else(|| format!("Channel {channel}"), String::clone);
    let name: String = format!("{} - {suffix}", recording.name).chars().take(soundcraft_model::MAX_NAME_CHARS).collect();
    let timestamp = recording.time_reference;
    let audio = AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples.to_vec()] };
    metadata.extracted_channel = true;
    metadata.has_sync_reference = true;
    metadata.channels = channel_name.into_iter().map(|name| (1, name)).collect();
    let source = super::super::add_source(session, &format!("{name}.wav"), audio, None, FileFormat::Wav);
    if let Some(entry) = session.sources.last_mut() {
        entry.time_reference = timestamp;
    }
    store(session, source, metadata);
    Ok(source)
}
