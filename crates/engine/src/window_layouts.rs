//! Named window configurations embedded in the session document.

use crate::{Engine, EngineError, Result};
use serde_json::Value;
use soundcraft_model::Session;
use std::path::Path;

const PREFIX: &str = "session.window_configurations=";

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub struct WindowConfiguration {
    pub name: String,
    pub layout: Value,
}

/// Read only the donor document. Its track and media links are never followed.
pub fn read(path: &Path) -> Result<Vec<WindowConfiguration>> {
    let session = Session::from_json(&crate::io::read_session_text(path)?).map_err(|error| EngineError::Io(error.to_string()))?;
    from_session(&session).map_err(|error| EngineError::Io(error.to_string()))
}

fn from_session(session: &Session) -> serde_json::Result<Vec<WindowConfiguration>> {
    let Some(encoded) = session.edit.flags.iter().find_map(|flag| flag.strip_prefix(PREFIX)) else { return Ok(Vec::new()) };
    serde_json::from_str(encoded)
}

pub(crate) fn store(engine: &mut Engine, command: &str, data: Option<&Value>) -> Result<()> {
    let Some(data) = data else { return Ok(()) };
    let layouts: Vec<WindowConfiguration> = serde_json::from_value(data.clone()).map_err(|error| crate::cmd::bad(command, error.to_string()))?;
    if layouts.iter().any(|entry| entry.name.trim().is_empty() || !entry.layout.is_object()) {
        return Err(crate::cmd::bad(command, "window configurations require a name and layout"));
    }
    if layouts.is_empty() {
        return Ok(());
    }
    let mut stored = from_session(engine.session()).unwrap_or_default();
    for layout in layouts {
        if let Some(previous) = stored.iter_mut().find(|entry| entry.name == layout.name) {
            *previous = layout;
        } else {
            stored.push(layout);
        }
    }
    let encoded = serde_json::to_string(&stored).map_err(|error| crate::cmd::bad(command, error.to_string()))?;
    let flag = format!("{PREFIX}{encoded}");
    let previous = engine.session().edit.flags.iter().find(|entry| entry.starts_with(PREFIX));
    if previous != Some(&flag) {
        let flags = &mut engine.session_mut().edit.flags;
        flags.retain(|entry| !entry.starts_with(PREFIX));
        flags.insert(flag);
    }
    Ok(())
}
