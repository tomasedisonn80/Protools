use crate::{EditState, TrackId};

/// Store relative waveform magnification in existing session view values.
pub const TRACK_WAVEFORM_SCALE_PREFIX: &str = "view.waveform.track_scale.";

pub fn track_waveform_scale(edit: &EditState, track: TrackId) -> f64 {
    edit.values.get(&format!("{TRACK_WAVEFORM_SCALE_PREFIX}{}", track.0)).copied().map_or(1.0, bounded)
}

pub fn set_track_waveform_scale(edit: &mut EditState, track: TrackId, scale: f64) {
    let key = format!("{TRACK_WAVEFORM_SCALE_PREFIX}{}", track.0);
    let scale = bounded(scale);
    if scale == 1.0 {
        edit.values.remove(&key);
    } else {
        edit.values.insert(key, scale);
    }
}

pub fn reset_track_waveform_scales(edit: &mut EditState) {
    edit.values.retain(|key, _| !key.starts_with(TRACK_WAVEFORM_SCALE_PREFIX));
}

fn bounded(scale: f64) -> f64 {
    if scale.is_finite() { scale.clamp(0.25, 64.0) } else { 1.0 }
}
