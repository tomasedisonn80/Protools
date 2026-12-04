use crate::{Samples, Session};
use soundcraft_dsp::Plugin;
use soundcraft_model::{Insert, drum_pattern};

/// Schedule pattern strikes in the host's sample window.
pub(crate) fn schedule(session: &Session, insert: &Insert, plugin: &mut dyn Plugin, start: Samples, frames: usize) {
    if frames == 0 || !drum_pattern::enabled(insert) {
        return;
    }
    let rate = session.sample_rate;
    let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    // Inspect one preceding sample in tick space, because tick-to-sample rounds on either side.
    let start_tick = session.tempo.samples_to_ticks_f(start.saturating_sub(1), rate);
    let end_tick = session.tempo.samples_to_ticks_f(end, rate);
    for strike in drum_pattern::strikes(insert, start_tick..end_tick) {
        let at = session.tempo.tick_to_samples(strike.tick, rate);
        if !(start..end).contains(&at) {
            continue;
        }
        let pitch = drum_pattern::step_pitch(insert, strike.note, strike.cell);
        let pan = drum_pattern::step_pan(insert, strike.note, strike.cell);
        if pitch == 0 && pan == 0 {
            plugin.note_on((at - start) as usize, strike.note, strike.velocity);
        } else {
            plugin.drum_hit((at - start) as usize, strike.note, strike.velocity, pitch, pan);
        }
    }
}

pub(crate) fn tail_scale(insert: &Insert) -> f64 {
    if !drum_pattern::enabled(insert) {
        return 1.0;
    }
    let minimum = drum_pattern::lanes(insert)
        .flat_map(|lane| {
            (1..=lane.length)
                .filter(move |step| lane.steps & (1 << (step - 1)) != 0)
                .map(move |step| drum_pattern::step_pitch(insert, lane.note, step))
        })
        .min()
        .unwrap_or(0)
        .min(0);
    2.0f64.powf(-f64::from(minimum) / 12.0)
}
