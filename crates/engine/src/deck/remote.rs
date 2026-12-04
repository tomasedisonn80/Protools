use super::{
    DeckClock, DeckFailure,
    auto_edit::{AutoEdit, AutoEditMessage, AutoEditStatus},
};
use crate::TransportRequest;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

pub(super) const QUEUE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAction {
    Play,
    Stop,
}

pub(super) enum RemoteEvent {
    Accepted,
    Action(RemoteAction),
    Arm { policy: u64, request: RemoteArm },
    Edit { policy: u64, message: AutoEditMessage },
    Failed(DeckFailure),
}

#[derive(Clone, Copy)]
pub(crate) struct RemoteArm {
    pub(crate) armed: bool,
    mask: u64,
}

impl RemoteArm {
    pub(super) fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_ascii_whitespace();
        if parts.next()? != "ARM" {
            return None;
        }
        let armed = match parts.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let mask = parts.next()?;
        if mask.len() != 16 || !mask.bytes().all(|byte| byte.is_ascii_hexdigit()) || parts.next().is_some() {
            return None;
        }
        let mask = u64::from_str_radix(mask, 16).ok()?;
        (mask != 0).then_some(Self { armed, mask })
    }

    pub(crate) fn targets(self, channel: u8) -> bool {
        self.mask & (1u64 << (channel - 1)) != 0
    }
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RemoteStatus {
    #[default]
    Local,
    Connecting,
    Following,
    Closing,
    Failed {
        reason: DeckFailure,
    },
}

struct Listener {
    listening: Arc<AtomicBool>,
    arm_policy: Arc<AtomicU64>,
    edit_policy: Arc<AtomicU64>,
    events: Receiver<RemoteEvent>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.listening.store(false, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct RemoteFollow {
    listener: Option<Listener>,
    status: RemoteStatus,
    arm_policy: u64,
    edit_policy: u64,
    auto_edit: AutoEdit,
}

impl RemoteFollow {
    pub(super) fn connect(&mut self, device: PathBuf) -> crate::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        {
            use crate::file_access::{self, check_read, check_write};
            check_read(&device).and_then(|()| check_write(&device)).map_err(crate::EngineError::Io)?;
            let scope = file_access::current();
            let listening = Arc::new(AtomicBool::new(true));
            let worker = Arc::clone(&listening);
            let arm_policy = Arc::new(AtomicU64::new(self.arm_policy));
            let worker_arm = Arc::clone(&arm_policy);
            let edit_policy = Arc::new(AtomicU64::new(self.edit_policy));
            let worker_policy = Arc::clone(&edit_policy);
            let (send, events) = std::sync::mpsc::sync_channel(QUEUE);
            std::thread::Builder::new()
                .name("deck-follow".into())
                .spawn(move || {
                    file_access::confine(scope.as_ref(), || super::serial::listen(&device, &worker, &worker_arm, &worker_policy, &send));
                })
                .map_err(|err| crate::EngineError::Io(err.to_string()))?;
            self.listener = Some(Listener { listening, arm_policy, edit_policy, events });
            self.status = RemoteStatus::Connecting;
            Ok(())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {
            let _ = device;
            Err(crate::EngineError::Unsupported("serial deck control is unavailable on this platform".into()))
        }
    }

    pub(super) fn local(&mut self) {
        self.set_allow_arm(false);
        self.set_allow_auto_edit(false);
        self.status = if let Some(listener) = &self.listener {
            listener.listening.store(false, Ordering::Release);
            RemoteStatus::Closing
        } else {
            RemoteStatus::Local
        };
    }

    pub(super) fn status(&self) -> RemoteStatus {
        self.status
    }

    pub(super) fn owns_port(&self) -> bool {
        self.listener.is_some()
    }

    pub(super) fn allow_arm(&self) -> bool {
        self.arm_policy & 1 != 0
    }

    pub(super) fn set_allow_arm(&mut self, allow: bool) {
        if self.allow_arm() != allow {
            self.arm_policy = self.arm_policy.wrapping_add(1);
            if let Some(listener) = &self.listener {
                listener.arm_policy.store(self.arm_policy, Ordering::Release);
            }
        }
    }

    pub(super) fn allow_auto_edit(&self) -> bool {
        self.edit_policy & 1 != 0
    }

    pub(super) fn set_allow_auto_edit(&mut self, allow: bool) {
        if self.allow_auto_edit() != allow {
            self.edit_policy = self.edit_policy.wrapping_add(1);
            self.auto_edit = AutoEdit::default();
            if let Some(listener) = &self.listener {
                listener.edit_policy.store(self.edit_policy, Ordering::Release);
            }
        }
    }

    pub(super) fn permits_auto_edit(&self, policy: u64) -> bool {
        self.allow_auto_edit() && policy == self.edit_policy && matches!(self.status, RemoteStatus::Following)
    }

    pub(super) fn auto_edit_status(&self) -> AutoEditStatus {
        self.auto_edit.status
    }

    pub(super) fn advance(&mut self, accept: bool, stopped_clock: Option<DeckClock>, requests: &mut Vec<TransportRequest>) -> Vec<RemoteArm> {
        if stopped_clock.is_none() {
            self.auto_edit.discard();
        }
        let Some(listener) = &self.listener else { return Vec::new() };
        let mut arms = Vec::new();
        for _ in 0..=QUEUE {
            match listener.events.try_recv() {
                Ok(RemoteEvent::Accepted) if matches!(self.status, RemoteStatus::Connecting) => self.status = RemoteStatus::Following,
                Ok(RemoteEvent::Action(action)) if accept && matches!(self.status, RemoteStatus::Following) => {
                    requests.push(TransportRequest::RemoteDeck(action));
                }
                Ok(RemoteEvent::Arm { policy, request }) if accept && policy == self.arm_policy && matches!(self.status, RemoteStatus::Following) => {
                    arms.push(request);
                }
                Ok(RemoteEvent::Edit { policy, message }) if self.permits_auto_edit(policy) => {
                    if let Some(clock) = stopped_clock
                        && let Some(range) = self.auto_edit.receive(message, clock)
                    {
                        requests.push(TransportRequest::RemoteAutoEdit { range, policy });
                    }
                }
                Ok(RemoteEvent::Failed(reason)) if !matches!(self.status, RemoteStatus::Closing) => {
                    self.status = RemoteStatus::Failed { reason };
                }
                Err(TryRecvError::Disconnected) => {
                    self.listener = None;
                    self.set_allow_arm(false);
                    self.set_allow_auto_edit(false);
                    self.status = match self.status {
                        RemoteStatus::Closing => RemoteStatus::Local,
                        failed @ RemoteStatus::Failed { .. } => failed,
                        _ => RemoteStatus::Failed { reason: DeckFailure::Link },
                    };
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Ok(_) => {}
            }
        }
        if self.allow_arm() && matches!(self.status, RemoteStatus::Following) { arms } else { Vec::new() }
    }
}
