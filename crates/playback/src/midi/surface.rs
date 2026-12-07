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

/// A mapped action with the input it arrived on, so several surfaces can share one queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceEvent {
    pub port: u8,
    pub channel: u8,
    pub action: SurfaceAction,
}

pub(super) struct Input {
    routes: Vec<(u8, u8)>,
    queue: VecDeque<SurfaceEvent>,
}

impl Default for Input {
    fn default() -> Self {
        Self { routes: Vec::new(), queue: VecDeque::with_capacity(CAPACITY) }
    }
}

impl Input {
    /// True when this is a mapped control message. The queue's empty state lets the caller
    /// request one UI wake for a burst.
    pub(super) fn receive(&mut self, port: u8, status: u8, key: u8, value: u8) -> Option<bool> {
        let channel = status & 0x0F;
        if !self.routes.contains(&(port, channel)) {
            return None;
        }
        let Some(action) = SurfaceAction::decode(status, key, value) else {
            return matches!((status & 0xF0, key), (0x80 | 0x90, 60 | 61)).then_some(false);
        };
        let wake = self.queue.is_empty();
        if self.queue.len() == CAPACITY {
            self.queue.pop_front();
        }
        self.queue.push_back(SurfaceEvent { port, channel, action });
        Some(wake)
    }

    pub(super) fn drain(&mut self, routes: &[(u8, u8)]) -> Vec<SurfaceEvent> {
        if self.routes != routes {
            self.queue.clear();
            self.routes = routes.to_vec();
        }
        self.queue.drain(..).collect()
    }

    pub(super) fn disconnect(&mut self, port: u8) {
        if self.routes.iter().any(|(source, _)| *source == port) {
            self.routes.clear();
            self.queue.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_surface_routes_queue_their_own_actions_without_swallowing_each_other() {
        let mut input = Input::default();
        let routes = [(2, 0), (5, 3)];
        assert!(input.receive(2, 0xB0, 16, 64).is_none(), "a route is armed by drain");
        input.drain(&routes);
        assert!(input.receive(2, 0xB0, 16, 64).is_some());
        assert!(input.receive(5, 0xB3, 17, 96).is_some());
        assert!(input.receive(5, 0xB2, 17, 96).is_none(), "a different channel is another surface");
        let events = input.drain(&routes);
        assert_eq!(
            events,
            [
                SurfaceEvent { port: 2, channel: 0, action: SurfaceAction::Fader { strip: 0, value: 64 } },
                SurfaceEvent { port: 5, channel: 3, action: SurfaceAction::Fader { strip: 1, value: 96 } },
            ]
        );
    }
}
