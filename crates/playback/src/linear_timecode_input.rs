//! Decode SMPTE linear timecode from input-device PCM before any mixer resampling.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU32, Ordering},
};

use soundcraft_time::{FrameRate, Timecode};

const SYNC: u16 = 0xbffc;
const FRAME_BITS: u8 = 80;
const CONFIG_MASK: u32 = 0x000f_ffff;
const GENERATION: u32 = CONFIG_MASK + 1;

/// A measured address and the run of adjacent frames ending at it.
#[derive(Clone, Copy)]
pub struct Report {
    pub frame: Option<i64>,
    pub rate: FrameRate,
    pub consecutive: u16,
    pub discontinuity: bool,
}

#[derive(Default)]
pub(crate) struct Input {
    config: AtomicU32,
    latest: Mutex<Option<(u32, Report)>>,
}

impl Input {
    pub(crate) fn configure(&self, channel: Option<u16>, rate: FrameRate) {
        let index = FrameRate::ALL.iter().position(|&candidate| candidate == rate);
        let config = match (channel, index) {
            (Some(channel), Some(index)) if rate.nominal() <= 30 => u32::from(channel) | ((index as u32) << 16),
            _ => 0,
        };
        let prior = self.config.load(Ordering::Relaxed);
        if prior & CONFIG_MASK != config {
            let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
            *latest = None;
            self.config.store((prior.wrapping_add(GENERATION) & !CONFIG_MASK) | config, Ordering::Release);
        }
    }

    pub(crate) fn take(&self) -> Option<Report> {
        let (config, report) = self.latest.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        (config == self.config.load(Ordering::Acquire)).then_some(report)
    }

    pub(crate) fn observe(&self, decoder: &mut Receiver, samples: &[f32], channels: usize, sample_rate: u32) {
        let config = self.config.load(Ordering::Acquire);
        if decoder.config != config {
            *decoder = Receiver { config, ..Receiver::default() };
        }
        let channel = (config & 0xffff) as usize;
        if channel == 0 || channel > channels {
            return;
        }
        let Some(&rate) = FrameRate::ALL.get(((config & CONFIG_MASK) >> 16) as usize) else { return };
        let (num, den) = rate.rational();
        let bit_samples = f64::from(sample_rate) * den as f64 / (num as f64 * f64::from(FRAME_BITS));
        for frame in samples.chunks_exact(channels) {
            decoder.sample(frame[channel - 1], rate, bit_samples);
        }
        if let Some(mut report) = decoder.pending
            && let Ok(mut latest) = self.latest.try_lock()
            && self.config.load(Ordering::Acquire) == config
        {
            report.discontinuity |= latest.is_some_and(|(source, previous)| source == config && previous.discontinuity);
            *latest = Some((config, report));
            decoder.pending = None;
        }
    }
}

#[derive(Default)]
pub(crate) struct Receiver {
    config: u32,
    at: u64,
    sign: Option<bool>,
    last_edge: u64,
    half: bool,
    bits: u128,
    count: u8,
    previous: Option<(i64, u64)>,
    consecutive: u16,
    pending: Option<Report>,
}

impl Receiver {
    fn lose(&mut self, rate: FrameRate) {
        if self.previous.take().is_some() {
            self.pending = Some(Report { frame: None, rate, consecutive: 0, discontinuity: true });
        }
        self.consecutive = 0;
        self.half = false;
        self.count = 0;
    }

    fn sample(&mut self, sample: f32, rate: FrameRate, bit_samples: f64) {
        self.at += 1;
        if self.previous.is_some_and(|(_, at)| (self.at - at) as f64 > 1.6 * f64::from(FRAME_BITS) * bit_samples) {
            self.lose(rate);
        }
        let sign = if sample >= 0.025 {
            true
        } else if sample <= -0.025 {
            false
        } else {
            return;
        };
        let previous = self.sign.replace(sign);
        if previous == Some(sign) {
            return;
        }
        let elapsed = self.at - std::mem::replace(&mut self.last_edge, self.at);
        if previous.is_none() {
            return;
        }
        let length = elapsed as f64 / bit_samples;
        if (0.30..0.73).contains(&length) {
            self.half = !self.half;
            if !self.half {
                self.bit(true, rate);
            }
        } else if (0.73..=1.30).contains(&length) {
            if self.half {
                self.lose(rate);
            }
            self.bit(false, rate);
        } else {
            self.lose(rate);
        }
    }

    fn bit(&mut self, bit: bool, rate: FrameRate) {
        self.bits = (self.bits >> 1) | (u128::from(bit) << 79);
        self.count = self.count.saturating_add(1);
        if self.count < FRAME_BITS || (self.bits >> 64) as u16 != SYNC {
            return;
        }
        let Some(frame) = address(self.bits as u64, rate) else { return };
        self.count = 0;
        let day = Timecode { negative: false, hours: 24, minutes: 0, seconds: 0, frames: 0 }.to_frames(rate);
        let gap = self.previous.is_some_and(|(previous, _)| frame != (previous + 1).rem_euclid(day));
        self.consecutive = if gap { 1 } else { self.consecutive.saturating_add(1) };
        self.previous = Some((frame, self.at));
        let discontinuity = gap || self.pending.is_some_and(|report| report.discontinuity);
        self.pending = Some(Report { frame: Some(frame), rate, consecutive: self.consecutive, discontinuity });
    }
}

fn address(bits: u64, rate: FrameRate) -> Option<i64> {
    let bytes = bits.to_le_bytes();
    let bcd = |at: usize, mask: u8| {
        let units = bytes[at] & 0x0f;
        (units <= 9).then_some(i64::from(units) + 10 * i64::from(bytes[at + 1] & mask))
    };
    let [hours, minutes, seconds, frames] = [bcd(6, 3)?, bcd(4, 7)?, bcd(2, 7)?, bcd(0, 3)?];
    let drop = bytes[1] & 4 != 0;
    let skipped = drop && minutes % 10 != 0 && seconds == 0 && frames < 2;
    if hours >= 24 || minutes >= 60 || seconds >= 60 || frames >= rate.nominal() || rate.is_drop() != drop || skipped {
        return None;
    }
    Some(Timecode { negative: false, hours, minutes, seconds, frames }.to_frames(rate))
}
