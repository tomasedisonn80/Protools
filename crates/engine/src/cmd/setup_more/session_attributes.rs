use super::{bad, session_playlists};
use crate::Result;
use serde_json::Value;
use soundcraft_model::{Session, SourceId, Track, TrackId, TrackKind};
use std::collections::BTreeMap;

const COMMAND: &str = "file.import_session_data";

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Selection {
    pub(super) clips: bool,
    comments: bool,
    pub(super) inserts: bool,
    overlay: bool,
}

impl Selection {
    fn attributes(value: &Value) -> Result<Self> {
        let items = value.as_array().ok_or_else(|| bad(COMMAND, "`attributes` must be a list"))?;
        if items.is_empty() {
            return Err(bad(COMMAND, "Choose at least one track attribute to import"));
        }
        let mut choices = Self::default();
        for item in items {
            match item.as_str() {
                Some("clips") => choices.clips = true,
                Some("comments") => choices.comments = true,
                Some("inserts") => choices.inserts = true,
                _ => return Err(bad(COMMAND, "Track attributes must be clips, comments or inserts")),
            }
        }
        Ok(choices)
    }

    pub(super) fn from_request(params: &Value, target: Option<TrackId>) -> Result<Option<Self>> {
        let attributes = params.get("attributes").map(Self::attributes).transpose()?;
        let mut selected = attributes.or_else(|| target.map(|_| Self { clips: true, ..Self::default() }));
        if let Some(mode) = params.get("playlist_mode") {
            let selection = selected
                .as_mut()
                .filter(|selection| selection.clips && target.is_some())
                .ok_or_else(|| bad(COMMAND, "Choose an existing destination track and include clips to set playlist mode"))?;
            selection.overlay = match mode.as_str() {
                Some("replace") => false,
                Some("overlay") => true,
                _ => return Err(bad(COMMAND, "Playlist mode must be replace or overlay")),
            };
        }
        Ok(selected)
    }

    pub(super) fn prepare(self, session: &Session, picked: &mut [Track], target: Option<TrackId>) -> Result<()> {
        if self.overlay {
            let [donor] = &mut *picked else { return Err(bad(COMMAND, "Choose one donor track to overlay")) };
            session_playlists::keep_active(donor)?;
        }
        if self.clips && picked.iter().flat_map(|track| &track.playlists).flat_map(|playlist| &playlist.clips).any(|clip| clip.is_video()) {
            return Err(bad(COMMAND, "Importing selected track clips requires audio or MIDI clips"));
        }
        let Some(target) = target else { return Ok(()) };
        let [donor] = picked else { return Err(bad(COMMAND, "Choose one donor track when importing into an existing track")) };
        let target = session.track(target).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
        if (self.clips || self.inserts) && (donor.kind != target.kind || donor.format != target.format) {
            return Err(bad(COMMAND, "Choose a donor and destination of the same track type and width for clips or inserts"));
        }
        if self.clips && (!matches!(donor.kind, TrackKind::Audio | TrackKind::Midi | TrackKind::Instrument) || donor.playlists.is_empty()) {
            return Err(bad(COMMAND, "Choose an audio, MIDI or instrument donor with playlists"));
        }
        Ok(())
    }

    pub(super) fn apply(
        self,
        session: &mut Session,
        document: &Session,
        picked: Vec<Track>,
        targets: &[TrackId],
        sources: &BTreeMap<u64, SourceId>,
    ) -> Result<Vec<TrackId>> {
        if !targets.is_empty() && targets.len() != picked.len() {
            return Err(bad(COMMAND, "Each donor needs one approved destination"));
        }
        let mut output = Vec::new();
        let mut names = BTreeMap::new();
        for (index, mut donor) in picked.into_iter().enumerate() {
            let target = targets.get(index).copied();
            let id = target.unwrap_or_else(|| session.add_track(donor.kind, donor.format, Some(&donor.name)));
            if self.clips {
                session_playlists::remap_clips(session, document, &mut donor, sources, &mut names);
                if self.overlay {
                    session_playlists::overlay(session, id, &mut donor)?;
                } else {
                    session_playlists::replace(session, id, &mut donor)?;
                }
            }
            let track = session.track_mut(id).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
            if target.is_none() && self.clips {
                track.ticks_timebase = donor.ticks_timebase;
            }
            if self.comments {
                track.comments = donor.comments;
            }
            if self.inserts {
                for insert in donor.mixer.inserts.iter_mut().flatten() {
                    insert.sample = insert.sample.and_then(|sample| sources.get(&sample.0).copied());
                }
                track.mixer.inserts = donor.mixer.inserts;
            }
            output.push(id);
        }
        session.edit.selected_tracks.clone_from(&output);
        Ok(output)
    }
}
