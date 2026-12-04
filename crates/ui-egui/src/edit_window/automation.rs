use super::layout::{sample_at, x_of};
use super::{Align2, AutoParam, Color32, Pos2, Rect, Samples, Session, Shape, Stroke, Tokens, Track, pos2, regular};
pub(super) use soundcraft_model::shown_automation;
use soundcraft_model::surround_automation::SurroundLane;

pub(super) fn draw_automation(painter: &egui::Painter, s: &Session, track: &Track, p: &AutoParam, tl: Rect, lane: Rect) {
    let t = Tokens::current();
    let range = lane_range(track, p);
    let def = if let Some(lane) = SurroundLane::from_param(p) {
        *lane.field(&mut SurroundLane::static_pan(track))
    } else {
        match p {
            AutoParam::Volume => track.mixer.volume_db,
            AutoParam::Pan(i) => track.mixer.pan.get(usize::from(*i)).copied().unwrap_or(0.0),
            _ => 0.0,
        }
    };
    let yv = |v: f32| auto_y(lane, range, v);
    let lanes = track.lane(p);
    let pts: Vec<(f32, f32)> = match lanes {
        Some(l) if !l.points.is_empty() => {
            let mut v: Vec<(f32, f32)> = Vec::new();
            v.push((lane.min.x, yv(l.value_at(sample_at(s, tl, lane.min.x), def))));
            for pt in &l.points {
                let x = x_of(s, tl, pt.at);
                if x > lane.min.x && x < lane.max.x {
                    v.push((x, yv(pt.value)));
                }
            }
            v.push((lane.max.x, yv(l.value_at(sample_at(s, tl, lane.max.x), def))));
            v
        }
        _ => vec![(lane.min.x, yv(def)), (lane.max.x, yv(def))],
    };
    let line: Vec<Pos2> = pts.iter().map(|(x, y)| pos2(*x, *y)).collect();
    painter.add(Shape::line(line, Stroke::new(1.5, t.automation_line)));
    if let Some(l) = lanes {
        for pt in &l.points {
            let x = x_of(s, tl, pt.at);
            if x > lane.min.x - 4.0 && x < lane.max.x + 4.0 {
                painter.circle(pos2(x, yv(pt.value)), 3.0, Color32::from_rgb(40, 40, 40), Stroke::new(1.5, t.automation_line));
            }
        }
    }
    let label = SurroundLane::from_param(p).map_or_else(|| p.label(), |lane| crate::localization::text(lane.label()).to_owned());
    painter.text(pos2(lane.min.x + 6.0, lane.min.y + 9.0), Align2::LEFT_CENTER, label, regular(10.0), t.text_dim);
}

/// Draw the three fader terms on one dB scale. Curve shapes distinguish the terms when their
/// colors coincide or the display is monochrome.
pub(super) fn draw_volume_composite(painter: &egui::Painter, s: &Session, track: &Track, tl: Rect, lane: Rect, at: Samples) -> String {
    let t = Tokens::current();
    let fader = soundcraft_mix::FaderAutomation::new(track, &s.edit);
    let first = sample_at(s, tl, lane.min.x);
    let last = sample_at(s, tl, lane.max.x).max(first);
    let mut samples = vec![(lane.min.x, fader.at(first))];
    let mut left = first;
    while left < last {
        let right = fader.next_breakpoint(left).unwrap_or(last).min(last);
        let before = fader.at(left);
        let after = fader.at(right);
        let x_end = if right == last { lane.max.x } else { x_of(s, tl, right) };
        // The summed line changes slope where it reaches the fader limit or silence, even in
        // between stored breakpoints. Include those intersections when drawing the result.
        let a = f64::from(before.base_db + before.trim_db);
        let b = f64::from(after.base_db + after.trim_db);
        let mut limits = [soundcraft_dsp::MIN_DB, fader.max_db()];
        if b < a {
            limits.reverse();
        }
        if a.is_finite() && b.is_finite() && a != b {
            for limit in limits {
                let part = (f64::from(limit) - a) / (b - a);
                if part > 0.0 && part < 1.0 {
                    let pos = (left as f64 + part * (right.saturating_sub(left) as f64)).round() as Samples;
                    if pos > left && pos < right {
                        samples.push((x_of(s, tl, pos), fader.at(pos)));
                    }
                }
            }
        }
        samples.push((x_end, after));
        left = right;
    }
    if samples.len() == 1 {
        samples.push((lane.max.x, fader.at(last)));
    }

    let terms = |reading: soundcraft_mix::FaderAutomationSample| [reading.base_db, reading.trim_db, reading.effective_db];
    let range = samples.iter().flat_map(|&(_, value)| terms(value)).fold((-60.0_f32, 12.0_f32), |(lo, hi), db| {
        let value = db.clamp(soundcraft_dsp::MIN_DB, 200.0);
        (lo.min(value), hi.max(value))
    });
    let graph = lane.with_min_y((lane.min.y + 13.0).min(lane.max.y));
    let points = |which: usize| {
        samples
            .iter()
            .map(|&(x, reading)| {
                let db = terms(reading)[which];
                pos2(x, auto_y(graph, range, if db.is_nan() { soundcraft_dsp::MIN_DB } else { db }))
            })
            .collect::<Vec<_>>()
    };
    painter.add(Shape::line(points(2), Stroke::new(2.5, t.automation_line)));
    painter.extend(Shape::dashed_line(&points(0), Stroke::new(1.3, t.auto_read), 6.0, 3.0));
    painter.extend(Shape::dotted_line(&points(1), t.accent, 4.0, 1.2));

    let current = fader.at(at);
    let labels = [
        crate::localized_format!("Base {} dB", crate::widgets::db_text(current.base_db)),
        crate::localized_format!("Trim {} dB", crate::widgets::db_text(current.trim_db)),
        crate::localized_format!("Effective {} dB", crate::widgets::db_text(current.effective_db)),
    ];
    let mut left = lane.min.x + 6.0;
    let y = lane.min.y + 8.0;
    for (index, label) in labels.iter().enumerate() {
        let key = [pos2(left, y), pos2(left + 18.0, y)];
        match index {
            0 => painter.extend(Shape::dashed_line(&key, Stroke::new(1.3, t.auto_read), 6.0, 3.0)),
            1 => painter.extend(Shape::dotted_line(&key, t.accent, 4.0, 1.2)),
            _ => {
                painter.line_segment(key, Stroke::new(2.5, t.automation_line));
            }
        }
        let label = painter.text(pos2(left + 21.0, y), Align2::LEFT_CENTER, label, regular(10.0), t.text);
        left = label.max.x + 12.0;
    }
    labels.join(" · ")
}

pub(super) fn update_pencil_pattern(pattern: &mut crate::PencilPattern, s: &Session, track: &Track, lane: Rect, tl: Rect, pointer: Pos2) {
    let end = sample_at(s, tl, pointer.x).max(0);
    let other_value = auto_value(lane, lane_range(track, &pattern.param), pointer.y);
    if pattern.end == end && pattern.other_value == other_value {
        return;
    }
    pattern.end = end;
    pattern.other_value = other_value;
    let (low, high) = pencil_pattern_values(pattern);
    pattern.points = soundcraft_engine::cmd::automation_pattern_points(
        s,
        &pattern.param,
        soundcraft_time::Range::new(pattern.start, end),
        pattern.shape,
        low,
        high,
    )
    .unwrap_or_default();
}

pub(super) fn pencil_pattern_values(pattern: &crate::PencilPattern) -> (f32, f32) {
    if matches!(pattern.param, AutoParam::Mute | AutoParam::SendMute(_)) {
        (0.0, 1.0)
    } else {
        (pattern.first_value.min(pattern.other_value), pattern.first_value.max(pattern.other_value))
    }
}

pub(super) fn draw_pencil_pattern(painter: &egui::Painter, s: &Session, track: &Track, pattern: &crate::PencilPattern, tl: Rect, lane: Rect) {
    let range = lane_range(track, &pattern.param);
    let line = pattern.points.iter().map(|p| pos2(x_of(s, tl, p.at), auto_y(lane, range, p.value))).collect();
    painter.add(Shape::line(line, Stroke::new(2.0, Tokens::current().accent)));
}

/// The values an automation lane spans, bottom to top.
pub(super) fn lane_range(track: &Track, p: &AutoParam) -> (f32, f32) {
    if matches!(p, AutoParam::Volume | AutoParam::SendLevel(_)) {
        (-60.0, 12.0)
    } else if matches!(p, AutoParam::Plugin { .. }) {
        plugin_range(track, p)
    } else {
        let (lo, hi, _) = p.range();
        (lo, hi)
    }
}

fn auto_y(lane: Rect, (lo, hi): (f32, f32), v: f32) -> f32 {
    let k = ((v.clamp(lo, hi) - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
    lane.max.y - 4.0 - k * (lane.height() - 8.0)
}

pub(super) fn auto_value(lane: Rect, (lo, hi): (f32, f32), y: f32) -> f32 {
    let k = ((lane.max.y - 4.0 - y) / (lane.height() - 8.0)).clamp(0.0, 1.0);
    lo + (hi - lo) * k
}

/// The drawn breakpoint nearest `pos`, within grabbing distance.
pub(super) fn breakpoint_at(s: &Session, tl: Rect, lane: Rect, track: &Track, p: &AutoParam, pos: Pos2) -> Option<Samples> {
    let range = lane_range(track, p);
    let dist = |at: Samples, v: f32| pos2(x_of(s, tl, at), auto_y(lane, range, v)).distance(pos);
    track
        .lane(p)?
        .points
        .iter()
        .map(|pt| (pt.at, dist(pt.at, pt.value)))
        .filter(|(_, d)| *d <= 6.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(at, _)| at)
}

pub(super) fn plugin_range(track: &Track, p: &AutoParam) -> (f32, f32) {
    if let Some(lane) = SurroundLane::from_param(p) {
        return lane.range();
    }
    if let AutoParam::Plugin { slot, param } = p
        && let Some(Some(ins)) = track.mixer.inserts.get(usize::from(*slot))
        && let Some(info) = soundcraft_dsp::plugin_info(&ins.plugin)
        && let Some(pi) = info.param(param)
    {
        return (pi.min, pi.max);
    }
    (0.0, 1.0)
}

pub(super) fn automation_id(p: &AutoParam) -> String {
    match p {
        AutoParam::Volume => "volume".into(),
        AutoParam::Pan(0) => "pan".into(),
        AutoParam::Pan(_) => "pan2".into(),
        AutoParam::Mute => "mute".into(),
        AutoParam::SendLevel(i) => format!("send_{}_level", slot_id(*i)),
        AutoParam::SendPan(i) => format!("send_{}_pan", slot_id(*i)),
        AutoParam::SendMute(i) => format!("send_{}_mute", slot_id(*i)),
        AutoParam::Plugin { slot, param } => format!("plugin:{}:{param}", slot_id(*slot)),
    }
}

/// A slot as `AutoParam::parse` reads it: a letter for 0..=25, the number beyond that.
fn slot_id(i: u8) -> String {
    if i < 26 { char::from(b'a' + i).to_string() } else { i.to_string() }
}
