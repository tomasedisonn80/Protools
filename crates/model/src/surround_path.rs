use crate::{ChannelFormat, EditState, TrackId};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "mix.surround.path.";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Free,
    Interpolate,
    Discrete,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Free, Self::Interpolate, Self::Discrete];

    pub fn id(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Interpolate => "interpolate",
            Self::Discrete => "discrete",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free Position",
            Self::Interpolate => "Interpolate Endpoints",
            Self::Discrete => "Discrete Speakers",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurroundPath {
    pub mode: Mode,
    pub front: f32,
    pub rear: f32,
}

impl SurroundPath {
    pub fn supports(format: ChannelFormat) -> bool {
        format.speakers().iter().any(|speaker| !speaker.is_lfe() && !speaker.is_height() && speaker.azimuth().abs() > 90.0)
    }

    pub fn read(edit: &EditState, track: TrackId) -> Self {
        let prefix = format!("{PREFIX}{track}");
        let mode = match edit.value(&prefix, 0.0) {
            1.0 => Mode::Interpolate,
            2.0 => Mode::Discrete,
            _ => Mode::Free,
        };
        let x = |key, default| {
            let value = edit.value(&format!("{prefix}.{key}"), default);
            if value.is_finite() { value.clamp(-1.0, 1.0) as f32 } else { default as f32 }
        };
        Self { mode, front: x("front", -1.0), rear: x("rear", 1.0) }
    }

    pub fn store(self, edit: &mut EditState, track: TrackId) {
        let prefix = format!("{PREFIX}{track}");
        let mode = match self.mode {
            Mode::Free => 0.0,
            Mode::Interpolate => 1.0,
            Mode::Discrete => 2.0,
        };
        if mode == 0.0 {
            edit.values.remove(&prefix);
        } else {
            edit.values.insert(prefix.clone(), mode);
        }
        for (key, value, default) in [("front", self.front, -1.0), ("rear", self.rear, 1.0)] {
            let key = format!("{prefix}.{key}");
            if value == default {
                edit.values.remove(&key);
            } else {
                edit.values.insert(key, f64::from(value));
            }
        }
    }

    pub fn front_share(depth: f32) -> f32 {
        (depth + 1.0).clamp(0.0, 2.0) * 0.5
    }

    pub fn horizontal(self, depth: f32) -> f32 {
        let amount = Self::front_share(depth);
        self.rear + (self.front - self.rear) * amount
    }
}

pub fn active_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    edit.values
        .range::<str, _>((Included(PREFIX), Unbounded))
        .map_while(|(key, _)| key.strip_prefix(PREFIX))
        .filter_map(|id| id.parse().ok().map(TrackId))
}
