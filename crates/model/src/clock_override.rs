use crate::EditState;

const ENABLED: &str = "sync.clock_override.enabled";
const RATIO: &str = "sync.clock_override.ratio";

/// Continuous override for the local transport clock. Bypass retains the requested ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockOverride {
    pub enabled: bool,
    pub ratio: f64,
}

impl ClockOverride {
    pub const LIMITS: std::ops::RangeInclusive<f64> = 0.5..=2.0;

    pub fn of(edit: &EditState) -> Self {
        let ratio = edit.value(RATIO, 1.0);
        Self { enabled: edit.flag(ENABLED), ratio: if Self::LIMITS.contains(&ratio) { ratio } else { 1.0 } }
    }

    pub fn apply(self, edit: &mut EditState) {
        edit.set_flag(ENABLED, self.enabled);
        edit.values.insert(RATIO.into(), self.ratio);
    }

    pub fn playback_ratio(self) -> f64 {
        if self.enabled { self.ratio } else { 1.0 }
    }
}
