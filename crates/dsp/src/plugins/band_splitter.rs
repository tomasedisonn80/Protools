//! A two-way crossover with separately routable low and high outputs.

use super::multiband::Crossover;
use crate::params::{Params, log, toggle};
use crate::util::{frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginAuxOutput, PluginInfo, Unit};

pub const OUTPUTS: [(u32, &str); 2] = [(0, "Low Band"), (1, "High Band")];

static PARAMS: [ParamInfo; 2] = [log("crossover", "Crossover", 80.0, 12000.0, 1000.0, Unit::Hz), toggle("main_output", "Main Output", true)];

pub static INFO: PluginInfo = PluginInfo {
    id: "band_splitter",
    name: "Band Splitter",
    short_name: "BandSplt",
    category: Category::Eq,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: false,
};

pub struct BandSplitter {
    p: Params,
    rate: f32,
    split: Vec<Crossover>,
}

impl BandSplitter {
    pub fn new() -> Self {
        Self { p: Params::new(&PARAMS), rate: 48_000.0, split: Vec::new() }
    }

    fn update(&mut self) {
        let frequency = self.p.v(0).clamp(self.rate * 0.001, self.rate * 0.45);
        let coeffs = Crossover::coefficients(frequency, self.rate);
        for crossover in &mut self.split {
            crossover.set(coeffs);
        }
    }
}

impl Plugin for BandSplitter {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.rate = sane_sr(sample_rate);
        self.split = vec![Crossover::default(); sane_channels(channels)];
        self.update();
    }

    fn reset(&mut self) {
        self.split.iter_mut().for_each(Crossover::reset);
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let previous = self.p.get(id);
        let Some(index) = self.p.set(id, value) else { return false };
        if index == 0 && self.p.get(id) != previous {
            self.update();
        }
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        self.p.get(id)
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        self.process_with_aux(io, frames, &mut []);
    }

    fn process_with_aux(&mut self, io: &mut [Vec<f32>], frames: usize, aux: &mut [PluginAuxOutput]) {
        let channels = self.split.len().min(io.len());
        let frames = frames_in(io, frames, channels);
        let main_output = self.p.on(1);
        for (index, (signal, crossover)) in io.iter_mut().zip(&mut self.split).enumerate() {
            for (frame, sample) in signal.iter_mut().take(frames).enumerate() {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let bands = crossover.split(input);
                for output in aux.iter_mut().filter(|output| output.audio.len() == channels) {
                    if let Some(band) = bands.get(output.port as usize)
                        && let Some(target) = output.audio[index].get_mut(frame)
                    {
                        *target = *band;
                    }
                }
                *sample = if main_output { input } else { 0.0 };
            }
        }
    }
}
