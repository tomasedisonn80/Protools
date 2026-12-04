use super::{MIDI_SURFACE_PARAMETER_CC, bad, midi_surface_parameter, set_text, str_param, track_param};
use crate::{Engine, Result, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{INSERT_SLOTS, Insert, TrackId};
use std::{collections::BTreeSet, path::Path};

const EXPORT: &str = "setup.midi_surface_layout_export";
const IMPORT: &str = "setup.midi_surface_layout_import";
const LAYOUT_FORMAT: &str = "soundcraft-surface-layout";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    format: String,
    version: u8,
    plugin: String,
    bindings: Vec<Binding>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    cc: u8,
    parameter: String,
}

pub(super) fn target<'a>(e: &'a Engine, id: &str, p: &Value) -> Result<(TrackId, usize, &'a Insert)> {
    let track =
        track_param(e, id, p, "track")?.or_else(|| e.session().edit.selected_tracks.first().copied()).ok_or_else(|| bad(id, "choose a track"))?;
    let slot = p.get("slot").and_then(|value| crate::cmd::mix::slot_value(value, INSERT_SLOTS)).ok_or_else(|| bad(id, "choose an insert slot"))?;
    let insert = e
        .session()
        .track(track)
        .and_then(|t| t.mixer.inserts.get(slot))
        .and_then(Option::as_ref)
        .ok_or_else(|| bad(id, "choose a populated insert slot"))?;
    Ok((track, slot, insert))
}

pub(super) fn binding(track: TrackId, slot: usize, plugin: &str, parameter: &str) -> String {
    format!("{}:{slot}:{plugin}:{parameter}", track.0)
}

pub(super) fn binding_key(cc: u8) -> String {
    format!("midi.surface.parameter.{cc}")
}

pub(super) fn export(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, insert) = target(e, EXPORT, p)?;
    let path = str_param(p, "path").filter(|s| !s.is_empty()).ok_or_else(|| bad(EXPORT, "choose a layout file path"))?;
    let bindings: Vec<_> = MIDI_SURFACE_PARAMETER_CC
        .filter_map(|cc| {
            let binding = midi_surface_parameter(e.session(), cc)?;
            (binding.track == track && binding.slot == slot).then(|| Binding { cc, parameter: binding.parameter.id.to_owned() })
        })
        .collect();
    if bindings.is_empty() {
        return Err(bad(EXPORT, "assign at least one MIDI surface control to this insert"));
    }
    let layout = Layout { format: LAYOUT_FORMAT.into(), version: 1, plugin: insert.plugin.clone(), bindings };
    let bytes = serde_json::to_vec_pretty(&layout).map_err(|err| bad(EXPORT, err.to_string()))?;
    if cfg!(target_arch = "wasm32") {
        io::write_file(path, &bytes)?;
    } else {
        io::write_new_session_file(Path::new(path), &bytes)?;
    }
    Ok(json!({"path": path, "layout": layout}))
}

pub(super) fn import(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, insert) = target(e, IMPORT, p)?;
    let path = str_param(p, "path").filter(|s| !s.is_empty()).ok_or_else(|| bad(IMPORT, "choose a layout file path"))?;
    let mut layout: Layout = serde_json::from_slice(&io::read_file(path)?).map_err(|err| bad(IMPORT, format!("invalid surface layout: {err}")))?;
    if layout.format != LAYOUT_FORMAT || layout.version != 1 || layout.bindings.is_empty() {
        return Err(bad(IMPORT, "unsupported or empty surface layout"));
    }
    let plugin = soundcraft_dsp::plugin_info(&insert.plugin)
        .filter(|plugin| plugin.id == layout.plugin)
        .ok_or_else(|| bad(IMPORT, "the destination must use the layout’s plug-in"))?;
    let mut used = BTreeSet::new();
    for entry in &layout.bindings {
        if !MIDI_SURFACE_PARAMETER_CC.contains(&entry.cc) || !used.insert(entry.cc) {
            return Err(bad(IMPORT, "a layout must use distinct controller numbers from 24 to 31"));
        }
        if plugin.param(&entry.parameter).is_none_or(|param| !soundcraft_dsp::insert_automation_eligible(plugin.id, param)) {
            return Err(bad(IMPORT, "the layout contains an unsupported plug-in parameter"));
        }
    }
    layout.bindings.sort_by_key(|entry| entry.cc);
    let previous: Vec<_> = MIDI_SURFACE_PARAMETER_CC
        .filter(|&cc| midi_surface_parameter(e.session(), cc).is_some_and(|binding| binding.track == track && binding.slot == slot))
        .collect();
    let edit = &mut e.session_mut().edit;
    for cc in previous {
        set_text(edit, &binding_key(cc), None);
    }
    for entry in &layout.bindings {
        let value = binding(track, slot, plugin.id, &entry.parameter);
        set_text(edit, &binding_key(entry.cc), Some(&value));
    }
    Ok(json!({"track": track, "slot": slot, "layout": layout}))
}
