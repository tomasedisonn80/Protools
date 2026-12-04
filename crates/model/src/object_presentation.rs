use crate::{EditState, Speaker, TrackId};
use std::ops::Bound::{Included, Unbounded};

const ZONE_KEY: &str = "mix.object.zone.";
const EXTENT_KEY: &str = "mix.object.extent.";
const HEADPHONE_DRR: &str = "mix.object.headphone_drr.";
const HEADPHONE_BYPASS: &str = "mix.object.headphone_bypass.";

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadphoneRender {
    pub bypass: bool,
    pub direct_to_reverberant_db: f32,
}

impl HeadphoneRender {
    pub const DRR: std::ops::RangeInclusive<f32> = -130.0..=130.0;
    pub const DEFAULT_DRR: f32 = 130.0;

    pub fn read(edit: &EditState, track: TrackId) -> Option<Self> {
        let ratio = *edit.values.get(&format!("{HEADPHONE_DRR}{track}"))? as f32;
        Self::DRR.contains(&ratio).then_some(Self { bypass: edit.flag(&format!("{HEADPHONE_BYPASS}{track}")), direct_to_reverberant_db: ratio })
    }

    pub fn store(edit: &mut EditState, track: TrackId, settings: Option<Self>) {
        let ratio = format!("{HEADPHONE_DRR}{track}");
        let bypass = format!("{HEADPHONE_BYPASS}{track}");
        if let Some(settings) = settings.filter(|settings| Self::DRR.contains(&settings.direct_to_reverberant_db)) {
            edit.values.insert(ratio, f64::from(settings.direct_to_reverberant_db));
            edit.set_flag(&bypass, settings.bypass);
        } else {
            edit.values.remove(&ratio);
            edit.set_flag(&bypass, false);
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SpeakerZone {
    #[default]
    All,
    Front,
    Rear,
    Overhead,
}

impl SpeakerZone {
    pub const ALL: [Self; 4] = [Self::All, Self::Front, Self::Rear, Self::Overhead];

    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Front => "front",
            Self::Rear => "rear",
            Self::Overhead => "overhead",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Speakers",
            Self::Front => "Front Speakers",
            Self::Rear => "Rear Speakers",
            Self::Overhead => "Overhead Speakers",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|zone| zone.id() == id)
    }

    pub fn allows(self, speaker: Speaker) -> bool {
        match self {
            Self::All => true,
            Self::Front => !speaker.is_lfe() && speaker.azimuth().abs() <= 90.0,
            Self::Rear => !speaker.is_lfe() && speaker.azimuth().abs() > 90.0,
            Self::Overhead => speaker.is_height(),
        }
    }

    fn decode(code: f64) -> Self {
        match code {
            1.0 => Self::Front,
            2.0 => Self::Rear,
            3.0 => Self::Overhead,
            _ => Self::All,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ObjectPresentation {
    pub zone: SpeakerZone,
    pub extent: f32,
}

impl ObjectPresentation {
    pub fn read(edit: &EditState, track: TrackId) -> Self {
        let zone = SpeakerZone::decode(edit.value(&format!("{ZONE_KEY}{track}"), 0.0));
        let extent = edit.value(&format!("{EXTENT_KEY}{track}"), 0.0);
        let extent = if extent.is_finite() { extent.clamp(0.0, 1.0) as f32 } else { 0.0 };
        Self { zone, extent }
    }

    pub fn store(self, edit: &mut EditState, track: TrackId) {
        for (prefix, value) in [(ZONE_KEY, self.zone as u8 as f64), (EXTENT_KEY, f64::from(self.extent))] {
            let key = format!("{prefix}{track}");
            if value == 0.0 {
                edit.values.remove(&key);
            } else {
                edit.values.insert(key, value);
            }
        }
    }

    /// Combine the footprint of the object with the panner's existing divergence.
    pub fn divergence(self, divergence: f32) -> f32 {
        1.0 - (1.0 - divergence) * (1.0 - self.extent)
    }
}

pub fn is_object(edit: &EditState, track: TrackId) -> bool {
    edit.flag(&format!("object.{track}"))
}

pub fn configured_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    [ZONE_KEY, EXTENT_KEY].into_iter().flat_map(|prefix| {
        edit.values
            .range::<str, _>((Included(prefix), Unbounded))
            .map_while(move |(key, _)| key.strip_prefix(prefix))
            .filter_map(|id| id.parse().ok().map(TrackId))
    })
}
