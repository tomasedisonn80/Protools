//! Bounded, timestamped MIDI messages from the audio callback to a selected MIDI output.
use soundcraft_time::Samples;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};

const CAPACITY: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Message {
    bytes: [u8; 10],
    len: u8,
}

impl Message {
    pub(crate) fn single(byte: u8) -> Self {
        Self { bytes: [byte, 0, 0, 0, 0, 0, 0, 0, 0, 0], len: 1 }
    }

    pub(crate) fn channel([status, data1, data2]: [u8; 3]) -> Self {
        let len = if matches!(status & 0xF0, 0xC0 | 0xD0) { 2 } else { 3 };
        Self { bytes: [status, data1, data2, 0, 0, 0, 0, 0, 0, 0], len }
    }

    pub(crate) fn quarter(data: u8) -> Self {
        Self { bytes: [0xF1, data, 0, 0, 0, 0, 0, 0, 0, 0], len: 2 }
    }

    pub(crate) fn full(bytes: [u8; 10]) -> Self {
        Self { bytes, len: 10 }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or_default()
    }

    fn pack(self) -> (u64, u64) {
        let [a, b, c, d, e, f, g, h, i, j] = self.bytes;
        (u64::from_le_bytes([a, b, c, d, e, f, g, h]), u64::from_le_bytes([i, j, self.len, 0, 0, 0, 0, 0]))
    }

    fn unpack(lo: u64, hi: u64) -> Self {
        let [a, b, c, d, e, f, g, h] = lo.to_le_bytes();
        let [i, j, len, ..] = hi.to_le_bytes();
        Self { bytes: [a, b, c, d, e, f, g, h, i, j], len }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Packet {
    #[cfg(test)]
    pub(crate) at: Samples,
    pub(crate) message: Message,
    pub(crate) due: u64,
    pub(crate) generation: u64,
    schedule: u64,
}

#[derive(Default)]
struct Slot {
    lo: AtomicU64,
    hi: AtomicU64,
    #[cfg(test)]
    at: AtomicI64,
    due: AtomicU64,
    generation: AtomicU64,
    schedule: AtomicU64,
}

pub(crate) struct Output {
    slots: Box<[Slot]>,
    written: AtomicUsize,
    read: AtomicUsize,
    /// Low bit enables output. The other bits distinguish old and new destinations.
    selected: AtomicU64,
    schedule: AtomicU64,
    pub(crate) offset: AtomicI64,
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
            schedule: AtomicU64::new(0),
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

    pub(crate) fn cancel_schedule(&self) {
        self.schedule.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn scheduled(&self, packet: &Packet) -> bool {
        packet.schedule == self.schedule.load(Ordering::Acquire)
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
            message: Message::unpack(slot.lo.load(Ordering::Relaxed), slot.hi.load(Ordering::Relaxed)),
            due: slot.due.load(Ordering::Relaxed),
            generation: slot.generation.load(Ordering::Relaxed),
            schedule: slot.schedule.load(Ordering::Relaxed),
        };
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some(packet)
    }

    pub(crate) fn send(&self, generation: u64, message: Message, at: Samples, due: u64) {
        self.send_batch(generation, &[message], at, due);
    }

    /// Publish a complete batch together so a full queue cannot split bank and program changes.
    pub(crate) fn send_batch(&self, generation: u64, messages: &[Message], _at: Samples, due: u64) -> bool {
        let written = self.written.load(Ordering::Relaxed);
        let used = written.wrapping_sub(self.read.load(Ordering::Acquire));
        if messages.len() > CAPACITY.saturating_sub(used) {
            return false;
        }
        let schedule = self.schedule.load(Ordering::Relaxed);
        for (offset, message) in messages.iter().enumerate() {
            let slot = &self.slots[written.wrapping_add(offset) % CAPACITY];
            let (lo, hi) = message.pack();
            slot.lo.store(lo, Ordering::Relaxed);
            slot.hi.store(hi, Ordering::Relaxed);
            #[cfg(test)]
            slot.at.store(_at, Ordering::Relaxed);
            slot.due.store(due, Ordering::Relaxed);
            slot.generation.store(generation, Ordering::Relaxed);
            slot.schedule.store(schedule, Ordering::Relaxed);
        }
        self.written.store(written.wrapping_add(messages.len()), Ordering::Release);
        true
    }
}

/// Timing for a callback render block on one selected output.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) generation: u64,
    pub(crate) due: u64,
}

impl Timing {
    pub(crate) fn segment(self, at: Samples, frames: usize, micros_per_sample: f64) -> Segment {
        Segment { generation: self.generation, at, end: at.saturating_add(frames as i64), due: self.due, micros_per_sample }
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

pub(crate) fn destination_index<T>(ports: &[(String, T)], destination: &str) -> Option<usize> {
    ports.iter().position(|(name, _)| name == destination)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod native {
    use super::{Message, Output, Packet, destination_index};
    use midir::{MidiOutput, MidiOutputPort};
    use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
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
        MidiOutput::new("SoundCraft MIDI Output").map_or_else(|_| Vec::new(), |out| ports(&out).into_iter().map(|(name, _)| name).collect())
    }

    enum Sender {
        Midi(midir::MidiOutputConnection),
        Loopback { socket: UdpSocket, receiver: SocketAddrV4 },
    }

    impl Sender {
        fn send(&mut self, message: &[u8]) -> Result<(), String> {
            match self {
                Self::Midi(connection) => connection.send(message).map_err(|error| error.to_string()),
                Self::Loopback { socket, receiver } => {
                    let mut packet = [0u8; 14];
                    packet[..4].copy_from_slice(b"SCM1");
                    let len = 4 + message.len();
                    packet.get_mut(4..len).ok_or("MIDI message too long for loopback")?.copy_from_slice(message);
                    // The receiver is optional and may restart. An unconnected, nonblocking
                    // datagram socket never stalls the MIDI scheduler or turns absence into EOF.
                    match socket.send_to(&packet[..len], *receiver) {
                        Ok(_) => Ok(()),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
                        Err(error) => Err(error.to_string()),
                    }
                }
            }
        }
    }

    fn connect(destination: &str, purpose: &str) -> Result<Sender, String> {
        if let Some(port) = destination.strip_prefix("loop-midi:") {
            let port = port.parse::<u16>().ok().filter(|port| *port != 0).ok_or("Loopback MIDI needs a port from 1 to 65535")?;
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
            socket.set_nonblocking(true).map_err(|error| error.to_string())?;
            return Ok(Sender::Loopback { socket, receiver: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port) });
        }
        let device = MidiOutput::new("SoundCraft MIDI Output").map_err(|error| error.to_string())?;
        let mut outputs = ports(&device);
        let index = destination_index(&outputs, destination).ok_or_else(|| destination.to_owned())?;
        let (_, port) = outputs.swap_remove(index);
        device.connect(&port, purpose).map(Sender::Midi).map_err(|error| error.to_string())
    }

    pub(super) fn send_mmc(destination: &str, message: &[u8; 6]) -> Result<(), String> {
        connect(destination, "machine control")?.send(message)
    }

    pub(super) struct Connection {
        shutdown: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Connection {
        pub(super) fn open(destination: &str, output: Arc<Output>, generation: u64, stop: Option<Message>) -> Result<Self, String> {
            let mut connection = connect(destination, "scheduled MIDI output")?;
            let shutdown = Arc::new(AtomicBool::new(false));
            let done = Arc::clone(&shutdown);
            let thread = thread::Builder::new()
                .name("soundcraft-midi-output".into())
                .spawn(move || {
                    run(&output, generation, &done, stop, |bytes| connection.send(bytes).is_ok());
                })
                .map_err(|e| e.to_string())?;
            Ok(Self { shutdown, thread: Some(thread) })
        }
    }

    fn run(output: &Output, generation: u64, done: &AtomicBool, stop: Option<Message>, mut send: impl FnMut(&[u8]) -> bool) {
        let mut pending: Option<Packet> = None;
        let mut clocked = false;
        while !done.load(Ordering::Acquire) {
            let Some(packet) = pending.take().or_else(|| output.next()) else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            if packet.generation != generation || !output.scheduled(&packet) {
                continue;
            }
            let wait = packet.due.saturating_sub(output.now());
            if wait != 0 {
                pending = Some(packet);
                thread::sleep(Duration::from_micros(wait.min(1000)));
                continue;
            }
            let bytes = packet.message.bytes();
            if !send(bytes) {
                return;
            }
            clocked = stop.is_some_and(|stop| bytes != stop.bytes());
        }
        if let Some(stop) = stop.filter(|_| clocked) {
            send(stop.bytes());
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

pub fn destinations() -> Vec<String> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    return native::destinations();
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    Vec::new()
}

/// An addressed Universal Real-Time MIDI Machine Control transport message.
pub struct MachineControlPacket([u8; 6]);

impl MachineControlPacket {
    pub fn addressed(device: u8, play: bool) -> Option<Self> {
        (device < 127).then_some(Self([0xF0, 0x7F, device, 0x06, if play { 0x02 } else { 0x01 }, 0xF7]))
    }

    pub fn bytes(&self) -> &[u8; 6] {
        &self.0
    }

    pub fn send(&self, destination: &str) -> Result<(), String> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        return native::send_mmc(destination, &self.0);
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = destination;
            Err("MIDI Machine Control output is unavailable on this platform".into())
        }
    }
}

/// A queued MIDI control output. Called by the UI, so the audio callback never opens a port.
pub struct SurfaceOutput {
    output: std::sync::Arc<Output>,
    _device: Device,
}

impl SurfaceOutput {
    pub fn open(destination: &str) -> Result<Self, String> {
        let output = std::sync::Arc::new(Output::default());
        let mut device = Device::default();
        device.set(&output, Some(destination), 0, None)?;
        Ok(Self { output, _device: device })
    }

    pub fn send_cc(&mut self, channel: u8, cc: u8, value: u8) -> bool {
        if !(1..=16).contains(&channel) || cc >= 128 || value >= 128 {
            return false;
        }
        self.output.selected().is_some_and(|generation| {
            self.output.send_batch(generation, &[Message::channel([0xB0 | (channel - 1), cc, value])], 0, self.output.now())
        })
    }

    #[cfg(feature = "test-support")]
    pub fn fixture() -> Self {
        let output = std::sync::Arc::new(Output::default());
        output.configure(true, 0);
        Self { output, _device: Device::default() }
    }

    #[cfg(feature = "test-support")]
    pub fn take_fixture_messages(&self) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| self.output.next().map(|packet| packet.message.bytes().to_vec())).collect()
    }
}

#[derive(Default)]
pub(crate) struct Device {
    destination: Option<String>,
    stop: Option<Message>,
    pub(crate) error: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    connection: Option<native::Connection>,
}

impl Device {
    pub(crate) fn destination(&self) -> Option<&str> {
        self.destination.as_deref()
    }

    pub(crate) fn set(
        &mut self,
        output: &std::sync::Arc<Output>,
        destination: Option<&str>,
        offset: Samples,
        stop: Option<Message>,
    ) -> Result<(), String> {
        if self.destination.as_deref() == destination && self.stop == stop {
            output.update_offset(offset);
            return Ok(());
        }
        self.destination = destination.map(str::to_owned);
        self.stop = stop;
        self.error = None;
        output.configure(false, offset);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            self.connection = None;
            while output.next().is_some() {}
            if let Some(destination) = destination {
                let generation = output.configure(true, offset);
                match native::Connection::open(destination, std::sync::Arc::clone(output), generation, stop) {
                    Ok(connection) => self.connection = Some(connection),
                    Err(error) => {
                        output.configure(false, offset);
                        self.error = Some(error.clone());
                        return Err(error);
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = stop;
            if let Some(destination) = destination {
                self.error = Some(destination.to_owned());
                return Err(destination.to_owned());
            }
        }
        Ok(())
    }
}
