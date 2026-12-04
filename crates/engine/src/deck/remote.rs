use super::DeckFailure;
use crate::TransportRequest;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    Failed(DeckFailure),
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
            let (send, events) = std::sync::mpsc::sync_channel(QUEUE);
            std::thread::Builder::new()
                .name("deck-follow".into())
                .spawn(move || {
                    file_access::confine(scope.as_ref(), || super::serial::listen(&device, &worker, &send));
                })
                .map_err(|err| crate::EngineError::Io(err.to_string()))?;
            self.listener = Some(Listener { listening, events });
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

    pub(super) fn advance(&mut self, accept: bool, requests: &mut Vec<TransportRequest>) {
        let Some(listener) = &self.listener else { return };
        for _ in 0..=QUEUE {
            match listener.events.try_recv() {
                Ok(RemoteEvent::Accepted) if matches!(self.status, RemoteStatus::Connecting) => self.status = RemoteStatus::Following,
                Ok(RemoteEvent::Action(action)) if accept && matches!(self.status, RemoteStatus::Following) => {
                    requests.push(TransportRequest::RemoteDeck(action));
                }
                Ok(RemoteEvent::Failed(reason)) if !matches!(self.status, RemoteStatus::Closing) => {
                    self.status = RemoteStatus::Failed { reason };
                }
                Err(TryRecvError::Disconnected) => {
                    self.listener = None;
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
    }
}
