//! The audio callback schedules MIDI Beat Clock from the played timeline. Device I/O
//! and deadline waits run on a separate thread.
use soundcraft_model::Session;
use soundcraft_time::{Samples, TICKS_PER_QUARTER};
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};

const CAPACITY: usize = 256;
const CLOCK: u8 = 0xF8;
const STEP: i64 = TICKS_PER_QUARTER / 24;

#[derive(Clone, Copy)]
pub(crate) struct Packet {
    #[cfg(test)]
    pub(crate) at: Samples,
    pub(crate) byte: u8,
    pub(crate) due: u64,
    generation: u64,
}

#[derive(Default)]
struct Slot {
    byte: AtomicU8,
    #[cfg(test)]
    at: AtomicI64,
    due: AtomicU64,
    generation: AtomicU64,
}

pub(crate) struct Output {
    slots: Box<[Slot]>,
    written: AtomicUsize,
    read: AtomicUsize,
    /// Low bit enables output. The other bits distinguish old and new destinations.
    selected: AtomicU64,
    offset: AtomicI64,
    #[cfg(not(target_arch = "wasm32"))]
    epoch: std::time::Instant,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            slots: (0..CAPACITY).map(|_| Slot::default()).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            selected: AtomicU64::new(0),
            offset: AtomicI64::new(0),
            #[cfg(not(target_arch = "wasm32"))]
            epoch: std::time::Instant::now(),
        }
    }
}

impl Output {
    pub(crate) fn configure(&self, enabled: bool, offset: Samples) -> u64 {
        self.offset.store(offset, Ordering::Relaxed);
        let generation = (self.selected.load(Ordering::Relaxed) & !1).wrapping_add(2) | u64::from(enabled);
        self.selected.store(generation, Ordering::Release);
        generation
    }

    pub(crate) fn update_offset(&self, offset: Samples) {
        self.offset.store(offset, Ordering::Relaxed);
    }

    pub(crate) fn selected(&self) -> Option<u64> {
        let generation = self.selected.load(Ordering::Acquire);
        (generation & 1 != 0).then_some(generation)
    }

    pub(crate) fn now(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        return u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX);
        #[cfg(target_arch = "wasm32")]
        0
    }

    pub(crate) fn next(&self) -> Option<Packet> {
        let read = self.read.load(Ordering::Relaxed);
        if read == self.written.load(Ordering::Acquire) {
            return None;
        }
        let slot = &self.slots[read % CAPACITY];
        let packet = Packet {
            #[cfg(test)]
            at: slot.at.load(Ordering::Relaxed),
            byte: slot.byte.load(Ordering::Relaxed),
            due: slot.due.load(Ordering::Relaxed),
            generation: slot.generation.load(Ordering::Relaxed),
        };
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some(packet)
    }

    fn send(&self, generation: u64, byte: u8, _at: Samples, due: u64) {
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) >= CAPACITY {
            return;
        }
        let slot = &self.slots[written % CAPACITY];
        slot.byte.store(byte, Ordering::Relaxed);
        #[cfg(test)]
        slot.at.store(_at, Ordering::Relaxed);
        slot.due.store(due, Ordering::Relaxed);
        slot.generation.store(generation, Ordering::Relaxed);
        self.written.store(written.wrapping_add(1), Ordering::Release);
    }
}

/// One timeline segment and when its first sample reaches the audio stream.
pub(crate) struct Segment {
    pub(crate) generation: u64,
    pub(crate) at: Samples,
    pub(crate) end: Samples,
    pub(crate) due: u64,
    pub(crate) micros_per_sample: f64,
}

pub(crate) fn schedule(output: &Output, s: &Session, running: &mut Option<u64>, segment: Segment) {
    let Segment { generation, at, end, due, micros_per_sample } = segment;
    if running.replace(generation) != Some(generation) {
        output.send(generation, if at == 0 { 0xFA } else { 0xFB }, at, due);
    }
    let offset = output.offset.load(Ordering::Relaxed);
    let sr = s.sample_rate;
    let before = at.saturating_sub(offset).saturating_sub(1);
    let tick = s.tempo.samples_to_ticks_f(before, sr).floor() as i64;
    let mut tick = tick.div_euclid(STEP).saturating_mul(STEP);
    for _ in 0..128 {
        let sample = s.tempo.tick_to_samples(tick, sr).saturating_add(offset);
        if sample >= end {
            break;
        }
        if sample >= at {
            let delay = ((sample - at) as f64 * micros_per_sample).max(0.0) as u64;
            output.send(generation, CLOCK, sample, due.saturating_add(delay));
        }
        tick = tick.saturating_add(STEP);
    }
}

pub(crate) fn stop(output: &Output, running: &mut Option<u64>, at: Samples, due: u64) {
    if let Some(generation) = running.take() {
        output.send(generation, 0xFC, at, due);
    }
}

fn destination_index<T>(ports: &[(String, T)], destination: &str) -> Option<usize> {
    ports.iter().position(|(name, _)| name == destination)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod native {
    use super::{Output, Packet, destination_index};
    use midir::{MidiOutput, MidiOutputPort};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    fn ports(output: &MidiOutput) -> Vec<(String, MidiOutputPort)> {
        let mut names = Vec::<(String, MidiOutputPort)>::new();
        for port in output.ports() {
            let Ok(raw) = output.port_name(&port) else { continue };
            let base = crate::midi::tidy_port_name(&raw);
            let mut name = base.clone();
            let mut index = 2;
            while names.iter().any(|(used, _)| *used == name) {
                name = format!("{base} ({index})");
                index += 1;
            }
            names.push((name, port));
        }
        names
    }

    pub(super) fn destinations() -> Vec<String> {
        MidiOutput::new("SoundCraft Beat Clock").map_or_else(|_| Vec::new(), |out| ports(&out).into_iter().map(|(name, _)| name).collect())
    }

    pub(super) struct Connection {
        shutdown: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Connection {
        pub(super) fn open(destination: &str, output: Arc<super::super::Shared>, generation: u64) -> Result<Self, String> {
            let device = MidiOutput::new("SoundCraft Beat Clock").map_err(|e| e.to_string())?;
            let mut outputs = ports(&device);
            let index = destination_index(&outputs, destination).ok_or_else(|| destination.to_owned())?;
            let (_, port) = outputs.swap_remove(index);
            let mut connection = device.connect(&port, "beat clock").map_err(|e| e.to_string())?;
            let shutdown = Arc::new(AtomicBool::new(false));
            let done = Arc::clone(&shutdown);
            let thread = thread::Builder::new()
                .name("soundcraft-midi-clock".into())
                .spawn(move || {
                    run(&output.beat_clock, generation, &done, mutably_send(&mut connection));
                })
                .map_err(|e| e.to_string())?;
            Ok(Self { shutdown, thread: Some(thread) })
        }
    }

    fn mutably_send(connection: &mut midir::MidiOutputConnection) -> impl FnMut(u8) -> bool + '_ {
        move |byte| connection.send(&[byte]).is_ok()
    }

    fn run(output: &Output, generation: u64, done: &AtomicBool, mut send: impl FnMut(u8) -> bool) {
        let mut pending: Option<Packet> = None;
        let mut clocked = false;
        while !done.load(Ordering::Acquire) {
            let Some(packet) = pending.take().or_else(|| output.next()) else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            if packet.generation != generation {
                continue;
            }
            let wait = packet.due.saturating_sub(output.now());
            if wait != 0 {
                pending = Some(packet);
                thread::sleep(Duration::from_micros(wait.min(1000)));
                continue;
            }
            if !send(packet.byte) {
                return;
            }
            clocked = packet.byte != 0xFC;
        }
        if clocked {
            send(0xFC);
        }
    }

    impl Drop for Connection {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// The configured clock state, destination, and sample offset in the current session.
pub fn settings(session: &Session) -> (bool, Option<&str>, Samples) {
    let prefix = "midi.beat_clock.destination=";
    let edit = &session.edit;
    let destination = edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|name| !name.is_empty());
    (edit.flag("midi.beat_clock"), destination, edit.value("midi.beat_clock.offset", 0.0) as Samples)
}

pub fn destinations() -> Vec<String> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    return native::destinations();
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    Vec::new()
}

#[derive(Default)]
pub(crate) struct Device {
    destination: Option<String>,
    pub(crate) error: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    connection: Option<native::Connection>,
}

impl Device {
    pub(crate) fn set(&mut self, shared: &std::sync::Arc<super::Shared>, destination: Option<&str>, offset: Samples) -> Result<(), String> {
        if self.destination.as_deref() == destination {
            shared.beat_clock.update_offset(offset);
            return Ok(());
        }
        self.destination = destination.map(str::to_owned);
        self.error = None;
        shared.beat_clock.configure(false, offset);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            self.connection = None;
            while shared.beat_clock.next().is_some() {}
            if let Some(destination) = destination {
                let generation = shared.beat_clock.configure(true, offset);
                match native::Connection::open(destination, std::sync::Arc::clone(shared), generation) {
                    Ok(connection) => self.connection = Some(connection),
                    Err(error) => {
                        shared.beat_clock.configure(false, offset);
                        self.error = Some(error.clone());
                        return Err(error);
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        if let Some(destination) = destination {
            self.error = Some(destination.to_owned());
            return Err(destination.to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioState, Cmd, Shared};
    use std::sync::{Arc, mpsc::channel};

    #[test]
    fn native_callback_sends_twenty_four_clocks_per_beat_only_to_the_named_receiver() {
        let mut session = Session::default();
        session.tempo.set_tempo(960, 60.0).unwrap();
        assert_eq!(session.sample_rate.hz(), 48_000);
        let (commands, rx) = channel();
        let (garbage, _retired) = channel();
        let shared = Arc::new(Shared::default());
        let mut callback = AudioState::new(rx, shared.clone(), Arc::new(session), 48_000.0, garbage);
        let port = "Fixture clock receiver";
        let mut receivers = [("Unselected receiver".into(), Vec::new()), (port.into(), Vec::new())];
        let selected = destination_index(&receivers, port).unwrap();
        let generation = shared.beat_clock.configure(true, 137);
        commands.send(Cmd::Play { from: 0, end: Some(72_000), looped: None }).unwrap();
        let mut audio = [0.0; 1024];
        for _ in 0..144 {
            callback.fill(&mut audio, 2);
        }
        while let Some(packet) = shared.beat_clock.next() {
            if packet.generation == generation {
                receivers[selected].1.push((packet.byte, packet.at));
            }
        }
        assert!(receivers[0].1.is_empty());
        let received = &receivers[selected].1;
        assert_eq!(received.first(), Some(&(0xFA, 0)));
        assert_eq!(received.last(), Some(&(0xFC, 72_000)));
        let actual: Vec<_> = received.iter().filter_map(|&(byte, at)| (byte == 0xF8).then_some(at)).collect();
        let expected: Vec<_> = (0..24).map(|pulse| pulse * 1000 + 137).chain((0..24).map(|pulse| 24_000 + pulse * 2000 + 137)).collect();
        assert_eq!(actual, expected);
        shared.beat_clock.configure(false, 0);
        commands.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        callback.fill(&mut audio, 2);
        assert!(shared.beat_clock.next().is_none());
    }
}
