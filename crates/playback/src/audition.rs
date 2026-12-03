use soundcraft_model::{Session, SourceId};
use std::sync::Arc;

/// A source preview has its own cursor. It reads the callback's session snapshot without
/// allocating or changing its playback position, speed, or track routing.
pub(crate) struct Audition {
    source: SourceId,
    channel: usize,
    cursor: f64,
}

impl Audition {
    pub(crate) fn new(source: SourceId, channel: usize) -> Self {
        Self { source, channel, cursor: 0.0 }
    }

    /// A new document can reuse a source ID. Keep a preview only while its actual audio survives.
    pub(crate) fn survives(&self, old: &Session, new: &Session) -> bool {
        old.pool.get(self.source).zip(new.pool.get(self.source)).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// Add a mono preview to the first one or two hardware channels. Returns whether audio remains.
    pub(crate) fn mix(&mut self, session: &Session, device_rate: f64, out: &mut [f32], channels: usize) -> bool {
        let Some(audio) = session.pool.get(self.source) else { return false };
        let Some(samples) = audio.channel(self.channel) else { return false };
        let step = f64::from(audio.buffer.sample_rate) / device_rate.max(1.0);
        if !step.is_finite() || step <= 0.0 {
            return false;
        }
        let gain = if channels > 1 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
        for frame in out.chunks_exact_mut(channels.max(1)) {
            let index = self.cursor as usize;
            let Some(&left) = samples.get(index) else { return false };
            let right = samples.get(index + 1).copied().unwrap_or(left);
            let frac = (self.cursor - index as f64) as f32;
            let sample = (left + (right - left) * frac) * gain;
            if sample.is_finite() {
                for output in frame.iter_mut().take(2) {
                    *output = (*output + sample).clamp(-1.0, 1.0);
                }
            }
            self.cursor += step;
        }
        self.cursor < samples.len() as f64
    }
}
