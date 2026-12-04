//! The editable Drum Synth step pattern stored with its instrument.
use crate::{Insert, drum_samples::DRUM_SYNTH_ID};
use std::ops::Bound::{Included, Unbounded};

pub const STEPS: u8 = 16;
const ENABLED: &str = "drum_pattern.enabled";
const LANE: &str = "drum_pattern.lane.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrumPatternLane {
    pub note: u8,
    pub steps: u16,
}

pub fn enabled(insert: &Insert) -> bool {
    insert.plugin == DRUM_SYNTH_ID && insert.params.get(ENABLED) == Some(&1.0)
}

pub fn set_enabled(insert: &mut Insert, enabled: bool) {
    if enabled {
        insert.params.insert(ENABLED.into(), 1.0);
    } else {
        insert.params.remove(ENABLED);
    }
}

pub fn lanes(insert: &Insert) -> impl Iterator<Item = DrumPatternLane> + '_ {
    insert
        .params
        .range::<str, _>((Included(LANE), Unbounded))
        .take_while(|(key, _)| insert.plugin == DRUM_SYNTH_ID && key.starts_with(LANE))
        .filter_map(|(key, &steps)| {
            let note = key.strip_prefix(LANE)?;
            if note.len() != 3 || !note.as_bytes().iter().all(u8::is_ascii_digit) {
                return None;
            }
            let note = note.parse::<u8>().ok().filter(|note| *note <= 127)?;
            Some(DrumPatternLane { note, steps: steps as u16 })
        })
}

pub fn set_lane(insert: &mut Insert, note: u8, steps: Option<u16>) {
    let key = format!("{LANE}{note:03}");
    if let Some(steps) = steps {
        insert.params.insert(key, f32::from(steps));
    } else {
        insert.params.remove(&key);
    }
}
