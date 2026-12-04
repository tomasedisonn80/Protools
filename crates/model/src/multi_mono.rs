//! Saved per-channel settings for an insert running independent mono effects.

use crate::{EditState, TrackId};

#[derive(Default)]
pub struct Settings {
    pub enabled: bool,
    pub overrides: Vec<(String, f64)>,
}

/// These built-ins support mono processing and have no variable per-channel latency or sidechain.
pub fn supported(plugin: &str) -> bool {
    matches!(plugin, "gain" | "trim" | "invert" | "dc_offset_removal" | "eq_1band" | "eq_7band")
}

fn prefix(track: TrackId, slot: usize) -> String {
    format!("mix.multi_mono.{}.{slot}.", track.0)
}

pub fn enabled(edit: &EditState, track: TrackId, slot: usize) -> bool {
    edit.flag(&prefix(track, slot))
}

pub fn set_enabled(edit: &mut EditState, track: TrackId, slot: usize, enabled: bool) {
    edit.set_flag(&prefix(track, slot), enabled);
}

pub fn parameter(edit: &EditState, track: TrackId, slot: usize, channel: usize, parameter: &str) -> Option<f32> {
    edit.values
        .get(&format!("{}{channel}.{parameter}", prefix(track, slot)))
        .copied()
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32)
}

pub fn set_parameter(edit: &mut EditState, track: TrackId, slot: usize, channel: usize, parameter: &str, value: Option<f32>) {
    let key = format!("{}{channel}.{parameter}", prefix(track, slot));
    if let Some(value) = value {
        edit.values.insert(key, f64::from(value));
    } else {
        edit.values.remove(&key);
    }
}

pub fn settings(edit: &EditState, track: TrackId, slot: usize) -> Settings {
    let key = prefix(track, slot);
    let overrides =
        edit.values.range(key.clone()..).map_while(|(flag, value)| flag.strip_prefix(&key).map(|name| (name.to_owned(), *value))).collect();
    Settings { enabled: edit.flag(&key), overrides }
}

pub fn set_settings(edit: &mut EditState, track: TrackId, slot: usize, settings: Settings) {
    let key = prefix(track, slot);
    edit.set_flag(&key, settings.enabled);
    edit.values.retain(|flag, _| !flag.starts_with(&key));
    edit.values.extend(settings.overrides.into_iter().map(|(param, value)| (format!("{key}{param}"), value)));
}
