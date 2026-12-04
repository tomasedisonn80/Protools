use crate::{Samples, Session, TICKS_PER_QUARTER};
use soundcraft_dsp::Plugin;
use soundcraft_model::{Insert, drum_pattern};

const STEP_TICKS: i64 = TICKS_PER_QUARTER / 4;
const MAX_SWING_TICKS: i64 = STEP_TICKS / 3;
const MAX_OFFSET_TICKS: i64 = drum_pattern::MAX_OFFSET_TICKS as i64;
const STRIKE_VELOCITY: u8 = 100;

/// Schedule sixteenth notes in the host's sample window. Every boundary uses the tempo map,
/// even when a tempo change lies inside the block. There is no running step counter to reset.
pub(crate) fn schedule(session: &Session, insert: &Insert, plugin: &mut dyn Plugin, start: Samples, frames: usize) {
    if frames == 0 || !drum_pattern::enabled(insert) {
        return;
    }
    let rate = session.sample_rate;
    let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    let step_at = |sample| (session.tempo.samples_to_ticks_f(sample, rate) / STEP_TICKS as f64).floor().max(0.0) as i64;
    // A tick may round to the first sample of a block. Inspect the preceding sample as well.
    let first = step_at(start.saturating_sub(1));
    // An advanced hit can occur before the nominal step at the right edge.
    let last = step_at(end).saturating_add(1);
    for step in first.saturating_sub(1).max(0)..=last {
        let tick = step.saturating_mul(STEP_TICKS);
        let earliest = session.tempo.tick_to_samples(tick.saturating_sub(MAX_OFFSET_TICKS), rate);
        let latest = session.tempo.tick_to_samples(tick.saturating_add(MAX_SWING_TICKS + MAX_OFFSET_TICKS), rate);
        if earliest >= end || latest < start {
            continue;
        }
        for lane in drum_pattern::lanes(insert) {
            let mask = 1u16 << (step % i64::from(lane.length));
            if lane.steps & mask == 0 {
                continue;
            }
            // Match MIDI grid swing: 100% delays the offbeat by one third of a step.
            // Pairing uses the absolute grid, so a restart or an odd lane length cannot flip it.
            let swing = if step & 1 == 0 { 0 } else { (MAX_SWING_TICKS * i64::from(lane.swing) + 50) / 100 };
            let shifted = tick.saturating_add(swing + i64::from(lane.offset_ticks));
            let at = session.tempo.tick_to_samples(shifted, rate);
            if (start..end).contains(&at) {
                plugin.note_on((at - start) as usize, lane.note, STRIKE_VELOCITY);
            }
        }
    }
}
