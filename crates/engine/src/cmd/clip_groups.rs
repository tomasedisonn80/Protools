//! Clip group membership lives on clips. Range groups also preserve their silent outer edges.
use super::{bad, clip_ids_param, more_util, range_param, tracks_param};
use crate::{Engine, Result, edit};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, TrackId};
use soundcraft_time::{Range, Samples};
use std::collections::{BTreeSet, HashSet};

const GROUP: &str = "clip.group";
const MOVE: &str = "edit.move_clips";
const BOUNDS: &str = "clip.group_bounds.";

fn key(group: u64) -> String {
    format!("{BOUNDS}{group}")
}

fn track_members<'a>(s: &'a Session, groups: &'a BTreeSet<u64>) -> impl Iterator<Item = (TrackId, &'a Clip)> + 'a {
    s.tracks
        .iter()
        .flat_map(|track| track.clips().iter().map(move |clip| (track.id, clip)))
        .filter(|(_, clip)| clip.group.is_some_and(|group| groups.contains(&group)))
}

fn selected(s: &Session, ids: &[ClipId]) -> BTreeSet<u64> {
    ids.iter().filter_map(|id| s.find_clip(*id)?.1.group).collect()
}

/// Expand an edit of any member to the rest of its group on the active playlists.
pub fn members(s: &Session, ids: &[ClipId]) -> Vec<ClipId> {
    let groups = selected(s, ids);
    let mut expanded = ids.to_vec();
    let mut seen: HashSet<_> = ids.iter().copied().collect();
    expanded.extend(track_members(s, &groups).map(|(_, clip)| clip.id).filter(|id| seen.insert(*id)));
    expanded
}

pub(super) fn move_members(s: &Session, ids: &[ClipId]) -> Result<Vec<ClipId>> {
    let groups = selected(s, ids);
    if track_members(s, &groups).any(|(_, clip)| edit::locked(clip)) {
        return Err(bad(MOVE, "unlock the clip group members before moving the group"));
    }
    Ok(members(s, ids))
}

pub(super) fn make(e: &mut Engine, p: &Value) -> Result<Value> {
    let span = range_param(e, GROUP, p)?;
    let explicit_range = ["start", "end", "length"].iter().any(|key| p.get(key).is_some());
    let explicit_clips = p.get("clip").is_some() || p.get("clips").is_some();
    if explicit_range || !explicit_clips && e.session().edit.selected_clips.is_empty() && !span.is_empty() {
        return make_range(e, p, span);
    }
    let ids = clip_ids_param(e, p);
    if ids.len() < 2 || ids.iter().any(|id| e.session().find_clip(*id).is_none()) {
        return Err(bad(GROUP, "select two or more clips or a range with audio or notes"));
    }
    let s = e.session_mut();
    let group = mark(s, &ids);
    Ok(json!({"group": group}))
}

fn mark(s: &mut Session, ids: &[ClipId]) -> u64 {
    let group = s.alloc();
    for id in ids {
        if let Some(clip) = s.find_clip_mut(*id) {
            clip.group = Some(group);
        }
    }
    group
}

fn make_range(e: &mut Engine, p: &Value, span: Range) -> Result<Value> {
    let tracks = tracks_param(e, GROUP, p)?;
    if tracks.is_empty() || span.start < 0 || span.is_empty() {
        return Err(bad(GROUP, "select a positive timeline range on one or more tracks"));
    }
    let s = e.session();
    let clips = tracks.iter().filter_map(|track| s.track(*track)).flat_map(|track| track.clips()).filter(|clip| clip.range().overlaps(&span));
    if clips.clone().any(edit::locked) {
        return Err(bad(GROUP, "unlock the clips in the selected range before grouping"));
    }
    if clips.count() == 0 {
        return Err(bad(GROUP, "select a range containing at least part of a clip"));
    }
    let s = e.session_mut();
    edit::separate_at_edit_with_fades(s, &tracks, &[span.start, span.end], false, true);
    let ids: Vec<_> = tracks
        .iter()
        .filter_map(|track| s.track(*track))
        .flat_map(|track| track.clips())
        .filter(|clip| clip.range().intersect(&span) == Some(clip.range()))
        .map(|clip| clip.id)
        .collect();
    let content = extent(s, &ids).ok_or_else(|| bad(GROUP, "the range has no movable clip material"))?;
    let group = mark(s, &ids);
    more_util::set_text(&mut s.edit, &key(group), Some(&format!("{},{}", content.start - span.start, span.end - content.end)));
    s.edit.selected_tracks = tracks;
    s.edit.selected_clips = ids;
    s.edit.selection = span;
    if s.edit.link_timeline_edit {
        s.edit.timeline_selection = span;
    }
    Ok(json!({"group": group, "start": span.start, "end": span.end}))
}

fn enclosing(mut clips: impl Iterator<Item = Range>) -> Option<Range> {
    let first = clips.next()?;
    Some(clips.fold(first, |r, next| Range::new(r.start.min(next.start), r.end.max(next.end))))
}

fn extent(s: &Session, ids: &[ClipId]) -> Option<Range> {
    enclosing(ids.iter().filter_map(|id| s.find_clip(*id).map(|(_, clip)| clip.range())))
}

fn bounds(s: &Session, group: u64) -> Option<Range> {
    let text = more_util::text(&s.edit, &key(group))?;
    let (head, tail) = text.split_once(',')?;
    let (head, tail) = (head.parse::<Samples>().ok()?.max(0), tail.parse::<Samples>().ok()?.max(0));
    let groups = BTreeSet::from([group]);
    let content = enclosing(track_members(s, &groups).map(|(_, clip)| clip.range()))?;
    Some(Range::new(content.start.saturating_sub(head), content.end.saturating_add(tail)))
}

pub(super) fn move_spans(s: &Session, ids: &[ClipId]) -> Vec<(TrackId, Range)> {
    selected(s, ids)
        .into_iter()
        .filter_map(|group| bounds(s, group).map(|span| (group, span)))
        .flat_map(|(group, span)| {
            s.tracks.iter().filter(move |track| track.clips().iter().any(|clip| clip.group == Some(group))).map(move |track| (track.id, span))
        })
        .collect()
}

pub(super) fn ungroup(e: &mut Engine, p: &Value) -> Result<Value> {
    let mut ids = clip_ids_param(e, p);
    let session = e.session();
    let groups = selected(session, &ids);
    let explicit_clips = p.get("clip").is_some() || p.get("clips").is_some();
    let dissolve: BTreeSet<_> =
        groups.into_iter().filter(|group| !explicit_clips || more_util::text(&session.edit, &key(*group)).is_some()).collect();
    ids.extend(track_members(session, &dissolve).map(|(_, clip)| clip.id));
    let s = e.session_mut();
    for group in dissolve {
        more_util::set_text(&mut s.edit, &key(group), None);
    }
    for id in ids {
        if let Some(clip) = s.find_clip_mut(id) {
            clip.group = None;
        }
    }
    Ok(json!({}))
}

pub(super) fn ungroup_all(e: &mut Engine, _: &Value) -> Result<Value> {
    let s = e.session_mut();
    s.edit.flags.retain(|flag| !flag.starts_with(BOUNDS));
    for track in &mut s.tracks {
        for playlist in &mut track.playlists {
            for clip in &mut playlist.clips {
                clip.group = None;
            }
        }
    }
    Ok(json!({}))
}
