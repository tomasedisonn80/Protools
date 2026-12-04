//! Independent input cuts for Clip Effects.

use soundcraft_dsp::biquad::{Biquad, Coeffs, FilterType};

use super::Session;
use super::clips::configured_clip_fx_params;
use soundcraft_model::ClipId;

pub const CLIP_EQ_BYPASS: &str = "eq_bypass";
pub const CLIP_CUT_MIN_HZ: f32 = 10.0;
pub const CLIP_CUT_MAX_HZ: f32 = 20_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipInputCut {
    Low,
    High,
}

impl ClipInputCut {
    pub fn enabled_key(self) -> &'static str {
        match self {
            Self::Low => "filter.low_cut_on",
            Self::High => "filter.high_cut_on",
        }
    }

    pub fn frequency_key(self) -> &'static str {
        match self {
            Self::Low => "filter.low_cut_hz",
            Self::High => "filter.high_cut_hz",
        }
    }

    pub fn default_hz(self) -> f32 {
        match self {
            Self::Low => 80.0,
            Self::High => 18_000.0,
        }
    }

    pub fn settings(self, session: &Session, clip: ClipId) -> (bool, f32) {
        self.read(configured_clip_fx_params(session, clip.0).into_iter().flatten())
    }

    pub(crate) fn read<'a>(self, params: impl Iterator<Item = (&'a str, f32)>) -> (bool, f32) {
        let mut settings = (false, self.default_hz());
        for (key, value) in params {
            self.read_param(&mut settings, key, value);
        }
        settings
    }

    pub(crate) fn read_param(self, settings: &mut (bool, f32), key: &str, value: f32) {
        if key == self.enabled_key() {
            settings.0 = value == 1.0;
        } else if key == self.frequency_key() && value.is_finite() {
            settings.1 = value.clamp(CLIP_CUT_MIN_HZ, CLIP_CUT_MAX_HZ);
        }
    }
}

#[derive(Default)]
pub(crate) struct CutState {
    frequency: Option<f32>,
    channels: Vec<Biquad>,
}

impl CutState {
    pub(crate) fn configure(&mut self, cut: ClipInputCut, settings: (bool, f32), channels: usize, sample_rate: f32) {
        let (enabled, hz) = settings;
        let frequency = enabled.then_some(hz);
        if self.frequency == frequency {
            return;
        }
        self.frequency = frequency;
        if enabled {
            let kind = match cut {
                ClipInputCut::Low => FilterType::HighPass,
                ClipInputCut::High => FilterType::LowPass,
            };
            let coeffs = Coeffs::design(kind, hz, std::f32::consts::FRAC_1_SQRT_2, 0.0, sample_rate);
            self.channels.resize(channels, Biquad::new(coeffs));
            for filter in &mut self.channels {
                filter.coeffs = coeffs;
            }
        } else {
            self.reset();
        }
    }

    pub(crate) fn reset(&mut self) {
        self.channels.iter_mut().for_each(Biquad::reset);
    }

    pub(crate) fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        if self.frequency.is_some() {
            for (filter, channel) in self.channels.iter_mut().zip(io) {
                let frames = frames.min(channel.len());
                filter.process_block(&mut channel[..frames]);
            }
        }
    }
}
