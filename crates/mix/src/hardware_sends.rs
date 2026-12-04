//! Named sends are summed into physical device channels after the session mix.
use crate::MAX_CHANNELS;
use soundcraft_model::{ChannelFormat, Route, Session};

#[derive(Default)]
pub(super) struct HardwareSends {
    channels: usize,
    paths: Vec<Path>,
    audio: Vec<Vec<f32>>,
}

struct Path {
    name: String,
    first: usize,
    format: ChannelFormat,
    audio: Vec<Vec<f32>>,
}

impl HardwareSends {
    pub(super) fn set_channels(&mut self, channels: usize) -> bool {
        if self.channels == channels {
            return false;
        }
        self.channels = channels;
        true
    }

    pub(super) fn sync(&mut self, session: &Session, block: usize) {
        self.paths.clear();
        let mut width = 0;
        for output in &session.outputs {
            let first = usize::from(output.first_channel);
            let count = output.format.channels().clamp(1, MAX_CHANNELS);
            if first + count > self.channels
                || !session
                    .tracks
                    .iter()
                    .flat_map(|track| track.mixer.sends.iter().flatten())
                    .any(|send| matches!(&send.target, Route::Hardware(name) if name == &output.name))
            {
                continue;
            }
            self.paths.push(Path { name: output.name.clone(), first, format: output.format, audio: vec![vec![0.0; block]; count] });
            width = width.max(first + count);
        }
        self.audio.resize_with(width, || vec![0.0; block]);
    }

    pub(super) fn clear(&mut self, frames: usize) {
        for path in &mut self.paths {
            for channel in &mut path.audio {
                channel[..frames].fill(0.0);
            }
        }
        for channel in &mut self.audio {
            channel[..frames].fill(0.0);
        }
    }

    pub(super) fn target(&mut self, name: &str) -> Option<(ChannelFormat, &mut [Vec<f32>])> {
        let path = self.paths.iter_mut().find(|path| path.name == name)?;
        Some((path.format, &mut path.audio))
    }

    pub(super) fn sum(&mut self, frames: usize) {
        for path in &self.paths {
            for (channel, input) in self.audio.iter_mut().skip(path.first).zip(&path.audio) {
                for (sum, &sample) in channel.iter_mut().zip(input).take(frames) {
                    if sample.is_finite() {
                        *sum += sample;
                    }
                }
            }
        }
    }

    pub(super) fn audio(&self) -> &[Vec<f32>] {
        &self.audio
    }
}
