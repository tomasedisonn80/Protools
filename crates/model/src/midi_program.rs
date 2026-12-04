//! Persisted patch output for MIDI tracks. A disabled track has no program destination.
use crate::{Session, TrackId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MidiProgramOutput {
    pub destination: String,
    /// One-based MIDI channel.
    pub channel: u8,
    pub bank: [u8; 2],
    pub program: u8,
}

impl MidiProgramOutput {
    pub fn valid(&self) -> bool {
        (1..=16).contains(&self.channel)
            && self.bank.iter().all(|&byte| byte < 128)
            && self.program < 128
            && !self.destination.trim().is_empty()
            && self.destination.chars().count() <= 256
            && !self.destination.chars().any(char::is_control)
    }
}

fn prefix(track: TrackId) -> String {
    format!("midi.program.output.{}=", track.0)
}

pub fn midi_program_output(session: &Session, track: TrackId) -> Option<MidiProgramOutput> {
    let prefix = prefix(track);
    let encoded = session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?;
    let mut fields = encoded.splitn(5, ':');
    let channel = fields.next()?.parse().ok()?;
    let bank = [fields.next()?.parse().ok()?, fields.next()?.parse().ok()?];
    let program = fields.next()?.parse().ok()?;
    let destination = fields.next()?.to_owned();
    let value = MidiProgramOutput { destination, channel, bank, program };
    value.valid().then_some(value)
}

/// Replaces the stored output, or removes it when disabled. Returns false for an invalid value.
pub fn set_midi_program_output(session: &mut Session, track: TrackId, setting: Option<&MidiProgramOutput>) -> bool {
    if setting.is_some_and(|value| !value.valid()) {
        return false;
    }
    let prefix = prefix(track);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if let Some(MidiProgramOutput { destination, channel, bank: [msb, lsb], program }) = setting {
        session.edit.flags.insert(format!("{prefix}{channel}:{msb}:{lsb}:{program}:{destination}"));
    }
    true
}
