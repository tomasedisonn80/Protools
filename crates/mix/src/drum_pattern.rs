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
    let seed = drum_pattern::seed(insert);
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
            let Some(cell) = lane.enabled_cell(step) else { continue };
            let delay = if step & 1 == 0 { offset } else { offset + swing };
            let tick = step.saturating_mul(stride).saturating_add(delay);
            let at = session.tempo.tick_to_samples(tick, rate);
            if (start..end).contains(&at) && plays(drum_pattern::step_probability(insert, lane.note, cell), seed, lane.note, step) {
                let pitch = drum_pattern::step_pitch(insert, lane.note, cell);
                let pan = drum_pattern::step_pan(insert, lane.note, cell);
                if pitch == 0 && pan == 0 {
                    plugin.note_on((at - start) as usize, lane.note, STRIKE_VELOCITY);
                } else {
                    plugin.drum_hit((at - start) as usize, lane.note, STRIKE_VELOCITY, pitch, pan);
                }
            }
        }
    }
}

// Derive each decision from the instrument seed, note and absolute occurrence. Block splits,
// loop wraps and locates do not consume or reset a shared sequence of random numbers.
fn plays(probability: u8, seed: u32, note: u8, ordinal: i64) -> bool {
    match probability {
        0 => false,
        100.. => true,
        _ => {
            let input = (u64::from(seed) << 8) | u64::from(note);
            let mut roll = (ordinal as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(input);
            roll = (roll ^ (roll >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            roll = (roll ^ (roll >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (roll ^ (roll >> 31)) % 100 < u64::from(probability)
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
