use crate::cmd::{bad, clip_id};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session};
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
