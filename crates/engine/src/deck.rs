//! Serial deck control. The wire contract is in docs/deck-link.md.

use serde::Serialize;
use soundcraft_time::FrameRate;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

mod arm_profile;
mod auto_edit;
mod playback;
mod remote;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
mod serial;
pub use arm_profile::DeckChannelProfiles;
pub(crate) use arm_profile::SELECTED;
pub use auto_edit::AutoEditStatus;
pub use playback::Leader;
use playback::{ActivePlayback, WorkerEvent};
pub(crate) use playback::{Advance, DeckClock, Rehearsal};
pub(crate) use remote::RemoteArm;
use remote::RemoteFollow;
pub use remote::{RemoteAction, RemoteStatus};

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
    Synchronizing {
        leader: Leader,
    },
    Aligned {
        position: String,
    },
    Playing {
        position: String,
    },
    RehearsalAccepted {
        position: String,
        end: String,
        channels: Vec<u8>,
    },
    ArmPending {
        channels: Vec<u8>,
        armed: bool,
    },
    ArmAcknowledged {
        channels: Vec<u8>,
        armed: bool,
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
    PositionMismatch,
    InvalidPosition,
    TransportChanged,
    Offline,
}

impl DeckFailure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Could not open the deck serial device",
            Self::Configure => "The deck port could not be configured as a serial device",
            Self::Link => "Connection to the deck was interrupted",
            Self::Timeout => "The deck response timed out",
            Self::InvalidReply => "The deck sent an invalid response",
            Self::Rejected => "The deck rejected the request",
            Self::Access => "Access to the deck device was denied",
            Self::PositionMismatch => "The deck did not reach the requested position",
            Self::InvalidPosition => "The deck position is outside the local timeline",
            Self::TransportChanged => "The local transport changed before deck playback could start",
            Self::Offline => "The serial deck is offline",
        }
    }
}

#[derive(Default)]
pub(crate) struct DeckControl {
    status: DeckStatus,
    reply: Option<Receiver<DeckStatus>>,
    pending_enabled: Option<Arc<AtomicBool>>,
    servo_preroll: BTreeMap<PathBuf, u32>,
    playback: Option<ActivePlayback>,
    retiring: Option<Receiver<WorkerEvent>>,
    follow: RemoteFollow,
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
        self.poll_retiring();
        if let Some(reply) = &self.reply {
            match reply.try_recv() {
                Ok(status) => {
                    self.status = status;
                    self.reply = None;
                    self.pending_enabled = None;
                }
                Err(TryRecvError::Disconnected) => {
                    let requested = match &self.status {
                        DeckStatus::Pending { requested } => requested.clone(),
                        _ => String::new(),
                    };
                    self.status = DeckStatus::Failed { requested, acknowledged: false, reason: DeckFailure::Link };
                    self.reply = None;
                    self.pending_enabled = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        &self.status
    }

    pub(crate) fn start(
        &mut self,
        device: PathBuf,
        leader: Leader,
        target: Option<String>,
        clock: DeckClock,
        rehearsal: Option<Rehearsal>,
    ) -> crate::Result<()> {
        self.check_idle()?;
        self.playback = Some(ActivePlayback::start(device, target, clock, rehearsal)?);
        self.status = DeckStatus::Synchronizing { leader };
        Ok(())
    }

    pub(crate) fn drive(&mut self, clock: DeckClock, local: crate::TransportStatus, available: bool) -> Option<Advance> {
        self.poll_retiring();
        let mut playback = self.playback.take()?;
        let next = playback.advance(clock, local, available);
        match &next {
            Some(Advance::Locate { position, .. }) => self.status = DeckStatus::Aligned { position: position.clone() },
            Some(Advance::Play { position, .. }) => {
                self.status = if let Some(plan) = &playback.rehearsal {
                    DeckStatus::RehearsalAccepted { position: position.clone(), end: plan.end.clone(), channels: plan.channel_numbers() }
                } else {
                    DeckStatus::Playing { position: position.clone() }
                };
                return next;
            }
            Some(Advance::Failed(reason)) => {
                self.status = playback.failure(*reason);
                self.retiring = Some(playback.into_events());
                return None;
            }
            None => {}
        }
        self.playback = Some(playback);
        next
    }

    pub(crate) fn cancel_playback(&mut self) {
        if let Some(playback) = self.playback.take() {
            self.status = playback.failure(DeckFailure::TransportChanged);
            self.retiring = Some(playback.into_events());
        }
    }

    pub(crate) fn take_offline(&mut self) {
        if let Some(enabled) = &self.pending_enabled {
            enabled.store(false, Ordering::Release);
        }
        self.cancel_playback();
        self.follow_local();
    }

    pub(crate) fn starting(&self) -> bool {
        self.playback.is_some() || self.retiring.is_some()
    }

    pub(crate) fn follow_remote(&mut self, device: PathBuf) -> crate::Result<()> {
        self.check_idle()?;
        self.follow.connect(device)
    }

    pub(crate) fn follow_local(&mut self) {
        self.follow.local();
    }

    pub(crate) fn remote_connected(&self) -> bool {
        self.follow.owns_port()
    }

    pub(crate) fn remote_status(&self) -> RemoteStatus {
        self.follow.status()
    }

    pub(crate) fn forward_remote(
        &mut self,
        accept: bool,
        stopped_clock: Option<DeckClock>,
        requests: &mut Vec<crate::TransportRequest>,
    ) -> Vec<RemoteArm> {
        self.follow.advance(accept, stopped_clock, requests)
    }

    pub(crate) fn allow_remote_arm(&self) -> bool {
        self.follow.allow_arm()
    }

    pub(crate) fn set_allow_remote_arm(&mut self, allow: bool) {
        self.follow.set_allow_arm(allow);
    }

    pub(crate) fn allow_auto_edit(&self) -> bool {
        self.follow.allow_auto_edit()
    }

    pub(crate) fn set_allow_auto_edit(&mut self, allow: bool) {
        self.follow.set_allow_auto_edit(allow);
    }

    pub(crate) fn auto_edit_status(&self) -> AutoEditStatus {
        self.follow.auto_edit_status()
    }

    pub(crate) fn permits_auto_edit(&self, policy: u64) -> bool {
        self.follow.permits_auto_edit(policy)
    }

    fn poll_retiring(&mut self) {
        if let Some(events) = &self.retiring {
            loop {
                match events.try_recv() {
                    Ok(event) => drop(event), // Drop any unreleased permission to start playback.
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.retiring = None;
                        break;
                    }
                }
            }
        }
    }

    fn check_idle(&mut self) -> crate::Result<()> {
        self.status();
        if self.reply.is_some() || self.starting() || self.remote_connected() {
            return Err(crate::EngineError::Io("a deck operation is already pending".into()));
        }
        Ok(())
    }

    pub(crate) fn cue(&mut self, device: PathBuf, requested: String, rate: FrameRate) -> crate::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        {
            let pending = DeckStatus::Pending { requested: requested.clone() };
            self.submit(device, pending, move |device, enabled| serial::cue(device, requested, rate, enabled))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {
            let _ = (device, requested, rate);
            Err(crate::EngineError::Unsupported("serial deck control is unavailable on this platform".into()))
        }
    }

    pub(crate) fn arm(&mut self, device: PathBuf, mask: u64, channels: Vec<u8>, armed: bool) -> crate::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        {
            let pending = DeckStatus::ArmPending { channels: channels.clone(), armed };
            self.submit(device, pending, move |device, enabled| serial::arm(device, mask, channels, armed, enabled))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {
            let _ = (device, mask, channels, armed);
            Err(crate::EngineError::Unsupported("serial deck control is unavailable on this platform".into()))
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
    fn submit(
        &mut self,
        device: PathBuf,
        pending: DeckStatus,
        request: impl FnOnce(&Path, &AtomicBool) -> DeckStatus + Send + 'static,
    ) -> crate::Result<()> {
        use crate::file_access::{self, check_read, check_write};
        self.check_idle()?;
        check_read(&device).and_then(|()| check_write(&device)).map_err(crate::EngineError::Io)?;
        let scope = file_access::current();
        let (send, reply) = std::sync::mpsc::sync_channel(1);
        let enabled = Arc::new(AtomicBool::new(true));
        let worker_enabled = Arc::clone(&enabled);
        std::thread::Builder::new()
            .name("deck-command".into())
            .spawn(move || {
                let status = file_access::confine(scope.as_ref(), || request(&device, &worker_enabled));
                let _ = send.send(status);
            })
            .map_err(|err| crate::EngineError::Io(err.to_string()))?;
        self.reply = Some(reply);
        self.pending_enabled = Some(enabled);
        self.status = pending;
        Ok(())
    }
}
