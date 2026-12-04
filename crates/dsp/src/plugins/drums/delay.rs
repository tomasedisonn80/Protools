use crate::util::{DelayLine, ms_to_samples};

pub(super) const MAX_DELAY_MS: f32 = 1_000.0;
const CUTOFF: f32 = 1.0e-6;

#[derive(Default)]
pub(super) struct PadDelay {
    stereo: [DelayLine; 2],
    max_delay: usize,
    delay: usize,
    filled: usize,
    quiet_frames: usize,
    feedback: f32,
    level: f32,
}

impl PadDelay {
    pub(super) fn prepare(&mut self, rate: f32) {
        self.max_delay = ms_to_samples(MAX_DELAY_MS, rate).ceil().max(1.0) as usize;
        for channel in &mut self.stereo {
            if channel.max_delay() < self.max_delay as f32 {
                channel.allocate(self.max_delay);
            }
        }
        self.reset();
    }

    pub(super) fn configure(&mut self, rate: f32, milliseconds: f32, feedback: f32, level: f32) {
        self.delay = (ms_to_samples(milliseconds, rate).round() as usize).clamp(1, self.max_delay.max(1));
        self.feedback = feedback;
        self.level = level;
    }

    pub(super) fn reset(&mut self) {
        // An unread ring entry from before a locate is invalid until that many frames are written.
        self.filled = 0;
        self.quiet_frames = 0;
    }

    pub(super) fn active(&self) -> bool {
        self.filled != 0
    }

    pub(super) fn tail(&self) -> usize {
        let repeats = if self.feedback == 0.0 { 1 } else { (CUTOFF.ln() / self.feedback.ln()).ceil() as usize + 1 };
        self.delay.saturating_mul(repeats)
    }

    pub(super) fn process(&mut self, send: [f32; 2]) -> [f32; 2] {
        if self.filled == 0 && send == [0.0; 2] {
            return [0.0; 2];
        }
        let tap = self.delay;
        let audible = self.filled >= tap;
        let mut wet = [0.0; 2];
        let mut has_signal = false;
        for ((line, wet), input) in self.stereo.iter_mut().zip(&mut wet).zip(send) {
            let echo = if audible { line.tap(tap) } else { 0.0 };
            let next = input + echo * self.feedback;
            let stored = if next.abs() >= CUTOFF { next } else { 0.0 };
            line.push(stored);
            has_signal |= stored != 0.0;
            *wet = echo * self.level;
        }
        self.filled = (self.filled + 1).min(self.max_delay);
        if has_signal {
            self.quiet_frames = 0;
        } else {
            self.quiet_frames += 1;
            if self.quiet_frames >= self.max_delay {
                self.reset();
            }
        }
        wet
    }
}
