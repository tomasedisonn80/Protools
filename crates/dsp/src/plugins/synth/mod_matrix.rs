use crate::params::Params;

pub const MOD_SOURCES: &[&str] = &["Off", "Amp Envelope", "Filter Envelope", "LFO", "Velocity"];
pub const MOD_DESTINATIONS: &[&str] = &["Oscillator Pitch", "Filter Cutoff", "Oscillator Mix", "Amplitude"];

/// Parameter IDs in source, destination, amount order.
pub const MOD_SLOTS: [[&str; 3]; 4] = [
    ["mod_1_source", "mod_1_destination", "mod_1_amount"],
    ["mod_2_source", "mod_2_destination", "mod_2_amount"],
    ["mod_3_source", "mod_3_destination", "mod_3_amount"],
    ["mod_4_source", "mod_4_destination", "mod_4_amount"],
];

#[derive(Clone, Copy, Default)]
struct Route {
    source: usize,
    destination: usize,
    amount: f32,
}

#[derive(Default)]
pub(super) struct Matrix {
    routes: [Route; MOD_SLOTS.len()],
    len: usize,
    uses_lfo: bool,
}

impl Matrix {
    pub(super) fn update(&mut self, params: &Params, first_route: usize) {
        self.len = 0;
        self.uses_lfo = false;
        for i in 0..MOD_SLOTS.len() {
            let base = first_route + i * 3;
            let source = params.choice(base).min(MOD_SOURCES.len() - 1);
            let amount = params.v(base + 2) * 0.01;
            if source != 0 && amount != 0.0 {
                self.routes[self.len] = Route { source, destination: params.choice(base + 1).min(MOD_DESTINATIONS.len() - 1), amount };
                self.len += 1;
                self.uses_lfo |= source == 3;
            }
        }
    }

    pub(super) fn uses_lfo(&self) -> bool {
        self.uses_lfo
    }

    #[inline]
    pub(super) fn amounts(&self, amp: f32, filter: f32, lfo: f32, velocity: f32) -> [f32; 4] {
        let sources = [0.0, amp, filter, lfo, velocity];
        let mut output = [0.0; 4];
        for route in self.routes.iter().take(self.len) {
            output[route.destination] += sources[route.source] * route.amount;
        }
        output
    }
}
