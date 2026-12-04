//! Session source references for the built-in drum kit.
use crate::{Insert, SourceId};

pub const DRUM_SYNTH_ID: &str = "drum_synth";
pub const MAX_DRUM_SAMPLE_SLOT: u8 = 24;
pub const MAX_DRUM_SAMPLE_GAIN: f32 = 2.0;
const PREFIX: &str = "drum_sample.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrumLayer {
    pub note: u8,
    pub minimum_velocity: u8,
    pub slot: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrumSample {
    pub source: SourceId,
    pub gain: f32,
}

fn digits(value: &str, width: usize, range: std::ops::RangeInclusive<u8>) -> Option<u8> {
    (value.len() == width && value.as_bytes().iter().all(u8::is_ascii_digit))
        .then(|| value.parse::<u8>().ok())
        .flatten()
        .filter(|value| range.contains(value))
}

fn parse(key: &str) -> Option<(DrumLayer, SourceId)> {
    let mut parts = key.strip_prefix(PREFIX)?.split('.');
    let note = digits(parts.next()?, 3, 0..=127)?;
    let mut source = parts.next()?;
    let mut layer = DrumLayer { note, minimum_velocity: 1, slot: 1 };
    if let Some(next) = parts.next() {
        layer.minimum_velocity = digits(source, 3, 1..=127)?;
        source = next;
    }
    if let Some(next) = parts.next() {
        layer.slot = digits(source, 2, 1..=MAX_DRUM_SAMPLE_SLOT)?;
        source = next;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((layer, SourceId(source.parse().ok()?)))
}

/// The source id is stored in the parameter key, keeping all 64 bits in the existing insert format.
pub fn drum_samples(insert: &Insert) -> impl Iterator<Item = (DrumLayer, DrumSample)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    let mut note = None;
    let mut seen = [0u32; 128];
    insert
        .params
        .range::<str, _>((Included(PREFIX), Unbounded))
        .take_while(|(key, _)| insert.plugin == DRUM_SYNTH_ID && key.starts_with(PREFIX))
        .filter_map(move |(key, &gain)| {
            let (layer, source) = parse(key)?;
            if note.replace(layer.note) != Some(layer.note) {
                seen.fill(0);
            }
            let mask = 1u32 << layer.slot;
            let velocity = &mut seen[usize::from(layer.minimum_velocity)];
            let new = *velocity & mask == 0;
            *velocity |= mask;
            new.then_some((layer, DrumSample { source, gain: gain.clamp(0.0, MAX_DRUM_SAMPLE_GAIN) }))
        })
}

pub fn set_drum_sample(insert: &mut Insert, layer: DrumLayer, sample: Option<DrumSample>) {
    insert.params.retain(|key, _| parse(key).is_none_or(|(pad, _)| pad != layer));
    if let Some(DrumSample { source, gain }) = sample {
        let DrumLayer { note, minimum_velocity, slot } = layer;
        let key = match (minimum_velocity, slot) {
            (1, 1) => format!("{PREFIX}{note:03}.{}", source.0),
            (_, 1) => format!("{PREFIX}{note:03}.{minimum_velocity:03}.{}", source.0),
            _ => format!("{PREFIX}{note:03}.{minimum_velocity:03}.{slot:02}.{}", source.0),
        };
        insert.params.insert(key, gain);
    }
}

pub fn instrument_sources(insert: &Insert) -> impl Iterator<Item = SourceId> + '_ {
    insert.sample.into_iter().chain(drum_samples(insert).map(|(_, sample)| sample.source))
}

const CYCLE_PREFIX: &str = "drum_round_robin.";

pub fn drum_round_robin_pads(insert: &Insert) -> u128 {
    use std::ops::Bound::{Included, Unbounded};
    insert
        .params
        .range::<str, _>((Included(CYCLE_PREFIX), Unbounded))
        .take_while(|(key, _)| insert.plugin == DRUM_SYNTH_ID && key.starts_with(CYCLE_PREFIX))
        .filter_map(|(key, value)| {
            let note = digits(key.strip_prefix(CYCLE_PREFIX)?, 3, 0..=127)?;
            (*value == 1.0).then_some(note)
        })
        .fold(0, |mask, note| mask | 1u128 << note)
}

pub fn set_drum_round_robin(insert: &mut Insert, note: u8, enabled: bool) {
    let key = format!("{CYCLE_PREFIX}{note:03}");
    if enabled {
        insert.params.insert(key, 1.0);
    } else {
        insert.params.remove(&key);
    }
}

const DELAY_PREFIX: &str = "drum_delay_send.";

pub fn drum_delay_sends(insert: &Insert) -> [u8; 128] {
    use std::ops::Bound::{Included, Unbounded};
    let mut levels = [0; 128];
    if insert.plugin == DRUM_SYNTH_ID {
        for (key, &value) in insert.params.range::<str, _>((Included(DELAY_PREFIX), Unbounded)).take_while(|(key, _)| key.starts_with(DELAY_PREFIX)) {
            if let Some(note) = key.strip_prefix(DELAY_PREFIX).and_then(|note| digits(note, 3, 0..=127)) {
                levels[usize::from(note)] = value.round().clamp(0.0, 100.0) as u8;
            }
        }
    }
    levels
}

pub fn set_drum_delay_send(insert: &mut Insert, note: u8, amount: u8) {
    let key = format!("{DELAY_PREFIX}{note:03}");
    if amount == 0 {
        insert.params.remove(&key);
    } else {
        insert.params.insert(key, f32::from(amount.min(100)));
    }
}
