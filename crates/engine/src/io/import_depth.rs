//! Storage for a managed import after applying its session's PCM precision.
use super::pcm_depth::CommitPrecision;
use crate::{EngineError, Result};
use soundcraft_model::{BitDepthSetting, Session, SourceId};

const PREFIX: &str = "source.import.depth.";

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Storage {
    pub depth: CommitPrecision,
    pub bwf: Option<craft_audio::BwfInfo>,
}

pub(super) fn precision(depth: BitDepthSetting) -> CommitPrecision {
    match depth {
        BitDepthSetting::Int16 => CommitPrecision::Int16,
        BitDepthSetting::Int24 => CommitPrecision::Int24,
        BitDepthSetting::Float32 => CommitPrecision::Float32,
    }
}

pub(super) fn get(session: &Session, source: SourceId) -> Option<Storage> {
    let key = format!("{PREFIX}{}=", source.0);
    let value = session.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)?;
    serde_json::from_str(value).ok()
}

pub(super) fn store(session: &mut Session, source: SourceId, storage: &Storage) -> Result<()> {
    let data = serde_json::to_string(storage).map_err(|error| EngineError::Io(error.to_string()))?;
    session.edit.flags.insert(format!("{PREFIX}{}={data}", source.0));
    Ok(())
}

pub(crate) fn remove(session: &mut Session, source: SourceId) {
    let key = format!("{PREFIX}{}=", source.0);
    if let Some(flag) = session.edit.flags.range(key.clone()..).next().filter(|flag| flag.starts_with(&key)).cloned() {
        session.edit.flags.remove(&flag);
    }
}

pub(super) fn clear(session: &mut Session) {
    session.edit.flags.retain(|flag| !flag.starts_with(PREFIX));
}
