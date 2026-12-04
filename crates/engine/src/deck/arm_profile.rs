use serde::Serialize;
use soundcraft_model::{Session, TrackId};
use std::collections::BTreeMap;

pub(crate) const SELECTED: &str = "deck.channel_profile";
const PREFIX: &str = "deck.channel_profiles/";

#[derive(Serialize)]
pub struct DeckChannelProfiles {
    pub selected: Option<String>,
    pub profiles: BTreeMap<String, BTreeMap<TrackId, u8>>,
}

impl DeckChannelProfiles {
    pub fn from_session(session: &Session) -> Self {
        let mut profiles = BTreeMap::<String, BTreeMap<TrackId, u8>>::new();
        for (key, &value) in &session.edit.values {
            let Some((name, track)) = key.strip_prefix(PREFIX).and_then(|key| key.rsplit_once('/')) else { continue };
            let Ok(id) = track.parse::<u64>() else { continue };
            let id = TrackId(id);
            if (1.0..=64.0).contains(&value) && value.fract() == 0.0 && session.track(id).is_some_and(|track| track.kind.has_playlist()) {
                profiles.entry(name.into()).or_default().insert(id, value as u8);
            }
        }
        let prefix = format!("{SELECTED}=");
        let selected = session
            .edit
            .flags
            .range(prefix.clone()..)
            .next()
            .and_then(|flag| flag.strip_prefix(&prefix))
            .filter(|name| profiles.contains_key(*name))
            .map(str::to_owned);
        Self { selected, profiles }
    }

    pub(crate) fn key(profile: &str, track: TrackId) -> String {
        format!("{PREFIX}{profile}/{}", track.0)
    }
}
