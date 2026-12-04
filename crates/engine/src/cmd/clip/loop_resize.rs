//! Resize a contiguous loop by extending or trimming its outer repeated period.

use super::{MAX_LOOPS, loop_fades};
use crate::{Engine, Result, cmd, edit};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, SourceId, TrackId};
use soundcraft_time::{MAX_POSITION, Range, Samples};

const COMMAND: &str = "clip.resize_loop";
const PERIOD: &str = "clip.set_loop_period";

/// A trimmed first repetition no longer carries the whole period. Retain it independently so the
/// loop can be extended again after reopening.
#[derive(Serialize, Deserialize)]
struct Definition {
    unit: Clip,
    head_skip: Samples,
    fade: Option<loop_fades::Settings>,
}

fn prefix(id: ClipId) -> String {
    format!("clip.loop_definition.{}=", id.0)
}

fn saved(s: &Session, id: ClipId) -> Option<Definition> {
    let prefix = prefix(id);
    serde_json::from_str(s.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?).ok()
}

fn clear(s: &mut Session, id: ClipId) {
    let prefix = prefix(id);
    if let Some(record) = s.edit.flags.range(prefix.clone()..).next().filter(|record| record.starts_with(&prefix)).cloned() {
        s.edit.flags.remove(&record);
    }
}

fn store(s: &mut Session, id: ClipId, definition: Definition) -> Result<()> {
    let encoded = serde_json::to_string(&definition).map_err(|err| cmd::bad(COMMAND, err.to_string()))?;
    clear(s, id);
    s.edit.flags.insert(prefix(id) + &encoded);
    Ok(())
}

pub(super) fn remember(s: &mut Session, clip: &Clip, fade: Option<loop_fades::Settings>) -> Result<()> {
    store(s, clip.id, Definition { unit: clip.clone(), head_skip: 0, fade })
}

pub(crate) fn convert_copy_rate(session: &mut Session, scale: crate::io::copy_rate::CopyRate) -> Result<()> {
    let ids: Vec<_> = session
        .edit
        .flags
        .iter()
        .filter_map(|flag| {
            let (id, _) = flag.strip_prefix("clip.loop_definition.")?.split_once('=')?;
            Some(ClipId(id.parse().ok()?))
        })
        .collect();
    for id in ids {
        let mut definition = saved(session, id).ok_or_else(|| cmd::bad("session.save_copy", "a saved loop definition cannot be converted"))?;
        scale.clip(&mut definition.unit)?;
        definition.head_skip = scale.at(definition.head_skip)?.min(definition.unit.length - 1);
        if let Some(fade) = &mut definition.fade {
            fade.convert_copy_rate(scale)?;
        }
        store(session, id, definition)?;
    }
    Ok(())
}

pub(crate) fn original(s: &Session, id: ClipId) -> Option<SourceId> {
    saved(s, id)?.unit.source()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Start,
    End,
}

fn edge(s: &Session, id: ClipId, side: Edge) -> Option<(TrackId, Range)> {
    let (track, clip) = s.find_clip(id)?;
    let group = clip.loop_id?;
    let members = s.track(track)?.clips().iter().filter(|candidate| candidate.id != id && candidate.loop_id == Some(group));
    let connected = match side {
        Edge::Start => members.clone().any(|member| member.end() == clip.start),
        Edge::End => members.clone().any(|member| member.start == clip.end()),
    };
    (!connected && !edit::locked(clip)).then_some((track, clip.range()))
}

/// Whether a Trim gesture on this side addresses the outer edge of a tagged loop.
pub fn is_loop_resize_edge(s: &Session, id: ClipId, start: bool) -> bool {
    edge(s, id, if start { Edge::Start } else { Edge::End }).is_some()
}

struct Loop<'a> {
    track: TrackId,
    members: Vec<&'a Clip>,
    original: Range,
    definition: Definition,
}

/// The active playlist can contain separated pieces with a shared historical loop ID.
fn connected_loop(s: &Session, id: ClipId) -> Option<(TrackId, Vec<&Clip>)> {
    let (track, selected) = s.find_clip(id)?;
    let group_id = selected.loop_id?;
    let mut group: Vec<_> = s.track(track)?.clips().iter().filter(|clip| clip.loop_id == Some(group_id)).collect();
    group.sort_by_key(|member| (member.start, member.id));
    let index = group.iter().position(|member| member.id == id)?;
    let first = group[..=index].windows(2).rposition(|pair| pair[0].end() != pair[1].start).map_or(0, |at| at + 1);
    let end = group[index..].windows(2).position(|pair| pair[0].end() != pair[1].start).map_or(group.len(), |at| index + at + 1);
    Some((track, group[first..end].to_vec()))
}

/// Expand a grab to the connected loop, keeping the original grab first for track offsets.
pub fn loop_move_clips(s: &Session, ids: &[ClipId]) -> Result<Vec<ClipId>> {
    let mut seen = std::collections::HashSet::new();
    let mut clips = Vec::with_capacity(ids.len());
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        clips.push(id);
        if let Some((_, members)) = connected_loop(s, id).filter(|(_, members)| members.len() > 1) {
            if members.iter().any(|member| edit::locked(member)) {
                return Err(cmd::bad("edit.move_clips", "unlock the loop repetitions before moving the loop"));
            }
            clips.extend(members.into_iter().map(|member| member.id).filter(|id| seen.insert(*id)));
        }
    }
    Ok(clips)
}

impl<'a> Loop<'a> {
    fn view(s: &'a Session, id: ClipId, command: &str) -> Result<Self> {
        let (track, members) = connected_loop(s, id).ok_or_else(|| cmd::bad(command, "the loop clip is unavailable"))?;
        let first = members[0];
        let last = members[members.len() - 1];
        let definition = saved(s, first.id).unwrap_or_else(|| Definition { unit: first.clone(), head_skip: 0, fade: None });
        if members.iter().any(|clip| edit::locked(clip)) {
            return Err(cmd::bad(command, "unlock the loop repeats before editing the loop"));
        }
        if definition.unit.length < 1 || !(0..definition.unit.length).contains(&definition.head_skip) {
            return Err(cmd::bad(command, "the saved loop period is invalid"));
        }
        let original = Range::new(first.start, last.end());
        let base = original.start - definition.head_skip;
        let period = definition.unit.length;
        for (i, member) in members.iter().enumerate() {
            let start = base.saturating_add((i as Samples).saturating_mul(period));
            let end = start.saturating_add(period);
            if member.start != start.max(original.start) || member.end() != end.min(original.end) {
                return Err(cmd::bad(command, "restore the edited repetitions to their loop period before changing the loop"));
            }
        }
        Ok(Self { track, members, original, definition })
    }

    fn plan(&self, s: &Session, target: Samples, side: Edge) -> Result<ResizePlan> {
        let range = match side {
            Edge::Start => Range { start: target, end: self.original.end },
            Edge::End => Range { start: self.original.start, end: target },
        };
        if range.start < 0 || range.end > MAX_POSITION || range.start >= range.end {
            return Err(cmd::bad(COMMAND, "the resized loop must have a positive length on the timeline"));
        }
        let crosses_other_clip = s.track(self.track).is_some_and(|track| {
            track.clips().iter().any(|neighbor| {
                !self.members.iter().any(|c| c.id == neighbor.id)
                    && neighbor.range().intersect(&range).is_some_and(|shared| shared.start < self.original.start || shared.end > self.original.end)
            })
        });
        if crosses_other_clip {
            return Err(cmd::bad(COMMAND, "move neighboring clips before extending the loop into them"));
        }
        let base = self.original.start - self.definition.head_skip;
        let period = self.definition.unit.length;
        let first = (range.start - base).div_euclid(period);
        let last = (range.end - 1 - base).div_euclid(period);
        if last - first > MAX_LOOPS {
            return Err(cmd::bad(COMMAND, format!("a loop can have at most {MAX_LOOPS} repetitions after its first clip")));
        }
        let slots = (first..=last)
            .map(|index| {
                let start = base + index * period;
                let slot = Range::new(start, start + period);
                (slot, Range::new(slot.start.max(range.start), slot.end.min(range.end)))
            })
            .collect();
        Ok(ResizePlan { range, slots, head_skip: (range.start - base).rem_euclid(period) })
    }
}

struct ResizePlan {
    range: Range,
    slots: Vec<(Range, Range)>,
    head_skip: Samples,
}

fn prepare_members(s: &mut Session, plan: &ResizePlan, existing: &[Clip], definition: &Definition, keep_period: bool) -> Result<Vec<Clip>> {
    let reusable = |visible: &Range| existing.iter().find(|clip| keep_period && clip.range().intersect(visible) == Some(*visible));
    let fresh: Vec<_> = plan.slots.iter().enumerate().filter(|(_, (_, visible))| reusable(visible).is_none()).map(|(index, _)| index).collect();
    let last = plan.slots.len() - 1;
    let faded = if let Some(settings) = definition.fade
        && fresh.iter().any(|index| *index > 0)
    {
        let period = definition.unit.length;
        let last_len = plan.slots[last].1.len();
        let render_full = fresh.iter().any(|&index| index > 0 && index < last);
        Some(settings.sources(s, &definition.unit, if render_full { 2 } else { 1 }, if fresh.contains(&last) { last_len } else { period })?)
    } else {
        None
    };

    let mut resized = Vec::with_capacity(plan.slots.len());
    let mut used = std::collections::HashSet::new();
    for (index, &(slot, visible)) in plan.slots.iter().enumerate() {
        if let Some(existing) = reusable(&visible) {
            let part = fit(s, existing, visible)?;
            used.insert(part.id);
            resized.push(part);
            continue;
        }
        let mut unit = definition.unit.clone();
        unit.start = slot.start;
        if index > 0 {
            if let Some(faded) = &faded {
                faded.apply(&mut unit, index == last);
            } else if keep_period
                && definition.fade.is_none()
                && let Some(old) = existing.iter().find(|clip| loop_fades::is_faded_copy(s, &unit, clip))
            {
                // Legacy loops retained their blended PCM without the original fade settings.
                unit.content = old.content.clone();
            }
        }
        let mut part = fit(s, &unit, visible)?;
        part.id = if let Some(old) = existing.iter().find(|clip| clip.range().overlaps(&slot) && !used.contains(&clip.id)) {
            used.insert(old.id);
            old.id
        } else {
            s.new_clip_id()
        };
        resized.push(part);
    }
    Ok(resized)
}

fn fit(s: &Session, clip: &Clip, visible: Range) -> Result<Clip> {
    let mut part = edit::clip_intersection(clip, visible, edit::TimeCtx::of(s)).ok_or_else(|| cmd::bad(COMMAND, "the loop period is unavailable"))?;
    part.fade_in = clip.fade_in;
    part.fade_out = clip.fade_out;
    part.clamp_fades();
    Ok(part)
}

pub(super) fn resize(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = cmd::clip_id(p, COMMAND)?;
    let side = match p.get("edge").and_then(Value::as_str) {
        Some("start") => Edge::Start,
        Some("end") => Edge::End,
        _ => return Err(cmd::bad(COMMAND, "choose the start or end edge")),
    };
    let target = cmd::position_param(e, COMMAND, p, "to")?.ok_or_else(|| cmd::bad(COMMAND, "enter the new loop boundary"))?;
    let s = e.session_arc();
    edge(&s, id, side).ok_or_else(|| cmd::bad(COMMAND, "choose an unlocked outer loop edge"))?;
    let clip_loop = Loop::view(&s, id, COMMAND)?;
    let plan = clip_loop.plan(&s, target, side)?;
    if plan.range == clip_loop.original {
        return Ok(json!({"start": plan.range.start, "end": plan.range.end, "repetitions": clip_loop.members.len()}));
    }
    commit_plan(e, clip_loop, plan, true)
}

/// The end of the first full repetition, where a Trim gesture can change the period.
pub fn is_loop_period_edge(s: &Session, id: ClipId) -> bool {
    let Some((_, members)) = connected_loop(s, id) else { return false };
    let Some(first) = members.first() else { return false };
    first.id == id && !edit::locked(first) && members.len() > 1 && saved(s, id).is_none_or(|definition| definition.head_skip == 0)
}

pub(super) fn set_period(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = cmd::clip_id(p, PERIOD)?;
    let to = cmd::position_param(e, PERIOD, p, "to")?.ok_or_else(|| cmd::bad(PERIOD, "enter the new end of the first repetition"))?;
    let s = e.session_arc();
    if !is_loop_period_edge(&s, id) {
        return Err(cmd::bad(PERIOD, "choose the inner end of the first full loop repetition"));
    }
    let mut clip_loop = Loop::view(&s, id, PERIOD)?;
    let unit = clip_loop.members[0];
    let period = to.saturating_sub(unit.start);
    if period < 1 || period > clip_loop.original.len() {
        return Err(cmd::bad(PERIOD, "the new period must fit within the outer loop span"));
    }
    if period == clip_loop.definition.unit.length {
        return Ok(
            json!({"start": clip_loop.original.start, "end": clip_loop.original.end, "period": period, "repetitions": clip_loop.members.len()}),
        );
    }
    if clip_loop.definition.fade.is_none()
        && clip_loop.members.iter().filter_map(|clip| clip.source()).any(|source| super::loop_fades::loop_fade_original(&s, source).is_some())
    {
        return Err(cmd::bad(PERIOD, "recreate the legacy loop with its crossfade settings before changing its period"));
    }
    check_unit_source(&s, unit, period)?;
    clip_loop.definition.unit = unit.clone();
    clip_loop.definition.unit.trim_end_to(to);
    let plan = clip_loop.plan(&s, clip_loop.original.end, Edge::End)?;
    commit_plan(e, clip_loop, plan, false)
}

fn check_unit_source(s: &Session, clip: &Clip, period: Samples) -> Result<()> {
    if let Some(source) = clip.source().filter(|_| clip.is_audio()) {
        let audio = s.pool.get(source).ok_or_else(|| cmd::bad(PERIOD, "the audio for the loop unit is unavailable"))?;
        let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
        let last = clip.source_offset() as f64 + (period - 1) as f64 / stretch;
        if last >= audio.frames() as f64 {
            return Err(cmd::bad(PERIOD, "the first repetition has insufficient audio to reach the new period"));
        }
    }
    Ok(())
}

fn commit_plan(e: &mut Engine, clip_loop: Loop<'_>, plan: ResizePlan, keep_period: bool) -> Result<Value> {
    let track = clip_loop.track;
    let mut definition = clip_loop.definition;
    let existing: Vec<_> = clip_loop.members.into_iter().cloned().collect();
    let removed: std::collections::HashSet<_> = existing.iter().map(|clip| clip.id).collect();

    let s = e.session_mut();
    let resized = prepare_members(s, &plan, &existing, &definition, keep_period)?;
    let ids: Vec<_> = resized.iter().map(|clip| clip.id).collect();
    definition.head_skip = plan.head_skip;
    let period = definition.unit.length;
    clear(s, existing[0].id);
    store(s, ids[0], definition)?;
    if let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut()) {
        playlist.clips.retain(|clip| !removed.contains(&clip.id));
        playlist.clips.extend(resized);
        playlist.sort();
    }
    s.edit.selected_tracks = vec![track];
    s.edit.selected_clips = ids.clone();
    Ok(json!({"start": plan.range.start, "end": plan.range.end, "period": period, "repetitions": ids.len(), "clips": ids}))
}
