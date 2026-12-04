use crate::{EditState, Session, TrackId};

const STORED: &str = "edit.track_headers";
const MEMBER: &str = "edit.track_headers.";

pub fn contains(edit: &EditState, track: TrackId) -> bool {
    if edit.link_track_edit || !edit.flag(STORED) { edit.selected_tracks.contains(&track) } else { edit.flag(&format!("{MEMBER}{}", track.0)) }
}

pub fn tracks(session: &Session) -> Vec<TrackId> {
    session.tracks.iter().filter(|track| contains(&session.edit, track.id)).map(|track| track.id).collect()
}

pub fn set(edit: &mut EditState, tracks: &[TrackId]) {
    if edit.link_track_edit {
        edit.selected_tracks = tracks.to_vec();
    } else {
        clear(edit);
        edit.set_flag(STORED, true);
        edit.flags.extend(tracks.iter().map(|track| format!("{MEMBER}{}", track.0)));
    }
}

pub fn clear(edit: &mut EditState) {
    edit.set_flag(STORED, false);
    edit.flags.retain(|flag| !flag.starts_with(MEMBER));
}

pub fn initialize(edit: &mut EditState) {
    if !edit.link_track_edit && !edit.flag(STORED) {
        // Legacy sessions used one selection regardless of the old indicator.
        edit.link_track_edit = true;
    }
}
