//! Versioned MIDI Studio documents carry port names, not transient backend identifiers.
use super::{MidiStudioProfile, midi_studio_profiles, set_profiles, validate_profiles};
use crate::cmd::{bad, str_param};
use crate::{Engine, Result, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const EXPORT: &str = "setup.midi_studio_export";
const IMPORT: &str = "setup.midi_studio_import";
const FORMAT: &str = "soundcraft-midi-studio";
const MAX_BYTES: u64 = 192 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StudioFile {
    format: String,
    version: u8,
    profiles: Vec<MidiStudioProfile>,
}

fn path<'a>(params: &'a Value, command: &str) -> Result<&'a str> {
    str_param(params, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(command, "choose a MIDI Studio configuration file"))
}

pub(in crate::cmd) fn export(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = path(params, EXPORT)?;
    let document = StudioFile { format: FORMAT.into(), version: 1, profiles: midi_studio_profiles(engine.session()) };
    let bytes = serde_json::to_vec_pretty(&document).map_err(|error| bad(EXPORT, error.to_string()))?;
    if cfg!(target_arch = "wasm32") {
        io::write_file(path, &bytes)?;
    } else {
        io::write_new_session_file(Path::new(path), &bytes)?;
    }
    Ok(json!({ "path": path, "profiles": document.profiles.len() }))
}

pub(in crate::cmd) fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = path(params, IMPORT)?;
    let bytes = if cfg!(target_arch = "wasm32") { io::read_file(path)? } else { io::read_interchange_file(Path::new(path), MAX_BYTES)? };
    if bytes.len() as u64 > MAX_BYTES {
        return Err(bad(IMPORT, "the MIDI Studio configuration exceeds the file size limit"));
    }
    let document: StudioFile = serde_json::from_slice(&bytes).map_err(|error| bad(IMPORT, format!("invalid MIDI Studio configuration: {error}")))?;
    if document.format != FORMAT || document.version != 1 {
        return Err(bad(IMPORT, "unsupported MIDI Studio configuration version"));
    }
    validate_profiles(IMPORT, &document.profiles)?;
    let old = midi_studio_profiles(engine.session());
    let mut profiles = old.clone();
    let imported = document.profiles.len();
    for profile in document.profiles {
        if let Some(entry) = profiles.iter_mut().find(|entry| entry.alias == profile.alias) {
            *entry = profile;
        } else {
            profiles.push(profile);
        }
    }
    set_profiles(engine.session_mut(), IMPORT, &old, &profiles, None)?;
    Ok(json!({ "path": path, "imported": imported, "profiles": profiles }))
}
