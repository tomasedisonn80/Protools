use crate::group_keys::GroupKey;
use soundcraft_model::{
    GROUP_PLAYLIST_ATTRIBUTE, Group, GroupId, Session, TrackId,
    playlist_generation::{self, TakeGeneration},
};
use std::collections::{BTreeMap, HashSet};

fn links_selection(group: &Group) -> bool {
    group.attributes.iter().any(|attribute| attribute == GROUP_PLAYLIST_ATTRIBUTE)
}

pub(super) fn set_link(group: &mut Group, enabled: bool) {
    group.attributes.retain(|item| item != GROUP_PLAYLIST_ATTRIBUTE);
    if enabled {
        group.attributes.push(GROUP_PLAYLIST_ATTRIBUTE.to_owned());
    }
}

pub(super) fn linked_groups(session: &Session, track: TrackId) -> impl Iterator<Item = &Group> {
    let enabled = !session.edit.flag(soundcraft_model::GROUPS_SUSPENDED);
    session.groups.iter().filter(move |group| enabled && group.active && links_selection(group) && group.members.contains(&track))
}

pub(super) fn initialize_group(session: &mut Session, id: GroupId) {
    let flag = format!("playlist.generation.group.{}", id.0);
    if session.edit.flag(&flag) {
        return;
    }
    let Some(group) = session.group(id).filter(|group| links_selection(group)) else { return };
    let members = group.members.clone();
    let width = members.iter().filter_map(|&track| session.track(track)).map(|track| track.playlists.len()).max().unwrap_or_default();
    for index in 0..width {
        let known = members.iter().find_map(|&track| playlist_generation::get(&session.edit, track, index));
        let generation = known.unwrap_or_else(|| TakeGeneration { id: session.alloc(), number: index as u64 + 1 });
        for &track in &members {
            if session.track(track).is_some_and(|track| track.kind.has_playlist() && index < track.playlists.len())
                && playlist_generation::get(&session.edit, track, index).is_none()
            {
                playlist_generation::set(&mut session.edit, track, index, generation);
            }
        }
    }
    session.edit.set_flag(&flag, true);
}

#[derive(Clone, Copy)]
pub(super) enum TakeSelection {
    Index(usize),
    Missing(TakeGeneration),
}

/// Linked takes follow their shared generation even when insertion and removal change local indices.
/// Legacy, untracked takes retain ordinal selection until a shared generation is established.
pub(super) fn expand(session: &Session, explicit: &[(TrackId, usize)]) -> BTreeMap<TrackId, TakeSelection> {
    let mut choices: BTreeMap<_, _> = explicit.iter().map(|&(track, index)| (track, TakeSelection::Index(index))).collect();
    for &(track, index) in explicit {
        let generation = playlist_generation::get(&session.edit, track, index);
        for group in linked_groups(session, track) {
            for &id in &group.members {
                let Some(peer) = session.track(id).filter(|track| track.kind.has_playlist()) else { continue };
                if let Some(generation) = generation {
                    let matching =
                        playlist_generation::generations(&session.edit, id).find(|&(index, take)| index < peer.playlists.len() && take == generation);
                    choices
                        .entry(id)
                        .or_insert_with(|| matching.map_or(TakeSelection::Missing(generation), |(index, _)| TakeSelection::Index(index)));
                } else if index < peer.playlists.len() && playlist_generation::get(&session.edit, id, index).is_none() {
                    choices.entry(id).or_insert(TakeSelection::Index(index));
                }
            }
        }
    }
    choices
}

fn unique_name(session: &Session, source: &str) -> String {
    let base = if source.is_empty() { "Playlist Group" } else { source };
    let available = |name: &str| session.groups.iter().all(|group| group.name != name);
    if available(base) {
        return base.to_owned();
    }
    for index in 2..=session.groups.len().saturating_add(2) {
        let suffix = format!(" {index}");
        let mut name = base.to_owned();
        soundcraft_model::truncate_chars(&mut name, soundcraft_model::MAX_NAME_CHARS.saturating_sub(suffix.len()));
        name.push_str(&suffix);
        if available(&name) {
            return name;
        }
    }
    base.to_owned()
}

/// Only members actually imported into this session participate in a new group. Never match an
/// existing group or track by its name, letter or donor ID.
pub(super) fn import(session: &mut Session, donor: &Session, tracks: &BTreeMap<TrackId, TrackId>) {
    for source in donor.groups.iter().filter(|group| links_selection(group)) {
        let mut seen = HashSet::new();
        let members: Vec<_> = source.members.iter().filter_map(|id| tracks.get(id).copied()).filter(|id| seen.insert(*id)).collect();
        if members.len() < 2 {
            continue;
        }
        let id = GroupId(session.alloc());
        let mut group = Group { id, name: unique_name(session, &source.name), members, ..source.clone() };
        GroupKey::next(session).assign(&mut group);
        session.groups.push(group);
    }
}
