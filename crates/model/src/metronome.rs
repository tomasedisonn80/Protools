//! The optional mixer strip fed by the session metronome.
use crate::{Session, TrackId};

const ROUTED_CLICK: &str = "click.routed_track=";

pub fn routed_track(session: &Session) -> Option<TrackId> {
    session.edit.flags.iter().find_map(|flag| flag.strip_prefix(ROUTED_CLICK)?.parse().ok().map(TrackId))
}

pub fn set_routed_track(session: &mut Session, track: Option<TrackId>) {
    session.edit.flags.retain(|flag| !flag.starts_with(ROUTED_CLICK));
    if let Some(track) = track {
        session.edit.flags.insert(format!("{ROUTED_CLICK}{}", track.0));
    }
}
