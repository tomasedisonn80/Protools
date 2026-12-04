use crate::PadSample;

use super::{VOICES, VoiceMix};

struct SampleVoice {
    note: u8,
    band: usize,
    slot: usize,
    frame: f64,
    step: f64,
    gain: f32,
    pan: [f32; 2],
    frames: usize,
    age: u64,
}

struct VelocityBand {
    minimum: u8,
    next_slot: usize,
    slots: Vec<(u8, PadSample)>,
}

pub(super) struct Samples {
    pads: [Vec<VelocityBand>; 128],
    round_robin: u128,
    voices: [Option<SampleVoice>; VOICES],
    active: usize,
    age: u64,
}

impl Samples {
    pub(super) fn new() -> Self {
        Self { pads: std::array::from_fn(|_| Vec::new()), round_robin: 0, voices: std::array::from_fn(|_| None), active: 0, age: 0 }
    }

    pub(super) fn set(&mut self, note: u8, minimum_velocity: u8, slot: u8, sample: PadSample) {
        let Some(pad) = self.pads.get_mut(usize::from(note)) else { return };
        let band = match pad.binary_search_by_key(&minimum_velocity, |band| band.minimum) {
            Ok(index) => index,
            Err(_) if matches!(sample, PadSample::Unassigned) => return,
            Err(index) => {
                pad.insert(index, VelocityBand { minimum: minimum_velocity, next_slot: 0, slots: Vec::new() });
                index
            }
        };
        let slots = &mut pad[band].slots;
        match (slots.binary_search_by_key(&slot, |(slot, _)| *slot), sample) {
            (Ok(index), PadSample::Unassigned) => {
                slots.remove(index);
            }
            (Ok(index), sample) => slots[index].1 = sample,
            (Err(_), PadSample::Unassigned) => return,
            (Err(index), sample) => slots.insert(index, (slot, sample)),
        }
        if slots.is_empty() {
            pad.remove(band);
        } else {
            pad[band].next_slot = 0;
        }
        for voice in &mut self.voices {
            if voice.as_ref().is_some_and(|v| v.note == note) {
                *voice = None;
                self.active -= 1;
            }
        }
    }

    pub(super) fn set_round_robin(&mut self, note: u8, enabled: bool) {
        let Some(pad) = self.pads.get_mut(usize::from(note)) else { return };
        let bit = 1u128 << note;
        if (self.round_robin & bit != 0) != enabled {
            self.round_robin ^= bit;
            for band in pad {
                band.next_slot = 0;
            }
        }
    }

    /// Use the highest eligible velocity band and trigger all slots or the next slot in its cycle.
    /// Offline samples and velocities below the first band stay silent.
    pub(super) fn trigger(&mut self, note: u8, velocity: u8, sample_rate: f32, pitch: f64, pan: [f32; 2]) -> bool {
        let Some(pad) = self.pads.get_mut(usize::from(note)).filter(|pad| !pad.is_empty()) else { return false };
        let Some(band) = pad.partition_point(|band| band.minimum <= velocity).checked_sub(1) else { return true };
        let strike = f32::from(velocity.min(127)) / 127.0;
        let selected = &mut pad[band];
        let count = selected.slots.len();
        let range = if self.round_robin & (1u128 << note) != 0 {
            let chosen = selected.next_slot;
            selected.next_slot = (chosen + 1) % count;
            chosen..chosen + 1
        } else {
            0..count
        };
        for slot in range {
            let (_, sample) = &selected.slots[slot];
            let PadSample::Audio { source, gain } = sample else { continue };
            let frames = source.frames();
            if frames == 0 || *gain <= 0.0 {
                continue;
            }
            let index = self
                .voices
                .iter()
                .position(Option::is_none)
                .or_else(|| {
                    self.voices.iter().enumerate().min_by_key(|(_, voice)| voice.as_ref().map_or(0, |voice| voice.age)).map(|(index, _)| index)
                })
                .unwrap_or(0);
            self.age = self.age.saturating_add(1);
            self.active += usize::from(self.voices[index].is_none());
            self.voices[index] = Some(SampleVoice {
                note,
                band,
                slot,
                frame: 0.0,
                step: f64::from(source.sample_rate()) / f64::from(sample_rate) * pitch,
                frames,
                gain: strike * gain,
                pan,
                age: self.age,
            });
        }
        true
    }

    pub(super) fn reset(&mut self) {
        self.voices.fill_with(|| None);
        self.active = 0;
        self.age = 0;
        for band in self.pads.iter_mut().flatten() {
            band.next_slot = 0;
        }
    }

    pub(super) fn tail(&self, sample_rate: f32) -> usize {
        self.pads
            .iter()
            .flatten()
            .flat_map(|band| band.slots.iter())
            .filter_map(|(_, sample)| match sample {
                PadSample::Audio { source, .. } => Some(source),
                PadSample::Missing | PadSample::Unassigned => None,
            })
            .map(|sample| (sample.frames() as f64 * f64::from(sample_rate) / f64::from(sample.sample_rate())).ceil() as usize)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn render(&mut self, sends: &[u8; 128], audible: impl Fn(u8) -> bool, mut route: impl FnMut(u8, usize, f32) -> bool) -> VoiceMix {
        let mut output = VoiceMix::default();
        if self.active == 0 {
            return output;
        }
        for slot in &mut self.voices {
            let Some(voice) = slot.as_mut() else { continue };
            let sample = self.pads[usize::from(voice.note)].get(voice.band).and_then(|band| band.slots.get(voice.slot));
            if let Some((_, PadSample::Audio { source, .. })) = sample {
                let index = voice.frame as usize;
                if audible(voice.note) {
                    let send = f32::from(sends[usize::from(voice.note)]) * 0.01;
                    for (index_out, balance) in voice.pan.into_iter().enumerate() {
                        if let Some(pcm) = source.channel(index_out).or_else(|| source.channel(0))
                            && let Some(&current) = pcm.get(index)
                        {
                            let next = pcm.get(index + 1).copied().unwrap_or(0.0);
                            let sample = (current + (next - current) * voice.frame.fract() as f32) * voice.gain * balance;
                            if !route(voice.note, index_out, sample) {
                                output.add(index_out, sample, send);
                            }
                        }
                    }
                }
                voice.frame += voice.step;
                if voice.frame < voice.frames as f64 {
                    continue;
                }
            }
            *slot = None;
            self.active -= 1;
        }
        output
    }
}
