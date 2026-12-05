//! Meter profile settings shared by the meter display, the preferences surface and automation.
//!
//! The profile is stored with the session (so it travels with a project) as edit values for the
//! numeric fields and `key=value` flags for the enumerated ones.

use crate::EditState;
use serde::{Deserialize, Serialize};

pub const LINKED: &str = "meter.linked";
pub const TRACK_KIND: &str = "meter.track_kind";
pub const MASTER_KIND: &str = "meter.master_kind";
pub const RELEASE: &str = "meter.release_db_per_second";
pub const INTEGRATION: &str = "meter.integration_ms";
pub const REFERENCE: &str = "meter.reference_dbfs";
pub const COLOR_HIGH: &str = "meter.color_high_db";
pub const COLOR_LOW: &str = "meter.color_low_db";
pub const PEAK_HOLD: &str = "meter.peak_hold";
pub const CLIP_CLEAR: &str = "meter.clip_clear";
pub const GR_AGGREGATION: &str = "meter.gr_aggregation";

/// How a meter derives its displayed level from the measured signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeterKind {
    /// Instant attack and the configured release rate.
    Peak,
    /// A one-pole average over the configured integration window.
    Integrating,
}

impl MeterKind {
    pub const ALL: [Self; 2] = [Self::Peak, Self::Integrating];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::Integrating => "integrating",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Peak => "Peak",
            Self::Integrating => "Integrating",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }
}

/// How long a meter keeps showing the highest recent peak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldMode {
    /// Hold for three seconds after the peak.
    ThreeSeconds,
    /// Hold until the meter is reset.
    Infinite,
    /// Do not hold; the marker follows the falling level.
    None,
}

impl HoldMode {
    pub const ALL: [Self; 3] = [Self::ThreeSeconds, Self::Infinite, Self::None];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ThreeSeconds => "3s",
            Self::Infinite => "infinite",
            Self::None => "none",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ThreeSeconds => "3 Seconds",
            Self::Infinite => "Infinite",
            Self::None => "None",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

/// How long a clip indication stays lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearMode {
    /// Clear three seconds after the last clipped sample.
    ThreeSeconds,
    /// Keep the indication until the meter is reset.
    Infinite,
    /// Do not show clip indications.
    None,
}

impl ClearMode {
    pub const ALL: [Self; 3] = [Self::ThreeSeconds, Self::Infinite, Self::None];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ThreeSeconds => "3s",
            Self::Infinite => "infinite",
            Self::None => "none",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ThreeSeconds => "3 Seconds",
            Self::Infinite => "Infinite",
            Self::None => "None",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

/// Which dynamics reading a track meter shows when a chain has several processors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrAggregation {
    /// The first dynamics insert with a reading.
    First,
    /// The largest reduction in the chain.
    Max,
    /// Every reduction added together.
    Sum,
}

impl GrAggregation {
    pub const ALL: [Self; 3] = [Self::First, Self::Max, Self::Sum];

    pub const fn id(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Max => "max",
            Self::Sum => "sum",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::First => "Compressor/Limiter Only",
            Self::Max => "Priority Compressor/Limiter",
            Self::Sum => "All — Summed",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.id() == id)
    }
}

/// The meter settings of one session, with separate track and master kinds when unlinked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeterConfig {
    pub linked: bool,
    pub track_kind: MeterKind,
    pub master_kind: MeterKind,
    pub release_db_per_second: f32,
    pub integration_ms: f32,
    pub reference_dbfs: f32,
    pub color_high_db: f32,
    pub color_low_db: f32,
    pub peak_hold: HoldMode,
    pub clip_clear: ClearMode,
    pub gr_aggregation: GrAggregation,
}

impl Default for MeterConfig {
    fn default() -> Self {
        Self {
            linked: true,
            track_kind: MeterKind::Peak,
            master_kind: MeterKind::Peak,
            release_db_per_second: 26.0,
            integration_ms: 300.0,
            reference_dbfs: 0.0,
            color_high_db: -3.0,
            color_low_db: -12.0,
            peak_hold: HoldMode::ThreeSeconds,
            clip_clear: ClearMode::ThreeSeconds,
            gr_aggregation: GrAggregation::First,
        }
    }
}

impl MeterConfig {
    pub const RELEASE_RANGE: (f32, f32) = (1.0, 120.0);
    pub const INTEGRATION_RANGE: (f32, f32) = (0.0, 2000.0);
    pub const REFERENCE_RANGE: (f32, f32) = (-40.0, 0.0);
    pub const COLOR_RANGE: (f32, f32) = (-60.0, 0.0);

    /// The live meter settings of a session, falling back to defaults for absent or invalid fields.
    pub fn from_edit(edit: &EditState) -> Self {
        let defaults = Self::default();
        let mut config = Self {
            linked: edit.value(LINKED, if defaults.linked { 1.0 } else { 0.0 }) >= 0.5,
            track_kind: word(edit, TRACK_KIND).and_then(|id| MeterKind::from_id(&id)).unwrap_or(defaults.track_kind),
            master_kind: word(edit, MASTER_KIND).and_then(|id| MeterKind::from_id(&id)).unwrap_or(defaults.master_kind),
            release_db_per_second: number(edit, RELEASE, defaults.release_db_per_second, Self::RELEASE_RANGE),
            integration_ms: number(edit, INTEGRATION, defaults.integration_ms, Self::INTEGRATION_RANGE),
            reference_dbfs: number(edit, REFERENCE, defaults.reference_dbfs, Self::REFERENCE_RANGE),
            color_high_db: number(edit, COLOR_HIGH, defaults.color_high_db, Self::COLOR_RANGE),
            color_low_db: number(edit, COLOR_LOW, defaults.color_low_db, Self::COLOR_RANGE),
            peak_hold: word(edit, PEAK_HOLD).and_then(|id| HoldMode::from_id(&id)).unwrap_or(defaults.peak_hold),
            clip_clear: word(edit, CLIP_CLEAR).and_then(|id| ClearMode::from_id(&id)).unwrap_or(defaults.clip_clear),
            gr_aggregation: word(edit, GR_AGGREGATION).and_then(|id| GrAggregation::from_id(&id)).unwrap_or(defaults.gr_aggregation),
        };
        if config.color_low_db >= config.color_high_db {
            config.color_low_db = config.color_high_db - 1.0;
        }
        config
    }

    /// Keep this profile in the session so it reopens with the project.
    pub fn store(&self, edit: &mut EditState) {
        edit.values.insert(LINKED.into(), if self.linked { 1.0 } else { 0.0 });
        edit.values.insert(RELEASE.into(), f64::from(self.release_db_per_second));
        edit.values.insert(INTEGRATION.into(), f64::from(self.integration_ms));
        edit.values.insert(REFERENCE.into(), f64::from(self.reference_dbfs));
        edit.values.insert(COLOR_HIGH.into(), f64::from(self.color_high_db));
        edit.values.insert(COLOR_LOW.into(), f64::from(self.color_low_db));
        set_word(edit, TRACK_KIND, self.track_kind.id());
        set_word(edit, MASTER_KIND, self.master_kind.id());
        set_word(edit, PEAK_HOLD, self.peak_hold.id());
        set_word(edit, CLIP_CLEAR, self.clip_clear.id());
        set_word(edit, GR_AGGREGATION, self.gr_aggregation.id());
    }

    /// The profile a track or the master meter draws with.
    pub fn profile(&self, master: bool) -> MeterProfile {
        MeterProfile {
            kind: if master { self.master_kind } else { self.track_kind },
            release_db_per_second: self.release_db_per_second,
            integration_ms: self.integration_ms,
            reference_dbfs: self.reference_dbfs,
            color_high_db: self.color_high_db,
            color_low_db: self.color_low_db,
            peak_hold: self.peak_hold,
            clip_clear: self.clip_clear,
        }
    }
}

/// The part of the settings a single meter needs to draw and animate itself.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeterProfile {
    pub kind: MeterKind,
    pub release_db_per_second: f32,
    pub integration_ms: f32,
    pub reference_dbfs: f32,
    pub color_high_db: f32,
    pub color_low_db: f32,
    pub peak_hold: HoldMode,
    pub clip_clear: ClearMode,
}

impl Default for MeterProfile {
    fn default() -> Self {
        MeterConfig::default().profile(false)
    }
}

fn number(edit: &EditState, key: &str, default: f32, range: (f32, f32)) -> f32 {
    let value = edit.value(key, f64::from(default)) as f32;
    if value.is_finite() { value.clamp(range.0, range.1) } else { default }
}

fn word(edit: &EditState, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix).map(str::to_owned)
}

fn set_word(edit: &mut EditState, key: &str, value: &str) {
    let prefix = format!("{key}=");
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
    edit.flags.insert(format!("{prefix}{value}"));
}
