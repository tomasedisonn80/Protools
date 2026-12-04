use crate::{EditState, SurroundPan, TrackId};
use std::ops::Bound::{Included, Unbounded};

const KEY: &str = "mix.surround.height_mode.";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HeightMode {
    #[default]
    Manual,
    FrontRises,
    EdgesRise,
}

impl HeightMode {
    pub const ALL: [Self; 3] = [Self::Manual, Self::FrontRises, Self::EdgesRise];

    pub fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::FrontRises => "front_rises",
            Self::EdgesRise => "edges_rise",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual Height",
            Self::FrontRises => "Front Rises",
            Self::EdgesRise => "Edges Rise",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub fn read(edit: &EditState, track: TrackId) -> Self {
        edit.values.get(&format!("{KEY}{track}")).copied().and_then(Self::from_value).unwrap_or_default()
    }

    pub fn store(self, edit: &mut EditState, track: TrackId) {
        let key = format!("{KEY}{track}");
        match self {
            Self::Manual => {
                edit.values.remove(&key);
            }
            Self::FrontRises => {
                edit.values.insert(key, 1.0);
            }
            Self::EdgesRise => {
                edit.values.insert(key, 2.0);
            }
        }
    }

    fn from_value(value: f64) -> Option<Self> {
        match value {
            1.0 => Some(Self::FrontRises),
            2.0 => Some(Self::EdgesRise),
            _ => None,
        }
    }

    /// Derive elevation from the room puck without overwriting its authored manual elevation.
    pub fn elevation(self, pan: SurroundPan) -> f32 {
        match self {
            Self::Manual => pan.z,
            Self::FrontRises => (pan.y + 1.0) * 0.5,
            Self::EdgesRise => pan.x.abs().max(pan.y.abs()),
        }
        .clamp(0.0, 1.0)
    }
}

pub fn active_modes(edit: &EditState) -> impl Iterator<Item = (TrackId, HeightMode)> + '_ {
    edit.values
        .range::<str, _>((Included(KEY), Unbounded))
        .map_while(|(key, &value)| Some((key.strip_prefix(KEY)?, value)))
        .filter_map(|(track, value)| Some((TrackId(track.parse().ok()?), HeightMode::from_value(value)?)))
}
