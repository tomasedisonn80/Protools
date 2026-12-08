//! Project monitoring settings. These affect device playback and leave rendered project audio intact.
use crate::{Bus, BusId, EditState, Session, Speaker};
use std::ops::Bound::{Included, Unbounded};

const MONITOR_BUS: &str = "renderer.monitor.bus.";
const BINAURAL: &str = "renderer.monitor.binaural";
const FRONT_ONLY: &str = "renderer.monitor.front_only";
const TRIM_KEYS: [&str; 4] = ["renderer.monitor.output", "renderer.monitor.center", "renderer.monitor.surround", "renderer.monitor.height"];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Downmix {
    #[default]
    Itu,
    FrontPair,
    Binaural,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub downmix: Downmix,
    /// Output, center, surrounds, and height trim, in decibels.
    pub trim_db: [f32; 4],
}

impl Profile {
    pub const TRIM_RANGE: std::ops::RangeInclusive<f32> = -24.0..=12.0;

    pub fn is_valid(self) -> bool {
        self.trim_db.iter().all(|value| Self::TRIM_RANGE.contains(value))
    }

    pub fn read(edit: &EditState) -> Self {
        Self {
            downmix: if edit.flag(BINAURAL) {
                Downmix::Binaural
            } else if edit.flag(FRONT_ONLY) {
                Downmix::FrontPair
            } else {
                Downmix::Itu
            },
            trim_db: TRIM_KEYS.map(|key| {
                edit.values.get(key).copied().map(|value| value as f32).filter(|value| Self::TRIM_RANGE.contains(value)).unwrap_or_default()
            }),
        }
    }

    pub fn is_stored(edit: &EditState) -> bool {
        edit.flag(BINAURAL) || edit.flag(FRONT_ONLY) || TRIM_KEYS.iter().any(|key| edit.values.contains_key(*key))
    }

    pub fn store(self, edit: &mut EditState) {
        edit.set_flag(BINAURAL, self.downmix == Downmix::Binaural);
        edit.set_flag(FRONT_ONLY, self.downmix == Downmix::FrontPair);
        for (key, trim) in TRIM_KEYS.into_iter().zip(self.trim_db) {
            if Self::TRIM_RANGE.contains(&trim) && trim != 0.0 {
                edit.values.insert(key.to_owned(), f64::from(trim));
            } else {
                edit.values.remove(key);
            }
        }
    }

    pub fn speaker_trim(self, speaker: Speaker) -> f32 {
        use Speaker::*;
        let [all, center, surround, height] = self.trim_db;
        all + match speaker {
            C => center,
            Cs | Ls | Rs | Lss | Rss | Lrs | Rrs => surround,
            Ltf | Rtf | Ltm | Rtm | Ltr | Rtr => height,
            _ => 0.0,
        }
    }
}

/// Personal calibration for the analytic headphone renderer, stored outside the session.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadphoneProfile {
    pub version: u8,
    /// Maximum interaural delay, in microseconds, for a source directly to one side.
    pub interaural_delay_us: u16,
    /// Left and right headphone correction gains.
    pub ear_trim_db: [f32; 2],
}

impl Default for HeadphoneProfile {
    fn default() -> Self {
        Self { version: 1, interaural_delay_us: 640, ear_trim_db: [0.0; 2] }
    }
}

impl HeadphoneProfile {
    pub fn is_valid(self) -> bool {
        self.version == 1 && (100..=900).contains(&self.interaural_delay_us) && self.ear_trim_db.iter().all(|db| (-12.0..=12.0).contains(db))
    }
}

/// Portable preset exchanged independently of either project's session document.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub version: u8,
    pub name: String,
    pub profile: Profile,
}

impl Preset {
    pub const VERSION: u8 = 1;

    pub fn valid_name(name: &str) -> bool {
        !name.is_empty() && name == name.trim() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
    }

    pub fn is_valid(&self) -> bool {
        self.version == Self::VERSION && Self::valid_name(&self.name) && self.profile.is_valid()
    }
}

/// Only a mix bus can be assigned to the monitor path. Addressed raw renderer inputs stay independent.
pub fn available(session: &Session, bus: BusId) -> bool {
    session.bus(bus).is_some() && !crate::renderer_inputs::inputs(session).any(|(_, input)| input.id == bus)
}

pub fn bus(session: &Session) -> Option<&Bus> {
    session
        .edit
        .flags
        .range::<str, _>((Included(MONITOR_BUS), Unbounded))
        .map_while(|flag| flag.strip_prefix(MONITOR_BUS))
        .filter_map(|raw| raw.parse().ok().map(BusId))
        .find(|&id| available(session, id))
        .and_then(|id| session.bus(id))
}

pub fn set_bus(edit: &mut EditState, bus: Option<BusId>) {
    edit.flags.retain(|flag| !flag.starts_with(MONITOR_BUS));
    if let Some(bus) = bus {
        edit.set_flag(&format!("{MONITOR_BUS}{}", bus.0), true);
    }
}
