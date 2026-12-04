use super::{DeckFailure, DeckStatus};
use crate::TransportStatus;
use serde::Serialize;
use soundcraft_model::Session;
use soundcraft_time::{FrameRate, MAX_POSITION, SampleRate, Samples, Timecode};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Leader {
    Cursor,
    Deck,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct DeckClock {
    pub(crate) rate: FrameRate,
    sample_rate: SampleRate,
    origin: Samples,
}

impl From<&Session> for DeckClock {
    fn from(session: &Session) -> Self {
        Self { rate: session.frame_rate, sample_rate: session.sample_rate, origin: session.timecode_start }
    }
}

impl DeckClock {
    pub(crate) fn label_at(self, at: Samples) -> Option<String> {
        let label = Timecode::from_samples(at.checked_add(self.origin)?, self.rate, self.sample_rate);
        (!label.negative && label.hours < 24).then(|| label.format(self.rate))
    }

    pub(crate) fn rehearsal_boundary(self, at: Samples, inward_start: bool) -> Option<(String, Samples)> {
        let absolute = at.checked_add(self.origin)?;
        let frame = self.rate.frames_at(absolute, self.sample_rate);
        let at_frame = self.rate.samples_at_frame(frame, self.sample_rate);
        let frame = if inward_start && at_frame < absolute { frame.checked_add(1)? } else { frame };
        let label = Timecode::from_frames(frame, self.rate);
        if label.negative || label.hours >= 24 {
            return None;
        }
        let label = label.format(self.rate);
        let aligned = self.sample_at(&label)?;
        Some((label, aligned))
    }

    fn sample_at(self, position: &str) -> Option<Samples> {
        let label = Timecode::parse(position).ok()?;
        let at = label.to_samples(self.rate, self.sample_rate).checked_sub(self.origin)?;
        (0..=MAX_POSITION).contains(&at).then_some(at)
    }

    pub(super) fn remote_sample_at(self, position: &str) -> Option<Samples> {
        let label = Timecode::parse(position).ok()?;
        if label.negative || label.hours >= 24 || Timecode::from_frames(label.to_frames(self.rate), self.rate).format(self.rate) != position {
            return None;
        }
        self.sample_at(position)
    }
}

#[derive(Clone)]
pub(crate) struct Rehearsal {
    pub(crate) end: String,
    pub(crate) end_at: Samples,
    pub(crate) channels: u64,
}

impl Rehearsal {
    pub(crate) fn channel_numbers(&self) -> Vec<u8> {
        (0..64).filter(|bit| self.channels & (1u64 << bit) != 0).map(|bit| bit + 1).collect()
    }
}

pub(super) enum WorkerEvent {
    Ready { position: String, release: SyncSender<()> },
    Playing,
    Failed { acknowledged: bool, reason: DeckFailure },
}

pub(crate) enum Advance {
    Locate { position: String, at: Samples },
    Play { position: String, at: Samples, end: Option<Samples> },
    Failed(DeckFailure),
}

enum Phase {
    Acquire,
    Aligning { position: String, at: Samples, release: Option<SyncSender<()>> },
}

pub(super) struct ActivePlayback {
    events: Receiver<WorkerEvent>,
    enabled: Arc<AtomicBool>,
    target: Option<String>,
    clock: DeckClock,
    acknowledged: bool,
    phase: Phase,
    pub(super) rehearsal: Option<Rehearsal>,
}

impl ActivePlayback {
    pub(super) fn start(device: PathBuf, target: Option<String>, clock: DeckClock, rehearsal: Option<Rehearsal>) -> crate::Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        {
            use crate::file_access::{self, check_read, check_write};
            check_read(&device).and_then(|()| check_write(&device)).map_err(crate::EngineError::Io)?;
            let scope = file_access::current();
            let (send, events) = std::sync::mpsc::sync_channel(2);
            let request = target.clone();
            let worker_rehearsal = rehearsal.clone();
            let enabled = Arc::new(AtomicBool::new(true));
            let worker_enabled = Arc::clone(&enabled);
            std::thread::Builder::new()
                .name("deck-playback".into())
                .spawn(move || {
                    file_access::confine(scope.as_ref(), || {
                        super::serial::start(&device, request.as_deref(), clock.rate, worker_rehearsal.as_ref(), &worker_enabled, &send);
                    });
                })
                .map_err(|err| crate::EngineError::Io(err.to_string()))?;
            Ok(Self { events, enabled, target, clock, acknowledged: false, phase: Phase::Acquire, rehearsal })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {
            let _ = (device, target, clock, rehearsal);
            Err(crate::EngineError::Unsupported("serial deck control is unavailable on this platform".into()))
        }
    }

    pub(super) fn advance(&mut self, clock: DeckClock, local: TransportStatus, available: bool) -> Option<Advance> {
        if clock != self.clock || !available || local.playing || local.recording {
            return Some(Advance::Failed(DeckFailure::TransportChanged));
        }
        match self.events.try_recv() {
            Ok(WorkerEvent::Ready { position, release }) => {
                self.acknowledged = true;
                let Some(at) = clock.sample_at(&position) else {
                    return Some(Advance::Failed(DeckFailure::InvalidPosition));
                };
                self.phase = Phase::Aligning { position: position.clone(), at, release: Some(release) };
                Some(Advance::Locate { position, at })
            }
            Ok(WorkerEvent::Failed { acknowledged, reason }) => {
                self.acknowledged = acknowledged;
                Some(Advance::Failed(reason))
            }
            Ok(WorkerEvent::Playing) => {
                if let Phase::Aligning { position, at, release: None } = &self.phase
                    && local.position == *at
                {
                    Some(Advance::Play { position: position.clone(), at: *at, end: self.rehearsal.as_ref().map(|plan| plan.end_at) })
                } else {
                    Some(Advance::Failed(DeckFailure::TransportChanged))
                }
            }
            Err(TryRecvError::Disconnected) => Some(Advance::Failed(DeckFailure::Link)),
            Err(TryRecvError::Empty) => self.release_when_aligned(local.position),
        }
    }

    fn release_when_aligned(&mut self, local_at: Samples) -> Option<Advance> {
        if let Phase::Aligning { at, release, .. } = &mut self.phase
            && local_at == *at
            && let Some(send) = release.take()
            && send.try_send(()).is_err()
        {
            return Some(Advance::Failed(DeckFailure::Link));
        }
        None
    }

    pub(super) fn failure(&self, reason: DeckFailure) -> DeckStatus {
        let requested = match &self.phase {
            Phase::Aligning { position, .. } => position.clone(),
            Phase::Acquire => self.target.clone().unwrap_or_default(),
        };
        DeckStatus::Failed { requested, acknowledged: self.acknowledged, reason }
    }

    pub(super) fn into_events(self) -> Receiver<WorkerEvent> {
        self.enabled.store(false, Ordering::Release);
        self.events
    }
}
