use super::{Clip, Engine, Range, Result, Samples, Session, TrackId, bad, range_param, tracks_required};
use serde_json::{Value, json};
use soundcraft_model::{Fade, FadeShape};

const COMMAND: &str = "event.beat_fill_gaps";

#[derive(Default)]
struct Report {
    filled: usize,
    transitions: usize,
    unavailable: Vec<Value>,
}

pub(super) fn apply(engine: &mut Engine, params: &Value) -> Result<Value> {
    let range = range_param(engine, COMMAND, params)?;
    if range.is_empty() {
        return Err(bad(COMMAND, "select a nonempty range containing the gaps to fill"));
    }
    let tracks = tracks_required(engine, COMMAND, params)?;
    let milliseconds = match params.get("transition_ms") {
        None => 0.0,
        Some(value) => value
            .as_f64()
            .filter(|value| (0.0..=1_000.0).contains(value))
            .ok_or_else(|| bad(COMMAND, "transition_ms must be between 0 and 1000 milliseconds"))?,
    };
    let session = engine.session();
    let transition = session.sample_rate.samples(milliseconds / 1000.0);
    let mut report = Report::default();
    let edits: Vec<_> = tracks.into_iter().filter_map(|track| plan_track(session, track, range, transition, &mut report)).collect();
    if !edits.is_empty() {
        let session = engine.session_mut();
        for (track, clips) in edits {
            if let Some(playlist) = session.track_mut(track).and_then(soundcraft_model::Track::playlist_mut) {
                playlist.clips = clips;
                playlist.sort();
            }
        }
    }
    Ok(json!({"filled": report.filled, "transitions": report.transitions, "unavailable": report.unavailable}))
}

fn plan_track(session: &Session, track: TrackId, selection: Range, transition: Samples, report: &mut Report) -> Option<(TrackId, Vec<Clip>)> {
    let lane = session.track(track)?;
    let clips = lane.clips();
    let gaps = gaps_in(clips, selection);
    if gaps.is_empty() {
        return None;
    }
    let before = report.filled;
    let mut clips = clips.to_vec();
    for (left, right, range, other_tail) in gaps {
        let (earlier, later) = clips.split_at_mut(right);
        let (left, right) = (&mut earlier[left], &mut later[0]);
        let leading = handles(session, right).map_or(0, |(head, _)| head);
        let outgoing = handles(session, left);
        let trailing = outgoing.map_or(0, |(_, tail)| tail);
        let from_right = leading.min(range.len());
        let from_left = range.len().saturating_sub(from_right);
        if from_left > trailing {
            report
                .unavailable
                .push(json!({"track": track, "start": range.start, "end": range.end, "available_samples": leading.saturating_add(trailing)}));
            continue;
        }
        if from_left > 0 {
            left.trim_end_to(left.end().saturating_add(from_left));
        }
        let sync = right.start.saturating_add(right.sync_point);
        if from_right > 0 {
            right.trim_start_to(right.start.saturating_sub(from_right));
            right.sync_point = sync.saturating_sub(right.start);
        }
        report.filled += 1;
        let overlap = transition.min(leading - from_right).min(left.end().saturating_sub(other_tail));
        if outgoing.is_some() && apply_transition(left, right, sync, overlap) {
            report.transitions += 1;
        }
    }
    (report.filled > before).then_some((track, clips))
}

/// Track the furthest covered end so a short overlapping clip cannot create a false gap.
/// Record the next furthest end to avoid fading over an unrelated earlier overlap.
fn gaps_in(clips: &[Clip], selection: Range) -> Vec<(usize, usize, Range, Samples)> {
    let mut gaps = Vec::new();
    let mut frontier: Option<(usize, Samples)> = None;
    let mut other_tail = 0;
    for (i, clip) in clips.iter().enumerate() {
        if let Some((left, covered)) = frontier
            && covered < clip.start
            && selection.start <= covered
            && clip.start <= selection.end
            && clips[left].is_audio()
            && clip.is_audio()
        {
            gaps.push((left, i, Range::new(covered, clip.start), other_tail));
        }
        if let Some((_, end)) = frontier {
            if clip.end() > end {
                other_tail = other_tail.max(end);
            } else {
                other_tail = other_tail.max(clip.end());
                continue;
            }
        }
        frontier = Some((i, clip.end()));
    }
    gaps
}

fn handles(session: &Session, clip: &Clip) -> Option<(Samples, Samples)> {
    if crate::edit::locked(clip) || clip.muted || !clip.is_audio() {
        return None;
    }
    let source = session.pool.get(clip.source()?)?;
    let remaining = (source.frames() as Samples).checked_sub(clip.source_offset())?;
    let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
    let tail = ((remaining as f64 * stretch).floor() as Samples).checked_sub(clip.length)?;
    (tail >= 0 && clip.source_offset() >= 0).then(|| ((clip.source_offset() as f64 * stretch).floor() as Samples, tail))
}

fn apply_transition(left: &mut Clip, right: &mut Clip, sync: Samples, limit: Samples) -> bool {
    if limit <= 0 || crate::edit::locked(left) || crate::edit::locked(right) {
        return false;
    }
    let len = limit.min(left.length.saturating_sub(left.fade_in.len)).min(right.length.saturating_sub(right.fade_out.len));
    if len <= 0 {
        return false;
    }
    right.trim_start_to(right.start.saturating_sub(len));
    right.sync_point = sync.saturating_sub(right.start);
    let fade = Fade { len, shape: FadeShape::EqualPower, curvature: 0.0 };
    left.fade_out = fade;
    right.fade_in = fade;
    true
}
