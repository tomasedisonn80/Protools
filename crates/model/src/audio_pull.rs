use crate::Session;

/// Monitoring speed of project audio against an independent nominal picture clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioPull {
    #[default]
    #[serde(rename = "nominal")]
    Nominal,
    #[serde(rename = "up_0_1")]
    Up001,
    #[serde(rename = "down_0_1")]
    Down001,
}

impl AudioPull {
    pub const ALL: [Self; 3] = [Self::Nominal, Self::Up001, Self::Down001];

    pub fn ratio(self) -> (u32, u32) {
        match self {
            Self::Nominal => (1, 1),
            Self::Up001 => (1001, 1000),
            Self::Down001 => (1000, 1001),
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Self::Nominal => "audio.pull.nominal",
            Self::Up001 => "audio.pull.up_0_1",
            Self::Down001 => "audio.pull.down_0_1",
        }
    }

    pub fn configured(session: &Session) -> Self {
        Self::ALL.into_iter().find(|pull| session.edit.flag(pull.flag())).unwrap_or_default()
    }

    pub fn configure(self, session: &mut Session) {
        for pull in Self::ALL {
            session.edit.set_flag(pull.flag(), self == pull && self != Self::Nominal);
        }
    }
}
