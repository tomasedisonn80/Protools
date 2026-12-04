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
    pub length: u8,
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
            // A zero length field also reads patterns written before lane lengths existed.
            let packed = steps as u32;
            let length = u8::try_from(packed >> 16).ok().filter(|length| (1..=STEPS).contains(length)).unwrap_or(STEPS);
            Some(DrumPatternLane { note, steps: packed as u16, length })
        })
}

pub fn set_lane(insert: &mut Insert, note: u8, lane: Option<DrumPatternLane>) {
    let key = format!("{LANE}{note:03}");
    if let Some(lane) = lane {
        // Keep the original representation for 16 steps. The other lengths fit above the mask.
        let length = if lane.length == STEPS { 0 } else { u32::from(lane.length) };
        let packed = (length << 16) | u32::from(lane.steps);
        insert.params.insert(key, packed as f32);
    } else {
        insert.params.remove(&key);
    }
}
