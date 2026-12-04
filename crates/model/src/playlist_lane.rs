//! Alternate playlist lane heights stored with the session layout.

use crate::{EditState, TrackId};
use std::ops::Bound::{Included, Unbounded};

pub const DEFAULT_HEIGHT: f32 = 46.0;
pub const MIN_HEIGHT: f32 = 28.0;
pub const MAX_HEIGHT: f32 = 240.0;

fn key(track: TrackId, index: usize) -> String {
    format!("playlist.lane_height.{track}.{index}")
}

pub fn height(edit: &EditState, track: TrackId, index: usize) -> f32 {
    edit.values
        .get(&key(track, index))
        .copied()
        .filter(|points| points.is_finite())
        .map_or(DEFAULT_HEIGHT, |points| (points as f32).clamp(MIN_HEIGHT, MAX_HEIGHT))
}

pub fn set_height(edit: &mut EditState, track: TrackId, index: usize, value: f32) {
    let key = key(track, index);
    if value == DEFAULT_HEIGHT {
        edit.values.remove(&key);
    } else {
        edit.values.insert(key, f64::from(value));
    }
}

pub fn reindex(edit: &mut EditState, track: TrackId, remap: impl Fn(usize) -> Option<usize>) {
    crate::playlist_generation::reindex(edit, track, &remap);
    let prefix = format!("playlist.lane_height.{track}.");
    let entries: Vec<_> = edit
        .values
        .range::<str, _>((Included(prefix.as_str()), Unbounded))
        .take_while(|(key, _)| key.starts_with(&prefix))
        .map(|(key, &value)| (key.clone(), value))
        .collect();
    for (key, _) in &entries {
        edit.values.remove(key);
    }
    for (old, value) in entries {
        if let Some(index) = old.strip_prefix(&prefix).and_then(|suffix| suffix.parse().ok()).and_then(&remap) {
            edit.values.insert(key(track, index), value);
        }
    }
}
