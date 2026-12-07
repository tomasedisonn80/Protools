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
    order: Vec<usize>,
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
            if !soundcraft_model::io_paths::output_active(&session.edit, &output.name) {
                continue;
            }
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
            let order = soundcraft_model::io_paths::output_order(&session.edit, &output.name, count).unwrap_or_else(|| (0..count).collect());
            self.paths.push(Path { name: output.name.clone(), first, format: output.format, order, audio: vec![vec![0.0; block]; count] });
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
            for (logical, input) in path.audio.iter().enumerate() {
                let Some(channel) = self.audio.get_mut(path.first + path.order.get(logical).copied().unwrap_or(logical)) else { continue };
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

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, OutputPath, SendSlot, TrackKind};

    fn six_channel_session() -> Session {
        let mut session =
            Session { outputs: vec![OutputPath { name: "Six".into(), first_channel: 0, format: ChannelFormat::Surround51 }], ..Session::default() };
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Stems"));
        session.track_mut(track).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Hardware("Six".into())));
        session
    }

    #[test]
    fn a_saved_channel_order_moves_each_signal_to_its_physical_connector() {
        let mut session = six_channel_session();
        let mut sends = HardwareSends::default();
        sends.set_channels(6);
        sends.sync(&session, 4);
        for (logical, channel) in sends.target("Six").unwrap().1.iter_mut().enumerate() {
            channel.fill((logical + 1) as f32 * 0.1);
        }
        sends.sum(4);
        assert_eq!(sends.audio().len(), 6, "reordering never changes the output width");
        for (physical, channel) in sends.audio().iter().enumerate() {
            assert!((channel[0] - (physical + 1) as f32 * 0.1).abs() < 1e-6, "the natural order reaches connector {physical}");
        }

        soundcraft_model::io_paths::set_output_order(&mut session.edit, "Six", &[2, 0, 1, 5, 4, 3]);
        sends.sync(&session, 4);
        sends.clear(4);
        for (logical, channel) in sends.target("Six").unwrap().1.iter_mut().enumerate() {
            channel.fill((logical + 1) as f32 * 0.1);
        }
        sends.sum(4);
        let expected = [0.2, 0.3, 0.1, 0.6, 0.5, 0.4];
        let actual: Vec<f32> = sends.audio().iter().map(|channel| channel[0]).collect();
        for (physical, channel) in sends.audio().iter().enumerate() {
            assert!(
                (channel[0] - expected[physical]).abs() < 1e-6,
                "logical signals reach their reassigned connectors: {actual:?}, expected {expected:?}"
            );
        }
        assert_eq!(session.track(session.tracks[0].id).unwrap().mixer.sends[0].as_ref().unwrap().target, Route::Hardware("Six".into()));
    }

    #[test]
    fn deactivating_a_shared_output_path_silences_it_and_reactivating_restores_both_sends() {
        let mut session = six_channel_session();
        let second = session.add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Aux"));
        session.track_mut(second).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Hardware("Six".into())));
        // A second live path keeps the physical buffer at six channels while `Six` is off, so a
        // zero-width buffer cannot make the silence assertion pass by accident.
        session.outputs.push(OutputPath { name: "Cue".into(), first_channel: 4, format: ChannelFormat::Stereo });
        let cue = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Cue"));
        session.track_mut(cue).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Hardware("Cue".into())));
        let mut sends = HardwareSends::default();
        sends.set_channels(6);
        sends.sync(&session, 4);
        for channel in sends.target("Six").unwrap().1.iter_mut() {
            channel.fill(0.5);
        }
        sends.sum(4);
        assert!(sends.audio().iter().take(6).all(|channel| channel[..4].iter().all(|sample| (*sample - 0.5).abs() < 1e-6)));

        soundcraft_model::io_paths::set_output_active(&mut session.edit, "Six", false);
        sends.sync(&session, 4);
        assert!(sends.target("Six").is_none(), "the deactivated path takes no signal");
        assert_eq!(sends.audio().len(), 6, "the live path keeps the physical width");
        sends.clear(4);
        sends.sum(4);
        assert!(sends.audio().iter().take(6).all(|channel| channel[..4].iter().all(|sample| *sample == 0.0)));
        for track in &session.tracks {
            let sends = &track.mixer.sends;
            let six = sends.iter().flatten().any(|send| send.target == Route::Hardware("Six".into()));
            let cue = sends.iter().flatten().any(|send| send.target == Route::Hardware("Cue".into()));
            assert!(six || cue, "every assignment survives deactivation");
        }

        soundcraft_model::io_paths::set_output_active(&mut session.edit, "Six", true);
        sends.sync(&session, 4);
        let six = sends.target("Six").expect("reactivation restores the path");
        for channel in six.1.iter_mut() {
            channel.fill(0.25);
        }
        sends.sum(4);
        assert!(sends.audio().iter().take(6).all(|channel| channel[..4].iter().all(|sample| (*sample - 0.25).abs() < 1e-6)));
    }
}
