use crate::{EditState, TrackId};

const PREFIX: &str = "mix.surround.divergence.";

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SurroundDivergence {
    pub front: f32,
    pub rear: f32,
    pub depth: f32,
}

impl SurroundDivergence {
    pub fn read(edit: &EditState, track: TrackId) -> Self {
        let get = |key| {
            let value = edit.value(&format!("{PREFIX}{track}.{key}"), 0.0);
            if value.is_finite() { value.clamp(0.0, 1.0) as f32 } else { 0.0 }
        };
        Self { front: get("front"), rear: get("rear"), depth: get("depth") }
    }

    pub fn store(self, edit: &mut EditState, track: TrackId) {
        for (key, value) in [("front", self.front), ("rear", self.rear), ("depth", self.depth)] {
            let key = format!("{PREFIX}{track}.{key}");
            if value == 0.0 {
                edit.values.remove(&key);
            } else {
                edit.values.insert(key, f64::from(value));
            }
        }
    }

    pub fn configured_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
        use std::ops::Bound::{Included, Unbounded};
        edit.values
            .range::<str, _>((Included(PREFIX), Unbounded))
            .map_while(|(key, _)| key.strip_prefix(PREFIX))
            .filter_map(|key| key.split_once('.').and_then(|(id, _)| id.parse().ok()).map(TrackId))
    }
}
