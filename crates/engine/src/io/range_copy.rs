use crate::edit::{TimeCtx, clip_intersection, rebase_midi_sequence};
use soundcraft_model::{AutomationLane, AutomationPoint, ClipId, Session, SourceId};
use soundcraft_time::{MAX_POSITION, Range};
use std::collections::HashSet;

use super::{field_recorder, native_source, split_source};

const EXPORTED_RANGE: &str = "session.exported_range=";

/// Unlike the edit selection, the exported bounds remain fixed when the copy is opened and edited.
pub(crate) fn exported_range(session: &Session) -> Option<Range> {
    let bounds = session.edit.flags.iter().find_map(|flag| flag.strip_prefix(EXPORTED_RANGE))?;
    let (start, end) = bounds.split_once(',')?;
    let (start, end) = (start.parse().ok()?, end.parse().ok()?);
    (start >= -MAX_POSITION && end <= MAX_POSITION && start < end).then(|| Range::new(start, end))
}

pub(super) fn convert_copy_rate(session: &mut Session, scale: super::copy_rate::CopyRate) -> super::Result<()> {
    if let Some(range) = exported_range(session) {
        let range = scale.times(range)?;
        session.edit.flags.retain(|flag| !flag.starts_with(EXPORTED_RANGE));
        session.edit.flags.insert(format!("{EXPORTED_RANGE}{},{}", range.start, range.end));
    }
    Ok(())
}

fn anchor_lane(lane: &mut AutomationLane, range: Range) {
    if lane.points.is_empty() {
        return;
    }
    let start_value = lane.value_at(range.start, 0.0);
    let end_value = lane.value_at(range.end, 0.0);
    lane.points.retain(|point| range.contains(point.at));
    lane.set_point(range.start, start_value);
    lane.set_point(range.end, end_value);
}

/// Replace the inclusive segment. Guards immediately outside it stop either edge from pulling
/// the destination's existing ramps toward the imported points.
pub(crate) fn splice_automation(destination: &mut AutomationLane, source: &AutomationLane, range: Range, base: f32) {
    let before = (range.start > -MAX_POSITION).then(|| (range.start - 1, destination.value_at(range.start - 1, base)));
    let after = (range.end < MAX_POSITION).then(|| (range.end + 1, destination.value_at(range.end + 1, base)));
    for (at, value) in before.into_iter().chain(after) {
        if destination.points.binary_search_by_key(&at, |point| point.at).is_err() {
            destination.set_point(at, value);
        }
    }
    let start = destination.points.partition_point(|point| point.at < range.start);
    let end = destination.points.partition_point(|point| point.at <= range.end);
    let bounds = [range.start, range.end].map(|at| AutomationPoint { at, value: source.value_at(at, base) });
    let interior = source.points.iter().copied().filter(|point| point.at > range.start && point.at < range.end);
    destination.points.splice(start..end, std::iter::once(bounds[0]).chain(interior).chain(std::iter::once(bounds[1])));
}

/// A standalone copy at its original session coordinates. Retain alternate playlists unless
/// the user asks to keep only the active playlist of each track.
pub(super) fn copy_filtered(session: &Session, range: Option<Range>, active_playlists_only: bool) -> Option<Session> {
    if range.is_none() && !active_playlists_only {
        return None;
    }
    let mut copy = session.clone();
    if active_playlists_only {
        for track in &mut copy.tracks {
            for kind in ["target", "recent"] {
                let key = format!("playlist.{kind}.{}", track.id.0);
                if copy.edit.values.remove(&key) == Some(track.active_playlist as f64) {
                    copy.edit.values.insert(key, 0.0);
                }
            }
            soundcraft_model::playlist_lane::reindex(&mut copy.edit, track.id, |index| (index == track.active_playlist).then_some(0));
            track.playlists = std::mem::take(&mut track.playlists).into_iter().nth(track.active_playlist).into_iter().collect();
            track.active_playlist = 0;
        }
    }
    if let Some(range) = range {
        // A cached freeze covers the original timeline. A ranged copy keeps its editable audio.
        let frozen: Vec<_> = copy.tracks.iter().filter(|track| track.frozen).map(|track| track.id).collect();
        for track in frozen {
            super::freeze::unfreeze_track(&mut copy, track);
        }
        trim_to_range(&mut copy, TimeCtx::of(session), range);
    }
    let clips: HashSet<_> = copy.all_clips().map(|clip| clip.id).collect();
    copy.midi_originals.retain(|id, _| clips.contains(&ClipId(*id)));
    copy.edit.selected_clips.retain(|id| clips.contains(id));
    keep_media(&mut copy);
    Some(copy)
}

fn trim_to_range(copy: &mut Session, time: TimeCtx<'_>, range: Range) {
    let tick_at = |sample| time.tempo.samples_to_ticks(sample, time.sr);
    for playlist in copy.tracks.iter_mut().flat_map(|track| &mut track.playlists) {
        playlist.clips = playlist
            .clips
            .iter()
            .filter_map(|clip| {
                let kept = clip_intersection(clip, range, time)?;
                if let Some(original) = copy.midi_originals.get_mut(&kept.id.0)
                    && (kept.start != clip.start || kept.end() != clip.end())
                {
                    let begin = tick_at(kept.start);
                    let length = tick_at(kept.end()).saturating_sub(begin);
                    rebase_midi_sequence(original, begin.saturating_sub(tick_at(clip.start)));
                    original.notes.retain(|note| note.start < length);
                    original.ctrls.retain(|control| control.tick < length);
                }
                Some(kept)
            })
            .collect();
        playlist.sort();
    }
    copy.edit.selection = range;
    copy.edit.flags.retain(|flag| !flag.starts_with(EXPORTED_RANGE));
    copy.edit.flags.insert(format!("{EXPORTED_RANGE}{},{}", range.start, range.end));
    for lane in copy.tracks.iter_mut().flat_map(|track| &mut track.automation) {
        anchor_lane(lane, range);
    }
}

fn keep_media(copy: &mut Session) {
    let audio: HashSet<_> = copy
        .all_clips()
        .flat_map(|clip| {
            let unwarped = crate::cmd::warp_original(copy, clip.id).map(|(source, _, _)| source);
            let loop_original = clip.source().and_then(|source| crate::cmd::loop_fade_original(copy, source));
            [
                clip.source(),
                unwarped,
                crate::cmd::pitch_correction_original(copy, clip),
                loop_original,
                crate::cmd::loop_template_source(copy, clip.id),
            ]
            .into_iter()
            .flatten()
        })
        .chain(copy.tracks.iter().filter_map(|track| track.instrument.as_ref()).flat_map(soundcraft_model::drum_samples::instrument_sources))
        .chain(copy.tracks.iter().flat_map(|track| track.mixer.inserts.iter().flatten().filter_map(|insert| insert.sample)))
        .chain(soundcraft_model::freeze::caches(&copy.edit).map(|(_, cache)| cache.source))
        .chain(crate::captured_clips::sources(copy))
        .chain(crate::clip_group_file::reusable_sources(copy))
        .chain(copy.room_tone.iter().map(|tone| tone.source))
        .collect();
    let pictures: HashSet<_> =
        copy.all_clips().filter_map(|clip| clip.video_source()).chain(crate::clip_group_file::reusable_pictures(copy)).collect();
    let removed: Vec<_> = copy.sources.iter().filter(|source| !audio.contains(&source.id)).map(|source| source.id).collect();
    for id in removed {
        forget_audio_source(copy, id);
    }
    copy.sources.retain(|source| audio.contains(&source.id));
    copy.videos.retain(|source| pictures.contains(&source.id));
    copy.edit.selected_sources.retain(|id| audio.contains(id));
}

pub(super) fn forget_audio_source(copy: &mut Session, id: SourceId) {
    copy.pool.remove(id);
    split_source::remove(copy, id);
    native_source::remove(copy, id);
    field_recorder::remove(copy, id);
    soundcraft_model::source_timestamp::set_source_user_timestamp(copy, id, None);
}
