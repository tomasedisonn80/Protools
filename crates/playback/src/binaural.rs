//! Analytic headphone rendering for virtual speakers at the device sample rate.
use soundcraft_model::{ChannelFormat, Speaker, renderer_monitor::HeadphoneProfile};

use crate::MAX_CHANNELS;

// At most 0.9 ms of contralateral delay, with headroom through 384 kHz.
const HISTORY: usize = 512;

#[derive(Clone, Copy, Default)]
struct Ear {
    delay: usize,
    fraction: f32,
    gain: f32,
    low_pass: f32,
    direct: f32,
}

impl Ear {
    fn at(speaker: Speaker, ear_side: f32, rate: f32, max_delay: f32) -> Self {
        let az = speaker.azimuth().to_radians();
        let elevation = speaker.elevation().to_radians();
        let lateral = az.sin() * elevation.cos();
        let far = (-ear_side * lateral).max(0.0);
        let rear = (-az.cos() * elevation.cos()).max(0.0);
        let overhead = elevation.sin();
        let delay = (rate * max_delay * far).min((HISTORY - 2) as f32);
        let cutoff = if speaker.is_lfe() { 120.0 } else { 6500.0 / (1.0 + 3.0 * far + 0.9 * rear + 0.5 * overhead) };
        Self {
            delay: delay as usize,
            fraction: delay.fract(),
            gain: if speaker.is_lfe() { 0.28 } else { 0.64 * (1.0 + 0.15 * ear_side * lateral - 0.24 * far) },
            low_pass: 1.0 - (-std::f32::consts::TAU * cutoff / rate).exp(),
            direct: if speaker.is_lfe() { 0.0 } else { 1.0 - 0.67 * far - 0.37 * rear - 0.22 * overhead },
        }
    }
}

pub(crate) struct Binaural {
    format: ChannelFormat,
    ears: [[Ear; 2]; MAX_CHANNELS],
    past: [[f32; HISTORY]; MAX_CHANNELS],
    filtered: [[f32; 2]; MAX_CHANNELS],
    write: usize,
    pub(crate) profile: HeadphoneProfile,
    ear_gain: [f32; 2],
}

impl Binaural {
    pub(crate) fn new() -> Self {
        Self {
            format: ChannelFormat::Stereo,
            ears: [[Ear::default(); 2]; MAX_CHANNELS],
            past: [[0.0; HISTORY]; MAX_CHANNELS],
            filtered: [[0.0; 2]; MAX_CHANNELS],
            write: 0,
            profile: HeadphoneProfile::default(),
            ear_gain: [1.0; 2],
        }
    }

    pub(crate) fn configure(&mut self, format: ChannelFormat, rate: f64, profile: HeadphoneProfile) {
        self.format = format;
        self.clear();
        self.profile = profile;
        self.ear_gain = profile.ear_trim_db.map(soundcraft_dsp::db_to_gain);
        let max_delay = f32::from(profile.interaural_delay_us) * 1e-6;
        for (&speaker, ears) in format.speakers().iter().zip(&mut self.ears) {
            *ears = [-1.0, 1.0].map(|ear| Ear::at(speaker, ear, (rate as f32).max(1.0), max_delay));
        }
    }

    pub(crate) fn uses(&self, channels: usize) -> bool {
        let speakers = self.format.speakers().len();
        channels > 2 && channels == speakers
    }

    pub(crate) fn clear(&mut self) {
        self.past.fill([0.0; HISTORY]);
        self.filtered.fill([0.0; 2]);
        self.write = 0;
    }

    pub(crate) fn render(&mut self, sample: impl Fn(usize) -> f32) -> [f32; 2] {
        let mut stereo = [0.0; 2];
        for (channel, ears) in self.ears.iter().enumerate().take(self.format.speakers().len()) {
            let frame = sample(channel);
            let history = &mut self.past[channel];
            history[self.write] = if frame.is_finite() { frame } else { 0.0 };
            for ((ear, low), output) in ears.iter().zip(&mut self.filtered[channel]).zip(&mut stereo) {
                let read = self.write.wrapping_sub(ear.delay) & (HISTORY - 1);
                let current = history[read];
                let preceding = history[read.wrapping_sub(1) & (HISTORY - 1)];
                let delayed = current + (preceding - current) * ear.fraction;
                *low += ear.low_pass * (delayed - *low);
                *output += ear.gain * (*low + (delayed - *low) * ear.direct);
            }
        }
        self.write = (self.write + 1) & (HISTORY - 1);
        [stereo[0] * self.ear_gain[0], stereo[1] * self.ear_gain[1]]
    }
}
