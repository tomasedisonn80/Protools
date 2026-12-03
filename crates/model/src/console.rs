//! Session-wide analog saturation settings shared by the mixer and its controls.

use crate::EditState;

const ENABLED: &str = "mix.console.enabled";
const DRIVE: &str = "mix.console.drive";
const TONE: &str = "mix.console.tone";
const FIRM: &str = "mix.console.firm";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConsoleCharacter {
    #[default]
    Soft,
    Firm,
}

impl ConsoleCharacter {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Firm => "firm",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "soft" => Some(Self::Soft),
            "firm" => Some(Self::Firm),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ConsoleColoration {
    pub enabled: bool,
    /// Shared drive from 0 (unity) to 100.
    pub drive: f32,
    /// High shelf from -100 (dark) through 0 (neutral) to 100 (bright).
    pub tone: f32,
    pub character: ConsoleCharacter,
}

impl ConsoleColoration {
    pub fn of(edit: &EditState) -> Self {
        Self {
            enabled: edit.flag(ENABLED),
            drive: edit.values.get(DRIVE).copied().filter(|value| value.is_finite()).unwrap_or(0.0).clamp(0.0, 100.0) as f32,
            tone: edit.values.get(TONE).copied().filter(|value| value.is_finite()).unwrap_or(0.0).clamp(-100.0, 100.0) as f32,
            character: if edit.flag(FIRM) { ConsoleCharacter::Firm } else { ConsoleCharacter::Soft },
        }
    }

    pub fn store(self, edit: &mut EditState) {
        edit.set_flag(ENABLED, self.enabled);
        edit.set_flag(FIRM, self.character == ConsoleCharacter::Firm);
        if self.drive.is_finite() && self.drive > 0.0 {
            edit.values.insert(DRIVE.into(), f64::from(self.drive.min(100.0)));
        } else {
            edit.values.remove(DRIVE);
        }
        if self.tone.is_finite() && self.tone != 0.0 {
            edit.values.insert(TONE.into(), f64::from(self.tone.clamp(-100.0, 100.0)));
        } else {
            edit.values.remove(TONE);
        }
    }
}
