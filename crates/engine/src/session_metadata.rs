use soundcraft_model::Session;

// The shared session schema already persists document-specific edit flags. Use a namespaced
// entry, as Score Setup does, so older files need no migration and older readers preserve it.
const CREDITS_KEY: &str = "session.credits=";

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionCredits {
    pub title: String,
    pub artists: Vec<String>,
    pub contributors: Vec<String>,
    pub recording_location: String,
}

impl SessionCredits {
    pub fn from_session(session: &Session) -> Self {
        session.edit.flags.iter().find_map(|flag| serde_json::from_str(flag.strip_prefix(CREDITS_KEY)?).ok()).unwrap_or_default()
    }

    pub(crate) fn store(&self, session: &mut Session) -> serde_json::Result<()> {
        let encoded = if *self == Self::default() { None } else { Some(serde_json::to_string(self)?) };
        session.edit.flags.retain(|flag| !flag.starts_with(CREDITS_KEY));
        if let Some(encoded) = encoded {
            session.edit.flags.insert(format!("{CREDITS_KEY}{encoded}"));
        }
        Ok(())
    }
}

/// The full tempo map, including events beyond the current end of the recorded media.
pub fn tempo_range(session: &Session) -> (f64, f64) {
    let initial = session.tempo.tempo_at_tick(0);
    session.tempo.tempos().iter().fold((initial, initial), |(min, max), event| (min.min(event.bpm), max.max(event.bpm)))
}
