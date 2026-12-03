//! Saved spacing for the transport's Back and Forward controls.

use crate::Session;

const SECONDS: &str = "transport.step.seconds";
const BARS: &str = "transport.step.bars";
const QUARTERS: &str = "transport.step.quarter_notes";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportStep {
    Seconds(f64),
    Bars(u32),
    QuarterNotes(u32),
}

impl TransportStep {
    pub const MAX_MUSICAL: u32 = 1024;
    pub const MAX_SECONDS: f64 = 86_400.0;

    pub fn for_session(session: &Session) -> Self {
        let step = |key| session.edit.values.get(key).copied().filter(|n| (1.0..=f64::from(Self::MAX_MUSICAL)).contains(n) && n.fract() == 0.0);
        if let Some(bars) = step(BARS) {
            Self::Bars(bars as u32)
        } else if let Some(quarters) = step(QUARTERS) {
            Self::QuarterNotes(quarters as u32)
        } else {
            Self::Seconds(session.edit.value(SECONDS, 1.0).clamp(0.0, Self::MAX_SECONDS))
        }
    }

    pub fn store(self, session: &mut Session) {
        for key in [SECONDS, BARS, QUARTERS] {
            session.edit.values.remove(key);
        }
        let (key, value) = match self {
            Self::Seconds(seconds) if seconds == 1.0 => return,
            Self::Seconds(seconds) => (SECONDS, seconds),
            Self::Bars(bars) => (BARS, f64::from(bars)),
            Self::QuarterNotes(notes) => (QUARTERS, f64::from(notes)),
        };
        session.edit.values.insert(key.into(), value);
    }
}
