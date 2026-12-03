//! Stored routing for built-in inserts that accept a separate detector input.

use crate::{BusId, ChannelFormat, EditState, INSERT_SLOTS, TrackId, TrackKind};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "mix.insert_key.";
pub const COMPRESSOR: &str = "compressor";

/// Only these strips read mix buses by the time their inserts are processed.
pub fn supports_insert_key(kind: TrackKind, plugin: &str) -> bool {
    matches!(kind, TrackKind::Aux | TrackKind::Folder) && plugin == COMPRESSOR
}

pub fn supports_key_format(format: ChannelFormat) -> bool {
    matches!(format, ChannelFormat::Mono | ChannelFormat::Stereo)
}

pub fn insert_keys(edit: &EditState) -> impl Iterator<Item = (TrackId, usize, BusId)> + '_ {
    edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|flag| flag.strip_prefix(PREFIX)).filter_map(|key| {
        let (track, key) = key.split_once('.')?;
        let (slot, bus) = key.split_once('.')?;
        let slot = slot.parse().ok().filter(|&slot| slot < INSERT_SLOTS)?;
        Some((TrackId(track.parse().ok()?), slot, BusId(bus.parse().ok()?)))
    })
}

fn slot_prefix(track: TrackId, slot: usize) -> String {
    format!("{PREFIX}{}.{slot}.", track.0)
}

pub fn insert_key(edit: &EditState, track: TrackId, slot: usize) -> Option<BusId> {
    let prefix = slot_prefix(track, slot);
    edit.flags
        .range::<str, _>((Included(prefix.as_str()), Unbounded))
        .map_while(|flag| flag.strip_prefix(&prefix))
        .find_map(|bus| bus.parse().ok().map(BusId))
}

pub fn set_insert_key(edit: &mut EditState, track: TrackId, slot: usize, bus: Option<BusId>) {
    let prefix = slot_prefix(track, slot);
    let previous: Vec<_> =
        edit.flags.range::<str, _>((Included(prefix.as_str()), Unbounded)).take_while(|key| key.starts_with(&prefix)).cloned().collect();
    for key in previous {
        edit.flags.remove(&key);
    }
    if let Some(bus) = bus {
        edit.flags.insert(format!("{prefix}{}", bus.0));
    }
}

pub fn is_key_setting(key: &str) -> bool {
    key.starts_with(PREFIX)
}
