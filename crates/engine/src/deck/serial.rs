use super::auto_edit::AutoEditMessage;
use super::{DeckFailure, DeckStatus, Rehearsal, playback::WorkerEvent};
use super::{
    RemoteAction,
    remote::{RemoteArm, RemoteEvent},
};
use crate::io::{SerialDevice, open_deck_serial};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::{self, ControlModes, OptionalActions, QueueSelector, Termios};
use soundcraft_time::{FrameRate, Timecode};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

const CUE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_LINE_BYTES: usize = 32;

pub(super) fn cue(path: &Path, requested: String, rate: FrameRate, enabled: &AtomicBool) -> DeckStatus {
    let mut acknowledged = false;
    let exchange = Connection::open(path).and_then(|mut port| {
        require_online(enabled)?;
        port.position(Some(&requested), rate, &mut acknowledged)
    });
    match exchange {
        Ok(position) => DeckStatus::Cued { requested, position, acknowledged },
        Err(reason) => DeckStatus::Failed { requested, acknowledged, reason },
    }
}

pub(super) fn arm(path: &Path, mask: u64, channels: Vec<u8>, armed: bool, enabled: &AtomicBool) -> DeckStatus {
    let exchange = Connection::open(path).and_then(|mut port| {
        require_online(enabled)?;
        port.send(&format!("ARM {} {mask:016X}\n", u8::from(armed)))?;
        port.acknowledge()
    });
    match exchange {
        Ok(()) => DeckStatus::ArmAcknowledged { channels, armed },
        Err(reason) => DeckStatus::Failed { requested: String::new(), acknowledged: false, reason },
    }
}

pub(super) fn start(
    path: &Path,
    target: Option<&str>,
    rate: FrameRate,
    rehearsal: Option<&Rehearsal>,
    enabled: &AtomicBool,
    events: &SyncSender<WorkerEvent>,
) {
    let mut acknowledged = false;
    let mut exchange = || -> Result<(), DeckFailure> {
        let mut port = Connection::open(path)?;
        require_online(enabled)?;
        let position = port.position(target, rate, &mut acknowledged)?;
        if target.is_some_and(|requested| requested != position) {
            return Err(DeckFailure::PositionMismatch);
        }
        let (release, aligned) = mpsc::sync_channel(1);
        events.send(WorkerEvent::Ready { position, release }).map_err(|_| DeckFailure::TransportChanged)?;
        aligned.recv_timeout(port.0.get_ref().deadline.saturating_duration_since(Instant::now())).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => DeckFailure::Timeout,
            mpsc::RecvTimeoutError::Disconnected => DeckFailure::TransportChanged,
        })?;
        require_online(enabled)?;
        if let Some(plan) = rehearsal {
            port.send(&format!("REHEARSE {} {:016X}\n", plan.end, plan.channels))?;
        } else {
            port.send("PLAY\n")?;
        }
        port.acknowledge()
    };
    let event = match exchange() {
        Ok(()) => WorkerEvent::Playing,
        Err(reason) => WorkerEvent::Failed { acknowledged, reason },
    };
    let _ = events.send(event);
}

fn require_online(enabled: &AtomicBool) -> Result<(), DeckFailure> {
    if enabled.load(Ordering::Acquire) { Ok(()) } else { Err(DeckFailure::Offline) }
}

pub(super) fn listen(path: &Path, listening: &AtomicBool, arm_policy: &AtomicU64, edit_policy: &AtomicU64, events: &SyncSender<RemoteEvent>) {
    let exchange = || -> Result<(), DeckFailure> {
        let mut port = Connection::open(path)?;
        if !listening.load(Ordering::Acquire) {
            return Ok(());
        }
        port.send("FOLLOW\n")?;
        let deadline = port.0.get_ref().deadline;
        if let Some(reply) = port.remote_line(listening, Some(deadline))? {
            match reply.as_str() {
                "ACK" => events.try_send(RemoteEvent::Accepted).map_err(|_| DeckFailure::Link)?,
                "REJECT" => return Err(DeckFailure::Rejected),
                _ => return Err(DeckFailure::InvalidReply),
            }
            while let Some(command) = port.remote_line(listening, None)? {
                let event = match command.as_str() {
                    "PLAY" => RemoteEvent::Action(RemoteAction::Play),
                    "STOP" => RemoteEvent::Action(RemoteAction::Stop),
                    _ => {
                        if let Some(request) = RemoteArm::parse(&command) {
                            let policy = arm_policy.load(Ordering::Acquire);
                            if policy & 1 == 0 {
                                continue;
                            }
                            RemoteEvent::Arm { policy, request }
                        } else if let Some(message) = AutoEditMessage::parse(&command) {
                            let policy = edit_policy.load(Ordering::Acquire);
                            if policy & 1 == 0 {
                                continue;
                            }
                            RemoteEvent::Edit { policy, message }
                        } else {
                            continue;
                        }
                    }
                };
                events.try_send(event).map_err(|_| DeckFailure::Link)?;
            }
        }
        port.0.get_mut().deadline = Instant::now() + Duration::from_millis(100);
        port.send("UNFOLLOW\n")
    };
    if let Err(error) = exchange() {
        let _ = events.try_send(RemoteEvent::Failed(error));
    }
}

struct Connection(BufReader<SerialPort>);

impl Connection {
    fn open(path: &Path) -> Result<Self, DeckFailure> {
        Ok(Self(BufReader::with_capacity(64, SerialPort::open(path)?)))
    }

    fn send(&mut self, command: &str) -> Result<(), DeckFailure> {
        self.0.get_mut().write_all(command.as_bytes()).map_err(wire_fault)
    }

    fn acknowledge(&mut self) -> Result<(), DeckFailure> {
        match line(&mut self.0)?.as_str() {
            "ACK" => Ok(()),
            "REJECT" => Err(DeckFailure::Rejected),
            _ => Err(DeckFailure::InvalidReply),
        }
    }

    /// Poll in short slices so Local mode closes the port even during a fragmented reply.
    fn remote_line(&mut self, listening: &AtomicBool, mut limit: Option<Instant>) -> Result<Option<String>, DeckFailure> {
        let mut bytes = Vec::with_capacity(MAX_LINE_BYTES);
        while listening.load(Ordering::Acquire) {
            let now = Instant::now();
            let next = now + Duration::from_millis(35);
            self.0.get_mut().deadline = limit.map_or(next, |limit| limit.min(next));
            let mut byte = [0];
            match self.0.read_exact(&mut byte) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::TimedOut && limit.is_none_or(|end| Instant::now() < end) => continue,
                Err(error) => return Err(wire_fault(error)),
            }
            match byte[0] {
                b'\n' => return String::from_utf8(bytes).map(Some).map_err(|_| DeckFailure::InvalidReply),
                b' '..=b'~' if bytes.len() + 1 < MAX_LINE_BYTES => {
                    bytes.push(byte[0]);
                    limit.get_or_insert(now + Duration::from_secs(1));
                }
                _ => return Err(DeckFailure::InvalidReply),
            }
        }
        Ok(None)
    }

    fn position(&mut self, target: Option<&str>, rate: FrameRate, acknowledged: &mut bool) -> Result<String, DeckFailure> {
        if let Some(label) = target {
            self.send(&format!("CUE {label}\n"))?;
        } else {
            self.send("WHERE\n")?;
        }
        self.acknowledge()?;
        *acknowledged = true;
        let reply = line(&mut self.0)?;
        if reply == "REJECT" {
            return Err(DeckFailure::Rejected);
        }
        let position = reply.strip_prefix("POSITION ").ok_or(DeckFailure::InvalidReply)?;
        let label = Timecode::parse(position).map_err(|_| DeckFailure::InvalidReply)?;
        if label.negative || label.hours >= 24 || Timecode::from_frames(label.to_frames(rate), rate).format(rate) != position {
            return Err(DeckFailure::InvalidReply);
        }
        Ok(position.to_owned())
    }
}

fn line(input: &mut impl Read) -> Result<String, DeckFailure> {
    let mut bytes = Vec::with_capacity(MAX_LINE_BYTES);
    for _ in 0..MAX_LINE_BYTES {
        let mut byte = [0];
        input.read_exact(&mut byte).map_err(wire_fault)?;
        match byte[0] {
            b'\n' => return String::from_utf8(bytes).map_err(|_| DeckFailure::InvalidReply),
            b' '..=b'~' => bytes.push(byte[0]),
            _ => return Err(DeckFailure::InvalidReply),
        }
    }
    Err(DeckFailure::InvalidReply)
}

fn wire_fault(error: io::Error) -> DeckFailure {
    match error.kind() {
        io::ErrorKind::TimedOut => DeckFailure::Timeout,
        _ => DeckFailure::Link,
    }
}

struct SerialPort {
    file: SerialDevice,
    saved: Termios,
    deadline: Instant,
}

impl SerialPort {
    fn open(path: &Path) -> Result<Self, DeckFailure> {
        let deadline = Instant::now() + CUE_TIMEOUT;
        let file = open_deck_serial(path).map_err(|error| match error.kind() {
            io::ErrorKind::PermissionDenied => DeckFailure::Access,
            io::ErrorKind::InvalidData => DeckFailure::Configure,
            _ => DeckFailure::Open,
        })?;
        let saved = termios::tcgetattr(&file).map_err(|_| DeckFailure::Configure)?;
        let mut settings = saved.clone();
        settings.make_raw();
        settings.control_modes.remove(ControlModes::CSTOPB | ControlModes::CRTSCTS);
        settings.control_modes.insert(ControlModes::CLOCAL | ControlModes::CREAD);
        settings.set_speed(38_400).map_err(|_| DeckFailure::Configure)?;
        termios::tcsetattr(&file, OptionalActions::Now, &settings).map_err(|_| DeckFailure::Configure)?;
        let port = Self { file, saved, deadline };
        termios::tcflush(&port.file, QueueSelector::IFlush).map_err(|_| DeckFailure::Configure)?;
        Ok(port)
    }

    fn exchange<T>(&mut self, flags: PollFlags, mut perform: impl FnMut(&mut SerialDevice) -> io::Result<T>) -> io::Result<T> {
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let timeout = Timespec { tv_sec: remaining.as_secs() as _, tv_nsec: remaining.subsec_nanos() as _ };
            let mut wait = [PollFd::new(&self.file, flags)];
            match poll(&mut wait, Some(&timeout)) {
                Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
            if !wait[0].revents().contains(flags) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            match perform(&mut self.file) {
                Err(error) if matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {}
                result => return result,
            }
        }
    }
}

impl Read for SerialPort {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.exchange(PollFlags::IN, |file| file.read(data))
    }
}

impl Write for SerialPort {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.exchange(PollFlags::OUT, |file| file.write(data))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Drop for SerialPort {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(&self.file, OptionalActions::Now, &self.saved);
    }
}
