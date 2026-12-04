//! Independent live MIDI forwarding to a fixed external destination.
use crate::Session;
use serde::{Deserialize, Serialize};

const SETTING: &str = "midi.external_monitor=";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MidiExternalMonitor {
    pub enabled: bool,
    pub destination: String,
    /// One-based channel.
    pub channel: u8,
}

impl Default for MidiExternalMonitor {
    fn default() -> Self {
        Self { enabled: false, destination: String::new(), channel: 1 }
    }
}

impl MidiExternalMonitor {
    pub fn valid(&self) -> bool {
        (1..=16).contains(&self.channel)
            && (!self.enabled || !self.destination.trim().is_empty())
            && self.destination.chars().count() <= 256
            && !self.destination.chars().any(char::is_control)
    }
}

pub fn midi_external_monitor(session: &Session) -> MidiExternalMonitor {
    use std::ops::Bound::{Included, Unbounded};
    let setting = session.edit.flags.range::<str, _>((Included(SETTING), Unbounded)).next().and_then(|flag| flag.strip_prefix(SETTING));
    setting.and_then(parse).filter(MidiExternalMonitor::valid).unwrap_or_default()
}

fn parse(record: &str) -> Option<MidiExternalMonitor> {
    let mut fields = record.splitn(3, ':');
    let enabled = fields.next()?.parse().ok()?;
    let channel = fields.next()?.parse().ok()?;
    let destination = fields.next()?.to_owned();
    Some(MidiExternalMonitor { enabled, channel, destination })
}

pub fn set_midi_external_monitor(session: &mut Session, monitor: &MidiExternalMonitor) -> bool {
    if !monitor.valid() {
        return false;
    }
    session.edit.flags.retain(|flag| !flag.starts_with(SETTING));
    if monitor != &MidiExternalMonitor::default() {
        session.edit.flags.insert(format!("{SETTING}{}:{}:{}", monitor.enabled, monitor.channel, monitor.destination));
    }
    true
}
