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

    pub(crate) fn mix_into(&self, out: &mut [f32], channels: usize) {
        let Ok(mut queue) = self.0.try_lock() else { return };
        mix_frames(out, channels, || queue.pop_front());
    }
}

pub(crate) fn mix_frames(out: &mut [f32], channels: usize, mut next: impl FnMut() -> Option<[f32; 2]>) {
    for frame in out.chunks_exact_mut(channels.max(1)) {
        let Some([left, right]) = next() else { break };
        if let [mono] = frame {
            *mono = super::callback::out_sample(*mono + 0.5 * left + 0.5 * right);
        } else if let [l, r, ..] = frame {
            *l = super::callback::out_sample(*l + left);
            *r = super::callback::out_sample(*r + right);
        }
    }
}

/// Device-rate audition audio. Both versions share one cursor so a bypass toggle keeps time.
#[derive(Default)]
pub(crate) struct OfflineAudition(Mutex<OfflineSamples>);

#[derive(Default)]
struct OfflineSamples {
    processed: Vec<[f32; 2]>,
    dry: Vec<[f32; 2]>,
    cursor: usize,
    bypass: bool,
    /// Dedicated audition path: first device channel and width. `None` replaces the main output.
    target: Option<(usize, usize)>,
}

impl OfflineAudition {
    pub(crate) fn replace(&self, processed: Vec<[f32; 2]>, dry: Vec<[f32; 2]>, bypass: bool, target: Option<(usize, usize)>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = OfflineSamples { processed, dry, cursor: 0, bypass, target };
    }

    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = OfflineSamples::default();
    }

    pub(crate) fn active(&self) -> bool {
        let audition = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        audition.cursor < audition.processed.len()
    }

    pub(crate) fn set_bypass(&self, bypass: bool) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).bypass = bypass;
    }

    pub(crate) fn monitor(&self, out: &mut [f32], channels: usize) {
        let Ok(mut audition) = self.0.try_lock() else { return };
        for frame in out.chunks_exact_mut(channels.max(1)) {
            let cursor = audition.cursor;
            let Some(&processed) = audition.processed.get(cursor) else { break };
            let [left, right] = if audition.bypass { audition.dry.get(cursor).copied().unwrap_or_default() } else { processed };
            audition.cursor += 1;
            if let Some((first, width)) = audition.target {
                // A dedicated pair leaves the main mix and every other device channel untouched.
                match width {
                    0 => {}
                    1 => {
                        if let Some(sample) = frame.get_mut(first) {
                            *sample = super::callback::out_sample(0.5 * left + 0.5 * right);
                        }
                    }
                    _ => {
                        if let Some(sample) = frame.get_mut(first) {
                            *sample = left;
                        }
                        if let Some(sample) = frame.get_mut(first + 1) {
                            *sample = right;
                        }
                    }
                }
            } else {
                frame.fill(0.0);
                if let [mono] = frame {
                    *mono = super::callback::out_sample(0.5 * left + 0.5 * right);
                } else if let [l, r, ..] = frame {
                    *l = left;
                    *r = right;
                }
            }
        }
    }
}

pub(crate) fn file_preview_loop_frames(audio: &craft_audio::AudioBuffer, rate: u32) -> Option<Vec<[f32; 2]>> {
    let device_frames = preview_frame_count(audio.frames(), audio.sample_rate, rate);
    (device_frames <= MAX_AUDITION_FRAMES as u128).then(|| file_preview_frames(audio, rate))
}

fn preview_frame_count(frames: usize, source_rate: u32, device_rate: u32) -> u128 {
    (frames as u128 * u128::from(device_rate.max(1))).div_ceil(u128::from(source_rate.max(1)))
}

pub(crate) fn file_preview_frames(audio: &craft_audio::AudioBuffer, rate: u32) -> Vec<[f32; 2]> {
    let Some(left) = audio.channels.first() else { return Vec::new() };
    let right = audio.channels.get(1).unwrap_or(left);
    let step = f64::from(audio.sample_rate.max(1)) / f64::from(rate.max(1));
    let count = preview_frame_count(left.len().min(right.len()), audio.sample_rate, rate).min(MAX_AUDITION_FRAMES as u128) as usize;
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

#[cfg(test)]
mod offline_audition_tests {
    use super::OfflineAudition;

    #[test]
    fn bypass_switches_the_audition_without_restarting_its_sample_cursor() {
        let audition = OfflineAudition::default();
        let dry = vec![[0.1, 0.3], [0.2, 0.4], [0.3, 0.5]];
        let wet = dry.iter().map(|&[l, r]| [-l, -r]).collect::<Vec<_>>();
        audition.replace(wet.clone(), dry.clone(), false, None);
        let mut frame = [0.8; 2];
        audition.monitor(&mut frame, 2);
        assert_eq!(frame, wet[0]);
        audition.set_bypass(true);
        audition.monitor(&mut frame, 2);
        assert_eq!(frame, dry[1]);
        audition.set_bypass(false);
        audition.monitor(&mut frame, 2);
        assert_eq!(frame, wet[2]);
        assert!(!audition.active());
        let normal = [0.7, 0.75];
        frame = normal;
        audition.monitor(&mut frame, 2);
        assert_eq!(frame, normal);
    }
}
