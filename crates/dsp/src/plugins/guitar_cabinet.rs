//! A standalone linear guitar-cabinet model with enclosure and speaker voicings.

use crate::biquad::{Biquad, Coeffs, FilterType};
use crate::params::{Params, choice, log};
use crate::util::{frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit};

static PARAMS: [ParamInfo; 2] =
    [choice("enclosure", "Enclosure", &["Open Back", "Closed Back"], 1), log("high_cut", "High Cut", 2500.0, 8500.0, 4900.0, Unit::Hz)];

pub static INFO: PluginInfo = PluginInfo {
    id: "guitar_cabinet",
    name: "Guitar Cabinet",
    short_name: "Gtr Cab",
    category: Category::Harmonic,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

pub struct GuitarCabinet {
    p: Params,
    rate: f32,
    channels: Vec<[Biquad; 5]>,
}

impl GuitarCabinet {
    pub fn new() -> Self {
        Self { p: Params::new(&PARAMS), rate: 48_000.0, channels: Vec::new() }
    }

    fn update_response(&mut self) {
        // These analytic voicings use an enclosure roll-off and resonance, a broad
        // cone peak, and two low-pass sections for the speaker's upper roll-off.
        let (bass_cut, resonance, resonance_gain, cone_peak, cone_gain) =
            if self.p.choice(0) == 0 { (105.0, 155.0, 1.5, 2250.0, 2.5) } else { (72.0, 112.0, 3.5, 1750.0, 2.0) };
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let cutoff = self.p.v(1);
        let sections = [
            (FilterType::HighPass, bass_cut, q, 0.0),
            (FilterType::Peak, resonance, 1.2, resonance_gain),
            (FilterType::Peak, cone_peak, 1.05, cone_gain),
            (FilterType::LowPass, cutoff, q, 0.0),
            (FilterType::LowPass, cutoff, q, 0.0),
        ];
        let coeffs = sections.map(|(kind, hz, q, db)| Coeffs::design(kind, hz, q, db, self.rate));
        for channel in &mut self.channels {
            for (section, coeffs) in channel.iter_mut().zip(coeffs) {
                section.coeffs = coeffs;
            }
        }
    }
}

impl Plugin for GuitarCabinet {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.rate = sane_sr(sample_rate);
        self.channels = vec![[Biquad::default(); 5]; sane_channels(channels)];
        self.update_response();
    }

    fn reset(&mut self) {
        self.channels.iter_mut().flatten().for_each(Biquad::reset);
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let previous = self.p.get(id);
        if self.p.set(id, value).is_none() {
            return false;
        }
        if self.p.get(id) != previous {
            self.update_response();
        }
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        self.p.get(id)
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let channels = self.channels.len().min(io.len());
        let frames = frames_in(io, frames, channels);
        for (sections, channel) in self.channels.iter_mut().zip(io) {
            for sample in &mut channel[..frames] {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                *sample = sections.iter_mut().fold(input, |value, section| section.process_sample(value));
            }
        }
    }
}
