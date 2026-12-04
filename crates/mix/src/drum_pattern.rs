use crate::{Samples, Session};
use soundcraft_dsp::Plugin;
use soundcraft_model::{Insert, drum_pattern};

const STRIKE_VELOCITY: u8 = 100;

/// Schedule each lane in the host's sample window, mapping shifted ticks through the same tempo map
/// as the grid. The absolute step ordinal survives tempo changes, block splits, stops and locates.
pub(crate) fn schedule(session: &Session, insert: &Insert, plugin: &mut dyn Plugin, start: Samples, frames: usize) {
    if frames == 0 || !drum_pattern::enabled(insert) {
        return;
    }
    let rate = session.sample_rate;
    let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    // Inspect one preceding sample in tick space, because tick-to-sample rounds on either side.
    let start_tick = session.tempo.samples_to_ticks_f(start.saturating_sub(1), rate);
    let end_tick = session.tempo.samples_to_ticks_f(end, rate);
    for lane in drum_pattern::lanes(insert).filter(|lane| lane.steps != 0) {
        let stride = lane.subdivision.ticks();
        let offset = i64::from(lane.offset_ticks);
        let swing = (stride * i64::from(lane.swing) + 150) / 300;
        let step_at = |tick: f64| (tick / stride as f64).floor().max(0.0) as i64;
        // Use the earliest and latest possible shifts so hits are found even when the full delay
        // covers several callbacks, or the signed offset exceeds one triplet subdivision.
        let first = step_at(start_tick - (offset + swing) as f64);
        let last = step_at(end_tick - offset as f64);
        for step in first..=last {
            let mask = 1u16 << (step % i64::from(lane.length));
            if lane.steps & mask == 0 {
                continue;
            }
            let delay = if step & 1 == 0 { offset } else { offset + swing };
            let tick = step.saturating_mul(stride).saturating_add(delay);
            let at = session.tempo.tick_to_samples(tick, rate);
            if (start..end).contains(&at) {
                plugin.note_on((at - start) as usize, lane.note, STRIKE_VELOCITY);
            }
        }
    }
}
