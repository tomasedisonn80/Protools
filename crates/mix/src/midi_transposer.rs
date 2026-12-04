//! The MIDI transposer is upstream of the instrument and downstream of recorded clip properties.
use crate::{Session, TrackId, clips::Key};

pub const MIDI_TRANSPOSER_PREFIX: &str = "mix.midi_transposer.";
pub const MIDI_TRANSPOSER_BYPASS_PREFIX: &str = "mix.midi_transposer_bypass.";

#[derive(Clone, Copy)]
pub struct MidiTransposer {
    pub semitones: i8,
    pub bypass: bool,
}

impl MidiTransposer {
    pub fn shift(self) -> i8 {
        if self.bypass { 0 } else { self.semitones }
    }
}

pub fn midi_transposer(session: &Session, track: TrackId) -> Option<MidiTransposer> {
    let value = Key::new(format_args!("{MIDI_TRANSPOSER_PREFIX}{}", track.0))?;
    let bypass = Key::new(format_args!("{MIDI_TRANSPOSER_BYPASS_PREFIX}{}", track.0))?;
    let semitones = session.edit.values.get(value.as_str()).copied()?;
    Some(MidiTransposer { semitones: semitones.clamp(-127.0, 127.0) as i8, bypass: session.edit.flag(bypass.as_str()) })
}

/// Notes outside MIDI's range are silent rather than piled up on pitches 0 or 127.
pub(crate) fn transpose(pitch: u8, shift: i8) -> Option<u8> {
    let pitch = i16::from(pitch) + i16::from(shift);
    (0..128).contains(&pitch).then_some(pitch as u8)
}

/// Live Note Off and key pressure address the original key. Keep each physical key's emitted pitch
/// until release so bypass or a new interval cannot strand a sounding note.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeldKeys {
    pitches: [u8; 128],
    outputs: u128,
}

impl Default for HeldKeys {
    fn default() -> Self {
        Self { pitches: [u8::MAX; 128], outputs: 0 }
    }
}

impl HeldKeys {
    pub(crate) fn get(&self, key: u8) -> Option<u8> {
        self.pitches.get(usize::from(key)).copied().filter(|pitch| *pitch < 128)
    }

    pub(crate) fn press(&mut self, key: u8, shift: i8) -> Option<u8> {
        let pitch = self.get(key).or_else(|| transpose(key, shift))?;
        *self.pitches.get_mut(usize::from(key))? = pitch;
        self.outputs |= 1u128 << pitch;
        Some(pitch)
    }

    pub(crate) fn release(&mut self, key: u8) -> Option<u8> {
        let pitch = self.get(key)?;
        *self.pitches.get_mut(usize::from(key))? = u8::MAX;
        if !self.pitches.contains(&pitch) {
            self.outputs &= !(1u128 << pitch);
        }
        Some(pitch)
    }

    pub(crate) fn outputs(&self) -> u128 {
        self.outputs
    }
}
