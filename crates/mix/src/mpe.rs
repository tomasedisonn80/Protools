//! Per-channel voice ownership for MIDI Polyphonic Expression tracks.
use super::clips::Key;
use super::live_midi::midi_port_bit;
use super::strip::LiveInput;
use super::{Plugin, Session, TrackId};
use soundcraft_midi::Note;
use soundcraft_model::MidiInput;

pub const MIDI_EXPRESSION_PREFIX: &str = "midi.expression.";

pub fn midi_expression_enabled(session: &Session, track: TrackId) -> bool {
    Key::new(format_args!("{MIDI_EXPRESSION_PREFIX}{}", track.0)).is_some_and(|key| session.edit.flag(key.as_str()))
}

#[derive(Default)]
struct Channel {
    clip: u128,
    live: u128,
    port: Option<u8>,
}

#[derive(Default)]
pub(crate) struct ExpressionNotes {
    pub(crate) active: bool,
    channels: [Channel; 16],
}

impl ExpressionNotes {
    pub(crate) fn clip_on(&mut self, instrument: &mut dyn Plugin, at: usize, note: Note) {
        let channel = note.channel & 0x0F;
        let pitch = note.pitch & 0x7F;
        self.channels[usize::from(channel)].clip |= 1u128 << pitch;
        instrument.mpe_midi(at, [0x90 | channel, pitch, note.velocity]);
    }

    pub(crate) fn clip_off(&mut self, instrument: &mut dyn Plugin, at: usize, note: Note) {
        let channel = note.channel & 0x0F;
        let pitch = note.pitch & 0x7F;
        let keys = &mut self.channels[usize::from(channel)];
        keys.clip &= !(1u128 << pitch);
        if keys.live & (1u128 << pitch) == 0 {
            instrument.mpe_midi(at, [0x80 | channel, pitch, note.release_velocity]);
        }
    }

    pub(crate) fn clip_holds(&self, pitch: u8) -> bool {
        self.channels.iter().any(|channel| channel.clip & (1u128 << (pitch & 0x7F)) != 0)
    }

    pub(crate) fn pending(&self) -> bool {
        self.active && self.channels.iter().any(|channel| channel.port.is_some() || channel.clip != 0)
    }

    pub(crate) fn release_clips(&mut self, instrument: &mut dyn Plugin) {
        for (channel, state) in (0..16u8).zip(&mut self.channels) {
            let notes = std::mem::take(&mut state.clip);
            release(instrument, channel, notes & !state.live);
            if state.port.is_none() {
                instrument.mpe_midi(0, [0xB0 | channel, 64, 0]);
            }
        }
    }

    pub(crate) fn release_all(&mut self, instrument: &mut dyn Plugin) {
        if self.active {
            for (channel, state) in (0..16u8).zip(&mut self.channels) {
                release(instrument, channel, state.clip | state.live);
                instrument.mpe_midi(0, [0xB0 | channel, 121, 0]);
                *state = Channel::default();
            }
        }
    }

    pub(crate) fn monitor(&mut self, instrument: &mut dyn Plugin, filter: MidiInput<'_>, input: &LiveInput<'_>, frames: usize, enabled: bool) {
        let accepts = |port, channel| enabled && filter.accepts(input.ports.and_then(|ports| ports.name(port)), channel);
        for (channel, state) in (0..16u8).zip(&mut self.channels) {
            if state.port.is_some_and(|port| input.midi_lost & midi_port_bit(port) != 0 || !accepts(port, channel)) {
                release(instrument, channel, std::mem::take(&mut state.live) & !state.clip);
                instrument.mpe_midi(0, [0xB0 | channel, 121, 0]);
                state.port = None;
            }
        }
        for event in input.midi.iter().filter(|event| accepts(event.port, event.channel())) {
            let state = &mut self.channels[usize::from(event.channel())];
            let data1 = event.data1 & 0x7F;
            let data2 = event.data2 & 0x7F;
            let at = (event.offset as usize).min(frames.saturating_sub(1));
            let pressed = event.status & 0xF0 == 0x90 && data2 > 0;
            // Member channels identify voices. While a source holds a channel, another source
            // cannot move its expression or release its keys.
            if state.port.is_some_and(|port| port != event.port) && (!pressed || state.live != 0) {
                continue;
            }
            let bit = 1u128 << data1;
            match (event.status & 0xF0, pressed) {
                (0x90, true) => state.live |= bit,
                (0x80 | 0x90, false) => {
                    if state.live & bit == 0 {
                        continue;
                    }
                    state.live &= !bit;
                    if state.clip & bit != 0 {
                        continue;
                    }
                }
                _ => {}
            }
            state.port = Some(event.port);
            instrument.mpe_midi(at, [event.status, data1, data2]);
        }
    }
}

fn release(instrument: &mut dyn Plugin, channel: u8, mut notes: u128) {
    while notes != 0 {
        let pitch = notes.trailing_zeros() as u8;
        notes &= notes - 1;
        instrument.mpe_midi(0, [0x80 | channel, pitch, 0]);
    }
}
