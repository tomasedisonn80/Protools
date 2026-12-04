//! The editable Drum Synth step pattern stored with its instrument.
use crate::{Insert, drum_samples::DRUM_SYNTH_ID, soundcraft_time::NoteValue};
use std::ops::Bound::{Included, Unbounded};

pub const STEPS: u8 = 16;
const ENABLED: &str = "drum_pattern.enabled";
const LANE: &str = "drum_pattern.lane.";
const SWING: &str = "drum_pattern.swing.";
const OFFSET: &str = "drum_pattern.offset.";
const SUBDIVISION: &str = "drum_pattern.subdivision.";
const DIRECTION: &str = "drum_pattern.direction.";
pub const MAX_SWING: u8 = 100;
/// Timing offsets span up to half a sixteenth note in either direction.
pub const MAX_OFFSET_TICKS: i16 = (crate::soundcraft_time::TICKS_PER_QUARTER / 8) as i16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrumSubdivision {
    pub id: &'static str,
    pub label: &'static str,
    note: NoteValue,
    triplet: bool,
}

impl DrumSubdivision {
    pub const SIXTEENTH: Self = Self { id: "1/16", label: "1/16", note: NoteValue::Sixteenth, triplet: false };
    pub const ALL: [Self; 8] = [
        Self { id: "1/4", label: "1/4", note: NoteValue::Quarter, triplet: false },
        Self { id: "1/4T", label: "1/4 triplet", note: NoteValue::Quarter, triplet: true },
        Self { id: "1/8", label: "1/8", note: NoteValue::Eighth, triplet: false },
        Self { id: "1/8T", label: "1/8 triplet", note: NoteValue::Eighth, triplet: true },
        Self::SIXTEENTH,
        Self { id: "1/16T", label: "1/16 triplet", note: NoteValue::Sixteenth, triplet: true },
        Self { id: "1/32", label: "1/32", note: NoteValue::ThirtySecond, triplet: false },
        Self { id: "1/32T", label: "1/32 triplet", note: NoteValue::ThirtySecond, triplet: true },
    ];

    pub fn ticks(self) -> i64 {
        let ticks = self.note.ticks();
        if self.triplet { ticks * 2 / 3 } else { ticks }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DrumDirection {
    #[default]
    Forward = 0,
    Reverse = 1,
    Alternating = 2,
}

impl DrumDirection {
    pub const ALL: [Self; 3] = [Self::Forward, Self::Reverse, Self::Alternating];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Reverse => "reverse",
            Self::Alternating => "alternating",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Forward => "Forward",
            Self::Reverse => "Reverse",
            Self::Alternating => "Alternating",
        }
    }

    fn cell(self, step: i64, length: u8) -> u8 {
        let length = i64::from(length.clamp(1, STEPS));
        match self {
            Self::Forward => step.rem_euclid(length) as u8,
            Self::Reverse => (length - 1 - step.rem_euclid(length)) as u8,
            Self::Alternating if length == 1 => 0,
            Self::Alternating => {
                // Traverse the endpoints once each, even when turning around.
                let period = (length - 1) * 2;
                let phase = step.rem_euclid(period);
                phase.min(period - phase) as u8
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrumPatternLane {
    pub note: u8,
    pub steps: u16,
    pub length: u8,
    pub swing: u8,
    pub offset_ticks: i16,
    pub subdivision: DrumSubdivision,
    pub direction: DrumDirection,
}

impl DrumPatternLane {
    pub fn is_step_enabled(self, ordinal: i64) -> bool {
        self.steps & (1 << self.direction.cell(ordinal, self.length)) != 0
    }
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
            let ticks = lane_control(insert, SUBDIVISION, suffix);
            let subdivision =
                DrumSubdivision::ALL.into_iter().find(|subdivision| subdivision.ticks() as f32 == ticks).unwrap_or(DrumSubdivision::SIXTEENTH);
            let direction = DrumDirection::ALL.get(lane_control(insert, DIRECTION, suffix) as usize).copied().unwrap_or_default();
            Some(DrumPatternLane { note, steps: packed as u16, length, swing, offset_ticks, subdivision, direction })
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
    let subdivision = lane.map_or(DrumSubdivision::SIXTEENTH, |lane| lane.subdivision);
    let ticks = if subdivision == DrumSubdivision::SIXTEENTH { 0.0 } else { subdivision.ticks() as f32 };
    set_lane_control(insert, SUBDIVISION, note, ticks);
    set_lane_control(insert, DIRECTION, note, lane.map_or(0.0, |lane| f32::from(lane.direction as u8)));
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
