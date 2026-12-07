use crate::cmd::{bad, clip_id, position_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Playlist, Session};
use soundcraft_time::Range;
use std::mem::discriminant;

const COMMAND: &str = "track.playlist_replace_with_match";

/// Alternate takes that completely cover the nominated edit, ordered by rating
/// and then by proximity to its actual timeline anchor.
pub fn matching_playlist_takes(session: &Session, target: ClipId) -> Vec<(&str, &Clip)> {
    let Some((track, clip)) = session.find_clip(target) else { return Vec::new() };
    if clip.is_video() || crate::edit::locked(clip) || clip.range().is_empty() {
        return Vec::new();
    }
    let Some(track) = session.track(track) else { return Vec::new() };
    let mut candidates: Vec<_> = track
        .playlists
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != track.active_playlist)
        .flat_map(|(_, playlist)| playlist.clips.iter().map(|take| (playlist.name.as_str(), take)))
        .filter(|(_, take)| discriminant(&take.content) == discriminant(&clip.content) && take.start <= clip.start && take.end() >= clip.end())
        .collect();
    candidates
        .sort_by_key(|(_, take)| (std::cmp::Reverse(take.rating.min(5)), take.start.abs_diff(clip.start), take.end().abs_diff(clip.end()), take.id));
    candidates
}

pub(super) fn replace(engine: &mut Engine, params: &Value) -> Result<Value> {
    let target = clip_id(params, COMMAND)?;
    let take = params.get("take").and_then(Value::as_u64).map(ClipId).ok_or_else(|| bad(COMMAND, "`take` required"))?;
    let session = engine.session();
    let (track, clip) = session.find_clip(target).ok_or_else(|| bad(COMMAND, "target clip is unavailable"))?;
    let (_, alternate) = matching_playlist_takes(session, target)
        .into_iter()
        .find(|(_, candidate)| candidate.id == take)
        .ok_or_else(|| bad(COMMAND, "the alternate take must cover the unlocked edit"))?;
    let mut replacement = crate::edit::clip_slice_with_fades(alternate, clip.range(), crate::edit::TimeCtx::of(session))
        .ok_or_else(|| bad(COMMAND, "the alternate take does not cover the edit"))?;
    let session = engine.session_mut();
    replacement.id = session.new_clip_id();
    let replacement_id = replacement.id;
    let active = session.track_mut(track).and_then(|track| track.playlist_mut()).ok_or_else(|| bad(COMMAND, "target playlist is unavailable"))?;
    let clip = active.clips.iter_mut().find(|clip| clip.id == target).ok_or_else(|| bad(COMMAND, "target clip is unavailable"))?;
    *clip = replacement;
    for selected in &mut session.edit.selected_clips {
        if *selected == target {
            *selected = replacement_id;
        }
    }
    Ok(json!({"clip": replacement_id}))
}

/// Split the selected active clips at the insertion, and every alternate take on the same tracks
/// that covers that point, as one undo step.
pub(super) fn split_matching(engine: &mut Engine, params: &Value) -> Result<Value> {
    let before = engine.session_arc();
    let at = position_param(engine, "track.split_matching_takes", params, "at")?.unwrap_or(engine.session().edit.selection.start);
    let mut targets: Vec<ClipId> = match params.get("clips").and_then(Value::as_array) {
        Some(clips) => clips.iter().filter_map(|id| id.as_u64().map(ClipId)).collect(),
        None => engine.session().edit.selected_clips.to_vec(),
    };
    if targets.is_empty() {
        return Err(bad("track.split_matching_takes", "select a clip or pass `clips`"));
    }
    targets.sort_unstable();
    targets.dedup();
    let mut split = Vec::new();
    for target in targets {
        let Some((track_id, active)) = engine.session().find_clip(target) else { continue };
        if !active.is_audio() || at <= active.start || at >= active.end() {
            continue;
        }
        let Some(track) = engine.session().track(track_id) else { continue };
        let content = discriminant(&active.content);
        let active_range = active.range();
        let playlists: Vec<(usize, Vec<Clip>)> = track
            .playlists
            .iter()
            .enumerate()
            .map(|(index, playlist)| {
                let clips: Vec<Clip> = playlist
                    .clips
                    .iter()
                    .filter(|clip| {
                        discriminant(&clip.content) == content
                            && clip.start <= active_range.start
                            && clip.end() >= active_range.end
                            && clip.start < at
                            && at < clip.end()
                    })
                    .cloned()
                    .collect();
                (index, clips)
            })
            .filter(|(_, clips)| !clips.is_empty())
            .collect();
        let session = engine.session_mut();
        for (index, clips) in playlists {
            for clip in clips {
                let left_id = clip.id;
                let right_id = session.new_clip_id();
                let split_at = crate::edit::split_clip(&clip, at, right_id, crate::edit::TimeCtx::of(session));
                let Some((left, right)) = split_at else { continue };
                let Some(playlist) = session.track_mut(track_id).and_then(|track| track.playlists.get_mut(index)) else { continue };
                if let Some(slot) = playlist.clips.iter_mut().find(|candidate| candidate.id == left_id) {
                    *slot = left;
                }
                playlist.clips.push(right);
                playlist.clips.sort_by_key(|clip| (clip.start, clip.id));
                split.push(json!({"playlist": index, "clip": right_id}));
            }
        }
    }
    if split.is_empty() {
        return Ok(json!({"split": []}));
    }
    engine.push_undo("Split Matching Takes", before);
    Ok(json!({"at": at, "split": split}))
}

/// Copy every alternate take that covers the selected clip into its own aligned playlist.
pub(super) fn expand_matches(engine: &mut Engine, params: &Value) -> Result<Value> {
    let target = params.get("clip").and_then(Value::as_u64).map(ClipId).or_else(|| engine.session().edit.selected_clips.first().copied());
    let target = target.ok_or_else(|| bad("track.expand_matching_takes", "select a clip or pass `clip`"))?;
    let before = engine.session_arc();
    let session = engine.session();
    let Some((track_id, _)) = session.find_clip(target) else { return Err(bad("track.expand_matching_takes", "target clip is unavailable")) };
    let matches: Vec<(String, Clip)> =
        matching_playlist_takes(session, target).into_iter().map(|(name, clip)| (name.to_string(), clip.clone())).collect();
    if matches.is_empty() {
        return Err(bad("track.expand_matching_takes", "no alternate take covers the selected clip"));
    }
    let mut expanded = Vec::new();
    let session = engine.session_mut();
    for (name, take) in matches {
        let id = session.new_clip_id();
        let range = Range::new(take.start, take.end());
        let mut clip = take;
        clip.id = id;
        let playlist_name = format!("{name} match");
        let playlist = Playlist { name: playlist_name, clips: vec![clip] };
        let Some(track) = session.track_mut(track_id) else { break };
        track.playlists.push(playlist);
        let index = track.playlists.len() - 1;
        expanded.push(json!({"playlist": index, "clip": id, "range": range}));
    }
    engine.push_undo("Expand Matching Takes", before);
    Ok(json!({"takes": expanded}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, SourceId, TrackKind};

    fn setup() -> (Engine, ClipId) {
        let mut engine = Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let active = Clip::audio(engine.session_mut().new_clip_id(), "Take", SourceId(1), 0, 1_000, 1_000);
        let active_id = active.id;
        let s = engine.session_mut();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(active);
        let mut alternate = Playlist::new("Take 2");
        alternate.clips.push(Clip::audio(s.new_clip_id(), "Take 2", SourceId(2), 250, 900, 1_400));
        // Covers the split point but not the selected take's whole range.
        alternate.clips.push(Clip::audio(s.new_clip_id(), "Unrelated", SourceId(3), 0, 500, 1_200));
        s.track_mut(track).unwrap().playlists.push(alternate);
        let mut second = Playlist::new("Take 3");
        second.clips.push(Clip::audio(s.new_clip_id(), "Take 3", SourceId(4), 100, 900, 1_400));
        s.track_mut(track).unwrap().playlists.push(second);
        s.edit.selected_clips.push(active_id);
        s.edit.selection = Range::new(1_500, 1_500);
        (engine, active_id)
    }

    #[test]
    fn splitting_matching_takes_splits_every_covering_alternate_as_one_undo() {
        let (mut engine, active) = setup();
        let before = engine.session().track_by_name("Dialogue").unwrap().playlists.clone();
        let report = engine.execute("track.split_matching_takes", &json!({})).unwrap();
        assert_eq!(report["split"].as_array().unwrap().len(), 3);
        let track = engine.session().track_by_name("Dialogue").unwrap();
        assert_eq!(track.playlists[track.active_playlist].clips.len(), 2);
        assert_eq!(track.playlists[1].clips.len(), 3, "the matching alternate splits, the shorter unrelated clip stays whole");
        assert!(track.playlists[1].clips.iter().any(|clip| clip.name == "Unrelated" && clip.start == 500 && clip.end() == 1_700));
        assert_eq!(track.playlists[2].clips.len(), 2, "the second alternate take splits at the same point");
        assert!(engine.undo());
        assert_eq!(engine.session().track_by_name("Dialogue").unwrap().playlists, before);
        assert!(engine.session().find_clip(active).is_some());
    }

    #[test]
    fn expanding_matching_takes_adds_aligned_playlists_and_one_undo_removes_them() {
        let (mut engine, _) = setup();
        let playlists = engine.session().track_by_name("Dialogue").unwrap().playlists.len();
        let report = engine.execute("track.expand_matching_takes", &json!({})).unwrap();
        assert_eq!(report["takes"].as_array().unwrap().len(), 2);
        let track = engine.session().track_by_name("Dialogue").unwrap();
        assert_eq!(track.playlists.len(), playlists + 2);
        assert_eq!((track.playlists[playlists].clips[0].start, track.playlists[playlists].clips[0].end()), (900, 2_300));
        assert_eq!((track.playlists[playlists + 1].clips[0].start, track.playlists[playlists + 1].clips[0].end()), (900, 2_300));
        assert_eq!(track.playlists[playlists].clips[0].source_offset(), 250, "the expanded phone keeps its source handle");
        assert_eq!(track.playlists[playlists + 1].clips[0].source_offset(), 100, "the second match keeps its own source handle");
        assert!(engine.undo());
        assert_eq!(engine.session().track_by_name("Dialogue").unwrap().playlists.len(), playlists);
    }
}
