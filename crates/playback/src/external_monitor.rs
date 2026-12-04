//! Forward input once, before any per-track routing, through a native MIDI output queue.
use super::midi_output::{Device, Message, Output};
use soundcraft_mix::LiveMidi;
use soundcraft_model::MidiExternalMonitor;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Connection {
    device: Device,
    output: Arc<Output>,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    fixture: Option<(String, Option<u8>)>,
}

pub(crate) struct Route {
    output: Arc<Output>,
    generation: u64,
    channel: u8,
    forwarded: bool,
    pending_release: bool,
}

impl Connection {
    pub(crate) fn prepare(&mut self, setting: &MidiExternalMonitor) -> Option<Route> {
        let destination = setting.enabled.then_some(setting.destination.as_str());
        let channel = setting.channel - 1;
        #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
        if let Some((fixture, previous)) = &mut self.fixture {
            let active = (destination == Some(fixture.as_str())).then_some(channel);
            if active != *previous {
                self.output.configure(active.is_some(), 0);
                *previous = active;
            }
            return self.route(self.output.selected()?, channel);
        }
        let release = release(channel);
        if let Err(error) = self.device.set(&self.output, destination, 0, Some(release)) {
            log::warn!("External MIDI monitor output: {error}");
            return None;
        }
        self.route(self.output.selected()?, channel)
    }

    fn route(&self, generation: u64, channel: u8) -> Option<Route> {
        (self.output.selected() == Some(generation)).then(|| Route {
            output: Arc::clone(&self.output),
            generation,
            channel,
            forwarded: false,
            pending_release: false,
        })
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.device.error.clone()
    }

    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn fixture(&mut self, destination: &str) -> Arc<Output> {
        let _ = self.device.set(&self.output, None, 0, None);
        self.fixture = Some((destination.to_owned(), None));
        Arc::clone(&self.output)
    }
}

impl Route {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.output, &other.output) && self.channel == other.channel && self.generation == other.generation
    }

    pub(crate) fn forward(&mut self, event: LiveMidi) {
        let kind = event.status & 0xF0;
        if (0x80..=0xE0).contains(&kind) && self.output.selected() == Some(self.generation) {
            let message = Message::channel([kind | self.channel, event.data1 & 0x7F, event.data2 & 0x7F]);
            self.flush_release();
            if !self.pending_release {
                if self.output.send_batch(self.generation, &[message], 0, self.output.now()) {
                    self.forwarded = true;
                } else {
                    self.release();
                }
            }
        }
    }

    pub(crate) fn release(&mut self) {
        self.pending_release |= std::mem::take(&mut self.forwarded);
        self.flush_release();
    }

    pub(crate) fn flush_release(&mut self) {
        if self.pending_release && self.output.selected() == Some(self.generation) {
            self.pending_release = !self.output.send_batch(self.generation, &[release(self.channel)], 0, self.output.now());
        }
    }
}

fn release(channel: u8) -> Message {
    // All Sound Off also clears a note held by a pedal when its input disappears.
    Message::channel([0xB0 | channel, 120, 0])
}
