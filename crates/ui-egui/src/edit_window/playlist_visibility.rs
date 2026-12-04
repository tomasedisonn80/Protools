//! Per-document view state for alternate lanes.

use soundcraft_model::{Track, TrackId};
use soundcraft_time::Range;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub(crate) struct PlaylistVisibility {
    // Playlist names can repeat. Keep the occurrence among matching names so unique names
    // retain their view state when playlists are inserted or the active playlist changes.
    hidden: HashMap<TrackId, Vec<(String, usize)>>,
    selection_filtered: HashSet<TrackId>,
}

impl PlaylistVisibility {
    pub(crate) fn is_shown(&self, track: &Track, index: usize) -> bool {
        let Some(playlist) = track.playlists.get(index) else { return false };
        if index == track.active_playlist {
            return false;
        }
        self.hidden.get(&track.id).is_none_or(|hidden| {
            !hidden.iter().any(|(name, occurrence)| playlist.name == *name && name_occurrence(track, index, name) == *occurrence)
        })
    }

    /// The effective lane visibility combines the explicit lane choice and the current selection.
    pub(super) fn lane_is_shown(&self, track: &Track, index: usize, selection: Range) -> bool {
        self.is_shown(track, index)
            && (selection.is_empty() || !self.filters_selection(track.id) || track.playlists[index].clips_in(selection).next().is_some())
    }

    pub(super) fn filters_selection(&self, track: TrackId) -> bool {
        self.selection_filtered.contains(&track)
    }

    pub(super) fn set_selection_filter(&mut self, track: TrackId, filtered: bool) {
        if filtered {
            self.selection_filtered.insert(track);
        } else {
            self.selection_filtered.remove(&track);
        }
    }

    pub(crate) fn set_shown(&mut self, track: &Track, index: usize, shown: bool) {
        let Some(playlist) = track.playlists.get(index).filter(|_| index != track.active_playlist) else { return };
        let occurrence = name_occurrence(track, index, &playlist.name);
        if shown {
            if let Some(hidden) = self.hidden.get_mut(&track.id) {
                hidden.retain(|(name, number)| *name != playlist.name || *number != occurrence);
                if hidden.is_empty() {
                    self.hidden.remove(&track.id);
                }
            }
        } else if self.is_shown(track, index) {
            self.hidden.entry(track.id).or_default().push((playlist.name.clone(), occurrence));
        }
    }
}

fn name_occurrence(track: &Track, index: usize, name: &str) -> usize {
    track.playlists[..index].iter().filter(|playlist| playlist.name == name).count()
}
