//! Phase-aligned Linkwitz–Riley crossovers with independent stereo-linked band compression.

use super::dynamics::{ballistic, compress_gr};
use crate::biquad::{Biquad, Coeffs, FilterType};
use crate::params::{Params, lin, log};
use crate::util::{frames_in, sane_channels, sane_sr, time_coef};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit, db_to_gain, gain_to_db};

static PARAMS: [ParamInfo; 10] = [
    log("low_crossover", "Low Crossover", 80.0, 900.0, 250.0, Unit::Hz),
    log("high_crossover", "High Crossover", 1000.0, 12000.0, 2500.0, Unit::Hz),
    lin("low_threshold", "Low Threshold", -60.0, 0.0, 0.0, Unit::Db),
    log("low_ratio", "Low Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    lin("mid_threshold", "Mid Threshold", -60.0, 0.0, 0.0, Unit::Db),
    log("mid_ratio", "Mid Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    lin("high_threshold", "High Threshold", -60.0, 0.0, 0.0, Unit::Db),
    log("high_ratio", "High Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    log("attack", "Attack", 0.1, 100.0, 5.0, Unit::Ms),
    log("release", "Release", 5.0, 1000.0, 100.0, Unit::Ms),
];

pub static INFO: PluginInfo = PluginInfo {
    id: "multiband_compressor",
    name: "Multiband Compressor",
    short_name: "MultiCmp",
    category: Category::Dynamics,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

#[derive(Clone, Default)]
pub(super) struct Crossover {
    low: [Biquad; 2],
    high: [Biquad; 2],
}

fn butterworth(kind: FilterType, hz: f32, rate: f32) -> Coeffs {
    Coeffs::design(kind, hz, std::f32::consts::FRAC_1_SQRT_2, 0.0, rate)
}

impl Crossover {
    pub(super) fn coefficients(frequency: f32, rate: f32) -> [Coeffs; 2] {
        [butterworth(FilterType::LowPass, frequency, rate), butterworth(FilterType::HighPass, frequency, rate)]
    }

    pub(super) fn set(&mut self, [low, high]: [Coeffs; 2]) {
        self.low.iter_mut().for_each(|section| section.coeffs = low);
        self.high.iter_mut().for_each(|section| section.coeffs = high);
    }

    pub(super) fn reset(&mut self) {
        self.low.iter_mut().chain(&mut self.high).for_each(Biquad::reset);
    }

    #[inline]
    pub(super) fn split(&mut self, sample: f32) -> [f32; 2] {
        let [low_a, low_b] = &mut self.low;
        let [high_a, high_b] = &mut self.high;
        [low_b.process_sample(low_a.process_sample(sample)), high_b.process_sample(high_a.process_sample(sample))]
    }
}

#[derive(Clone, Default)]
struct Channel {
    low_split: Crossover,
    high_split: Crossover,
    low_phase: Biquad,
    bands: [f32; 3],
}

impl Channel {
    fn split(&mut self, sample: f32) {
        let [low, upper] = self.low_split.split(sample);
        let [mid, high] = self.high_split.split(upper);
        // A fourth-order Linkwitz–Riley pair sums to a second-order all-pass. Applying the
        // upper crossover's all-pass to the untouched low branch keeps the recombined magnitude flat.
        self.bands = [self.low_phase.process_sample(low), mid, high];
    }

    fn reset(&mut self) {
        self.low_split.reset();
        self.high_split.reset();
        self.low_phase.reset();
        self.bands = [0.0; 3];
    }
}

pub struct MultibandCompressor {
    p: Params,
    rate: f32,
    channels: Vec<Channel>,
    reduction: [f32; 3],
    peak_reduction: f32,
    attack: f32,
    release: f32,
}

impl MultibandCompressor {
    pub fn new() -> Self {
        Self { p: Params::new(&PARAMS), rate: 48_000.0, channels: Vec::new(), reduction: [0.0; 3], peak_reduction: 0.0, attack: 0.0, release: 0.0 }
    }

    fn update_crossovers(&mut self) {
        // Keep the sections separated even when the host's Nyquist frequency is unusually low.
        let high = self.p.v(1).clamp(self.rate * 0.002, self.rate * 0.45);
        let low = self.p.v(0).clamp(self.rate * 0.001, high * 0.9);
        let low_coeffs = Crossover::coefficients(low, self.rate);
        let high_coeffs = Crossover::coefficients(high, self.rate);
        let phase = butterworth(FilterType::AllPass, high, self.rate);
        for channel in &mut self.channels {
            channel.low_split.set(low_coeffs);
            channel.high_split.set(high_coeffs);
            channel.low_phase.coeffs = phase;
        }
    }

    fn update_times(&mut self) {
        self.attack = time_coef(self.p.v(8), self.rate);
        self.release = time_coef(self.p.v(9), self.rate);
    }
}

impl Plugin for MultibandCompressor {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.rate = sane_sr(sample_rate);
        self.channels = vec![Channel::default(); sane_channels(channels)];
        self.update_crossovers();
        self.update_times();
        self.reset();
    }

    fn reset(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset);
        self.reduction = [0.0; 3];
        self.peak_reduction = 0.0;
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let previous = self.p.get(id);
        let Some(index) = self.p.set(id, value) else { return false };
        if self.p.get(id) != previous {
            match index {
                0 | 1 => self.update_crossovers(),
                8 | 9 => self.update_times(),
                _ => {}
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
        let thresholds = [self.p.v(2), self.p.v(4), self.p.v(6)];
        let ratios = [self.p.v(3), self.p.v(5), self.p.v(7)];
        self.peak_reduction = 0.0;
        for frame in 0..frames {
            let mut levels = [0.0f32; 3];
            for (channel, audio) in self.channels.iter_mut().zip(io.iter()) {
                let sample = audio[frame];
                channel.split(if sample.is_finite() { sample } else { 0.0 });
                for (level, band) in levels.iter_mut().zip(channel.bands) {
                    *level = level.max(band.abs());
                }
            }
            let gains: [f32; 3] = std::array::from_fn(|band| {
                let target = compress_gr(gain_to_db(levels[band]), thresholds[band], ratios[band], 0.0);
                let reduction = ballistic(self.reduction[band], target, self.attack, self.release).max(0.0);
                self.reduction[band] = reduction;
                self.peak_reduction = self.peak_reduction.max(reduction);
                db_to_gain(-reduction)
            });
            for (channel, audio) in self.channels.iter().zip(io.iter_mut()) {
                let result = channel.bands.iter().zip(gains).map(|(sample, gain)| sample * gain).sum::<f32>();
                audio[frame] = if result.is_finite() { result } else { 0.0 };
            }
        }
    }

    fn gain_reduction_db(&self) -> f32 {
        self.peak_reduction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn tone_amplitude(samples: &[f32], frequency: f32) -> f32 {
        let (sin, cos) = samples.iter().enumerate().fold((0.0, 0.0), |(sin, cos), (index, sample)| {
            let (s, c) = (index as f32 * frequency * TAU / 48_000.0).sin_cos();
            (sin + sample * s, cos + sample * c)
        });
        2.0 * sin.hypot(cos) / samples.len() as f32
    }

    fn render(tones: &[(f32, f32)], threshold: Option<&str>) -> (Vec<f32>, f32) {
        let mut plugin = crate::create(INFO.id).unwrap();
        plugin.prepare(48_000.0, 256, 2);
        plugin.set_param("low_crossover", 300.0);
        plugin.set_param("high_crossover", 3000.0);
        if let Some(threshold) = threshold {
            plugin.set_param(threshold, -24.0);
        }
        let mut audio = [vec![0.0; 256], vec![0.0; 256]];
        let mut output = Vec::new();
        for block in 0..188 {
            for frame in 0..256 {
                let time = (block * 256 + frame) as f32 / 48_000.0;
                let sample = tones.iter().map(|&(frequency, amplitude)| amplitude * (time * frequency * TAU).sin()).sum::<f32>();
                audio[0][frame] = sample;
                audio[1][frame] = sample * 0.5;
            }
            plugin.process(&mut audio, 256);
            assert!(audio[0].iter().zip(&audio[1]).all(|(left, right)| (*left * 0.5 - right).abs() < 1e-6));
            output.extend_from_slice(&audio[0]);
        }
        (output[24_000..48_000].to_vec(), plugin.gain_reduction_db())
    }

    #[test]
    fn registered_multiband_compresses_each_selected_band_and_preserves_other_tones() {
        let frequencies = [60.0, 1000.0, 9000.0];
        for (band, threshold) in ["low_threshold", "mid_threshold", "high_threshold"].into_iter().enumerate() {
            let tones: Vec<_> =
                frequencies.into_iter().enumerate().map(|(index, frequency)| (frequency, if index == band { 0.7 } else { 0.025 })).collect();
            let (neutral, neutral_reduction) = render(&tones, None);
            let (compressed, reduction) = render(&tones, Some(threshold));
            assert_eq!(neutral_reduction, 0.0);
            assert!(reduction > 10.0, "{threshold}: {reduction} dB");
            for (index, (frequency, amplitude)) in tones.into_iter().enumerate() {
                let reference = tone_amplitude(&neutral, frequency);
                let measured = tone_amplitude(&compressed, frequency);
                assert!((reference - amplitude).abs() < 0.001, "{frequency} Hz reference: {reference}");
                if index == band {
                    assert!(measured > 0.08 && measured < 0.25, "{frequency} Hz compressed: {measured}");
                } else {
                    assert!((measured - reference).abs() < 0.001, "{frequency} Hz quiet band: {measured} vs {reference}");
                }
            }
        }
    }

    #[test]
    fn neutral_crossovers_sum_at_unity_including_both_split_points() {
        let tones = [(60.0, 0.1), (300.0, 0.1), (1000.0, 0.1), (3000.0, 0.1), (9000.0, 0.1)];
        let (output, reduction) = render(&tones, None);
        assert_eq!(reduction, 0.0);
        for (frequency, expected) in tones {
            let measured = tone_amplitude(&output, frequency);
            assert!((measured - expected).abs() < 0.001, "{frequency} Hz: {measured}");
        }
    }
}
