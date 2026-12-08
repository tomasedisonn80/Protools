//! Additional language programmes in the public ITU-R BS.2076 ADM interchange format.
//! In each programme, a shared bed content reference accompanies one dialogue content reference.

use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use soundcraft_model::{Session, TrackId, TrackKind, object_presentation};
use std::collections::HashSet;

pub(super) const LIMIT: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AudioPresentationPlan {
    pub bed: TrackId,
    pub dialogue: Vec<Dialogue>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Dialogue {
    pub track: TrackId,
    pub language: String,
    pub name: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct Programme {
    pub id: String,
    pub name: String,
    pub language: Option<String>,
    /// IDs of media-bearing ADM objects. A stereo bed is still one object.
    pub objects: Vec<String>,
}

impl AudioPresentationPlan {
    pub(super) fn tracks(&self, session: &Session) -> Result<Vec<TrackId>> {
        let bed = session.track(self.bed).ok_or_else(|| invalid("Choose an existing audio bed track"))?;
        if bed.kind != TrackKind::Audio || bed.inactive || bed.format.speakers().is_empty() || object_presentation::is_object(&session.edit, self.bed)
        {
            return Err(invalid("The shared bed must be an active speaker-layout audio track that is not an object"));
        }
        if !(2..=LIMIT).contains(&self.dialogue.len()) {
            return Err(invalid("Choose two to 32 alternative language tracks"));
        }
        let mut tracks = vec![self.bed];
        let mut languages = HashSet::new();
        let mut assigned = HashSet::from([self.bed]);
        for entry in &self.dialogue {
            validate_dialogue(session, entry, &mut assigned, &mut languages)?;
            tracks.push(entry.track);
        }
        Ok(tracks)
    }
}

fn validate_dialogue<'a>(session: &Session, entry: &'a Dialogue, tracks: &mut HashSet<TrackId>, languages: &mut HashSet<&'a str>) -> Result<()> {
    if !tracks.insert(entry.track) {
        return Err(invalid("Each language requires a distinct track separate from the shared bed"));
    }
    if !(2..=3).contains(&entry.language.len()) || !entry.language.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Err(invalid("Use lower-case two- or three-letter ISO language codes"));
    }
    if !languages.insert(&entry.language) {
        return Err(invalid("Use each language code only once"));
    }
    if entry.name.as_ref().is_some_and(|name| name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control)) {
        return Err(invalid("Use a nonempty programme name of at most 128 bytes without control characters"));
    }
    let track = session.track(entry.track).ok_or_else(|| invalid("Choose an existing audio track for each language"))?;
    if track.kind != TrackKind::Audio || track.inactive || track.channels() != 1 || !object_presentation::is_object(&session.edit, track.id) {
        return Err(invalid("Each language must use its own active mono audio object track"));
    }
    Ok(())
}

fn invalid(reason: &str) -> EngineError {
    EngineError::Io(reason.into())
}
