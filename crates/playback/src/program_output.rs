//! Patch messages share the native timestamped MIDI output queue used by transport sync.
use super::midi_output::{Device, Message, Output};
use soundcraft_model::{MidiProgramOutput, Session, midi_program_output};
use soundcraft_time::Samples;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Default)]
struct Connection {
    device: Device,
    output: Arc<Output>,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    fixture: bool,
}

#[derive(Default)]
pub(crate) struct Connections(BTreeMap<String, Connection>);

#[derive(Default)]
pub(crate) struct Timeline(Vec<Destination>);

struct Destination {
    output: Arc<Output>,
    defaults: Vec<[Message; 3]>,
    events: Vec<(Samples, Message)>,
    /// Channels this destination has sent notes on, so a stop or locate can release them.
    channels: BTreeSet<u8>,
}

impl Connections {
    pub(crate) fn prepare(&mut self, session: &Session) -> Timeline {
        let mut destinations = BTreeMap::<String, Destination>::new();
        for track in session.tracks.iter().filter(|track| track.kind.is_midi() && !track.inactive && !track.mixer.mute) {
            let Some(setting) = midi_program_output(session, track.id) else { continue };
            let connection = self.0.entry(setting.destination.clone()).or_default();
            let destination = destinations.entry(setting.destination.clone()).or_insert_with(|| Destination {
                output: Arc::clone(&connection.output),
                defaults: Vec::new(),
                events: Vec::new(),
                channels: BTreeSet::new(),
            });
            destination.channels.insert(setting.channel - 1);
            destination.defaults.push(default_messages(&setting));
            destination.events.extend(soundcraft_mix::midi_patch_changes(session, track).map(|(at, mut bytes)| {
                bytes[0] |= setting.channel - 1;
                (at, Message::channel(bytes))
            }));
            let channel = setting.channel - 1;
            destination.events.extend(soundcraft_mix::midi_program_notes(session, track).into_iter().flat_map(move |(on, off, pitch, velocity)| {
                [(on, Message::channel([0x90 | channel, pitch, velocity])), (off, Message::channel([0x80 | channel, pitch, 0]))]
            }));
        }
        self.0.retain(|name, connection| {
            let use_port = destinations.contains_key(name);
            connection.set(name, use_port);
            use_port
        });
        let mut timeline: Vec<_> = destinations.into_values().collect();
        for destination in &mut timeline {
            // At one sample, release old notes before starting new ones and keep patch changes
            // between them, so a repeated pitch is not cut short by its own release.
            destination.events.sort_by_key(|(at, message)| {
                let order = match message.bytes().first().copied() {
                    Some(status) if status & 0xF0 == 0x80 => 0,
                    Some(status) if status & 0xF0 == 0x90 => 2,
                    _ => 1,
                };
                (*at, order)
            });
        }
        Timeline(timeline)
    }

    pub(crate) fn error(&self, destination: &str) -> Option<String> {
        self.0.get(destination)?.device.error.clone()
    }

    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn fixture(&mut self, destination: &str) -> Arc<Output> {
        let connection = self.0.entry(destination.into()).or_default();
        let _ = connection.device.set(&connection.output, None, 0, None);
        connection.fixture = true;
        connection.output.configure(true, 0);
        Arc::clone(&connection.output)
    }
}

impl Connection {
    fn set(&mut self, name: &str, enabled: bool) {
        #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
        if self.fixture {
            if !enabled {
                self.output.configure(false, 0);
            }
            return;
        }
        if let Err(error) = self.device.set(&self.output, enabled.then_some(name), 0, None) {
            log::warn!("MIDI program output {name}: {error}");
        }
    }
}

impl Timeline {
    pub(crate) fn cancel(&self) {
        for destination in &self.0 {
            destination.output.cancel_schedule();
        }
    }

    /// Release every note a destination may be holding. Stop and Locate call this after `cancel`;
    /// starting playback does not, so a live performance is not cut when transport starts.
    pub(crate) fn release(&self) {
        for destination in &self.0 {
            let output = &destination.output;
            let Some(generation) = output.selected() else { continue };
            let due = output.now();
            for &channel in &destination.channels {
                output.send(generation, Message::channel([0xB0 | channel, 64, 0]), 0, due);
                output.send(generation, Message::channel([0xB0 | channel, 123, 0]), 0, due);
            }
        }
    }

    pub(crate) fn schedule(&self, start: Samples, frames: usize, initial: bool, delay: u64, micros_per_sample: f64) {
        let end = start.saturating_add(frames as i64);
        for destination in &self.0 {
            let output = &destination.output;
            let Some(generation) = output.selected() else { continue };
            let due = output.now().saturating_add(delay);
            if initial {
                for patch in &destination.defaults {
                    output.send_batch(generation, patch, start, due);
                }
            }
            let first = destination.events.partition_point(|(at, _)| *at < start);
            for &(at, message) in &destination.events[first..] {
                if at >= end {
                    break;
                }
                let extra = ((at - start) as f64 * micros_per_sample) as u64;
                output.send(generation, message, at, due.saturating_add(extra));
            }
        }
    }
}

fn default_messages(setting: &MidiProgramOutput) -> [Message; 3] {
    let channel = setting.channel - 1;
    [
        Message::channel([0xB0 | channel, 0, setting.bank[0]]),
        Message::channel([0xB0 | channel, 32, setting.bank[1]]),
        Message::channel([0xC0 | channel, setting.program, 0]),
    ]
}
