//! The editable Drum Synth step pattern stored with its instrument.
use crate::{Insert, drum_samples::DRUM_SYNTH_ID, soundcraft_time::NoteValue};
use std::ops::Bound::{Included, Unbounded};

pub const MAX_EXPORT_BARS: u8 = 64;
pub const STEPS: u8 = 16;
const ENABLED: &str = "drum_pattern.enabled";
const LANE: &str = "drum_pattern.lane.";
const SWING: &str = "drum_pattern.swing.";
const OFFSET: &str = "drum_pattern.offset.";
const SUBDIVISION: &str = "drum_pattern.subdivision.";
const DIRECTION: &str = "drum_pattern.direction.";
const PROBABILITY: &str = "drum_pattern.probability.";
const PITCH: &str = "drum_pattern.pitch.";
const PAN: &str = "drum_pattern.pan.";
const VELOCITY: &str = "drum_pattern.velocity.";
pub const DEFAULT_STEP_VELOCITY: u8 = 100;
pub const MAX_STEP_PITCH: i8 = 24;
const SEED: &str = "drum_pattern.seed";
// Exactly representable as a session parameter.
pub const MAX_SEED: u32 = 0xFF_FFFF;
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
    pub fn enabled_cell(self, ordinal: i64) -> Option<u8> {
        let cell = self.direction.cell(ordinal, self.length);
        (self.steps & (1 << cell) != 0).then_some(cell + 1)
    }
}

pub fn seed(insert: &Insert) -> u32 {
    (insert.params.get(SEED).copied().unwrap_or(0.0) as u32).min(MAX_SEED)
}

pub fn set_seed(insert: &mut Insert, value: u32) {
    if value == 0 {
        insert.params.remove(SEED);
    } else {
        insert.params.insert(SEED.into(), value.min(MAX_SEED) as f32);
    }
}

pub fn step_probability(insert: &Insert, note: u8, step: u8) -> u8 {
    step_control(insert, PROBABILITY, note, step).map_or(100, |value| value.round().clamp(0.0, 100.0) as u8)
}

/// Step numbers in the model and commands are one-based.
pub fn set_step_probability(insert: &mut Insert, note: u8, step: u8, percent: u8) {
    set_step_control(insert, PROBABILITY, note, step, (percent < 100).then_some(f32::from(percent)));
}

pub fn step_pitch(insert: &Insert, note: u8, step: u8) -> i8 {
    let limit = f32::from(MAX_STEP_PITCH);
    step_control(insert, PITCH, note, step).map_or(0, |value| value.round().clamp(-limit, limit) as i8)
}

pub fn set_step_pitch(insert: &mut Insert, note: u8, step: u8, semitones: i8) {
    set_step_control(insert, PITCH, note, step, (semitones != 0).then_some(f32::from(semitones)));
}

pub fn step_pan(insert: &Insert, note: u8, step: u8) -> i8 {
    step_control(insert, PAN, note, step).map_or(0, |value| value.round().clamp(-100.0, 100.0) as i8)
}

pub fn set_step_pan(insert: &mut Insert, note: u8, step: u8, pan: i8) {
    set_step_control(insert, PAN, note, step, (pan != 0).then_some(f32::from(pan)));
}

pub fn step_velocity(insert: &Insert, note: u8, step: u8) -> u8 {
    step_control(insert, VELOCITY, note, step).map_or(DEFAULT_STEP_VELOCITY, |value| value.round().clamp(1.0, 127.0) as u8)
}

pub fn set_step_velocity(insert: &mut Insert, note: u8, step: u8, velocity: u8) {
    set_step_control(insert, VELOCITY, note, step, (velocity != DEFAULT_STEP_VELOCITY).then_some(f32::from(velocity)));
}

fn step_control(insert: &Insert, prefix: &str, note: u8, step: u8) -> Option<f32> {
    use std::io::Write;
    let mut bytes = [0; 40];
    let mut remainder = bytes.as_mut_slice();
    write!(remainder, "{prefix}{note:03}.{step:02}").ok()?;
    let unused = remainder.len();
    let key = std::str::from_utf8(&bytes[..bytes.len() - unused]).ok()?;
    insert.params.get(key).copied().filter(|value| value.is_finite())
}

fn set_step_control(insert: &mut Insert, prefix: &str, note: u8, step: u8, value: Option<f32>) {
    let key = format!("{prefix}{note:03}.{step:02}");
    if let Some(value) = value {
        insert.params.insert(key, value);
    } else {
        insert.params.remove(&key);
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
        let probability = format!("{PROBABILITY}{note:03}.");
        let pitch = format!("{PITCH}{note:03}.");
        let pan = format!("{PAN}{note:03}.");
        let velocity = format!("{VELOCITY}{note:03}.");
        insert
            .params
            .retain(|key, _| !key.starts_with(&probability) && !key.starts_with(&pitch) && !key.starts_with(&pan) && !key.starts_with(&velocity));
        insert.params.remove(&key);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrumPatternStrike {
    pub tick: i64,
    pub note: u8,
    pub cell: u8,
    pub velocity: u8,
    /// A short gate suitable for transmitting a one-shot strike over MIDI.
    pub gate_ticks: i64,
}

/// Iterate strikes in an absolute musical window, in lane order. The host can map the same
/// events to audio frames or export ticks. The pattern's live playback switch is separate.
pub fn strikes(insert: &Insert, window: std::ops::Range<f64>) -> impl Iterator<Item = DrumPatternStrike> + '_ {
    let seed = seed(insert);
    let valid = window.start.is_finite() && window.end.is_finite() && !window.is_empty();
    lanes(insert).filter(move |lane| valid && lane.steps != 0).flat_map(move |lane| {
        let stride = lane.subdivision.ticks();
        let offset = i64::from(lane.offset_ticks);
        let swing = (stride * i64::from(lane.swing) + 150) / 300;
        let step_at = |tick: f64| (tick / stride as f64).floor().max(0.0) as i64;
        let first = step_at(window.start - (offset + swing) as f64);
        let last = step_at(window.end - offset as f64);
        let window = window.clone();
        (first..=last).filter_map(move |ordinal| {
            let cell = lane.enabled_cell(ordinal)?;
            let delay = if ordinal & 1 == 0 { offset } else { offset + swing };
            let tick = ordinal.saturating_mul(stride).saturating_add(delay);
            if !window.contains(&(tick as f64)) || !plays(step_probability(insert, lane.note, cell), seed, lane.note, ordinal) {
                return None;
            }
            Some(DrumPatternStrike { tick, note: lane.note, cell, velocity: step_velocity(insert, lane.note, cell), gate_ticks: stride / 4 })
        })
    })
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
