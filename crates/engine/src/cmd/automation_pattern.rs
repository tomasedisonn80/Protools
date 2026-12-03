//! Periodic Pencil gestures share the same grid planner for preview and commit.

use super::{CommandSpec, bad, has_selection, range_param, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{AutoParam, AutomationPoint, Session};
use soundcraft_time::{Range, Samples};

const MAX_PATTERN_POINTS: usize = 4096;

/// Shapes supported by the automation pencil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPattern {
    Triangle,
    Square,
}

impl AutomationPattern {
    pub const ALL: [Self; 2] = [Self::Triangle, Self::Square];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Triangle => "triangle",
            Self::Square => "square",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Triangle => "Triangle",
            Self::Square => "Square",
        }
    }
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "automation.draw_pattern",
        "Draw Automation Pattern",
        [],
        None,
        "{track?, param, start, end, shape: triangle|square, low, high} — uses the session grid and a half-open range",
        has_selection,
        draw_pattern
    )]
}

/// Breakpoints for the part of a periodic grid pattern inside `range`.
///
/// One cycle spans two successive session grid lines. Include each clipped segment's
/// endpoint so a partial cycle keeps its shape right up to the selection edge.
pub fn automation_pattern_points(
    session: &Session,
    param: &AutoParam,
    range: Range,
    shape: AutomationPattern,
    low: f32,
    high: f32,
) -> std::result::Result<Vec<AutomationPoint>, &'static str> {
    if range.is_empty() || range.start < 0 || !low.is_finite() || !high.is_finite() || low > high {
        return Err("Specify a nonempty range and finite, ordered pattern values.");
    }
    if session.edit.grid_clips_markers {
        return Err("Choose a periodic grid to draw an automation pattern.");
    }
    let switched = matches!(param, AutoParam::Mute | AutoParam::SendMute(_));
    if switched && shape != AutomationPattern::Square {
        return Err("Switch automation supports square patterns only.");
    }
    let (min, max, _) = param.range();
    let low = if switched { f32::from(u8::from(low >= 0.5)) } else { low.clamp(min, max) };
    let high = if switched { f32::from(u8::from(high >= 0.5)) } else { high.clamp(min, max) };
    let grid_start = session.grid_line_at_or_before(range.start);
    let last_cycle = session.grid_line_at_or_before(range.end - 1);
    let grid_step = session.edit.grid.step_samples(last_cycle, session.sample_rate, &session.tempo, session.frame_rate);
    let limit = range.end.saturating_add(grid_step.saturating_mul(2)).saturating_add(2);
    let grid = session.grid_lines(grid_start, limit, MAX_PATTERN_POINTS + 2);
    let Some(end_line) = grid.iter().position(|&at| at >= range.end) else {
        return Err("The pattern exceeds the available grid or breakpoint limit.");
    };
    let mut points = Vec::new();
    for cycle in grid[..=end_line].windows(2) {
        let (first, next) = (cycle[0], cycle[1]);
        let width = next - first;
        if width < 2 {
            return Err("The grid must leave at least two samples per cycle.");
        }
        let center = first + width / 2;
        let mut segment = |a: Samples, b: Samples, value_at: &dyn Fn(Samples) -> f32| {
            let start = a.max(range.start);
            let end = b.min(range.end - 1);
            if start <= end {
                points.push(AutomationPoint { at: start, value: value_at(start) });
                if end > start {
                    points.push(AutomationPoint { at: end, value: value_at(end) });
                }
            }
        };
        match shape {
            AutomationPattern::Triangle => {
                let ramp = |at: Samples, a: Samples, b: Samples, from: f32, to: f32| {
                    let fraction = (at - a) as f64 / (b - a) as f64;
                    (f64::from(from) * (1.0 - fraction) + f64::from(to) * fraction) as f32
                };
                segment(first, center - 1, &|at| ramp(at, first, center, low, high));
                segment(center, next - 1, &|at| ramp(at, center, next, high, low));
            }
            AutomationPattern::Square => {
                segment(first, center - 1, &|_| high);
                segment(center, next - 1, &|_| low);
            }
        }
        if points.len() > MAX_PATTERN_POINTS {
            return Err("The pattern would generate too many breakpoints.");
        }
    }
    if points.is_empty() {
        return Err("The range contains no drawable pattern.");
    }
    Ok(points)
}

fn draw_pattern(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.draw_pattern";
    let tracks = tracks_required(e, id, p)?;
    let range = range_param(e, id, p)?;
    let param = str_param(p, "param").and_then(AutoParam::parse).ok_or_else(|| bad(id, "unknown automation parameter"))?;
    let shape = str_param(p, "shape")
        .and_then(|shape| AutomationPattern::ALL.into_iter().find(|v| v.id() == shape))
        .ok_or_else(|| bad(id, "choose triangle or square"))?;
    let level = |key| p.get(key).and_then(Value::as_f64).map(|v| v as f32).ok_or_else(|| bad(id, format!("`{key}` is required")));
    let points = automation_pattern_points(e.session(), &param, range, shape, level("low")?, level("high")?).map_err(|why| bad(id, why))?;
    if points.len().saturating_mul(tracks.len()) > MAX_PATTERN_POINTS {
        return Err(bad(id, "The pattern would generate too many breakpoints."));
    }
    let s = e.session_mut();
    for id in &tracks {
        let Some(track) = s.track_mut(*id) else { continue };
        let base = super::mix::current_value(track, &param);
        let lane = track.lane_mut(&param);
        let before = lane.value_at(range.start.saturating_sub(1), base);
        let after = lane.value_at(range.end, base);
        lane.clear_range(range.start, range.end);
        if range.start > 0 {
            lane.set_point(range.start - 1, before);
        }
        let index = lane.points.partition_point(|p| p.at < range.start);
        lane.points.splice(index..index, points.iter().copied());
        lane.set_point(range.end, after);
    }
    Ok(json!({"points": points.len(), "tracks": tracks.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, TrackKind};
    use soundcraft_time::{FrameRate, GridValue, NoteValue};

    #[test]
    fn triangle_pattern_follows_a_musical_grid_and_commits_the_preview_in_one_edit() {
        let mut session = Session::default();
        session.edit.grid = GridValue::Note { value: NoteValue::Quarter, dotted: false, triplet: false };
        let period = session.edit.grid.step_samples(0, session.sample_rate, &session.tempo, session.frame_rate);
        let span = Range::new(period / 4, period * 7 / 4);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Pan"));
        let t = session.track_mut(track).unwrap();
        t.lane_mut(&AutoParam::Volume).set_point(period, -18.0);
        let pan = AutoParam::Pan(0);
        let lane = t.lane_mut(&pan);
        lane.set_point(0, 0.125);
        lane.set_point(period, 0.375);
        lane.set_point(period * 2, -0.25);
        let old = lane.clone();
        let preview = automation_pattern_points(&session, &pan, span, AutomationPattern::Triangle, -1.0, 1.0).unwrap();
        let mut e = Engine::new(session);
        let args = json!({"track": track.0, "param": "pan", "start": span.start, "end": span.end, "shape": "triangle", "low": -1.0, "high": 1.0});
        assert_eq!(e.execute("automation.draw_pattern", &args).unwrap()["points"], preview.len());
        let t = e.session().track(track).unwrap();
        let lane = t.lane(&pan).unwrap();
        let applied: Vec<_> = lane.points.iter().filter(|point| span.contains(point.at)).copied().collect();
        assert_eq!(applied, preview);
        assert_eq!(lane.value_at(span.start, 0.0), 0.0);
        assert_eq!(lane.value_at(period / 2, 0.0), 1.0);
        assert_eq!(lane.value_at(period, 0.0), -1.0);
        assert_eq!(lane.value_at(period * 3 / 2, 0.0), 1.0);
        assert_eq!(lane.value_at(span.start - 1, 0.0), old.value_at(span.start - 1, 0.0));
        assert_eq!(lane.value_at(span.end, 0.0), old.value_at(span.end, 0.0));
        assert!(lane.points.contains(old.points.last().unwrap()));
        assert_eq!(t.lane(&AutoParam::Volume).unwrap().points.len(), 1);
        assert_eq!(e.undo_history().len(), 1);
        assert!(e.undo());
        assert_eq!(e.session().track(track).unwrap().lane(&pan), Some(&old));
    }

    #[test]
    fn square_pattern_switches_mute_at_frame_grid_half_cycles_and_retains_the_edges() {
        let mut session = Session::default();
        session.sample_rate = soundcraft_time::SampleRate::HZ_48000;
        session.frame_rate = FrameRate::Fps24;
        session.edit.grid = GridValue::Frames(1);
        let span = Range::new(500, 4500);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mute"));
        let lane = session.track_mut(track).unwrap().lane_mut(&AutoParam::Mute);
        for (at, value) in [(0, 0.0), (2300, 1.0), (6300, 0.0)] {
            lane.set_point(at, value);
        }
        let original = lane.clone();
        let mut e = Engine::new(session);
        let args = json!({"track": track.0, "param": "mute", "start": span.start, "end": span.end, "shape": "square", "low": 0.0, "high": 1.0});
        e.execute("automation.draw_pattern", &args).unwrap();
        let lane = e.session().track(track).unwrap().lane(&AutoParam::Mute).unwrap();
        for at in 0..6500 {
            let expected = if span.contains(at) { f32::from(u8::from(at % 2000 < 1000)) } else { original.value_at(at, 0.0) };
            assert_eq!(lane.value_at(at, 0.0), expected, "sample {at}");
        }
        assert!(lane.points.contains(original.points.last().unwrap()));
    }

    #[test]
    fn pattern_budget_and_unsupported_shapes_fail_before_touching_the_document() {
        let mut session = Session::default();
        session.edit.grid = GridValue::Samples(2);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let mut e = Engine::new(session);
        let old = e.session_arc();
        let revision = e.revision;
        for (param, shape, end) in [("volume", "triangle", 25_000), ("mute", "triangle", 10)] {
            let p = json!({"track": track.0, "param": param, "start": 0, "end": end, "shape": shape, "low": 0.0, "high": 1.0});
            assert!(e.execute("automation.draw_pattern", &p).is_err());
            assert!(std::sync::Arc::ptr_eq(&old, &e.session_arc()));
            assert_eq!(e.revision, revision);
            assert!(!e.can_undo());
        }
    }
}
