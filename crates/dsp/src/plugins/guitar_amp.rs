//! Guitar amplifier with two softly saturating stages and an interstage tone stack.

use crate::biquad::{Biquad, Coeffs, FilterType};
use crate::params::{Params, lin};
use crate::util::{Smoother, frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit, db_to_gain};

static PARAMS: [ParamInfo; 5] = [
    lin("drive", "Input Drive", -12.0, 36.0, 0.0, Unit::Db),
    lin("bass", "Bass", -12.0, 12.0, 0.0, Unit::Db),
    lin("mid", "Mid", -12.0, 12.0, 0.0, Unit::Db),
    lin("treble", "Treble", -12.0, 12.0, 0.0, Unit::Db),
    lin("output", "Output Level", -36.0, 6.0, -3.0, Unit::Db),
];

pub static INFO: PluginInfo = PluginInfo {
    id: "guitar_amp",
    name: "Guitar Amplifier",
    short_name: "Gtr Amp",
    category: Category::Harmonic,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

/// First-order antiderivative antialiasing for x / sqrt(1 + x²). Rationalizing the
/// divided difference gives a stable form, including at equal inputs.
#[derive(Clone, Copy)]
struct SoftClip {
    bias: f32,
    bias_output: f32,
    previous_input: f32,
    previous_root: f32,
}

impl SoftClip {
    fn new(bias: f32) -> Self {
        let root = (1.0 + bias * bias).sqrt();
        Self { bias, bias_output: bias / root, previous_input: bias, previous_root: root }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let input = input.clamp(-32.0, 32.0) + self.bias;
        let root = (1.0 + input * input).sqrt();
        let sample = (input + self.previous_input) / (root + self.previous_root) - self.bias_output;
        self.previous_input = input;
        self.previous_root = root;
        sample
    }

    fn reset(&mut self) {
        *self = Self::new(self.bias);
    }
}

#[derive(Clone)]
struct Channel {
    input: Biquad,
    preamp: SoftClip,
    tone: [Biquad; 3],
    power: SoftClip,
    coupling: Biquad,
    bandwidth: Biquad,
}

impl Channel {
    fn new(rate: f32) -> Self {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        Self {
            input: Biquad::design(FilterType::HighPass, 65.0, q, 0.0, rate),
            preamp: SoftClip::new(0.24),
            tone: [Biquad::default(); 3],
            power: SoftClip::new(-0.08),
            coupling: Biquad::design(FilterType::HighPass1, 24.0, q, 0.0, rate),
            bandwidth: Biquad::design(FilterType::LowPass, 11_000.0, q, 0.0, rate),
        }
    }

    fn reset(&mut self) {
        self.input.reset();
        self.preamp.reset();
        self.tone.iter_mut().for_each(Biquad::reset);
        self.power.reset();
        self.coupling.reset();
        self.bandwidth.reset();
    }

    #[inline]
    fn process(&mut self, sample: f32, drive: f32, level: f32) -> f32 {
        let input = self.input.process_sample(if sample.is_finite() { sample } else { 0.0 });
        let mut preamp = self.preamp.process(input * drive);
        for band in &mut self.tone {
            preamp = band.process_sample(preamp);
        }
        let output = self.power.process(preamp * 1.4);
        self.bandwidth.process_sample(self.coupling.process_sample(output)) * level
    }
}

pub struct GuitarAmp {
    p: Params,
    rate: f32,
    channels: Vec<Channel>,
    drive: Smoother,
    level: Smoother,
}

impl GuitarAmp {
    pub fn new() -> Self {
        let p = Params::new(&PARAMS);
        let drive = Smoother::new(db_to_gain(p.v(0)));
        let level = Smoother::new(db_to_gain(p.v(4)));
        Self { p, rate: 48_000.0, channels: Vec::new(), drive, level }
    }

    fn update_tone(&mut self) {
        let coeffs = [(FilterType::LowShelf, 180.0, 1), (FilterType::Peak, 750.0, 2), (FilterType::HighShelf, 2400.0, 3)]
            .map(|(kind, hz, param)| Coeffs::design(kind, hz, std::f32::consts::FRAC_1_SQRT_2, self.p.v(param), self.rate));
        for channel in &mut self.channels {
            for (band, coeffs) in channel.tone.iter_mut().zip(coeffs) {
                band.coeffs = coeffs;
            }
        }
    }
}

impl Plugin for GuitarAmp {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.rate = sane_sr(sample_rate);
        self.channels = vec![Channel::new(self.rate); sane_channels(channels)];
        self.drive.set_time(15.0, self.rate);
        self.level.set_time(15.0, self.rate);
        self.update_tone();
        self.reset();
    }

    fn reset(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset);
        self.drive.snap();
        self.level.snap();
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let previous = self.p.get(id);
        let Some(index) = self.p.set(id, value) else { return false };
        if self.p.get(id) != previous {
            match index {
                0 => self.drive.set(db_to_gain(self.p.v(0))),
                4 => self.level.set(db_to_gain(self.p.v(4))),
                _ => self.update_tone(),
            }
        }
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        self.p.get(id)
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let channels = self.channels.len().min(io.len());
        let frames = if channels == 0 { 0 } else { frames_in(io, frames, channels) };
        for frame in 0..frames {
            let drive = self.drive.next();
            let level = self.level.next();
            for (channel, audio) in self.channels.iter_mut().zip(io.iter_mut()) {
                audio[frame] = channel.process(audio[frame], drive, level);
            }
        }
    }
}
