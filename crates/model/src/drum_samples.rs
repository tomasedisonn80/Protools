//! Session source references for the built-in drum kit.
use crate::{Insert, SourceId};

pub const DRUM_SYNTH_ID: &str = "drum_synth";
const PREFIX: &str = "drum_sample.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrumLayer {
    pub note: u8,
    pub minimum_velocity: u8,
}

fn parse(key: &str) -> Option<(DrumLayer, SourceId)> {
    let (note, rest) = key.strip_prefix(PREFIX)?.split_once('.')?;
    if note.len() != 3 || !note.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    let note = note.parse::<u8>().ok().filter(|note| *note <= 127)?;
    let (minimum_velocity, source) = match rest.split_once('.') {
        Some((velocity, source)) if velocity.len() == 3 && velocity.as_bytes().iter().all(u8::is_ascii_digit) => {
            (velocity.parse::<u8>().ok().filter(|velocity| (1..=127).contains(velocity))?, source)
        }
        Some(_) => return None,
        None => (1, rest),
    };
    Some((DrumLayer { note, minimum_velocity }, SourceId(source.parse().ok()?)))
}

/// The source id is stored in the parameter key, keeping all 64 bits in the existing insert format.
pub fn drum_samples(insert: &Insert) -> impl Iterator<Item = (DrumLayer, SourceId)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    let mut note = None;
    let mut seen = 0u128;
    insert
        .params
        .range::<str, _>((Included(PREFIX), Unbounded))
        .take_while(|(key, _)| insert.plugin == DRUM_SYNTH_ID && key.starts_with(PREFIX))
        .filter_map(|(key, _)| parse(key))
        .filter(move |(layer, _)| {
            if note.replace(layer.note) != Some(layer.note) {
                seen = 0;
            }
            let mask = 1u128 << layer.minimum_velocity;
            let new = seen & mask == 0;
            seen |= mask;
            new
        })
}

pub fn set_drum_sample(insert: &mut Insert, layer: DrumLayer, source: Option<SourceId>) {
    insert.params.retain(|key, _| parse(key).is_none_or(|(pad, _)| pad != layer));
    if let Some(source) = source {
        let DrumLayer { note, minimum_velocity } = layer;
        let key = if minimum_velocity == 1 {
            format!("{PREFIX}{note:03}.{}", source.0)
        } else {
            format!("{PREFIX}{note:03}.{minimum_velocity:03}.{}", source.0)
        };
        insert.params.insert(key, 1.0);
    }
}

pub fn instrument_sources(insert: &Insert) -> impl Iterator<Item = SourceId> + '_ {
    insert.sample.into_iter().chain(drum_samples(insert).map(|(_, source)| source))
}
