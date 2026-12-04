//! A group trim masks its original clip edits, so re-extending can restore the actual media and notes.
use super::{Hierarchy, bounds, enclosing, track_members};
use crate::{Engine, Result, cmd, edit};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, SourceId, TrackId};
use soundcraft_time::Range;
use std::collections::{BTreeSet, HashSet};

pub(super) const PREFIX: &str = "clip.group_trim.";
const COMMAND: &str = "clip.trim_group";

#[derive(Serialize, Deserialize)]
struct Trim {
    outer: Range,
    visible: Range,
    clips: Vec<(TrackId, Clip)>,
}

fn record(group: u64) -> String {
    format!("{PREFIX}{group}=")
}

fn saved(s: &Session, group: u64) -> Option<Trim> {
    let record = record(group);
    serde_json::from_str(s.edit.flags.range(record.clone()..).next()?.strip_prefix(&record)?).ok()
}

pub(super) fn clear(s: &mut Session, group: u64) {
    let record = record(group);
    if let Some(value) = s.edit.flags.range(record.clone()..).next().filter(|flag| flag.starts_with(&record)).cloned() {
        s.edit.flags.remove(&value);
    }
}

pub(crate) fn retained_sources(s: &Session) -> impl Iterator<Item = SourceId> + '_ {
    s.edit
        .flags
        .range(PREFIX.to_owned()..)
        .map_while(|flag| flag.strip_prefix(PREFIX))
        .filter_map(|entry| serde_json::from_str::<Trim>(entry.split_once('=')?.1).ok())
        .flat_map(|edit| edit.clips.into_iter().filter_map(|(_, clip)| clip.source()))
}

pub(super) fn visible_span(s: &Session, group: u64, anchor: ClipId) -> Option<Range> {
    let state = saved(s, group)?;
    let original = state.clips.iter().find(|(_, clip)| clip.id == anchor)?;
    let (_, actual) = s.find_clip(anchor)?;
    Some(state.visible.shifted(actual.start.saturating_sub(original.1.start.max(state.visible.start))))
}

pub(super) fn has_saved(s: &Session, group: u64) -> bool {
    let prefix = record(group);
    s.edit.flags.range(prefix.clone()..).next().is_some_and(|record| record.starts_with(&prefix))
}

pub fn is_member(s: &Session, id: ClipId) -> bool {
    s.find_clip(id).is_some_and(|(_, clip)| clip.group.is_some() && !edit::locked(clip))
}

pub(crate) fn apply(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = cmd::clip_id(p, COMMAND)?;
    let to = cmd::position_param(e, COMMAND, p, "to")?.ok_or_else(|| cmd::bad(COMMAND, "enter the new group edge"))?;
    let start = match p.get("edge").and_then(Value::as_str) {
        Some("start") => true,
        Some("end") => false,
        _ => return Err(cmd::bad(COMMAND, "choose the start or end edge")),
    };
    let s = e.session();
    let hierarchy = Hierarchy::read(s);
    let leaf = s.find_clip(id).and_then(|(_, clip)| clip.group).ok_or_else(|| cmd::bad(COMMAND, "choose a clip in a group"))?;
    let group = hierarchy.root(leaf);
    let mut state = match saved(s, group) {
        Some(mut state) => {
            state.align(s, id)?;
            state
        }
        None => Trim::capture(s, &hierarchy, group)?,
    };
    let first = state.outer.start.max(0);
    let last = state.outer.end.min(cmd::MAX_POSITION);
    if first >= last {
        return Err(cmd::bad(COMMAND, "the saved group is outside the playable timeline"));
    }
    let to = to.clamp(first, last);
    let next =
        if start { Range::new(to.min(state.visible.end), state.visible.end) } else { Range::new(state.visible.start, to.max(state.visible.start)) };
    if next == state.visible {
        return Ok(json!({"group": group, "start": next.start, "end": next.end}));
    }
    let parts = state.trimmed(s, next)?;
    state.visible = next;
    store(e.session_mut(), group, state, parts)?;
    Ok(json!({"group": group, "start": next.start, "end": next.end}))
}

impl Trim {
    fn capture(s: &Session, tree: &Hierarchy, group: u64) -> Result<Self> {
        let groups = BTreeSet::from([group]);
        let clips: Vec<_> = track_members(s, tree, &groups).map(|(track, clip)| (track, clip.clone())).collect();
        let child_groups: BTreeSet<_> = clips.iter().filter_map(|(_, clip)| clip.group).flat_map(|leaf| tree.lineage(leaf)).collect();
        let ranges = child_groups.into_iter().filter_map(|child| bounds(s, tree, child));
        let outer = enclosing(clips.iter().map(|(_, clip)| clip.range()).chain(ranges))
            .ok_or_else(|| cmd::bad(COMMAND, "the group has no editable material"))?;
        Ok(Self { outer, visible: outer, clips })
    }

    fn align(&mut self, s: &Session, id: ClipId) -> Result<()> {
        let anchor =
            self.clips.iter().find(|(_, clip)| clip.id == id).ok_or_else(|| cmd::bad(COMMAND, "the group trim no longer matches this clip"))?;
        let (actual_track, actual) = s.find_clip(id).ok_or_else(|| cmd::bad(COMMAND, "the group clip is unavailable"))?;
        let by = actual.start.saturating_sub(anchor.1.start.max(self.visible.start));
        let shift = TrackShift::new(s, anchor.0, actual_track)?;
        for (track, original) in &mut self.clips {
            *track = shift.track(s, *track)?;
            if let Some(expected) = original.range().intersect(&self.visible) {
                let (observed_track, observed) =
                    s.find_clip(original.id).ok_or_else(|| cmd::bad(COMMAND, "restore the edited group members before extending this trim"))?;
                if observed_track != *track || observed.range() != expected.shifted(by) {
                    return Err(cmd::bad(COMMAND, "restore the edited group members before extending this trim"));
                }
                original.name.clone_from(&observed.name);
                original.gain_db = observed.gain_db;
                original.muted = observed.muted;
                original.time_locked = observed.time_locked;
                original.edit_locked = observed.edit_locked;
            }
            original.start = original.start.saturating_add(by);
        }
        self.outer = self.outer.shifted(by);
        self.visible = self.visible.shifted(by);
        Ok(())
    }

    fn trimmed(&self, s: &Session, target: Range) -> Result<Vec<(TrackId, Clip)>> {
        if self.clips.iter().any(|(_, clip)| edit::locked(clip)) {
            return Err(cmd::bad(COMMAND, "unlock the group members before trimming"));
        }
        let time = edit::TimeCtx::of(s);
        let ids: HashSet<_> = self.clips.iter().map(|(_, clip)| clip.id).collect();
        let parts: Vec<_> =
            self.clips.iter().filter_map(|(track, clip)| edit::clip_slice_with_fades(clip, target, time).map(|part| (*track, part))).collect();
        if parts.is_empty() {
            return Err(cmd::bad(COMMAND, "leave some group material visible so its edges remain editable"));
        }
        for (track, part) in &parts {
            let lane =
                s.track(*track).and_then(|track| track.playlist()).ok_or_else(|| cmd::bad(COMMAND, "restore the group track before extending it"))?;
            if lane.clips.iter().filter(|clip| !ids.contains(&clip.id)).any(|clip| {
                clip.range().intersect(&part.range()).is_some_and(|shared| shared.start < self.visible.start || shared.end > self.visible.end)
            }) {
                return Err(cmd::bad(COMMAND, "move neighboring clips before extending the group into them"));
            }
        }
        Ok(parts)
    }
}

struct TrackShift {
    rows: Vec<TrackId>,
    by: isize,
}

impl TrackShift {
    fn new(s: &Session, from: TrackId, to: TrackId) -> Result<Self> {
        let rows: Vec<_> = s.tracks.iter().map(|track| track.id).collect();
        let from =
            rows.iter().position(|id| *id == from).ok_or_else(|| cmd::bad(COMMAND, "restore the group's original track before extending it"))?;
        let to = rows.iter().position(|id| *id == to).ok_or_else(|| cmd::bad(COMMAND, "the group destination is unavailable"))?;
        Ok(Self { rows, by: to as isize - from as isize })
    }

    fn track(&self, s: &Session, from: TrackId) -> Result<TrackId> {
        let map = || {
            let original = s.track(from)?;
            let index = self.rows.iter().position(|id| *id == from)?.checked_add_signed(self.by)?;
            let proposed = s.track(*self.rows.get(index)?)?;
            (proposed.kind == original.kind || proposed.kind.is_midi() && original.kind.is_midi()).then_some(proposed.id)
        };
        map().ok_or_else(|| cmd::bad(COMMAND, "restore a compatible track layout before extending this group"))
    }
}

fn store(s: &mut Session, group: u64, state: Trim, visible: Vec<(TrackId, Clip)>) -> Result<()> {
    let ids: HashSet<_> = state.clips.iter().map(|(_, clip)| clip.id).collect();
    let mut tracks: BTreeSet<_> = visible.iter().map(|(track, _)| *track).collect();
    tracks.extend(state.clips.iter().map(|(track, _)| *track));
    let selected = visible.iter().map(|(_, clip)| clip.id).collect();
    let record = if state.visible != state.outer {
        let data = serde_json::to_string(&state).map_err(|err| cmd::bad(COMMAND, err.to_string()))?;
        Some(record(group) + &data)
    } else {
        None
    };
    clear(s, group);
    s.edit.flags.extend(record);
    for track in &tracks {
        if let Some(playlist) = s.track_mut(*track).and_then(|track| track.playlist_mut()) {
            playlist.clips.retain(|clip| !ids.contains(&clip.id));
        }
    }
    for (track, clip) in visible {
        if let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut()) {
            playlist.clips.push(clip);
            playlist.sort();
        }
    }
    s.edit.selected_clips = selected;
    s.edit.selected_tracks = tracks.into_iter().collect();
    s.edit.selection = state.visible;
    if s.edit.link_timeline_edit {
        s.edit.timeline_selection = state.visible;
    }
    Ok(())
}
