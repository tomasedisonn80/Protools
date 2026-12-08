use crate::scrub::mix_frames;
use soundcraft_time::Samples;
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering},
};

#[derive(Default)]
struct Frames {
    samples: Vec<[f32; 2]>,
    owner: Option<u64>,
    cursor: usize,
    looped: bool,
    downbeat: Option<Samples>,
    peaks: Option<[f32; 2]>,
    applied_gain: f32,
}

/// Workspace audio is added after the project render and has its own gain and peak readings.
pub(crate) struct FilePreview {
    frames: Mutex<Frames>,
    target_gain: AtomicU32,
    downbeat: AtomicI64,
    next_owner: AtomicU64,
}

impl Default for FilePreview {
    fn default() -> Self {
        Self {
            frames: Mutex::new(Frames::default()),
            target_gain: AtomicU32::new(1.0_f32.to_bits()),
            downbeat: AtomicI64::new(-1),
            next_owner: AtomicU64::new(1),
        }
    }
}

impl FilePreview {
    pub(crate) fn set_gain_db(&self, db: f32) {
        if db.is_finite() {
            let gain = soundcraft_dsp::db_to_gain(db.clamp(-60.0, 12.0));
            self.target_gain.store(gain.to_bits(), Ordering::Relaxed);
        }
    }

    fn target_gain(&self) -> f32 {
        f32::from_bits(self.target_gain.load(Ordering::Relaxed))
    }

    pub(crate) fn replace(&self, samples: Vec<[f32; 2]>, loop_start: Option<usize>, downbeat: Option<Samples>) {
        let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        let cursor = loop_start.unwrap_or(0).min(samples.len().saturating_sub(1));
        *frames = Frames { samples, owner: None, cursor, looped: loop_start.is_some(), downbeat, peaks: None, applied_gain: self.target_gain() };
        self.downbeat.store(downbeat.unwrap_or(-1), Ordering::Release);
    }

    pub(crate) fn play_owned(&self, samples: Vec<[f32; 2]>, start: usize) -> Option<u64> {
        if start >= samples.len() {
            return None;
        }
        let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        let owner = self.next_owner.fetch_add(1, Ordering::Relaxed);
        *frames = Frames { samples, owner: Some(owner), cursor: start, applied_gain: self.target_gain(), ..Frames::default() };
        self.downbeat.store(-1, Ordering::Release);
        Some(owner)
    }

    pub(crate) fn owned_cursor(&self, owner: u64) -> Option<(usize, bool)> {
        let frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        (frames.owner == Some(owner)).then_some((frames.cursor, frames.cursor < frames.samples.len()))
    }

    pub(crate) fn clear_owned(&self, owner: u64) {
        let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        if frames.owner == Some(owner) {
            *frames = Frames::default();
            self.downbeat.store(-1, Ordering::Release);
        }
    }

    pub(crate) fn clear(&self) {
        let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        *frames = Frames::default();
        self.downbeat.store(-1, Ordering::Release);
    }

    pub(crate) fn active(&self) -> bool {
        let frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        frames.cursor < frames.samples.len()
    }

    pub(crate) fn take_peaks(&self) -> Option<[f32; 2]> {
        self.frames.lock().unwrap_or_else(PoisonError::into_inner).peaks.take()
    }

    pub(crate) fn scheduled_downbeat(&self) -> Option<Samples> {
        let sample = self.downbeat.load(Ordering::Acquire);
        (sample >= 0).then_some(sample)
    }

    pub(crate) fn mix_into(&self, out: &mut [f32], channels: usize, downbeat: Option<(Samples, usize)>) {
        let Ok(mut frames) = self.frames.try_lock() else { return };
        let mut output = out;
        if let Some(expected) = frames.downbeat {
            let Some((_, offset)) = downbeat.filter(|(sample, _)| *sample == expected) else { return };
            output = &mut output[offset * channels.max(1)..];
            frames.downbeat = None;
            self.downbeat.store(-1, Ordering::Release);
        }
        let target = self.target_gain();
        let Frames { samples, cursor, looped, peaks, applied_gain, .. } = &mut *frames;
        // Smooth live gain changes over a short ramp to avoid a step in the device signal.
        let from = *applied_gain;
        let mut progress = 0.0_f32;
        mix_frames(output, channels, || {
            let input = *samples.get(*cursor)?;
            *cursor += 1;
            if *looped && *cursor == samples.len() {
                *cursor = 0;
            }
            progress = (progress + 1.0 / 64.0).min(1.0);
            *applied_gain = from + (target - from) * progress;
            let [left, right] = input.map(|sample| sample * *applied_gain);
            let peak = peaks.get_or_insert([0.0; 2]);
            peak[0] = peak[0].max(left.abs());
            peak[1] = peak[1].max(right.abs());
            Some([left, right])
        });
    }
}
