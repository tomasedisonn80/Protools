//! Horizontal nudging of clip gain breakpoints selected in Clip Gain lanes.
use crate::{Engine, Result, cmd, edit};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session};
use soundcraft_time::{Range, Samples};
use std::ops::Range as Indices;

const COMMAND: &str = "edit.nudge";

pub(super) fn lane_active(s: &Session, p: &Value) -> bool {
    p.get("clip").is_none()
        && p.get("clips").is_none()
        && s.tracks.iter().any(|track| track.view == "clip_gain" && s.edit.selected_tracks.contains(&track.id))
}

/// A half-open edit range selects every breakpoint it covers. An insertion point can select one.
pub fn point_selected(range: Range, at: Samples) -> bool {
    if range.is_empty() { at == range.start } else { range.contains(at) }
}

pub(super) fn nudge(e: &mut Engine, by: Samples) -> Result<Value> {
    let s = e.session();
    let range = s.edit.selection;
    let edits = s
        .tracks
        .iter()
        .filter(|track| track.view == "clip_gain" && s.edit.selected_tracks.contains(&track.id))
        .flat_map(|track| track.clips().iter().filter(|clip| clip.is_audio()))
        .filter_map(|clip| plan(clip, range, by).transpose())
        .collect::<Result<Vec<_>>>()?;
    let count = edits.iter().map(|(_, indices)| indices.len()).sum::<usize>();
    if count == 0 {
        return Err(cmd::bad(COMMAND, "select gain breakpoints in the Clip Gain lane"));
    }
    if by != 0 {
        let s = e.session_mut();
        for (id, points) in edits {
            let clip = s.find_clip_mut(id).ok_or_else(|| cmd::bad(COMMAND, "a selected gain clip is unavailable"))?;
            for (at, _) in &mut clip.gain_env[points] {
                *at += by;
            }
        }
        super::tab::set_selection(s, range.shifted(by));
    }
    Ok(json!({"moved": 0, "points": count, "by": by}))
}

fn plan(clip: &Clip, range: Range, by: Samples) -> Result<Option<(ClipId, Indices<usize>)>> {
    let env = &clip.gain_env;
    let first = env.partition_point(|(at, _)| clip.start.saturating_add(*at) < range.start);
    let last = first + env[first..].partition_point(|(at, _)| point_selected(range, clip.start.saturating_add(*at)));
    if first == last {
        return Ok(None);
    }
    if edit::locked(clip) {
        return Err(cmd::bad(COMMAND, "unlock the clips containing the selected gain breakpoints"));
    }
    let earliest = first.checked_sub(1).map_or(0, |previous| env[previous].0.saturating_add(1));
    let latest = env.get(last).map_or(clip.length, |(time, _)| time.saturating_sub(1));
    if env[first].0.saturating_add(by) < earliest || env[last - 1].0.saturating_add(by) > latest {
        return Err(cmd::bad(COMMAND, "the nudge would cross a clip edge or an unselected gain breakpoint"));
    }
    Ok(Some((clip.id, first..last)))
}
