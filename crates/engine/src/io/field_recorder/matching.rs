//! Select and place a field-recording channel using the original source clocks.

use super::{FieldRecorderMetadata, field_recorder_metadata, store};
use crate::{EngineError, Result};
use craft_audio::AudioBuffer;
use serde::{Deserialize, Serialize};
use soundcraft_model::{Clip, ClipContent, ClipId, FileFormat, Session, Source, SourceAudio, SourceId, TrackId};

/// Production tags that must agree in addition to the original sample clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FieldRecorderCriteria {
    pub scene: bool,
    pub take: bool,
    pub roll: bool,
}

impl Default for FieldRecorderCriteria {
    fn default() -> Self {
        Self { scene: true, take: true, roll: false }
    }
}

impl FieldRecorderCriteria {
    fn pairs<'a>(&self, metadata: &'a FieldRecorderMetadata) -> [(bool, Option<&'a str>); 3] {
        [(self.scene, metadata.scene.as_deref()), (self.take, metadata.take.as_deref()), (self.roll, metadata.roll.as_deref())]
    }

    fn validate(self, metadata: &FieldRecorderMetadata) -> Result<()> {
        if !(self.scene || self.take || self.roll) {
            return Err(bad("choose at least one matching criterion"));
        }
        if self.pairs(metadata).iter().any(|(selected, tag)| *selected && tag.is_none()) {
            return Err(bad("the guide is missing a selected production tag"));
        }
        Ok(())
    }

    fn matches(self, guide: &FieldRecorderMetadata, candidate: &FieldRecorderMetadata) -> bool {
        self.pairs(guide).iter().zip(self.pairs(candidate)).all(|((selected, value), (_, other))| !selected || *value == other)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldRecorderMatches {
    pub clip: ClipId,
    pub scene: String,
    pub take: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<String>,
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
    metadata: FieldRecorderMetadata,
    criteria: FieldRecorderCriteria,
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
    guide_with(session, id, FieldRecorderCriteria::default())
}

fn guide_with(session: &Session, id: ClipId, criteria: FieldRecorderCriteria) -> Result<Guide<'_>> {
    let (track, clip, source) = selected_guide(session, id)?;
    let metadata = field_recorder_metadata(session, source.id).ok_or_else(|| bad("guide source has no field recorder metadata"))?;
    let reference = source_reference(source, Some(&metadata)).ok_or_else(|| bad("guide source has no original synchronization time reference"))?;
    criteria.validate(&metadata)?;
    Ok(Guide { track, clip, source: source.id, metadata, criteria, first_sample: reference + i128::from(clip.source_offset()) })
}

pub(super) fn selected_guide(session: &Session, id: ClipId) -> Result<(TrackId, &Clip, &Source)> {
    let (track, clip) = session.find_clip(id).ok_or_else(|| bad("guide clip is not on an active playlist"))?;
    if clip.edit_locked || clip.length <= 0 || clip.stretch != 1.0 || clip.source_offset() < 0 {
        return Err(bad("choose an unlocked, unstretched guide edit"));
    }
    let source = clip.source().and_then(|id| session.source(id)).ok_or_else(|| bad("guide clip must reference audio media"))?;
    if source.sample_rate != session.sample_rate.hz() {
        return Err(bad("guide audio must be at the session sample rate"));
    }
    Ok((track, clip, source))
}

pub(super) fn source_reference(source: &Source, metadata: Option<&FieldRecorderMetadata>) -> Option<i128> {
    // Older native sessions may already have a nonzero BWF stamp but predate the presence bit.
    (metadata.is_some_and(|metadata| metadata.has_sync_reference) || source.time_reference != 0).then_some(i128::from(source.time_reference))
}

pub(super) fn synchronized<'a>(session: &'a Session, guide: &Guide<'_>, source: &'a Source) -> Option<Synchronized<'a>> {
    if source.id == guide.source || source.sample_rate != session.sample_rate.hz() {
        return None;
    }
    let metadata = field_recorder_metadata(session, source.id)?;
    if metadata.extracted_channel || !guide.criteria.matches(&guide.metadata, &metadata) {
        return None;
    }
    let reference = source_reference(source, Some(&metadata))?;
    let (audio, offset, end) = overlap(session, source, reference, guide.first_sample, guide.clip.length)?;
    Some(Synchronized { source, audio, metadata, offset, end })
}

pub(super) fn overlap<'a>(
    session: &'a Session,
    source: &Source,
    reference: i128,
    first_sample: i128,
    length: i64,
) -> Option<(&'a SourceAudio, i64, usize)> {
    let offset = i64::try_from(first_sample - reference).ok()?;
    let end = usize::try_from(offset.checked_add(length)?).ok()?;
    if offset < 0 || end as u64 > source.frames {
        return None;
    }
    let audio = session.pool.get(source.id).filter(|audio| audio.buffer.sample_rate == source.sample_rate)?;
    Some((audio, offset, end))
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
    field_recorder_matches_with(session, clip, FieldRecorderCriteria::default())
}

pub fn field_recorder_matches_with(session: &Session, clip: ClipId, criteria: FieldRecorderCriteria) -> Result<FieldRecorderMatches> {
    let guide = guide_with(session, clip, criteria)?;
    let recordings =
        session.sources.iter().filter_map(|source| synchronized(session, &guide, source).and_then(|candidate| candidate.recording())).collect();
    Ok(FieldRecorderMatches {
        clip,
        scene: guide.metadata.scene.unwrap_or_default(),
        take: guide.metadata.take.unwrap_or_default(),
        roll: guide.metadata.roll,
        recordings,
    })
}

pub(crate) fn replace_field_recorder_channel(
    session: &mut Session,
    clip: ClipId,
    source: SourceId,
    channel: u16,
    criteria: FieldRecorderCriteria,
) -> Result<(SourceId, i64)> {
    let guide = guide_with(session, clip, criteria)?;
    let candidate = session
        .source(source)
        .and_then(|source| synchronized(session, &guide, source))
        .ok_or_else(|| bad("recording must meet the matching criteria and cover the complete synchronized edit"))?;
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
