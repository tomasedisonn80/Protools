//! User-defined source timestamps, stored in session samples independently of the file header.

use crate::soundcraft_time::{MAX_POSITION, Samples};
use crate::{Clip, Session, SourceId};

pub const USER_TIMESTAMP_PREFIX: &str = "source.user_timestamp.";

fn key(source: SourceId) -> String {
    format!("{USER_TIMESTAMP_PREFIX}{}", source.0)
}

pub fn source_user_timestamp(session: &Session, source: SourceId) -> Option<Samples> {
    let value = *session.edit.values.get(&key(source))?;
    if value.fract() == 0.0 && value.abs() <= MAX_POSITION as f64 { Some(value as Samples) } else { None }
}

pub fn set_source_user_timestamp(session: &mut Session, source: SourceId, timestamp: Option<Samples>) {
    if let Some(timestamp) = timestamp {
        // The session position range fits exactly in the edit-value map's f64 representation.
        session.edit.values.insert(key(source), timestamp as f64);
    } else {
        session.edit.values.remove(&key(source));
    }
}

pub fn clip_user_timestamp(session: &Session, clip: &Clip) -> Option<Samples> {
    source_user_timestamp(session, clip.source()?)?.checked_add(clip.source_offset())
}
