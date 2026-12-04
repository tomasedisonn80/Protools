//! Locate-only serial deck control. The wire contract is in docs/deck-link.md.

use serde::Serialize;
use soundcraft_time::FrameRate;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
mod serial;

pub const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", target_os = "freebsd"));

/// Status is separate from the local transport and holds the device's reported position.
#[derive(Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DeckStatus {
    #[default]
    Idle,
    Pending {
        requested: String,
    },
    Cued {
        requested: String,
        position: String,
        acknowledged: bool,
    },
    Failed {
        requested: String,
        acknowledged: bool,
        reason: DeckFailure,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckFailure {
    Open,
    Configure,
    Link,
    Timeout,
    InvalidReply,
    Rejected,
    Access,
}

impl DeckFailure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Could not open the deck serial device",
            Self::Configure => "The deck port could not be configured as a serial device",
            Self::Link => "Connection to the deck was interrupted",
            Self::Timeout => "The deck response timed out",
            Self::InvalidReply => "The deck sent an invalid response",
            Self::Rejected => "The deck rejected the cue",
            Self::Access => "Access to the deck device was denied",
        }
    }
}

#[derive(Default)]
pub(crate) struct DeckControl {
    status: DeckStatus,
    reply: Option<Receiver<DeckStatus>>,
    servo_preroll: BTreeMap<PathBuf, u32>,
}

impl DeckControl {
    pub(crate) fn servo_preroll(&self, device: &Path) -> u32 {
        self.servo_preroll.get(device).copied().unwrap_or(0)
    }

    pub(crate) fn set_servo_preroll(&mut self, device: &Path, frames: u32) {
        if frames == 0 {
            self.servo_preroll.remove(device);
        } else {
            self.servo_preroll.insert(device.to_owned(), frames);
        }
    }

    pub(crate) fn status(&mut self) -> &DeckStatus {
        if let Some(reply) = &self.reply {
            match reply.try_recv() {
                Ok(status) => {
                    self.status = status;
                    self.reply = None;
                }
                Err(TryRecvError::Disconnected) => {
                    if let DeckStatus::Pending { requested } = &self.status {
                        self.status = DeckStatus::Failed { requested: requested.clone(), acknowledged: false, reason: DeckFailure::Link };
                    }
                    self.reply = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        &self.status
    }

    pub(crate) fn cue(&mut self, device: PathBuf, requested: String, rate: FrameRate) -> crate::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        {
            use crate::file_access::{self, check_read, check_write};
            self.status();
            if self.reply.is_some() {
                return Err(crate::EngineError::Io("a deck cue is already pending".into()));
            }
            check_read(&device).and_then(|()| check_write(&device)).map_err(crate::EngineError::Io)?;
            let scope = file_access::current();
            let (send, reply) = std::sync::mpsc::sync_channel(1);
            let worker_request = requested.clone();
            std::thread::Builder::new()
                .name("deck-cue".into())
                .spawn(move || {
                    let status = file_access::confine(scope.as_ref(), || serial::cue(&device, worker_request, rate));
                    let _ = send.send(status);
                })
                .map_err(|err| crate::EngineError::Io(err.to_string()))?;
            self.reply = Some(reply);
            self.status = DeckStatus::Pending { requested };
            Ok(())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {
            let _ = (device, requested, rate);
            Err(crate::EngineError::Unsupported("serial deck control is unavailable on this platform".into()))
        }
    }
}
