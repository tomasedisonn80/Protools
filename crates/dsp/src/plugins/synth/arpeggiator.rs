//! A bounded held-key scheduler for the subtractive instrument.

use crate::{Transport, util::MUSICAL_QUARTERS};

pub const ARP_ORDERS: &[&str] = &["Up", "Down", "As Played"];
const KEYS: usize = 128;
const EDGE: f64 = 1.0e-9;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Key {
    pub channel: u8,
    pub note: u8,
    pub velocity: u8,
    age: u64,
}

impl Key {
    fn matches(self, channel: u8, note: u8) -> bool {
        self.channel == channel && self.note == note
    }
}

/// Voice events for one audio frame. End an old gate before starting its replacement.
#[derive(Default)]
pub(super) struct Step {
    pub off: Option<Key>,
    pub on: Option<Key>,
}

pub(super) struct Arpeggiator {
    pub enabled: bool,
    keys: [Key; KEYS],
    len: usize,
    order: usize,
    age: u64,
    step: usize,
    gate: f64,
    quarters: f64,
    tempo: f64,
    increment: f64,
    phase: f64,
    start: bool,
    active: Option<Key>,
    last: Option<Key>,
    release_active: bool,
}

impl Arpeggiator {
    pub fn new() -> Self {
        Self {
            enabled: false,
            keys: [Key::default(); KEYS],
            len: 0,
            order: 0,
            age: 0,
            step: 0,
            gate: 0.5,
            quarters: 0.5,
            tempo: 120.0,
            increment: 0.0,
            phase: 0.0,
            start: true,
            active: None,
            last: None,
            release_active: false,
        }
    }

    pub fn configure(&mut self, enabled: bool, order: usize, division: usize, gate: f32, rate: f32) -> bool {
        let changed = self.enabled != enabled;
        self.enabled = enabled;
        if changed {
            self.reset();
        }
        if self.order != order {
            self.order = order;
            self.sort_keys();
        }
        self.quarters = MUSICAL_QUARTERS.get(division).copied().unwrap_or(0.5);
        self.gate = f64::from(gate) / 100.0;
        self.update_rate(rate);
        changed
    }

    pub fn transport(&mut self, transport: &Transport, rate: f32) {
        if transport.tempo.is_finite() && transport.tempo > 0.0 {
            self.tempo = transport.tempo.min(1_000.0);
        }
        self.update_rate(rate);
    }

    fn update_rate(&mut self, rate: f32) {
        self.increment = self.tempo / (60.0 * self.quarters * f64::from(rate));
    }

    pub fn reset(&mut self) {
        self.len = 0;
        self.age = 0;
        self.step = 0;
        self.phase = 0.0;
        self.start = true;
        self.active = None;
        self.last = None;
        self.release_active = false;
    }

    pub fn receive(&mut self, channel: u8, note: u8, velocity: u8) {
        let known = self.keys[..self.len].iter().position(|key| key.matches(channel, note));
        if velocity == 0 {
            if let Some(index) = known {
                self.remove(index);
            }
        } else if let Some(index) = known {
            self.keys[index].velocity = velocity;
        } else if self.len < KEYS {
            self.age = self.age.saturating_add(1);
            self.keys[self.len] = Key { channel, note, velocity, age: self.age };
            self.len += 1;
            self.sort_keys();
        }
    }

    pub fn release_channel(&mut self, channel: u8) {
        if channel == 0 {
            self.reset();
            return;
        }
        let mut write = 0;
        for read in 0..self.len {
            if self.keys[read].channel != channel {
                self.keys[write] = self.keys[read];
                write += 1;
            }
        }
        self.len = write;
        self.release_active |= self.active.is_some_and(|key| key.channel == channel);
    }

    fn sort_keys(&mut self) {
        let keys = &mut self.keys[..self.len];
        match self.order {
            1 => keys.sort_unstable_by_key(|key| (u8::MAX - key.note, key.age)),
            2 => keys.sort_unstable_by_key(|key| (0, key.age)),
            _ => keys.sort_unstable_by_key(|key| (key.note, key.age)),
        }
        if let Some(last) = self.last
            && let Some(index) = keys.iter().position(|key| key.matches(last.channel, last.note))
        {
            self.step = (index + 1) % self.len;
        }
    }

    fn remove(&mut self, index: usize) {
        let key = self.keys[index];
        self.release_active |= self.active.is_some_and(|active| active.matches(key.channel, key.note));
        self.keys.copy_within(index + 1..self.len, index);
        self.len -= 1;
        self.step = self.step.saturating_sub(usize::from(index < self.step));
    }

    pub fn advance(&mut self) -> Step {
        if self.len == 0 {
            if self.start {
                return Step::default();
            }
            let off = self.active.take();
            self.reset();
            return Step { off, on: None };
        }
        let mut result = Step::default();
        if std::mem::take(&mut self.release_active) {
            result.off = self.active.take();
        }
        if self.start || self.phase + EDGE >= 1.0 {
            self.phase = if self.start { 0.0 } else { (self.phase - 1.0).max(0.0) };
            result.off = result.off.or_else(|| self.active.take());
            let current = self.step % self.len;
            let note = self.keys[current];
            self.active = Some(note);
            self.last = Some(note);
            result.on = Some(note);
            self.step = (current + 1) % self.len;
            self.start = false;
        } else if self.phase + EDGE >= self.gate {
            result.off = result.off.or_else(|| self.active.take());
        }
        self.phase += self.increment;
        result
    }
}
