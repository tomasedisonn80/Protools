//! External crossfades apply one curve to the whole group; only the neighbor uses a new source handle.
use super::{crossfade_tail_handle, handle_on_timeline, locked};
use soundcraft_model::{Clip, ClipId, Fade, FadeShape, Session, TrackId, clip_group};
use soundcraft_time::{Range, Samples};
use std::collections::BTreeSet;

pub(super) enum Match {
    Ordinary,
    Blocked,
    External(Plan),
}

pub(super) struct Plan {
    group: u64,
    origin: Samples,
    curve: clip_group::FadeCurve,
    neighbor: Clip,
    prior: Fade,
}

fn fade_index(shape: FadeShape) -> usize {
    FadeShape::ALL.iter().position(|&candidate| candidate == shape).unwrap_or_default()
}

fn key(group: u64, incoming: bool) -> String {
    format!("{}{}=", clip_group::fade_prefix(incoming), group)
}

fn clear(s: &mut Session, group: u64, incoming: bool) {
    let key = key(group, incoming);
    if let Some(value) = s.edit.flags.range(key.clone()..).next().filter(|flag| flag.starts_with(&key)).cloned() {
        s.edit.flags.remove(&value);
    }
}

pub(super) fn plan(s: &Session, track: TrackId, range: Range, shape: FadeShape) -> Match {
    let Some(track) = s.track(track) else { return Match::Ordinary };
    let groups: BTreeSet<_> = track.clips().iter().filter_map(|clip| clip.group).map(|group| clip_group::root(&s.edit, group)).collect();
    for group in groups {
        let Some(span) = crate::cmd::clip_group_span(s, group) else { continue };
        for (incoming, edge) in [(true, span.start), (false, span.end)] {
            if !(range.start..=range.end).contains(&edge) {
                continue;
            }
            let neighbor =
                track.clips().iter().find(|c| c.is_audio() && c.group.is_none() && if incoming { c.end() == edge } else { c.start == edge });
            if let Some(neighbor) = neighbor {
                return propose(s, group, span, incoming, neighbor, range, shape).map_or(Match::Blocked, Match::External);
            }
        }
    }
    Match::Ordinary
}

fn propose(s: &Session, group: u64, span: Range, incoming: bool, neighbor: &Clip, selection: Range, shape: FadeShape) -> Option<Plan> {
    if locked(neighbor) || clip_group::fade_value(&s.edit, group, incoming).is_some() {
        return None;
    }
    let side = if incoming { Range::new(span.start, span.end.min(selection.end)) } else { Range::new(span.start.max(selection.start), span.end) };
    let available = if incoming { crossfade_tail_handle(s, neighbor) } else { handle_on_timeline(neighbor.source_offset(), neighbor.stretch) };
    let len = side.len().min(available);
    let range = if incoming { Range::new(span.start, span.start + len) } else { Range::new(span.end - len, span.end) };
    let affected = s
        .tracks
        .iter()
        .flat_map(|track| track.clips())
        .filter(|clip| clip.is_audio() && clip_group::contains(&s.edit, clip, group) && clip.range().overlaps(&range));
    if len <= 0 || affected.clone().any(locked) || !affected.clone().any(|clip| !clip.muted) {
        return None;
    }
    let origin = clip_group::material_span(s, group)?.start;
    let mut neighbor = neighbor.clone();
    let fade = Fade { len, shape, curvature: 0.0 };
    let prior = if incoming {
        neighbor.trim_end_to(range.end);
        std::mem::replace(&mut neighbor.fade_out, fade)
    } else {
        neighbor.trim_start_to(range.start);
        std::mem::replace(&mut neighbor.fade_in, fade)
    };
    Some(Plan { group, origin, curve: clip_group::FadeCurve { range, shape, incoming }, neighbor, prior })
}

impl Plan {
    pub(super) fn apply(self, s: &mut Session) -> usize {
        let Some(clip) = s.find_clip_mut(self.neighbor.id) else { return 0 };
        *clip = self.neighbor.clone();
        self.write(s);
        if let Some((track, _)) = s.find_clip(self.neighbor.id)
            && let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut())
        {
            playlist.sort();
        }
        1
    }

    fn write(&self, s: &mut Session) {
        clear(s, self.group, self.curve.incoming);
        let record = format!(
            "{}{},{},{},{},{},{},{}",
            key(self.group, self.curve.incoming),
            self.curve.range.start.saturating_sub(self.origin),
            self.curve.range.len(),
            fade_index(self.curve.shape),
            self.neighbor.id.0,
            self.prior.len,
            fade_index(self.prior.shape),
            self.prior.curvature,
        );
        s.edit.flags.insert(record);
    }
}

fn existing(s: &Session, group: u64, incoming: bool) -> Option<Plan> {
    let origin = clip_group::material_span(s, group)?.start;
    let value = clip_group::fade_value(&s.edit, group, incoming)?;
    let curve = clip_group::fade_from_value(value, origin, incoming)?;
    let mut fields = value.split(',').skip(3);
    let id = ClipId(fields.next()?.parse().ok()?);
    let len = fields.next()?.parse().ok()?;
    let shape = *FadeShape::ALL.get(fields.next()?.parse::<usize>().ok()?)?;
    let curvature = fields.next()?.parse().ok()?;
    let neighbor = s.find_clip(id)?.1.clone();
    let edge = if incoming { neighbor.end() } else { neighbor.start };
    if edge != if incoming { curve.range.end } else { curve.range.start } {
        return None;
    }
    Some(Plan { group, origin, curve, neighbor, prior: Fade { len, shape, curvature } })
}

fn selected(s: &Session, track: TrackId, range: Range) -> Vec<Plan> {
    let Some(row) = s.track(track) else { return Vec::new() };
    let roots: BTreeSet<_> = row.clips().iter().filter_map(|clip| clip.group).map(|leaf| clip_group::root(&s.edit, leaf)).collect();
    roots
        .into_iter()
        .flat_map(|group| [existing(s, group, true), existing(s, group, false)].into_iter().flatten())
        .filter(|plan| range.start <= plan.curve.range.start && plan.curve.range.end <= range.end)
        .filter(|plan| s.find_clip(plan.neighbor.id).is_some_and(|(owner, c)| owner == track && !locked(c)))
        .collect()
}

pub struct GroupCrossfadePreview {
    pub members: Vec<Clip>,
    pub neighbor: Clip,
    pub curve: clip_group::FadeCurve,
}

pub fn preview_group_crossfade(s: &Session, track: TrackId, range: Range, shape: FadeShape, adjust_existing: bool) -> Option<GroupCrossfadePreview> {
    let mut plan = if adjust_existing {
        selected(s, track, range).into_iter().next()?
    } else {
        let Match::External(plan) = plan(s, track, range, shape) else { return None };
        plan
    };
    plan.curve.shape = shape;
    if plan.curve.incoming {
        plan.neighbor.fade_out.shape = shape;
    } else {
        plan.neighbor.fade_in.shape = shape;
    }
    let members = s.track(track)?.clips().iter().filter(|clip| clip_group::contains(&s.edit, clip, plan.group)).cloned().collect();
    Some(GroupCrossfadePreview { members, neighbor: plan.neighbor, curve: plan.curve })
}

pub(super) fn reshape(s: &mut Session, track: TrackId, range: Range, shape: FadeShape) -> Option<usize> {
    let plans = selected(s, track, range);
    if plans.is_empty() {
        return None;
    }
    Some(
        plans
            .into_iter()
            .map(|mut plan| {
                plan.curve.shape = shape;
                if plan.curve.incoming {
                    plan.neighbor.fade_out.shape = shape;
                } else {
                    plan.neighbor.fade_in.shape = shape;
                }
                plan.apply(s)
            })
            .sum(),
    )
}

pub(super) fn delete(s: &mut Session, track: TrackId, range: Range) -> Option<usize> {
    let plans = selected(s, track, range);
    if plans.is_empty() {
        return None;
    }
    let count = plans.len();
    for plan in plans {
        restore(s, plan);
    }
    Some(count)
}

fn restore(s: &mut Session, mut plan: Plan) {
    if plan.curve.incoming {
        plan.neighbor.trim_end_to(plan.curve.range.start);
        plan.neighbor.fade_out = plan.prior;
    } else {
        plan.neighbor.trim_start_to(plan.curve.range.end);
        plan.neighbor.fade_in = plan.prior;
    }
    let group = plan.group;
    let incoming = plan.curve.incoming;
    plan.apply(s);
    clear(s, group, incoming);
}

pub(crate) fn remove_group_fades(s: &mut Session, group: u64) {
    for incoming in [true, false] {
        if let Some(plan) = existing(s, group, incoming).filter(|plan| !locked(&plan.neighbor)) {
            restore(s, plan);
        } else {
            clear(s, group, incoming);
        }
    }
}
