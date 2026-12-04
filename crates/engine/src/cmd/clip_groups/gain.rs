//! Edit continuous clip-group gain without rewriting any of its member clips.
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{ClipId, clip_group};
use soundcraft_time::Samples;
use std::collections::BTreeSet;

const COMMAND: &str = "clip.group_gain";

#[derive(Debug, Clone)]
pub struct ClipGroupGain {
    pub clip: ClipId,
    pub length: Samples,
    pub points: Vec<(Samples, f32)>,
}

fn target(e: &Engine, p: &Value) -> Option<(u64, ClipId)> {
    let s = e.session();
    let ids = cmd::clip_ids_param(e, p);
    let groups: BTreeSet<_> = ids.iter().filter_map(|id| s.find_clip(*id)?.1.group).map(|leaf| clip_group::root(&s.edit, leaf)).collect();
    if groups.len() != 1 {
        return None;
    }
    let group = *groups.first()?;
    let clip = s.tracks.iter().flat_map(|track| track.clips()).find(|clip| clip.is_audio() && clip_group::contains(&s.edit, clip, group))?;
    Some((group, clip.id))
}

pub(crate) fn available(e: &Engine) -> std::result::Result<(), String> {
    target(e, &Value::Null).map(|_| ()).ok_or_else(|| "select one clip group containing audio".to_owned())
}

pub fn selected(e: &Engine) -> Option<ClipGroupGain> {
    let (group, clip) = target(e, &Value::Null)?;
    let length = super::composite_span(e.session(), group)?.len();
    let points = clip_group::gain_envelope(e.session(), group).map_or_else(Vec::new, |envelope| envelope.points().collect());
    Some(ClipGroupGain { clip, length, points })
}

pub(crate) fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    let (group, _) = target(e, p).ok_or_else(|| cmd::bad(COMMAND, "select one clip group containing audio"))?;
    let span = super::composite_span(e.session(), group).ok_or_else(|| cmd::bad(COMMAND, "the selected group has no edit range"))?;
    let material = clip_group::material_span(e.session(), group).ok_or_else(|| cmd::bad(COMMAND, "the selected group has no material"))?;
    let mut points: Vec<(Samples, f32)> =
        serde_json::from_value(p.get("points").cloned().ok_or_else(|| cmd::bad(COMMAND, "enter points as [sample offset, gain dB] pairs"))?)
            .map_err(|_| cmd::bad(COMMAND, "enter points as [sample offset, gain dB] pairs"))?;
    if points.is_empty() || points.iter().any(|(at, db)| !(0..=span.len()).contains(at) || !db.is_finite() || !(-144.0..=36.0).contains(db)) {
        return Err(cmd::bad(COMMAND, "place points inside the group and use gains from −144 to +36 dB"));
    }
    points.sort_unstable_by_key(|(at, _)| *at);
    if points.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(cmd::bad(COMMAND, "each group gain point needs a different offset"));
    }
    clip_group::set_gain(&mut e.session_mut().edit, group, span.start - material.start, &points);
    Ok(json!({"group": group, "points": points}))
}

pub(crate) fn clear(e: &mut Engine, p: &Value) -> Result<Value> {
    let (group, _) = target(e, p).ok_or_else(|| cmd::bad(COMMAND, "select one clip group containing audio"))?;
    clip_group::set_gain(&mut e.session_mut().edit, group, 0, &[]);
    Ok(json!({"group": group, "points": []}))
}
