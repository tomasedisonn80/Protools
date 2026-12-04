use soundcraft_model::{GROUP_PLAYLIST_ATTRIBUTE, Group, GroupId, Session, TrackId};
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

/// Expand explicit selections to active group siblings. A direct choice wins when a track is
/// selected explicitly, and tracks without a corresponding playlist keep their currently active one.
pub(super) fn expand(session: &Session, explicit: &[(TrackId, usize)]) -> BTreeMap<TrackId, usize> {
    let mut choices: BTreeMap<_, _> = explicit.iter().copied().collect();
    if session.edit.flag(soundcraft_model::GROUPS_SUSPENDED) {
        return choices;
    }
    for &(track, index) in explicit {
        for group in session.groups.iter().filter(|group| group.active && links_selection(group) && group.members.contains(&track)) {
            for &id in &group.members {
                if session.track(id).is_some_and(|track| track.kind.has_playlist() && index < track.playlists.len()) {
                    choices.entry(id).or_insert(index);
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
        let letter = (b'a'..=b'z').map(char::from).find(|letter| session.groups.iter().all(|group| group.letter != *letter)).unwrap_or('z');
        session.groups.push(Group { id, name: unique_name(session, &source.name), letter, members, ..source.clone() });
    }
}
