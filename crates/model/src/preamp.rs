//! Microphone preamp bindings: a named input path resolves to one channel of a supported
//! preamp device. Bindings live in the session document so they survive reopening; the gain
//! itself is sent to the device and mirrored here for display.
use crate::EditState;
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "io.preamp.binding=";
const SEPARATOR: char = '|';
/// The simulated preamp used by the desktop test backend and the automation interface.
pub const MOCK_DEVICE: &str = "Mock Preamp";
pub const MOCK_CHANNELS: u16 = 8;
pub const GAIN_RANGE: std::ops::RangeInclusive<f32> = -20.0..=60.0;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreampBinding {
    /// The named input path this preamp channel feeds.
    pub input: String,
    pub device: String,
    /// One-based channel on the preamp.
    pub channel: u16,
    pub gain_db: f32,
}

impl PreampBinding {
    pub fn valid(&self) -> bool {
        !self.input.trim().is_empty()
            && self.input.chars().count() <= 128
            && !self.input.chars().any(char::is_control)
            && self.device == MOCK_DEVICE
            && (1..=MOCK_CHANNELS).contains(&self.channel)
            && GAIN_RANGE.contains(&self.gain_db)
    }

    fn encode(&self) -> String {
        format!("{PREFIX}{}{SEPARATOR}{}{SEPARATOR}{}", escape(&self.input), self.channel, self.gain_db)
    }

    fn decode(value: &str) -> Option<Self> {
        let mut fields = value.rsplitn(3, SEPARATOR);
        let gain_db = fields.next()?.parse().ok()?;
        let channel = fields.next()?.parse().ok()?;
        let input = unescape(fields.next()?)?;
        Some(Self { input, device: MOCK_DEVICE.to_owned(), channel, gain_db })
    }
}

fn escape(value: &str) -> String {
    value.replace('%', "%25").replace(SEPARATOR, "%7C")
}

fn unescape(value: &str) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            output.push(character);
            continue;
        }
        let hex: String = chars.by_ref().take(2).collect();
        output.push(match hex.as_str() {
            "25" => '%',
            "7C" => SEPARATOR,
            _ => return None,
        });
    }
    Some(output)
}

/// Every binding, sorted by input path so reports are stable.
pub fn bindings(edit: &EditState) -> Vec<PreampBinding> {
    let mut bindings: Vec<_> = edit
        .flags
        .range::<str, _>((Included(PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(PREFIX))
        .filter_map(PreampBinding::decode)
        .filter(PreampBinding::valid)
        .collect();
    bindings.sort_by_key(|binding| binding.input.to_lowercase());
    bindings
}

pub fn binding_for_input(edit: &EditState, input: &str) -> Option<PreampBinding> {
    bindings(edit).into_iter().find(|binding| binding.input.eq_ignore_ascii_case(input))
}

pub fn binding_for_channel(edit: &EditState, device: &str, channel: u16) -> Option<PreampBinding> {
    bindings(edit).into_iter().find(|binding| binding.device == device && binding.channel == channel)
}

/// Insert or replace the binding for an input path. A hardware channel can serve only one path.
pub fn set_binding(edit: &mut EditState, binding: &PreampBinding) -> bool {
    if !binding.valid() {
        return false;
    }
    let existing = bindings(edit);
    if existing
        .iter()
        .any(|other| !other.input.eq_ignore_ascii_case(&binding.input) && other.device == binding.device && other.channel == binding.channel)
    {
        return false;
    }
    edit.flags.retain(|flag| {
        flag.strip_prefix(PREFIX).and_then(PreampBinding::decode).is_none_or(|other| !other.input.eq_ignore_ascii_case(&binding.input))
    });
    edit.flags.insert(binding.encode());
    true
}

pub fn remove_input(edit: &mut EditState, input: &str) -> bool {
    let before = edit.flags.len();
    edit.flags.retain(|flag| flag.strip_prefix(PREFIX).and_then(PreampBinding::decode).is_none_or(|other| !other.input.eq_ignore_ascii_case(input)));
    edit.flags.len() != before
}

pub fn rename_input(edit: &mut EditState, old: &str, new: &str) {
    let moved: Vec<_> = bindings(edit)
        .into_iter()
        .filter(|binding| binding.input.eq_ignore_ascii_case(old))
        .map(|mut binding| {
            binding.input = new.to_owned();
            binding
        })
        .collect();
    if moved.is_empty() {
        return;
    }
    remove_input(edit, old);
    for binding in moved {
        set_binding(edit, &binding);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_resolve_by_input_and_rename_with_the_path() {
        let mut edit = EditState::default();
        let first = PreampBinding { input: "Mic A".into(), device: MOCK_DEVICE.into(), channel: 1, gain_db: 12.0 };
        let second = PreampBinding { input: "Mic B".into(), device: MOCK_DEVICE.into(), channel: 2, gain_db: 18.0 };
        assert!(set_binding(&mut edit, &first));
        assert!(set_binding(&mut edit, &second));
        assert_eq!(binding_for_input(&edit, "mic a"), Some(first.clone()));
        assert_eq!(binding_for_channel(&edit, MOCK_DEVICE, 2), Some(second.clone()));
        assert!(!set_binding(&mut edit, &PreampBinding { input: "Mic C".into(), ..first.clone() }), "one hardware channel serves one path");
        rename_input(&mut edit, "Mic A", "Host Mic");
        assert!(binding_for_input(&edit, "Mic A").is_none());
        assert_eq!(binding_for_input(&edit, "Host Mic").map(|binding| binding.channel), Some(1));
        assert!(remove_input(&mut edit, "Host Mic"));
        assert!(binding_for_input(&edit, "Host Mic").is_none());
    }
}
