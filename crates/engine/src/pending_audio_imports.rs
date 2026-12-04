//! Persist pending desktop audio import requests in a native session save.

use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soundcraft_model::Session;
use std::path::Path;

const TAG: &str = "pending.audio-imports.v1=";
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingAudioImport {
    pub params: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bounced: bool,
}

impl PendingAudioImport {
    fn valid(&self) -> bool {
        self.params.get("paths").is_none() && self.params.get("path").and_then(Value::as_str).is_some_and(|path| Path::new(path).is_absolute())
    }
}

pub(crate) fn take(session: &mut Session) -> Vec<PendingAudioImport> {
    let pending = session
        .edit
        .flags
        .range(TAG.to_owned()..)
        .next()
        .and_then(|flag| flag.strip_prefix(TAG))
        .filter(|text| text.len() <= MAX_BYTES)
        .and_then(|text| serde_json::from_str::<Vec<PendingAudioImport>>(text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(PendingAudioImport::valid)
        .collect();
    session.edit.flags.retain(|flag| !flag.starts_with(TAG));
    pending
}

pub(crate) fn put(session: &mut Session, pending: &[PendingAudioImport]) -> Result<()> {
    if pending.iter().any(|request| !request.valid()) {
        return Err(EngineError::Io("pending audio imports need individual absolute source paths".into()));
    }
    let text = serde_json::to_string(pending).map_err(|error| EngineError::Io(error.to_string()))?;
    if text.len() > MAX_BYTES {
        return Err(EngineError::Io("pending audio imports exceed the native session size limit".into()));
    }
    session.edit.flags.insert(TAG.to_owned() + &text);
    Ok(())
}
