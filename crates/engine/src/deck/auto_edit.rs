use super::DeckClock;
use serde::Serialize;
use soundcraft_time::{Range, Samples};

pub(super) enum AutoEditMessage {
    In(String),
    Out(String),
    Perform,
}

impl AutoEditMessage {
    pub(super) fn parse(line: &str) -> Option<Self> {
        if line == "PERFORM" {
            return Some(Self::Perform);
        }
        let (command, label) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "IN" => Some(Self::In(label.to_owned())),
            "OUT" => Some(Self::Out(label.to_owned())),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoEditStatus {
    Waiting,
    MarkedIn,
    Ready,
    Invalid,
    Queued,
}

struct Marks {
    clock: DeckClock,
    start: Samples,
    end: Option<Samples>,
}

pub(super) struct AutoEdit {
    marks: Option<Marks>,
    pub(super) status: AutoEditStatus,
}

impl Default for AutoEdit {
    fn default() -> Self {
        Self { marks: None, status: AutoEditStatus::Waiting }
    }
}

impl AutoEdit {
    pub(super) fn discard(&mut self) {
        self.marks = None;
        if matches!(self.status, AutoEditStatus::MarkedIn | AutoEditStatus::Ready) {
            self.status = AutoEditStatus::Waiting;
        }
    }

    pub(super) fn receive(&mut self, message: AutoEditMessage, clock: DeckClock) -> Option<Range> {
        match message {
            AutoEditMessage::In(label) => {
                self.marks = clock.remote_sample_at(&label).map(|start| Marks { clock, start, end: None });
                self.status = if self.marks.is_some() { AutoEditStatus::MarkedIn } else { AutoEditStatus::Invalid };
            }
            AutoEditMessage::Out(label) => {
                self.marks = self.marks.take().filter(|marks| marks.clock == clock).and_then(|mut marks| {
                    let end = clock.remote_sample_at(&label).filter(|&end| end > marks.start)?;
                    marks.end = Some(end);
                    Some(marks)
                });
                self.status = if self.marks.is_some() { AutoEditStatus::Ready } else { AutoEditStatus::Invalid };
            }
            AutoEditMessage::Perform => {
                let range = self.marks.take().filter(|marks| marks.clock == clock).and_then(|marks| Some(Range::new(marks.start, marks.end?)));
                self.status = if range.is_some() { AutoEditStatus::Queued } else { AutoEditStatus::Invalid };
                return range;
            }
        }
        None
    }
}
