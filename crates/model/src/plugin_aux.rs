//! Session assignments for auxiliary outputs that a hosted processor exposes separately.

use crate::{BusId, EditState, TrackId};

const PREFIX: &str = "mix.plugin_aux.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Route<'a> {
    pub track: TrackId,
    /// None addresses the instrument; Some uses a zero-based insert slot.
    pub slot: Option<usize>,
    pub port: u32,
    pub bus: BusId,
    pub plugin: &'a str,
}

pub fn routes(edit: &EditState) -> impl Iterator<Item = Route<'_>> {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|flag| flag.strip_prefix(PREFIX)).filter_map(|text| {
        let mut parts = text.splitn(5, ':');
        let track = TrackId(parts.next()?.parse().ok()?);
        let slot = match parts.next()? {
            "instrument" => None,
            slot => Some(slot.parse::<usize>().ok().filter(|&slot| slot < crate::INSERT_SLOTS)?),
        };
        let port = parts.next()?.parse().ok()?;
        let bus = BusId(parts.next()?.parse().ok()?);
        let plugin = parts.next()?;
        Some(Route { track, slot, port, bus, plugin })
    })
}

fn slot_prefix(track: TrackId, slot: Option<usize>) -> String {
    let slot = slot.map_or_else(|| "instrument".to_owned(), |slot| slot.to_string());
    format!("{PREFIX}{}:{slot}:", track.0)
}

pub fn clear_slot(edit: &mut EditState, track: TrackId, slot: Option<usize>) {
    let prefix = slot_prefix(track, slot);
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

pub fn set(edit: &mut EditState, track: TrackId, slot: Option<usize>, port: u32, plugin: &str, bus: Option<BusId>) {
    let prefix = format!("{}{port}:", slot_prefix(track, slot));
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if let Some(bus) = bus {
        edit.flags.insert(format!("{prefix}{}:{plugin}", bus.0));
    }
}
