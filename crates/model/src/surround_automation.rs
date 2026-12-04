use crate::{AutoParam, SurroundPan, Track};

// The session format carries extensible automation parameters in this variant.
// This reserved address sits outside both insert slots and the existing fader trim addresses.
const ADDRESS: u8 = 224;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurroundLane {
    LeftRight,
    FrontBack,
    Height,
    Divergence,
}

impl SurroundLane {
    pub const ALL: [Self; 4] = [Self::LeftRight, Self::FrontBack, Self::Height, Self::Divergence];

    pub fn from_param(param: &AutoParam) -> Option<Self> {
        let AutoParam::Plugin { slot: ADDRESS, param } = param else { return None };
        match param.as_str() {
            "surround_x" => Some(Self::LeftRight),
            "surround_y" => Some(Self::FrontBack),
            "surround_z" => Some(Self::Height),
            "surround_divergence" => Some(Self::Divergence),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::LeftRight => "plugin:224:surround_x",
            Self::FrontBack => "plugin:224:surround_y",
            Self::Height => "plugin:224:surround_z",
            Self::Divergence => "plugin:224:surround_divergence",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LeftRight => "Surround Left–Right",
            Self::FrontBack => "Surround Front–Back",
            Self::Height => "Surround Height",
            Self::Divergence => "Surround Divergence",
        }
    }

    pub fn range(self) -> (f32, f32) {
        match self {
            Self::LeftRight | Self::FrontBack => (-1.0, 1.0),
            Self::Height | Self::Divergence => (0.0, 1.0),
        }
    }

    pub fn field(self, pan: &mut SurroundPan) -> &mut f32 {
        match self {
            Self::LeftRight => &mut pan.x,
            Self::FrontBack => &mut pan.y,
            Self::Height => &mut pan.z,
            Self::Divergence => &mut pan.divergence,
        }
    }

    pub fn static_pan(track: &Track) -> SurroundPan {
        track.mixer.surround.unwrap_or_else(|| {
            let stereo = if track.mixer.pan.len() == 1 { track.mixer.pan.first().copied().unwrap_or(0.0) } else { 0.0 };
            SurroundPan::from_stereo(stereo)
        })
    }
}
