use crate::edit::{TimeCtx, clip_intersection, rebase_midi_sequence};
use soundcraft_model::{AutomationLane, AutomationPoint, Session};
use soundcraft_time::{MAX_POSITION, Range};
use std::collections::HashSet;

use super::{native_source, split_source};

const EXPORTED_RANGE: &str = "session.exported_range=";

/// Unlike the edit selection, the exported bounds remain fixed when the copy is opened and edited.
pub(crate) fn exported_range(session: &Session) -> Option<Range> {
    let bounds = session.edit.flags.iter().find_map(|flag| flag.strip_prefix(EXPORTED_RANGE))?;
    let (start, end) = bounds.split_once(',')?;
    let (start, end) = (start.parse().ok()?, end.parse().ok()?);
    (start >= -MAX_POSITION && end <= MAX_POSITION && start < end).then(|| Range::new(start, end))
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

/// A standalone editable range at its original session coordinates. Track structure, playlist
/// selection, tempo and timecode stay intact, including clips on inactive playlists.
pub(super) fn copy_range(session: &Session, range: Range) -> Session {
    let mut copy = session.clone();
    let time = TimeCtx::of(session);
    let tick_at = |sample| session.tempo.samples_to_ticks(sample, session.sample_rate);
    let mut clips = HashSet::new();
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
                clips.insert(kept.id);
                Some(kept)
            })
            .collect();
        playlist.sort();
    }
    copy.midi_originals.retain(|id, _| clips.contains(&soundcraft_model::ClipId(*id)));
    copy.edit.selected_clips.retain(|id| clips.contains(id));
    copy.edit.selection = range;
    copy.edit.flags.retain(|flag| !flag.starts_with(EXPORTED_RANGE));
    copy.edit.flags.insert(format!("{EXPORTED_RANGE}{},{}", range.start, range.end));
    for lane in copy.tracks.iter_mut().flat_map(|track| &mut track.automation) {
        anchor_lane(lane, range);
    }
    keep_media(&mut copy);
    copy
}

fn keep_media(copy: &mut Session) {
    let audio: HashSet<_> = copy
        .all_clips()
        .filter_map(|clip| clip.source())
        .chain(copy.tracks.iter().filter_map(|track| track.instrument.as_ref()?.sample))
        .chain(copy.tracks.iter().flat_map(|track| track.mixer.inserts.iter().flatten().filter_map(|insert| insert.sample)))
        .chain(copy.room_tone.iter().map(|tone| tone.source))
        .collect();
    let pictures: HashSet<_> = copy.all_clips().filter_map(|clip| clip.video_source()).collect();
    let removed: Vec<_> = copy.sources.iter().filter(|source| !audio.contains(&source.id)).map(|source| source.id).collect();
    for id in removed {
        copy.pool.remove(id);
        split_source::remove(copy, id);
        native_source::remove(copy, id);
    }
    copy.sources.retain(|source| audio.contains(&source.id));
    copy.videos.retain(|source| pictures.contains(&source.id));
    copy.edit.selected_sources.retain(|id| audio.contains(id));
}
