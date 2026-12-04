use crate::PadSample;

use super::VOICES;

struct SampleVoice {
    note: u8,
    layer: usize,
    frame: f64,
    step: f64,
    gain: f32,
    frames: usize,
}

pub(super) struct Samples {
    pads: [Vec<(u8, PadSample)>; 128],
    voices: [Option<SampleVoice>; VOICES],
    active: usize,
    next: usize,
}

impl Samples {
    pub(super) fn new() -> Self {
        Self { pads: std::array::from_fn(|_| Vec::new()), voices: std::array::from_fn(|_| None), active: 0, next: 0 }
    }

    pub(super) fn set(&mut self, note: u8, minimum_velocity: u8, sample: PadSample) {
        let Some(pad) = self.pads.get_mut(usize::from(note)) else { return };
        match (pad.binary_search_by_key(&minimum_velocity, |(velocity, _)| *velocity), sample) {
            (Ok(index), PadSample::Unassigned) => {
                pad.remove(index);
            }
            (Ok(index), sample) => pad[index].1 = sample,
            (Err(_), PadSample::Unassigned) => return,
            (Err(index), sample) => pad.insert(index, (minimum_velocity, sample)),
        }
        for voice in &mut self.voices {
            if voice.as_ref().is_some_and(|v| v.note == note) {
                *voice = None;
                self.active -= 1;
            }
        }
    }

    /// The layer with the highest minimum at or below the strike velocity owns the hit.
    /// Offline layers and velocities below the first layer stay silent.
    pub(super) fn trigger(&mut self, note: u8, velocity: u8, sample_rate: f32) -> bool {
        let Some(pad) = self.pads.get(usize::from(note)).filter(|pad| !pad.is_empty()) else { return false };
        let upper = pad.partition_point(|(minimum, _)| *minimum <= velocity);
        let Some(layer) = upper.checked_sub(1) else { return true };
        let Some((_, PadSample::Audio(sample))) = pad.get(layer) else { return true };
        let frames = sample.frames();
        if frames > 0 {
            let index = self.voices.iter().position(Option::is_none).unwrap_or(self.next);
            self.active += usize::from(self.voices[index].is_none());
            self.voices[index] = Some(SampleVoice {
                note,
                layer,
                frame: 0.0,
                step: f64::from(sample.sample_rate()) / f64::from(sample_rate),
                frames,
                gain: f32::from(velocity.min(127)) / 127.0,
            });
            self.next = (index + 1) % VOICES;
        }
        true
    }

    pub(super) fn reset(&mut self) {
        self.voices.fill_with(|| None);
        self.active = 0;
        self.next = 0;
    }

    pub(super) fn tail(&self, sample_rate: f32) -> usize {
        self.pads
            .iter()
            .flatten()
            .filter_map(|(_, pad)| match pad {
                PadSample::Audio(sample) => Some(sample),
                PadSample::Missing | PadSample::Unassigned => None,
            })
            .map(|sample| (sample.frames() as f64 * f64::from(sample_rate) / f64::from(sample.sample_rate())).ceil() as usize)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn render(&mut self, audible: impl Fn(u8) -> bool) -> [f32; 2] {
        let mut output = [0.0; 2];
        if self.active == 0 {
            return output;
        }
        for slot in &mut self.voices {
            let Some(voice) = slot.as_mut() else { continue };
            if let Some((_, PadSample::Audio(sample))) = self.pads[usize::from(voice.note)].get(voice.layer) {
                let index = voice.frame as usize;
                if audible(voice.note) {
                    for (index_out, dest) in output.iter_mut().enumerate() {
                        if let Some(pcm) = sample.channel(index_out).or_else(|| sample.channel(0))
                            && let Some(&current) = pcm.get(index)
                        {
                            let next = pcm.get(index + 1).copied().unwrap_or(0.0);
                            *dest += (current + (next - current) * voice.frame.fract() as f32) * voice.gain;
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
