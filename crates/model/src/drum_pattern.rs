//! The editable Drum Synth step pattern stored with its instrument.
use crate::{Insert, drum_samples::DRUM_SYNTH_ID};
use std::ops::Bound::{Included, Unbounded};

pub const STEPS: u8 = 16;
const ENABLED: &str = "drum_pattern.enabled";
const LANE: &str = "drum_pattern.lane.";
const SWING: &str = "drum_pattern.swing.";
const OFFSET: &str = "drum_pattern.offset.";
pub const MAX_SWING: u8 = 100;
/// Timing offsets span up to half a sixteenth note in either direction.
pub const MAX_OFFSET_TICKS: i16 = (crate::soundcraft_time::TICKS_PER_QUARTER / 8) as i16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrumPatternLane {
    pub note: u8,
    pub steps: u16,
    pub length: u8,
    pub swing: u8,
    pub offset_ticks: i16,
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
            let suffix = key.strip_prefix(LANE)?;
            if suffix.len() != 3 || !suffix.as_bytes().iter().all(u8::is_ascii_digit) {
                return None;
            }
            let note = suffix.parse::<u8>().ok().filter(|note| *note <= 127)?;
            // A zero length field also reads patterns written before lane lengths existed.
            let packed = steps as u32;
            let length = u8::try_from(packed >> 16).ok().filter(|length| (1..=STEPS).contains(length)).unwrap_or(STEPS);
            let swing = lane_control(insert, SWING, suffix).round().clamp(0.0, f32::from(MAX_SWING)) as u8;
            let limit = f32::from(MAX_OFFSET_TICKS);
            let offset_ticks = lane_control(insert, OFFSET, suffix).round().clamp(-limit, limit) as i16;
            Some(DrumPatternLane { note, steps: packed as u16, length, swing, offset_ticks })
        })
}

// The lane suffix has already been checked. Store the lookup key on the stack so audio
// blocks that contain pattern events still never allocate.
fn lane_control(insert: &Insert, prefix: &str, suffix: &str) -> f32 {
    let mut bytes = [0; 32];
    let length = prefix.len() + suffix.len();
    let Some(key) = bytes.get_mut(..length) else { return 0.0 };
    let (head, tail) = key.split_at_mut(prefix.len());
    head.copy_from_slice(prefix.as_bytes());
    tail.copy_from_slice(suffix.as_bytes());
    std::str::from_utf8(key).ok().and_then(|key| insert.params.get(key)).copied().filter(|value| value.is_finite()).unwrap_or(0.0)
}

fn set_lane_control(insert: &mut Insert, prefix: &str, note: u8, value: f32) {
    let key = format!("{prefix}{note:03}");
    if value == 0.0 {
        insert.params.remove(&key);
    } else {
        insert.params.insert(key, value);
    }
}

pub fn set_lane(insert: &mut Insert, note: u8, lane: Option<DrumPatternLane>) {
    set_lane_control(insert, SWING, note, lane.map_or(0.0, |lane| f32::from(lane.swing)));
    set_lane_control(insert, OFFSET, note, lane.map_or(0.0, |lane| f32::from(lane.offset_ticks)));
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
