use std::collections::VecDeque;

/// The documented MIDI 1.0 control-surface map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceAction {
    Fader { strip: u8, value: u8 },
    Parameter { cc: u8, value: u8 },
    Play,
    Stop,
}

impl SurfaceAction {
    fn decode(status: u8, key: u8, value: u8) -> Option<Self> {
        match (status & 0xF0, key, value) {
            (0xB0, 16..=23, value) => Some(Self::Fader { strip: key - 16, value }),
            (0xB0, 24..=31, value) => Some(Self::Parameter { cc: key, value }),
            (0x90, 60, 1..=127) => Some(Self::Play),
            (0x90, 61, 1..=127) => Some(Self::Stop),
            _ => None,
        }
    }
}

const CAPACITY: usize = 128;

pub(super) struct Input {
    route: Option<(u8, u8)>,
    queue: VecDeque<SurfaceAction>,
}

impl Default for Input {
    fn default() -> Self {
        Self { route: None, queue: VecDeque::with_capacity(CAPACITY) }
    }
}

impl Input {
    /// True when this is a mapped control message. The queue's empty state lets the caller
    /// request one UI wake for a burst.
    pub(super) fn receive(&mut self, port: u8, status: u8, key: u8, value: u8) -> Option<bool> {
        if self.route != Some((port, status & 0x0F)) {
            return None;
        }
        let Some(action) = SurfaceAction::decode(status, key, value) else {
            return matches!((status & 0xF0, key), (0x80 | 0x90, 60 | 61)).then_some(false);
        };
        let wake = self.queue.is_empty();
        if self.queue.len() == CAPACITY {
            self.queue.pop_front();
        }
        self.queue.push_back(action);
        Some(wake)
    }

    pub(super) fn drain(&mut self, route: Option<(u8, u8)>) -> Vec<SurfaceAction> {
        if self.route != route {
            self.queue.clear();
            self.route = route;
        }
        self.queue.drain(..).collect()
    }

    pub(super) fn disconnect(&mut self, port: u8) {
        if self.route.is_some_and(|(source, _)| source == port) {
            self.route = None;
            self.queue.clear();
        }
    }
}
