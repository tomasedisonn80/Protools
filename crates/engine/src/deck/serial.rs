use super::{DeckFailure, DeckStatus};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{self, Mode, OFlags};
use rustix::termios::{self, ControlModes, OptionalActions, QueueSelector, Termios};
use soundcraft_time::{FrameRate, Timecode};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::time::{Duration, Instant};

const CUE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_LINE_BYTES: usize = 32;

pub(super) fn cue(path: &Path, requested: String, rate: FrameRate) -> DeckStatus {
    let mut acknowledged = false;
    let mut exchange = || -> Result<String, DeckFailure> {
        crate::file_access::check_read(path).and_then(|()| crate::file_access::check_write(path)).map_err(|_| DeckFailure::Access)?;
        let mut port = SerialPort::open(path)?;
        write!(port, "CUE {requested}\n").map_err(wire_fault)?;
        let mut input = BufReader::with_capacity(64, port);
        match line(&mut input)?.as_str() {
            "ACK" => acknowledged = true,
            "REJECT" => return Err(DeckFailure::Rejected),
            _ => return Err(DeckFailure::InvalidReply),
        }
        let reply = line(&mut input)?;
        if reply == "REJECT" {
            return Err(DeckFailure::Rejected);
        }
        let position = reply.strip_prefix("POSITION ").ok_or(DeckFailure::InvalidReply)?;
        let label = Timecode::parse(position).map_err(|_| DeckFailure::InvalidReply)?;
        if label.negative || label.hours >= 24 || Timecode::from_frames(label.to_frames(rate), rate).format(rate) != position {
            return Err(DeckFailure::InvalidReply);
        }
        Ok(position.to_owned())
    };
    match exchange() {
        Ok(position) => DeckStatus::Cued { requested, position, acknowledged },
        Err(reason) => DeckStatus::Failed { requested, acknowledged, reason },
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
    file: File,
    saved: Termios,
    deadline: Instant,
}

impl SerialPort {
    fn open(path: &Path) -> Result<Self, DeckFailure> {
        let deadline = Instant::now() + CUE_TIMEOUT;
        if !std::fs::metadata(path).map_err(|_| DeckFailure::Open)?.file_type().is_char_device() {
            return Err(DeckFailure::Configure);
        }
        let file = fs::open(path, OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
            .map(File::from)
            .map_err(|_| DeckFailure::Open)?;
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

    fn exchange<T>(&mut self, flags: PollFlags, mut perform: impl FnMut(&mut File) -> io::Result<T>) -> io::Result<T> {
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
