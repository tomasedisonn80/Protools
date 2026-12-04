//! Put unlabeled timecode-aligned recordings on alternate playlists of the guide track.

use super::{
    field_recorder_metadata,
    matching::{overlap, selected_guide, source_reference},
};
use crate::{EngineError, Result};
use serde::Serialize;
use soundcraft_model::{ClipContent, ClipId, MAX_NAME_CHARS, Playlist, Session, SourceId, TrackId, TrackKind};
use std::collections::HashSet;

const MAX_TAKES: usize = 128;
const MAX_NEW_CLIPS: usize = 20_000;

#[derive(Clone, Debug, Serialize)]
pub struct FieldRecorderTimecodeTake {
    pub source: SourceId,
    pub name: String,
    pub source_offset: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct FieldRecorderTimecodeTakes {
    pub clip: ClipId,
    pub track: TrackId,
    pub takes: Vec<FieldRecorderTimecodeTake>,
    pub limited: bool,
}

fn bad(message: &'static str) -> EngineError {
    EngineError::BadParams("clip.expand_field_recorder_takes".into(), message.into())
}

pub fn field_recorder_timecode_takes(session: &Session, id: ClipId) -> Result<FieldRecorderTimecodeTakes> {
    let (track_id, clip, guide_source) = selected_guide(session, id)?;
    let track = session.track(track_id).filter(|track| track.kind == TrackKind::Audio).ok_or_else(|| bad("choose a guide on an audio track"))?;
    let metadata = field_recorder_metadata(session, guide_source.id);
    let reference = source_reference(guide_source, metadata.as_ref()).ok_or_else(|| bad("the guide needs an original time reference"))?;
    let first_sample = reference + i128::from(clip.source_offset());
    let current_placements: HashSet<_> = track
        .playlists
        .iter()
        .flat_map(|playlist| &playlist.clips)
        .filter(|alternate| alternate.start == clip.start && alternate.length == clip.length)
        .filter_map(|alternate| Some((alternate.source()?, alternate.source_offset())))
        .collect();
    let mut takes: Vec<_> = session
        .sources
        .iter()
        .filter_map(|source| {
            if source.id == guide_source.id
                || source.sample_rate != session.sample_rate.hz()
                || usize::from(source.channels) != track.format.channels()
            {
                return None;
            }
            let metadata = field_recorder_metadata(session, source.id);
            if metadata.as_ref().is_some_and(|metadata| metadata.extracted_channel || !metadata.channels.is_empty()) {
                return None;
            }
            let reference = source_reference(source, metadata.as_ref())?;
            let (audio, offset, end) = overlap(session, source, reference, first_sample, clip.length)?;
            if current_placements.contains(&(source.id, offset))
                || (0..source.channels).any(|index| audio.channel(index.into()).is_none_or(|c| c.len() < end))
            {
                return None;
            }
            Some(FieldRecorderTimecodeTake { source: source.id, name: source.name.clone(), source_offset: offset })
        })
        .take(MAX_TAKES + 1)
        .collect();
    let limited = takes.len() > MAX_TAKES;
    takes.truncate(MAX_TAKES);
    Ok(FieldRecorderTimecodeTakes { clip: id, track: track_id, takes, limited })
}

pub(crate) fn expand_field_recorder_takes(session: &mut Session, clip: ClipId, sources: &[SourceId]) -> Result<Vec<usize>> {
    if sources.is_empty() || sources.len() > MAX_TAKES || sources.iter().collect::<HashSet<_>>().len() != sources.len() {
        return Err(bad("choose one or more distinct timecode-matched recordings"));
    }
    let matches = field_recorder_timecode_takes(session, clip)?;
    let selected = sources
        .iter()
        .map(|source| matches.takes.iter().find(|take| take.source == *source).ok_or_else(|| bad("a selected recording no longer matches the guide")))
        .collect::<Result<Vec<_>>>()?;
    let track = session.track(matches.track).ok_or_else(|| bad("the guide track is unavailable"))?;
    if track.clips().len().saturating_mul(selected.len()) > MAX_NEW_CLIPS {
        return Err(bad("choose fewer takes to keep the number of duplicated edits within the playlist limit"));
    }
    let mut names: HashSet<_> = track.playlists.iter().map(|playlist| playlist.name.clone()).collect();
    let clips = track.clips().to_vec();
    let first = track.playlists.len();
    let mut alternates = Vec::new();
    for selected in selected {
        let name = take_name(&mut names, &selected.name);
        let mut alternate = clips.clone();
        for edit in &mut alternate {
            if edit.id == clip {
                edit.name.clone_from(&selected.name);
                edit.content = ClipContent::Audio { source: selected.source, offset: selected.source_offset };
            }
            edit.id = session.new_clip_id();
        }
        alternates.push(Playlist { name, clips: alternate });
    }
    let track = session.track_mut(matches.track).ok_or_else(|| bad("the guide track is unavailable"))?;
    let end = first + alternates.len();
    track.playlists.extend(alternates);
    Ok((first..end).collect())
}

fn take_name(names: &mut HashSet<String>, source: &str) -> String {
    let base: String = source.chars().take(MAX_NAME_CHARS).collect();
    if names.insert(base.clone()) {
        return base;
    }
    for number in 2.. {
        let suffix = format!(" ({number})");
        let mut name: String = source.chars().take(MAX_NAME_CHARS.saturating_sub(suffix.len())).collect();
        name.push_str(&suffix);
        if names.insert(name.clone()) {
            return name;
        }
    }
    base
}
