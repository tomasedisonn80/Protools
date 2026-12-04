//! Session source references for the built-in drum kit.
use crate::{Insert, SourceId};

pub const DRUM_SYNTH_ID: &str = "drum_synth";
const PREFIX: &str = "drum_sample.";

fn parse(key: &str) -> Option<(u8, SourceId)> {
    let (note, source) = key.strip_prefix(PREFIX)?.split_once('.')?;
    if note.len() != 3 || !note.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some((note.parse::<u8>().ok().filter(|note| *note <= 127)?, SourceId(source.parse().ok()?)))
}

/// The source id is stored in the parameter key, keeping all 64 bits in the existing insert format.
pub fn drum_samples(insert: &Insert) -> impl Iterator<Item = (u8, SourceId)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    let mut previous = None;
    insert
        .params
        .range::<str, _>((Included(PREFIX), Unbounded))
        .take_while(|(key, _)| insert.plugin == DRUM_SYNTH_ID && key.starts_with(PREFIX))
        .filter_map(|(key, _)| parse(key))
        .filter(move |(note, _)| previous.replace(*note) != Some(*note))
}

pub fn set_drum_sample(insert: &mut Insert, note: u8, source: Option<SourceId>) {
    insert.params.retain(|key, _| !parse(key).is_some_and(|(pad, _)| pad == note));
    if let Some(source) = source {
        insert.params.insert(format!("{PREFIX}{note:03}.{}", source.0), 1.0);
    }
}

pub fn instrument_sources(insert: &Insert) -> impl Iterator<Item = SourceId> + '_ {
    insert.sample.into_iter().chain(drum_samples(insert).map(|(_, source)| source))
}
