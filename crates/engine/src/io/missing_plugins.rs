use super::{EngineError, Path, Result, Session};
use serde_json::json;
use soundcraft_model::TrackId;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// A saved plugin slot whose ID does not appear in the available host inventory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissingPlugin {
    pub plugin_id: String,
    pub track_id: TrackId,
    pub track_name: String,
    /// The insert letter or `instrument` for the instrument slot.
    pub slot: String,
}

#[derive(Default)]
struct Inventory {
    clap: OnceCell<HashSet<String>>,
    vst3: OnceCell<HashSet<[u8; 16]>>,
    au: OnceCell<HashSet<(u32, u32, u32)>>,
}

impl Inventory {
    /// Discover descriptors only for the formats in use. Parameter lookup would create an instance
    /// and run its construction code, which this inventory does not need.
    fn available(&self, id: &str) -> bool {
        if soundcraft_dsp::plugin_info(id).is_some() {
            return true;
        }
        if let Some(id) = soundcraft_clap_host::parse_id(id) {
            return self.clap.get_or_init(|| soundcraft_clap_host::scan().into_iter().map(|item| item.plugin_id).collect()).contains(id);
        }
        if let Some(id) = soundcraft_vst3_host::parse_id(id) {
            return self
                .vst3
                .get_or_init(|| soundcraft_vst3_host::scan().iter().filter_map(|item| soundcraft_vst3_host::parse_id(&item.id)).collect())
                .contains(&id);
        }
        if let Some(id) = soundcraft_au_host::parse_id(id) {
            return self
                .au
                .get_or_init(|| soundcraft_au_host::scan().iter().filter_map(|item| soundcraft_au_host::parse_id(&item.id)).collect())
                .contains(&id);
        }
        false
    }
}

/// Inspect saved inserts and instruments against the installed plugin descriptors.
pub fn missing_plugins(session: &Session) -> Vec<MissingPlugin> {
    let inventory = Inventory::default();
    let mut available = HashMap::new();
    let mut missing = Vec::new();
    for track in &session.tracks {
        let inserts = track.mixer.inserts.iter().enumerate().filter_map(|(slot, insert)| Some((Some(slot), insert.as_ref()?)));
        let instrument = track.instrument.iter().map(|instrument| (None, instrument));
        for (slot, insert) in inserts.chain(instrument) {
            if !*available.entry(insert.plugin.as_str()).or_insert_with(|| inventory.available(&insert.plugin)) {
                missing.push(MissingPlugin {
                    plugin_id: insert.plugin.clone(),
                    track_id: track.id,
                    track_name: track.name.clone(),
                    slot: slot.map_or_else(|| "instrument".to_owned(), |slot| char::from(b'A' + slot.min(25) as u8).to_string()),
                });
            }
        }
    }
    missing
}

pub(crate) fn export_missing_plugins(session: &Session, path: &str) -> Result<usize> {
    let plugins = missing_plugins(session);
    let body = json!({"session": session.name, "missing_plugins": plugins});
    let bytes = serde_json::to_vec_pretty(&body).map_err(|error| EngineError::Io(error.to_string()))?;
    if cfg!(target_arch = "wasm32") {
        super::write_file(path, &bytes)?;
    } else {
        super::write_new_session_file(Path::new(path), &bytes)?;
    }
    Ok(plugins.len())
}
