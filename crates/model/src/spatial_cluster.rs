//! Editable channel coordinates for a speaker-based spatial track.

use crate::{ChannelFormat, EditState, TrackId};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "mix.spatial_cluster.";
const CHANNELS: usize = 16;
const AXES: [&str; 3] = ["x", "y", "z"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Orbit {
    #[default]
    Stationary,
    Quarter,
    Bar,
}

impl Orbit {
    pub const CHOICES: [Self; 3] = [Self::Stationary, Self::Quarter, Self::Bar];

    pub fn id(self) -> &'static str {
        match self {
            Self::Stationary => "stationary",
            Self::Quarter => "quarter",
            Self::Bar => "bar",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stationary => "Stationary",
            Self::Quarter => "One Turn per Quarter Note",
            Self::Bar => "One Turn per Bar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialChannel {
    /// An offset in the cluster's coordinate system, or an absolute position when unlinked.
    pub position: [f32; 3],
    pub linked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialCluster {
    pub enabled: bool,
    pub anchor: [f32; 3],
    pub angle: f32,
    pub orbit: Orbit,
    pub scale: [f32; 3],
    pub channels: [SpatialChannel; CHANNELS],
}

impl SpatialCluster {
    pub fn supports(format: ChannelFormat) -> bool {
        (2..=CHANNELS).contains(&format.channels()) && format.speakers().len() == format.channels() && !format.is_ambisonic()
    }

    fn initial(format: ChannelFormat) -> Self {
        let mut channels = [SpatialChannel { position: [0.0; 3], linked: true }; CHANNELS];
        for (channel, speaker) in channels.iter_mut().zip(format.speakers()) {
            let (x, y) = speaker.azimuth().to_radians().sin_cos();
            channel.position = [0.45 * x, 0.45 * y, speaker.elevation().to_radians().sin()];
        }
        Self { enabled: false, anchor: [0.0, 0.0, 0.0], angle: 0.0, orbit: Orbit::Stationary, scale: [1.0; 3], channels }
    }

    pub fn read(edit: &EditState, track: TrackId, format: ChannelFormat) -> Self {
        let mut cluster = Self::initial(format);
        let root = format!("{PREFIX}{}", track.0);
        cluster.enabled = edit.flag(&root);
        let value = |key: &str, fallback, min: f64, max: f64| {
            edit.values.get(key).copied().filter(|value| value.is_finite()).map_or(fallback, |value| value.clamp(min, max) as f32)
        };
        cluster.angle = value(&format!("{root}.angle"), 0.0, -180.0, 180.0);
        cluster.orbit = match edit.values.get(&format!("{root}.orbit")).copied() {
            Some(1.0) => Orbit::Quarter,
            Some(2.0) => Orbit::Bar,
            _ => Orbit::Stationary,
        };
        for (axis, name) in AXES.iter().enumerate() {
            let (lo, hi) = world_range(axis);
            cluster.anchor[axis] = value(&format!("{root}.anchor.{name}"), cluster.anchor[axis], f64::from(lo), f64::from(hi));
            cluster.scale[axis] = value(&format!("{root}.scale.{name}"), 1.0, 0.125, 4.0);
        }
        for (index, channel) in cluster.channels.iter_mut().enumerate().take(format.channels()) {
            let prefix = format!("{root}.channel.{index}");
            channel.linked = !edit.flag(&prefix);
            for (axis, name) in AXES.iter().enumerate() {
                let (lo, hi) = if channel.linked { (-16.0, 16.0) } else { world_range(axis) };
                channel.position[axis] = value(&format!("{prefix}.{name}"), channel.position[axis], f64::from(lo), f64::from(hi));
            }
        }
        cluster
    }

    pub fn store(&self, edit: &mut EditState, track: TrackId, format: ChannelFormat) {
        let root = format!("{PREFIX}{}", track.0);
        edit.set_flag(&root, self.enabled);
        let initial = Self::initial(format);
        let mut store = |key: String, value: f32, default: f32| {
            if value == default {
                edit.values.remove(&key);
            } else {
                edit.values.insert(key, f64::from(value));
            }
        };
        store(format!("{root}.angle"), self.angle, 0.0);
        let orbit = match self.orbit {
            Orbit::Stationary => 0.0,
            Orbit::Quarter => 1.0,
            Orbit::Bar => 2.0,
        };
        store(format!("{root}.orbit"), orbit, 0.0);
        for (axis, name) in AXES.iter().enumerate() {
            store(format!("{root}.anchor.{name}"), self.anchor[axis], initial.anchor[axis]);
            store(format!("{root}.scale.{name}"), self.scale[axis], 1.0);
        }
        for (index, channel) in self.channels.iter().enumerate().take(format.channels()) {
            for (axis, name) in AXES.iter().enumerate() {
                store(format!("{root}.channel.{index}.{name}"), channel.position[axis], initial.channels[index].position[axis]);
            }
        }
        for (index, channel) in self.channels.iter().enumerate().take(format.channels()) {
            edit.set_flag(&format!("{root}.channel.{index}"), !channel.linked);
        }
    }

    /// Project local coordinates to the room before converting them to speaker gains.
    pub fn position(&self, index: usize) -> Option<[f32; 3]> {
        let channel = self.channels.get(index)?;
        let [x, y, z] = channel.position;
        let [x, y, z] = if channel.linked {
            let (sin, cos) = self.angle.to_radians().sin_cos();
            let (x, y) = (x * self.scale[0], y * self.scale[1]);
            [self.anchor[0] + x * cos + y * sin, self.anchor[1] - x * sin + y * cos, self.anchor[2] + z * self.scale[2]]
        } else {
            [x, y, z]
        };
        Some([x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0), z.clamp(0.0, 1.0)])
    }

    /// Change the coordinate system while retaining the channel's current room position.
    pub fn set_linked(&mut self, index: usize, linked: bool) {
        let Some([x, y, z]) = self.position(index) else { return };
        let Some(channel) = self.channels.get_mut(index).filter(|channel| channel.linked != linked) else { return };
        channel.linked = linked;
        channel.position = if linked {
            let (sin, cos) = self.angle.to_radians().sin_cos();
            let (x, y) = (x - self.anchor[0], y - self.anchor[1]);
            [(x * cos - y * sin) / self.scale[0], (x * sin + y * cos) / self.scale[1], (z - self.anchor[2]) / self.scale[2]]
        } else {
            [x, y, z]
        };
    }
}

pub fn world_range(axis: usize) -> (f32, f32) {
    (if axis == 2 { 0.0 } else { -1.0 }, 1.0)
}

pub fn enabled_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|key| key.strip_prefix(PREFIX)).filter_map(|id| id.parse().ok().map(TrackId))
}
