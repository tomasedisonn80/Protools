//! Logical ADM sources keep a physical master link and their original channel association.

use super::{Arc, EngineError, Path, PathBuf, Session, SourceAudio, SourceId};
use serde::{Deserialize, Serialize};
use soundcraft_model::Source;
use std::collections::HashMap;

const PREFIX: &str = "source.adm.link.";

#[derive(Serialize, Deserialize)]
pub(crate) struct Channels {
    pub object: String,
    pub indices: Vec<usize>,
}

fn prefix(id: SourceId) -> String {
    format!("{PREFIX}{}=", id.0)
}

pub(super) fn stored(session: &Session, id: SourceId) -> Option<&str> {
    let prefix = prefix(id);
    session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)
}

pub(crate) fn store(session: &mut Session, id: SourceId, channels: &Channels) -> super::Result<()> {
    let value = serde_json::to_string(channels).map_err(|error| EngineError::Io(error.to_string()))?;
    session.edit.flags.insert(prefix(id) + &value);
    Ok(())
}

pub(super) fn remove(session: &mut Session, id: SourceId) {
    let prefix = prefix(id);
    session.edit.flags.retain(|key| !key.starts_with(&prefix));
}

pub(crate) fn saved_flags(session: &Session) -> impl Iterator<Item = String> + '_ {
    session.edit.flags.iter().filter(|key| key.starts_with(PREFIX)).cloned()
}

pub(super) fn clear(session: &mut Session) {
    session.edit.flags.retain(|key| !key.starts_with(PREFIX));
}

#[derive(Default)]
pub(super) struct DecodeCache {
    files: HashMap<PathBuf, std::result::Result<crate::adm::Master, String>>,
}

impl DecodeCache {
    pub(super) fn load(&mut self, value: &str, source: &Source, document: &Path) -> std::result::Result<Arc<SourceAudio>, String> {
        let invalid = |why: &str| format!("{}: {why}; restore the original ADM master or import it again", source.path);
        let channels: Channels = serde_json::from_str(value).map_err(|_| invalid("invalid ADM channel assignment"))?;
        let path = super::stored_path(&source.path, document).map_err(|error| invalid(&error))?;
        let master = self.files.entry(path).or_insert_with_key(|path| super::read_adm_master(path, true).map_err(|error| error.to_string()));
        let master = master.as_ref().map_err(|error| invalid(error))?;
        let buffer =
            master.linked_buffer(&channels, source.sample_rate, source.channels, source.frames).map_err(|error| invalid(&error.to_string()))?;
        Ok(Arc::new(SourceAudio::new(buffer)))
    }
}
