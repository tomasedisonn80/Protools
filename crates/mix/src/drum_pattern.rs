use crate::{Samples, Session, TICKS_PER_QUARTER};
use soundcraft_dsp::Plugin;
use soundcraft_model::{Insert, drum_pattern};

const STEP_TICKS: i64 = TICKS_PER_QUARTER / 4;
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
    let last = step_at(end);
    for step in first..=last {
        let at = session.tempo.tick_to_samples(step.saturating_mul(STEP_TICKS), rate);
        if !(start..end).contains(&at) {
            continue;
        }
        for lane in drum_pattern::lanes(insert) {
            let mask = 1u16 << (step % i64::from(lane.length));
            if lane.steps & mask != 0 {
                plugin.note_on((at - start) as usize, lane.note, STRIKE_VELOCITY);
            }
        }
    }
}
