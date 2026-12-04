//! Sampling a drawn tempo gesture at a musical interval. Both the graph preview and the document
//! command use this routine, so every rendered preview point corresponds to the tempo applied.

use soundcraft_time::{MAX_POSITION, TempoEvent};

pub const MAX_TRACE_POINTS: usize = 4096;
const MAX_SAMPLED_EVENTS: i64 = 10_000;

/// Interpolate BPM from two adjacent vertices of the drawn line.
pub fn interpolate(left: TempoEvent, right: TempoEvent, tick: i64) -> f64 {
    if left.tick == right.tick {
        return left.bpm;
    }
    let fraction = (tick - left.tick) as f64 / (right.tick - left.tick) as f64;
    left.bpm + (right.bpm - left.bpm) * fraction
}

/// Sample the trace from its first tick, retaining the exact BPM at both endpoints even when
/// the interval does not divide the span. Source vertices must arrive in strictly increasing tick order.
pub fn sample(points: &[TempoEvent], interval: i64) -> Result<Vec<TempoEvent>, &'static str> {
    let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else { return Err("draw at least two tempo points") };
    if !(2..=MAX_TRACE_POINTS).contains(&points.len()) || first.tick >= last.tick {
        return Err("draw between two and 4096 tempo points across a nonempty span");
    }
    if points.iter().any(|point| !(0..MAX_POSITION).contains(&point.tick) || !(5.0..=1000.0).contains(&point.bpm))
        || points.windows(2).any(|pair| pair[0].tick >= pair[1].tick)
    {
        return Err("tempo points must have increasing session ticks and rates from 5 to 1000 BPM");
    }
    if interval <= 0 {
        return Err("the tempo point interval must be positive");
    }
    let span = last.tick - first.tick;
    if span.div_euclid(interval) + i64::from(span % interval != 0) >= MAX_SAMPLED_EVENTS {
        return Err("too many tempo events; use a larger point interval");
    }

    let mut sampled = vec![first];
    let mut right = 1;
    let mut tick = first.tick.saturating_add(interval);
    while tick < last.tick {
        while points[right].tick < tick {
            right += 1;
        }
        let bpm = interpolate(points[right - 1], points[right], tick);
        sampled.push(TempoEvent { tick, bpm });
        tick = tick.saturating_add(interval);
    }
    sampled.push(last);
    Ok(sampled)
}
