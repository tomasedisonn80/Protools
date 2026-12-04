//! Portable Clip Effects settings. Presets carry the processor configuration, never clip media or edits.
use crate::{Engine, Result, cmd, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{ClipId, MAX_NAME_CHARS};
use std::collections::BTreeMap;
use std::path::Path;

const SAVE: &str = "clip.save_effects_preset";
const RECALL: &str = "clip.recall_effects_preset";
const FORMAT: &str = "soundcraft-clip-effects-preset";
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Preset {
    format: String,
    version: u32,
    name: String,
    params: BTreeMap<String, f64>,
    bypassed: bool,
}

fn targets(e: &Engine, p: &Value, command: &str) -> Result<Vec<ClipId>> {
    let ids = cmd::clip_ids_param(e, p);
    if ids.is_empty() || ids.iter().any(|id| e.session().find_clip(*id).is_none_or(|(_, clip)| !clip.is_audio())) {
        return Err(cmd::bad(command, "select audio clips for the Clip Effects preset"));
    }
    Ok(ids)
}

fn path<'a>(p: &'a Value, command: &str) -> Result<&'a str> {
    cmd::str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| cmd::bad(command, "choose a Clip Effects preset file"))
}

fn params_prefix(id: ClipId) -> String {
    format!("clip_fx.{}.", id.0)
}

fn bypass_key(id: ClipId) -> String {
    format!("clip_fx.bypass.{}", id.0)
}

pub(super) fn save(e: &mut Engine, p: &Value) -> Result<Value> {
    let path = path(p, SAVE)?;
    let id = targets(e, p, SAVE)?[0];
    let s = e.session();
    let fallback = Path::new(path).file_stem().and_then(|stem| stem.to_str()).unwrap_or("Clip Effects");
    let name = cmd::str_param(p, "name").unwrap_or(fallback).trim();
    let replace = p.get("replace").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| cmd::bad(SAVE, "`replace` must be a boolean")))?;
    let prefix = params_prefix(id);
    let params =
        s.edit.values.range(prefix.clone()..).map_while(|(key, value)| key.strip_prefix(&prefix).map(|name| (name.to_owned(), *value))).collect();
    let preset = Preset { format: FORMAT.to_owned(), version: 1, name: name.to_owned(), params, bypassed: s.edit.flag(&bypass_key(id)) };
    validate(&preset, SAVE)?;
    let bytes = serde_json::to_vec_pretty(&preset).map_err(|error| cmd::bad(SAVE, error.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(cmd::bad(SAVE, "the Clip Effects preset exceeds the maximum preset file size"));
    }
    io::write_preset_file(path, &bytes, replace)?;
    Ok(json!({"path": path, "name": preset.name}))
}

pub(super) fn recall(e: &mut Engine, p: &Value) -> Result<Value> {
    let path = path(p, RECALL)?;
    let ids = targets(e, p, RECALL)?;
    let bytes = io::read_interchange_file(Path::new(path), MAX_BYTES)?;
    let preset: Preset = serde_json::from_slice(&bytes).map_err(|error| cmd::bad(RECALL, format!("invalid Clip Effects preset: {error}")))?;
    validate(&preset, RECALL)?;
    let edit = &mut e.session_mut().edit;
    for id in &ids {
        let prefix = params_prefix(*id);
        edit.values.retain(|key, _| !key.starts_with(&prefix));
        for (name, value) in &preset.params {
            edit.values.insert(format!("{prefix}{name}"), *value);
        }
        edit.set_flag(&bypass_key(*id), preset.bypassed);
    }
    Ok(json!({"name": preset.name, "clips": ids}))
}

fn validate(preset: &Preset, command: &str) -> Result<()> {
    if preset.format != FORMAT || preset.version != 1 {
        return Err(cmd::bad(command, "choose a supported SoundCraft Clip Effects preset"));
    }
    if preset.name.trim().is_empty() || preset.name.chars().count() > MAX_NAME_CHARS {
        return Err(cmd::bad(command, "enter a preset name within the clip name limit"));
    }
    if preset.params.iter().any(|(key, value)| key.is_empty() || key.chars().count() > 64 || !value.is_finite()) {
        return Err(cmd::bad(command, "the Clip Effects preset contains an invalid processor setting"));
    }
    Ok(())
}
