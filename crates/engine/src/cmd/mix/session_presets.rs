//! Parameter presets carried in the session document, independently of a user's preset library.

use super::{Engine, INSERT_SLOTS, Result, Session, Value, bad, insert_params, json, str_param, track_slot};
use crate::cmd::clap::plugin_info;
use std::collections::BTreeMap;

type Presets = BTreeMap<String, BTreeMap<String, f32>>;

/// Use a versioned edit flag so ordinary saves, copies, and bundles retain the same preset data.
/// The ID length keeps each plugin's key separate even when one full ID prefixes another.
fn prefix(plugin: &str) -> String {
    format!("mix.session_presets.v1.{}:{plugin}:", plugin.len())
}

fn presets(session: &Session, key: &str) -> Presets {
    session
        .edit
        .flags
        .range(key.to_owned()..)
        .map_while(|flag| flag.strip_prefix(key))
        .find_map(|data| serde_json::from_str(data).ok())
        .unwrap_or_default()
}

impl Engine {
    /// Parameter presets saved for this plugin in the current session.
    pub fn session_insert_presets(&self, plugin: &str) -> BTreeMap<String, BTreeMap<String, f32>> {
        presets(self.session(), &prefix(plugin))
    }

    /// Names of the parameter presets saved for this plugin in the current session.
    pub fn session_insert_preset_names(&self, plugin: &str) -> Vec<String> {
        self.session_insert_presets(plugin).into_keys().collect()
    }
}

pub(super) fn list(e: &mut Engine, p: &Value) -> Result<Value> {
    let plugin = str_param(p, "plugin").ok_or_else(|| bad("mix.session_presets", "`plugin` required"))?;
    Ok(json!({"presets": e.session_insert_preset_names(plugin)}))
}

fn name<'a>(p: &'a Value, command: &str) -> Result<&'a str> {
    str_param(p, "name").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(command, "a preset name is required"))
}

pub(super) fn save(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "mix.session_preset_save";
    let (track, slot) = track_slot(e, p, command, INSERT_SLOTS)?;
    let name = name(p, command)?;
    let insert = e.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).ok_or_else(|| bad(command, "empty slot"))?;
    let info = plugin_info(&insert.plugin).ok_or_else(|| bad(command, "unknown plugin"))?;
    let params = info
        .params
        .iter()
        .map(|param| {
            let value = insert.params.get(param.id).copied().filter(|value| value.is_finite()).unwrap_or(param.default);
            (param.id.to_owned(), value.clamp(param.min, param.max))
        })
        .collect();
    let key = prefix(info.id);
    let mut saved = presets(e.session(), &key);
    saved.insert(name.to_owned(), params);
    let encoded = serde_json::to_string(&saved).map_err(|error| bad(command, error.to_string()))?;
    let session = e.session_mut();
    session.edit.flags.retain(|flag| !flag.starts_with(&key));
    session.edit.flags.insert(format!("{key}{encoded}"));
    if let Some(insert) = session.track_mut(track).and_then(|track| track.mixer.inserts[slot].as_mut()) {
        insert.preset = name.to_owned();
    }
    Ok(json!({"name": name, "plugin": info.id}))
}

pub(super) fn load(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "mix.session_preset_load";
    let (track, slot) = track_slot(e, p, command, INSERT_SLOTS)?;
    let name = name(p, command)?;
    let insert = e.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).ok_or_else(|| bad(command, "empty slot"))?;
    let info = plugin_info(&insert.plugin).ok_or_else(|| bad(command, "unknown plugin"))?;
    let mut params = presets(e.session(), &prefix(info.id)).remove(name).ok_or_else(|| bad(command, "preset not found for this plugin"))?;
    // The catalog may have dropped parameters since this session was last saved.
    params.retain(|id, _| info.param(id).is_some());
    insert_params(e, &json!({"track": track, "slot": slot, "params": params, "preset": name}))
}
