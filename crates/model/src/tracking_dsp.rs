//! Session intent is independent of device presence or temporary insert bypasses.
use crate::{Session, Track, TrackId, TrackKind};

pub const ENABLED: &str = "tracking.dsp.enabled";
pub const HOST_PREFIX: &str = "tracking.dsp.host.";

pub fn pinned(session: &Session, track: TrackId) -> bool {
    session.edit.flag(&format!("{HOST_PREFIX}{}", track.0))
}

pub fn pin(session: &mut Session, track: TrackId, host: bool) {
    session.edit.set_flag(&format!("{HOST_PREFIX}{}", track.0), host);
}

pub fn requested(session: &Session, track: &Track) -> bool {
    session.edit.flag(ENABLED)
        && track.kind == TrackKind::Audio
        && !track.inactive
        && !track.frozen
        && (track.mixer.record_arm || track.mixer.input_monitor)
        && !pinned(session, track.id)
}
