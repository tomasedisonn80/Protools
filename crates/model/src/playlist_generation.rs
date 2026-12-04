//! Stable identities shared by the playlists of one group take.

use crate::{EditState, TrackId};
use std::ops::Bound::{Included, Unbounded};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TakeGeneration {
    pub id: u64,
    pub number: u64,
}

fn prefix(track: TrackId) -> String {
    format!("playlist.generation.{track}.")
}

fn decode(entry: &str) -> Option<(usize, TakeGeneration)> {
    let (index, generation) = entry.split_once('=')?;
    let (id, number) = generation.split_once(':')?;
    Some((index.parse().ok()?, TakeGeneration { id: id.parse().ok()?, number: number.parse().ok()? }))
}

pub fn generations(edit: &EditState, track: TrackId) -> impl Iterator<Item = (usize, TakeGeneration)> + '_ {
    let key = prefix(track);
    let start = key.clone();
    edit.flags.range((Included(start), Unbounded)).map_while(move |entry| entry.strip_prefix(&key)).filter_map(decode)
}

pub fn get(edit: &EditState, track: TrackId, index: usize) -> Option<TakeGeneration> {
    let prefix = prefix(track);
    let key = format!("{prefix}{index}=");
    let entry = edit.flags.range::<str, _>((Included(key.as_str()), Unbounded)).next().filter(|entry| entry.starts_with(&key))?;
    decode(entry.strip_prefix(&prefix)?).map(|(_, generation)| generation)
}

pub fn set(edit: &mut EditState, track: TrackId, index: usize, generation: TakeGeneration) {
    let key = format!("{}{index}=", prefix(track));
    if let Some(previous) = edit.flags.range::<str, _>((Included(key.as_str()), Unbounded)).next().filter(|line| line.starts_with(&key)).cloned() {
        edit.flags.remove(&previous);
    }
    edit.flags.insert(format!("{key}{}:{}", generation.id, generation.number));
}

pub(crate) fn reindex(edit: &mut EditState, track: TrackId, remap: &impl Fn(usize) -> Option<usize>) {
    let prefix = prefix(track);
    let records: Vec<_> =
        edit.flags.range::<str, _>((Included(prefix.as_str()), Unbounded)).take_while(|entry| entry.starts_with(&prefix)).cloned().collect();
    for record in &records {
        edit.flags.remove(record);
    }
    for record in records {
        if let Some((index, generation)) = record.strip_prefix(&prefix).and_then(decode)
            && let Some(index) = remap(index)
        {
            set(edit, track, index, generation);
        }
    }
}
