//! Named ADM delivery groups and single-group membership by stable track ID.

use crate::{EditState, TrackId, TrackKind};

const NAME: &str = "delivery.group.name.";
const MEMBER: &str = "delivery.group.track.";
const LAST_ID: &str = "delivery.group.last_id";
pub const MAX_ID: u16 = 0xEFFE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Group<'a> {
    pub id: u16,
    pub name: &'a str,
}

pub fn groups(edit: &EditState) -> Vec<Group<'_>> {
    let mut names = edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(NAME), std::ops::Bound::Unbounded))
        .map_while(|flag| flag.strip_prefix(NAME))
        .filter_map(|entry| {
            let (id, name) = entry.split_once('=')?;
            let id = id.parse::<u16>().ok().filter(|id| (1..=MAX_ID).contains(id))?;
            Some(Group { id, name })
        })
        .collect::<Vec<_>>();
    names.sort_unstable_by_key(|group| group.id);
    names.dedup_by_key(|group| group.id);
    names
}

pub fn supports(kind: TrackKind) -> bool {
    matches!(kind, TrackKind::Audio | TrackKind::Aux | TrackKind::Instrument)
}

pub fn next_id(edit: &EditState) -> Option<u16> {
    let last = edit.value(LAST_ID, 0.0).clamp(0.0, f64::from(MAX_ID)) as u16;
    let last = groups(edit).last().map_or(last, |group| last.max(group.id));
    last.checked_add(1).filter(|id| *id <= MAX_ID)
}

pub fn store(edit: &mut EditState, id: u16, name: &str) {
    let key = format!("{NAME}{id}=");
    edit.flags.retain(|value| !value.starts_with(&key));
    edit.flags.insert(format!("{key}{name}"));
    let last = edit.value(LAST_ID, 0.0).max(f64::from(id));
    edit.values.insert(LAST_ID.to_owned(), last);
}

pub fn remove(edit: &mut EditState, id: u16) {
    let key = format!("{NAME}{id}=");
    edit.flags.retain(|value| !value.starts_with(&key));
    edit.values.retain(|key, value| !key.starts_with(MEMBER) || *value != f64::from(id));
}

pub fn membership(edit: &EditState, track: TrackId) -> Option<u16> {
    let raw = edit.values.get(&format!("{MEMBER}{track}")).copied()?;
    ((1.0..=f64::from(MAX_ID)).contains(&raw) && raw.fract() == 0.0).then_some(raw as u16)
}

pub fn assign(edit: &mut EditState, track: TrackId, group: Option<u16>) {
    let key = format!("{MEMBER}{track}");
    if let Some(id) = group {
        edit.values.insert(key, f64::from(id));
    } else {
        edit.values.remove(&key);
    }
}
