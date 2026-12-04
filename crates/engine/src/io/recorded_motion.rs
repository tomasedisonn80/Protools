//! Commit renderer positions only where their controller actually received a recorded audio clip.
use soundcraft_model::{
    AUTOMATION_SUSPENDED, AutoParam, AutomationLaneAccess, ClipId, Session, TrackId, automation_lane_enabled,
    renderer_inputs::{self, PositionUpdate},
    surround_automation::SurroundLane,
};
use soundcraft_time::{MAX_POSITION, Range, Samples};
use std::collections::BTreeMap;

pub(super) fn apply(session: &mut Session, clips: &[ClipId], updates: &[PositionUpdate]) {
    if updates.is_empty() || session.edit.flag(AUTOMATION_SUSPENDED) {
        return;
    }
    let mut tracks = BTreeMap::<TrackId, BTreeMap<Samples, [f32; 3]>>::new();
    for update in updates.iter().filter(|update| update.is_valid()) {
        if let Some(owner) = renderer_inputs::object_controller(session, update.address) {
            tracks.entry(owner).or_default().insert(update.sample, update.position);
        }
    }
    let spans: Vec<_> = clips.iter().filter_map(|&id| session.find_clip(id).map(|(track, clip)| (track, clip.range()))).collect();
    for (track, span) in spans {
        let Some(positions) = tracks.get(&track) else { continue };
        apply_to_span(session, track, span, positions);
    }
}

fn apply_to_span(session: &mut Session, track: TrackId, span: Range, positions: &BTreeMap<Samples, [f32; 3]>) {
    let mut in_take = positions.range(span.start..span.end).peekable();
    let Some((&first, &initial)) = in_take.peek().copied() else { return };
    let axes = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height];
    let mut allowed = [None, None, None];
    for (index, axis) in axes.into_iter().enumerate() {
        allowed[index] =
            AutoParam::parse(axis.id()).filter(|param| automation_lane_enabled(&session.edit, AutomationLaneAccess::Write, track, param));
    }
    let Some(track) = session.track_mut(track).filter(|track| !track.inactive) else { return };
    let static_position = SurroundLane::static_pan(track);
    let baseline = [static_position.x, static_position.y, static_position.z];
    for (index, param) in allowed.into_iter().enumerate() {
        let Some(param) = param else { continue };
        let lane = track.lane_mut(&param);
        let baseline = baseline[index];
        let before = span.start.checked_sub(1).filter(|&sample| sample >= 0).map(|sample| (sample, lane.value_at(sample, baseline)));
        let after = (span.end <= MAX_POSITION).then(|| (span.end, lane.value_at(span.end, baseline)));
        lane.points.retain(|point| point.at < span.start || point.at >= span.end);
        if let Some((sample, value)) = before {
            lane.set_point(sample, value);
        }
        lane.set_point(span.start, initial[index]);
        let mut last = (first, initial[index]);
        for (&sample, point) in in_take.clone() {
            last = (sample, point[index]);
            lane.set_point(sample, last.1);
        }
        if last.0 < span.end - 1 {
            lane.set_point(span.end - 1, last.1);
        }
        if let Some((sample, value)) = after {
            lane.set_point(sample, value);
        }
    }
}
