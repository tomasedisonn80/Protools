use super::{Mutex, PoisonError, Samples, Session, TrackId};
use std::collections::VecDeque;

const MAX_SWEEP_FRAMES: usize = 4_096;
const MAX_QUEUED_FRAMES: usize = 2 * MAX_SWEEP_FRAMES;
const MAX_AUDITION_FRAMES: usize = 1_440_000;

/// Device-rate preview samples. The producer renders and allocates on the UI thread. The
/// callback only tries the lock and mixes whatever frames were already produced.
#[derive(Default)]
pub(crate) struct ScrubOutput(Mutex<VecDeque<[f32; 2]>>);

impl ScrubOutput {
    pub(crate) fn push(&self, frames: &[[f32; 2]]) {
        let mut queue = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let frames = &frames[frames.len().saturating_sub(MAX_QUEUED_FRAMES)..];
        let drop = (queue.len() + frames.len()).saturating_sub(MAX_QUEUED_FRAMES);
        queue.drain(..drop);
        queue.extend(frames.iter().copied());
    }

    pub(crate) fn replace(&self, frames: Vec<[f32; 2]>) {
        let mut queue = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *queue = frames.into();
    }

    pub(crate) fn clear(&self) {
        let mut queue = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.capacity() > MAX_QUEUED_FRAMES {
            *queue = VecDeque::new();
        } else {
            queue.clear();
        }
    }

    pub(crate) fn active(&self) -> bool {
        !self.0.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
    }

    pub(crate) fn mix_into(&self, out: &mut [f32], channels: usize) {
        self.write_into(out, channels, false);
    }

    pub(crate) fn monitor(&self, out: &mut [f32], channels: usize) {
        self.write_into(out, channels, true);
    }

    fn write_into(&self, out: &mut [f32], channels: usize, replace: bool) {
        let Ok(mut queue) = self.0.try_lock() else { return };
        for frame in out.chunks_exact_mut(channels.max(1)) {
            let Some([left, right]) = queue.pop_front() else { break };
            if replace {
                frame.fill(0.0);
            }
            if let [mono] = frame {
                *mono = super::callback::out_sample(*mono + 0.5 * left + 0.5 * right);
            } else if let [l, r, ..] = frame {
                *l = super::callback::out_sample(*l + left);
                *r = super::callback::out_sample(*r + right);
            }
        }
    }
}

pub(crate) fn file_preview_frames(audio: &craft_audio::AudioBuffer, rate: u32) -> Vec<[f32; 2]> {
    let Some(left) = audio.channels.first() else { return Vec::new() };
    let right = audio.channels.get(1).unwrap_or(left);
    let step = f64::from(audio.sample_rate.max(1)) / f64::from(rate.max(1));
    let count = ((left.len().min(right.len()) as f64 / step).ceil() as usize).min(MAX_AUDITION_FRAMES);
    let gain = if audio.num_channels() == 1 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
    let mut frames = Vec::with_capacity(count);
    for frame in 0..count {
        let position = frame as f64 * step;
        let index = position as usize;
        let fraction = (position - index as f64) as f32;
        let read = |samples: &[f32]| {
            let a = samples.get(index).copied().unwrap_or_default();
            let b = samples.get(index + 1).copied().unwrap_or(a);
            super::callback::out_sample((a + (b - a) * fraction) * gain)
        };
        frames.push([read(left), read(right)]);
    }
    declick(&mut frames, rate);
    frames
}

/// At slow pointer speeds the preview keeps the original pitch. Long sweeps shorten to a
/// bounded burst, still traversing the span in the direction the user moved.
pub(crate) fn render(
    session: &Session,
    track: TrackId,
    clip: Option<&soundcraft_model::Clip>,
    from: Samples,
    to: Samples,
    rate: u32,
) -> Vec<[f32; 2]> {
    let from = from.max(0);
    let to = to.max(0);
    if from == to {
        return Vec::new();
    }
    let samples = from.abs_diff(to) as f64 * f64::from(rate.max(1)) / session.sample_rate.as_f64();
    let count = (samples.round() as usize).clamp(1, MAX_SWEEP_FRAMES);
    let mut frames = vec![[0.0; 2]; count];
    if let Some(clip) = clip {
        soundcraft_mix::render_clip_scrub_span(session, track, clip, from, to, &mut frames);
    } else {
        soundcraft_mix::render_scrub_span(session, track, from, to, &mut frames);
    }
    declick(&mut frames, rate);
    frames
}

/// Render a full-speed stopped audition, bounded by a fixed device-rate frame budget.
pub(crate) fn render_audition(session: &Session, track: TrackId, range: soundcraft_time::Range, rate: u32) -> Vec<[f32; 2]> {
    let ratio = f64::from(rate.max(1)) / session.sample_rate.as_f64();
    let max_samples = (MAX_AUDITION_FRAMES as f64 / ratio).floor() as Samples;
    let start = range.start.max(0);
    let length = range.end.saturating_sub(start).clamp(0, max_samples);
    let count = (length as f64 * ratio).round() as usize;
    let mut frames = vec![[0.0; 2]; count];
    soundcraft_mix::render_scrub_span(session, track, start, start.saturating_add(length), &mut frames);
    declick(&mut frames, rate);
    frames
}

fn declick(frames: &mut [[f32; 2]], rate: u32) {
    let count = frames.len();
    let ramp = (rate as usize / 1_000).min(count / 4);
    if ramp > 0 {
        for (i, frame) in frames.iter_mut().enumerate() {
            let gain = i.min(count - 1 - i).min(ramp) as f32 / ramp as f32;
            frame[0] *= gain;
            frame[1] *= gain;
        }
    }
}
