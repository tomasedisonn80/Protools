use crate::{Transport, util::Lfo};

pub const LFO_MODES: &[&str] = &["Free Rate", "Tempo Sync"];
pub const LFO_DIVISIONS: &[&str] = &["1/1", "1/2", "1/4", "1/8", "1/8 triplet", "1/16", "1/16 triplet"];
pub const LFO_RESTART: &[&str] = &["Free Running", "Per Note"];

/// A cycle's duration in quarter notes for each musical subdivision offered in the editor.
pub(super) const QUARTERS: [f64; 7] = [4.0, 2.0, 1.0, 0.5, 1.0 / 3.0, 0.25, 1.0 / 6.0];

pub(super) struct ModLfo {
    clock: Lfo,
    hz: f32,
    quarters: Option<f64>,
    tempo: f64,
    increment: f32,
    phase: f32,
    per_note: bool,
}

impl ModLfo {
    pub(super) fn new() -> Self {
        Self { clock: Lfo::new(), hz: 1.0, quarters: None, tempo: 120.0, increment: 0.0, phase: 0.0, per_note: false }
    }

    pub(super) fn configure(&mut self, hz: f32, division: Option<usize>, per_note: bool, degrees: f32, rate: f32) {
        self.hz = hz;
        self.quarters = division.and_then(|index| QUARTERS.get(index).copied());
        self.phase = degrees / 360.0;
        self.per_note = per_note;
        self.update_rate(rate);
    }

    fn update_rate(&mut self, rate: f32) {
        let hz = self.quarters.map_or(self.hz, |quarters| (self.tempo / (60.0 * quarters)) as f32);
        self.increment = hz / rate;
    }

    pub(super) fn transport(&mut self, transport: &Transport, rate: f32) {
        if transport.tempo.is_finite() && transport.tempo > 0.0 {
            self.tempo = transport.tempo.min(1_000.0);
        }
        if let Some(quarters) = self.quarters {
            self.update_rate(rate);
            if transport.playing && transport.quarters.is_finite() {
                self.clock.set_phase((transport.quarters / quarters).rem_euclid(1.0) as f32);
            }
        }
    }

    pub(super) fn reset(&mut self) {
        self.clock.reset();
    }

    pub(super) fn free_sample(&mut self, audible: bool) -> f32 {
        let phase = self.clock.tick(self.increment);
        if audible && !self.per_note {
            let start = if self.quarters.is_some() { phase - self.increment } else { phase };
            Lfo::sin_at(start + self.phase)
        } else {
            0.0
        }
    }

    pub(super) fn voice_sample(&self, oscillator: &mut Lfo, free: f32, audible: bool) -> f32 {
        if !self.per_note {
            return free;
        }
        let phase = oscillator.tick(self.increment);
        if audible { Lfo::sin_at(phase - self.increment + self.phase) } else { 0.0 }
    }
}
