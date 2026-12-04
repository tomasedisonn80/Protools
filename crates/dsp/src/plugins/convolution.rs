//! Uniform partitioned convolution with overlap-add. See Oppenheim and Schafer,
//! Discrete-Time Signal Processing, on sectioned convolution using the DFT.

use crate::params::lin;
use crate::util::{sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, SampleSource, Unit};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::sync::Arc;

pub const ID: &str = "convolution_reverb";
const MAX_SECONDS: usize = 6;
const MAX_FRAMES: usize = 1_152_000;
const MIX: ParamInfo = lin("mix", "Mix", 0.0, 100.0, 30.0, Unit::Percent);

pub static INFO: PluginInfo = PluginInfo {
    id: ID,
    name: "Convolution Reverb",
    short_name: "ConvVerb",
    category: Category::Reverb,
    params: &[MIX],
    is_instrument: false,
    audiosuite: false,
};

/// Maximum response length at a given session rate.
pub fn max_response_frames(rate: u32) -> usize {
    (rate as usize).saturating_mul(MAX_SECONDS).min(MAX_FRAMES)
}

pub struct ConvolutionReverb {
    response: Option<Arc<dyn SampleSource>>,
    prepared: Option<Prepared>,
    mix: f32,
}

impl ConvolutionReverb {
    pub fn new(response: Option<Arc<dyn SampleSource>>) -> Self {
        Self { response, prepared: None, mix: MIX.default }
    }
}

impl Plugin for ConvolutionReverb {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        let rate = sane_sr(sample_rate) as u32;
        self.prepared = self.response.as_deref().and_then(|response| Prepared::new(response, rate, sane_channels(channels)));
    }

    fn reset(&mut self) {
        if let Some(prepared) = &mut self.prepared {
            for channel in &mut prepared.channels {
                channel.dry.fill(0.0);
                channel.offset = 0;
                if let Some(wet) = &mut channel.wet {
                    wet.overlap.fill(0.0);
                    wet.output.fill(0.0);
                    wet.head = 0;
                    wet.filled = 0;
                }
            }
        }
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        if id != MIX.id {
            return false;
        }
        self.mix = MIX.clamp(value);
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        (id == MIX.id).then_some(self.mix)
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let Some(prepared) = &mut self.prepared else { return };
        let mix = self.mix * 0.01;
        for (index, (channel, samples)) in prepared.channels.iter_mut().zip(io).enumerate() {
            let kernel = &prepared.kernels[index.min(prepared.kernels.len() - 1)];
            for sample in samples.iter_mut().take(frames) {
                let offset = channel.offset;
                let dry = std::mem::replace(&mut channel.dry[offset], *sample);
                if let Some(wet) = &mut channel.wet {
                    wet.input[offset] = *sample;
                    *sample = dry * (1.0 - mix) + wet.output[offset] * mix;
                } else {
                    *sample = dry;
                }
                channel.offset += 1;
                if channel.offset == prepared.block {
                    channel.offset = 0;
                    if let Some(wet) = &mut channel.wet {
                        wet.convolve(kernel, &mut prepared.fft);
                    }
                }
            }
        }
    }

    fn latency(&self) -> usize {
        self.prepared.as_ref().map_or(0, |prepared| prepared.block)
    }

    fn tail_samples(&self) -> usize {
        self.prepared.as_ref().map_or(0, |prepared| prepared.frames.saturating_sub(1))
    }
}

struct Prepared {
    frames: usize,
    block: usize,
    fft: FftWork,
    kernels: Vec<Vec<Complex32>>,
    channels: Vec<Channel>,
}

impl Prepared {
    fn new(response: &dyn SampleSource, rate: u32, width: usize) -> Option<Self> {
        let source_rate = response.sample_rate() as u32;
        let count = response.num_channels();
        if rate == 0 || source_rate == 0 || width == 0 || !(1..=2).contains(&count) {
            return None;
        }
        let frames = response.frames();
        let new_frames = crate::offline::resampled_len(frames, source_rate, rate);
        if new_frames == 0 || new_frames > max_response_frames(rate) || frames > MAX_FRAMES {
            return None;
        }
        let mut impulse: Vec<_> = (0..count).map(|index| response.channel(index)?.get(..frames).map(<[f32]>::to_vec)).collect::<Option<_>>()?;
        if impulse.iter().flatten().any(|sample| !sample.is_finite()) {
            return None;
        }
        if source_rate != rate {
            impulse = crate::offline::resample(&impulse, source_rate, rate);
        }
        if width == 1 && count == 2 {
            let right = impulse.pop()?;
            for (left, right) in impulse.first_mut()?.iter_mut().zip(right) {
                *left = 0.5 * *left + 0.5 * right;
            }
        }
        // Approximately 11 ms at standard rates. Each FFT spans two partitions so their
        // linear convolution fits before overlap-add. Only the unique bins are stored.
        let block = (rate.clamp(8_000, 768_000) as usize / 94).next_power_of_two();
        let mut fft = FftWork::new(block * 2);
        let kernels = impulse.iter().map(|samples| fft.kernel(samples, block)).collect();
        let channels = (0..width)
            .map(|channel| Channel { dry: vec![0.0; block], offset: 0, wet: (channel < 2).then(|| Wet::new(block, new_frames.div_ceil(block))) })
            .collect();
        Some(Self { frames: new_frames, block, fft, kernels, channels })
    }
}

struct Channel {
    dry: Vec<f32>,
    offset: usize,
    /// A stereo response maps left to left and right to right. Surround-only channels stay dry.
    wet: Option<Wet>,
}

struct Wet {
    input: Vec<f32>,
    output: Vec<f32>,
    overlap: Vec<f32>,
    history: Vec<Complex32>,
    nonzero: Vec<bool>,
    head: usize,
    /// Number of input partitions seen since reset, capped at the history length.
    filled: usize,
}

impl Wet {
    fn new(block: usize, partitions: usize) -> Self {
        Self {
            input: vec![0.0; block],
            output: vec![0.0; block],
            overlap: vec![0.0; block],
            history: vec![Complex32::ZERO; partitions * (block + 1)],
            nonzero: vec![false; partitions],
            head: 0,
            filled: 0,
        }
    }

    fn convolve(&mut self, kernel: &[Complex32], fft: &mut FftWork) {
        let block = self.input.len();
        let bins = block + 1;
        let partitions = self.nonzero.len();
        let offset = self.head * bins;
        let nonzero = self.input.iter().any(|&sample| sample != 0.0);
        self.nonzero[self.head] = nonzero;
        if nonzero {
            fft.forward(&self.input);
            self.history[offset..offset + bins].copy_from_slice(&fft.buffer[..bins]);
        }
        fft.buffer[..bins].fill(Complex32::ZERO);

        // The newest input block is paired with the earliest impulse partition.
        self.filled = (self.filled + 1).min(partitions);
        let history = (0..=self.head).rev().chain((self.head + 1..partitions).rev()).take(self.filled);
        let mut has_input = false;
        for (index, impulse) in history.zip(kernel.chunks_exact(bins)) {
            if !self.nonzero[index] {
                continue;
            }
            has_input = true;
            let input = &self.history[index * bins..(index + 1) * bins];
            for ((sum, &input), &impulse) in fft.buffer[..bins].iter_mut().zip(input).zip(impulse) {
                *sum += input * impulse;
            }
        }
        self.head = (self.head + 1) % partitions;
        if has_input {
            self.finish(fft);
        } else {
            self.output.copy_from_slice(&self.overlap);
            self.overlap.fill(0.0);
        }
    }

    fn finish(&mut self, fft: &mut FftWork) {
        let block = self.input.len();
        let (positive, negative) = fft.buffer.split_at_mut(block + 1);
        for (bin, mirror) in negative.iter_mut().zip(positive[1..block].iter().rev()) {
            *bin = mirror.conj();
        }
        fft.inverse.process_with_scratch(&mut fft.buffer, &mut fft.scratch);

        // Forward spectra for the impulse were normalized for the inverse FFT.
        let (first, second) = fft.buffer.split_at(block);
        for (((out, overlap), a), b) in self.output.iter_mut().zip(&mut self.overlap).zip(first).zip(second) {
            *out = a.re + *overlap;
            *overlap = b.re;
        }
    }
}

struct FftWork {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    buffer: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl FftWork {
    fn new(size: usize) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch = vec![Complex32::ZERO; forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        Self { forward, inverse, buffer: vec![Complex32::ZERO; size], scratch }
    }

    fn forward(&mut self, samples: &[f32]) {
        self.buffer.fill(Complex32::ZERO);
        for (bin, &input) in self.buffer.iter_mut().zip(samples) {
            bin.re = input;
        }
        self.forward.process_with_scratch(&mut self.buffer, &mut self.scratch);
    }

    fn kernel(&mut self, impulse: &[f32], block: usize) -> Vec<Complex32> {
        let mut partitions = Vec::with_capacity(impulse.len().div_ceil(block) * (block + 1));
        let scale = 1.0 / self.buffer.len() as f32;
        for partition in impulse.chunks(block) {
            self.forward(partition);
            partitions.extend(self.buffer[..=block].iter().map(|bin| bin * scale));
        }
        partitions
    }
}
