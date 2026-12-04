//! Shift the smoothed spectral envelope without resampling or moving harmonic phases.

use std::sync::Arc;

use rustfft::{Fft, FftPlanner, num_complex::Complex32};

use crate::params::{Params, lin, param_plumbing};
use crate::util::{Smoother, frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit};

static FORMANT_PARAMS: [ParamInfo; 2] =
    [lin("formants", "Formant Shift", -12.0, 12.0, 0.0, Unit::Semitones), lin("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent)];

pub static FORMANT_INFO: PluginInfo = PluginInfo {
    id: "formant_shifter",
    name: "Formant Shifter",
    short_name: "Formant",
    category: Category::PitchShift,
    params: &FORMANT_PARAMS,
    is_instrument: false,
    audiosuite: true,
};

struct Stream {
    input: Vec<f32>,
    difference: Vec<f32>,
}

struct Analysis {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    spectrum: Vec<Complex32>,
    envelope: Vec<Complex32>,
    scratch: Vec<Complex32>,
    window: Vec<f32>,
    lifter: Vec<f32>,
}

impl Analysis {
    fn new(size: usize, rate: f32) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
        let window = (0..size).map(|i| (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos()).sqrt()).collect();
        // Retain the short quefrencies that describe the vocal tract and discard the longer
        // periodic excitation. Taper the boundary so sharp cepstral truncation does not ring.
        let end = (rate * 0.0035).clamp(4.0, size as f32 / 4.0);
        let start = end * 0.55;
        let lifter = (0..size)
            .map(|i| {
                let q = i.min(size - i) as f32;
                let blend = ((q - start) / (end - start)).clamp(0.0, 1.0);
                0.5 + 0.5 * (std::f32::consts::PI * blend).cos()
            })
            .collect();
        Self {
            forward,
            inverse,
            spectrum: vec![Complex32::default(); size],
            envelope: vec![Complex32::default(); size],
            scratch: vec![Complex32::default(); scratch],
            window,
            lifter,
        }
    }

    fn apply(&mut self, stream: &mut Stream, cursor: usize, ratio: f32) {
        let n = self.window.len();
        let mask = n - 1;
        for (i, (bin, window)) in self.spectrum.iter_mut().zip(&self.window).enumerate() {
            *bin = Complex32::new(stream.input[(cursor + i) & mask] * window, 0.0);
        }
        self.forward.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        let floor = self.spectrum.iter().map(|bin| bin.norm()).fold(0.0_f32, f32::max) * 0.0001;
        if floor < 1.0e-12 {
            return;
        }
        for (envelope, bin) in self.envelope.iter_mut().zip(&self.spectrum) {
            *envelope = Complex32::new(bin.norm().max(floor).ln(), 0.0);
        }
        self.inverse.process_with_scratch(&mut self.envelope, &mut self.scratch);
        for (coefficient, &scale) in self.envelope.iter_mut().zip(&self.lifter) {
            *coefficient *= scale / n as f32;
        }
        self.forward.process_with_scratch(&mut self.envelope, &mut self.scratch);

        let top = n / 2;
        for k in 0..=top {
            let source = (k as f32 / ratio).min(top as f32);
            let first = source as usize;
            let a = self.envelope[first].re;
            let b = self.envelope[(first + 1).min(top)].re;
            let shifted = a + (b - a) * source.fract();
            let original = self.envelope[k].re;
            // Limit narrow boosts. Keep the complex phases and Hermitian symmetry intact.
            let difference = (shifted - original).clamp(-2.763, 2.763).exp() - 1.0;
            self.spectrum[k] *= difference;
            if k != 0 && k != top {
                self.spectrum[n - k] *= difference;
            }
        }
        self.inverse.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        // Four quarter-hop Hann overlaps sum to two. Overlap only the change so that the
        // aligned direct path stays exact at zero shift and remains present during a sweep.
        let gain = 0.5 / n as f32;
        for (i, (sample, &window)) in self.spectrum.iter().zip(&self.window).enumerate() {
            stream.difference[(cursor + i) & mask] += sample.re * window * gain;
        }
    }
}

pub struct FormantShifter {
    p: Params,
    streams: Vec<Stream>,
    analysis: Option<Analysis>,
    cursor: usize,
    remaining: usize,
    shift: Smoother,
    mix: Smoother,
}

impl Default for FormantShifter {
    fn default() -> Self {
        Self::new()
    }
}

impl FormantShifter {
    pub fn new() -> Self {
        Self {
            p: Params::new(&FORMANT_PARAMS),
            streams: Vec::new(),
            analysis: None,
            cursor: 0,
            remaining: 0,
            shift: Smoother::new(0.0),
            mix: Smoother::new(1.0),
        }
    }

    fn update(&mut self) {
        self.shift.set(self.p.v(0));
        self.mix.set(self.p.v(1) * 0.01);
    }
}

impl Plugin for FormantShifter {
    param_plumbing!(FORMANT_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        let rate = sane_sr(sample_rate);
        let size = ((rate * 0.042) as usize).clamp(512, 8192).next_power_of_two();
        self.streams = (0..sane_channels(channels)).map(|_| Stream { input: vec![0.0; size], difference: vec![0.0; size] }).collect();
        self.analysis = Some(Analysis::new(size, rate));
        self.shift.set_time(30.0, rate);
        self.mix.set_time(20.0, rate);
        self.reset();
    }

    fn reset(&mut self) {
        for stream in &mut self.streams {
            stream.input.fill(0.0);
            stream.difference.fill(0.0);
        }
        self.cursor = 0;
        self.remaining = self.latency() / 4;
        self.shift.snap();
        self.mix.snap();
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let Some(analysis) = &mut self.analysis else { return };
        let size = analysis.window.len();
        let channels = self.streams.len().min(io.len());
        if channels == 0 {
            return;
        }
        let frames = frames_in(io, frames, channels);
        for frame in 0..frames {
            let amount = self.shift.next();
            let mix = self.mix.next();
            let index = self.cursor;
            for (stream, buffer) in self.streams.iter_mut().zip(io.iter_mut()).take(channels) {
                let sample = &mut buffer[frame];
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let dry = std::mem::replace(&mut stream.input[index], input);
                let difference = std::mem::take(&mut stream.difference[index]);
                *sample = dry + mix * difference;
            }
            self.cursor = (index + 1) & (size - 1);
            self.remaining -= 1;
            if self.remaining == 0 {
                self.remaining = size / 4;
                if amount.abs() > 0.001 {
                    let ratio = 2.0f32.powf(amount / 12.0);
                    for stream in self.streams.iter_mut().take(channels) {
                        analysis.apply(stream, self.cursor, ratio);
                    }
                }
            }
        }
    }

    fn latency(&self) -> usize {
        self.analysis.as_ref().map_or(0, |analysis| analysis.window.len())
    }

    fn tail_samples(&self) -> usize {
        self.latency()
    }
}
