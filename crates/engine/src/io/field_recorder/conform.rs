//! Expand guide edits to aligned mono tracks by recorder microphone name.

use super::matching::{Guide, guide, materialize_channel, synchronized};
use super::{FieldRecorderChannel, FieldRecorderRecording};
use crate::{EngineError, Result};
use serde::Serialize;
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, Session, SourceId, TrackId, TrackKind};
use std::collections::{HashMap, HashSet};

type RecordingChannel = (SourceId, u16);

#[derive(Debug, Serialize)]
pub(crate) struct FieldConformResult {
    tracks: Vec<TrackId>,
    edits: usize,
}

#[derive(PartialEq, Eq, Hash)]
enum Microphone {
    Named(String),
    Unnamed(u16),
}

struct Lane {
    name: String,
    edits: Vec<ConformedEdit>,
}

struct ConformedEdit {
    clip: Clip,
    channel: RecordingChannel,
    offset: i64,
}

#[derive(Default)]
struct ConformPlan {
    lanes: Vec<Lane>,
    lane_indices: HashMap<(TrackId, Microphone), usize>,
    channels: Vec<RecordingChannel>,
    used_channels: HashSet<RecordingChannel>,
    extracted_samples: u64,
}

fn bad(detail: impl Into<String>) -> EngineError {
    EngineError::BadParams("clip.expand_field_recorder".into(), detail.into())
}

fn choose_recording(session: &Session, guide: &Guide<'_>, selected: Option<SourceId>) -> Result<FieldRecorderRecording> {
    if let Some(source) = selected {
        return session
            .source(source)
            .and_then(|source| synchronized(session, guide, source))
            .and_then(|source| source.recording())
            .ok_or_else(|| bad(format!("Chosen recording does not match the entire guide edit {}", guide.clip.name)));
    }
    let mut candidates = session.sources.iter().filter_map(|source| synchronized(session, guide, source).and_then(|source| source.recording()));
    let candidate = candidates.next().ok_or_else(|| bad(format!("No imported recording matches the entire guide edit {}", guide.clip.name)))?;
    if candidates.next().is_some() {
        return Err(bad(format!("Choose a recording for the guide edit {}", guide.clip.name)));
    }
    Ok(candidate)
}

impl Microphone {
    fn of(channel: FieldRecorderChannel) -> (Self, String) {
        match channel.name {
            Some(name) => (Self::Named(name.clone()), name),
            None => (Self::Unnamed(channel.index), format!("Channel {}", channel.index)),
        }
    }
}

fn microphone_track_name(guide: &str, microphone: &str) -> String {
    let limit = soundcraft_model::MAX_NAME_CHARS;
    let guide_length = limit.saturating_sub(microphone.chars().count().saturating_add(3));
    if guide_length == 0 {
        microphone.chars().take(limit).collect()
    } else {
        let guide: String = guide.chars().take(guide_length).collect();
        format!("{guide} - {microphone}")
    }
}

impl ConformPlan {
    fn add_recording(&mut self, session: &Session, guide: Guide<'_>, recording: FieldRecorderRecording) -> Result<()> {
        let track = session.track(guide.track).ok_or_else(|| bad("Guide track is unavailable"))?;
        let source = session.source(recording.source).ok_or_else(|| bad("Production recording is unavailable"))?;
        let mut microphones = HashSet::new();
        for channel in recording.channels {
            let key = (recording.source, channel.index);
            let (microphone, label) = Microphone::of(channel);
            if let Microphone::Named(name) = &microphone
                && !microphones.insert(name.clone())
            {
                return Err(bad(format!("Recording {} has more than one channel named {label}", recording.name)));
            }
            let lane = *self.lane_indices.entry((guide.track, microphone)).or_insert_with(|| {
                let index = self.lanes.len();
                let name = microphone_track_name(&track.name, &label);
                self.lanes.push(Lane { name, edits: Vec::new() });
                index
            });
            self.lanes[lane].edits.push(ConformedEdit { clip: guide.clip.clone(), channel: key, offset: recording.source_offset });
            if self.used_channels.insert(key) {
                self.channels.push(key);
                if source.channels > 1 {
                    let samples = session
                        .pool
                        .get(source.id)
                        .and_then(|audio| audio.channel(usize::from(key.1) - 1))
                        .ok_or_else(|| bad("Production recording channel is unavailable"))?;
                    self.extracted_samples = self.extracted_samples.saturating_add(samples.len() as u64);
                    if self.extracted_samples > super::super::MAX_IMPORT_SAMPLES as u64 {
                        return Err(bad("Field recorder expansion would copy too much source audio"));
                    }
                }
            }
        }
        Ok(())
    }

    fn apply(self, session: &mut Session) -> Result<FieldConformResult> {
        let mut source_map = HashMap::new();
        for (source, channel) in self.channels {
            source_map.insert((source, channel), materialize_channel(session, source, channel)?);
        }
        let mut result = FieldConformResult { tracks: Vec::new(), edits: 0 };
        for lane in self.lanes {
            let mut clips = Vec::new();
            for edit in lane.edits {
                let source = *source_map.get(&edit.channel).ok_or_else(|| bad("Expanded microphone source is unavailable"))?;
                let mut clip = edit.clip;
                clip.id = session.new_clip_id();
                clip.content = ClipContent::Audio { source, offset: edit.offset };
                // The new clips do not become members of an existing group or loop.
                clip.group = None;
                clip.loop_id = None;
                clip.auto_name = None;
                clips.push(clip);
            }
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&lane.name));
            let playlist =
                session.track_mut(track).and_then(|track| track.playlist_mut()).ok_or_else(|| bad("New microphone playlist is unavailable"))?;
            result.edits += clips.len();
            // Copy the guide's ordering and extents verbatim, including existing overlaps.
            playlist.clips = clips;
            result.tracks.push(track);
        }
        Ok(result)
    }
}

pub(crate) fn expand_field_recorder(session: &mut Session, clips: &[ClipId], recordings: &HashMap<ClipId, SourceId>) -> Result<FieldConformResult> {
    let keys: HashSet<_> = clips.iter().copied().collect();
    if keys.len() != clips.len() || recordings.keys().any(|clip| !keys.contains(clip)) {
        return Err(bad("Pass unique guide clips and only recording choices for those clips"));
    }
    if keys.is_empty() {
        return Err(bad("Select at least one guide clip"));
    }
    let mut guides =
        clips.iter().map(|id| guide(session, *id).map_err(|error| bad(format!("Guide clip {}: {error}", id.0)))).collect::<Result<Vec<_>>>()?;
    let track_order: HashMap<_, _> = session.tracks.iter().enumerate().map(|(index, track)| (track.id, index)).collect();
    guides.sort_by_key(|guide| (track_order.get(&guide.track).copied(), guide.clip.start, guide.clip.id));
    let mut plan = ConformPlan::default();
    for guide in guides {
        let recording = choose_recording(session, &guide, recordings.get(&guide.clip.id).copied())?;
        plan.add_recording(session, guide, recording)?;
    }
    plan.apply(session)
}
