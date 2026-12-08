//! A physical insert writes the pre-insert block to a dedicated output and replaces it with capture.
use soundcraft_model::{Session, Track, TrackId, hardware_insert as model};

#[derive(Clone, Copy)]
pub(super) struct Binding {
    pub(super) slot: usize,
    ports: model::Ports,
    width: usize,
}

pub(super) fn bindings(session: &Session, device_outputs: usize) -> Vec<(TrackId, Binding)> {
    let mut ready = Vec::<(TrackId, Binding)>::new();
    for track in &session.tracks {
        if track.frozen || track.inactive {
            continue;
        }
        let Some(width) = model::width(track) else { continue };
        let Some((slot, ports)) = live_slot(track) else { continue };
        if !ports.in_bounds(width) || ports.send.saturating_add(width) > device_outputs || model::output_reserved(session, ports, width) {
            continue;
        }
        if ready.iter().any(|(_, other)| {
            model::overlaps((ports.send, width), (other.ports.send, other.width))
                || model::overlaps((ports.input, width), (other.ports.input, other.width))
        }) {
            continue;
        }
        ready.push((track.id, Binding { slot, ports, width }));
    }
    ready
}

fn live_slot(track: &Track) -> Option<(usize, model::Ports)> {
    let mut slots = track.mixer.inserts.iter().enumerate().filter_map(|(index, insert)| {
        let insert = insert.as_ref().filter(|insert| insert.active && !insert.bypass)?;
        Some((index, model::Ports::of(insert)?))
    });
    let assigned = slots.next()?;
    slots.next().is_none().then_some(assigned)
}

#[derive(Default)]
pub(super) struct Slot {
    binding: Option<Binding>,
    send: Vec<Vec<f32>>,
    ready: bool,
    emitted: bool,
}

impl Slot {
    pub(super) fn sync(&mut self, binding: Option<Binding>, block: usize) {
        self.binding = binding;
        self.ready = false;
        self.emitted = false;
        let width = binding.map_or(0, |b| b.width);
        self.send.resize_with(width, || vec![0.0; block]);
        for channel in &mut self.send {
            channel.resize(block, 0.0);
        }
    }

    pub(super) fn begin(&mut self, capture: usize) {
        self.emitted = false;
        self.ready = self.binding.is_some_and(|binding| binding.ports.input + binding.width <= capture);
    }

    pub(super) fn ready(&self, index: usize, width: usize) -> bool {
        self.ready && self.binding.is_some_and(|binding| binding.slot == index && binding.width == width)
    }

    pub(super) fn latency(&self, index: usize, width: usize) -> usize {
        self.binding.filter(|_| self.ready(index, width)).map_or(0, |binding| binding.ports.latency)
    }

    pub(super) fn exchange(&mut self, signal: &mut [Vec<f32>], input: &[Vec<f32>], frames: usize) {
        let Some(binding) = self.binding else { return };
        for (i, (source, send)) in signal.iter_mut().zip(&mut self.send).enumerate() {
            for (index, (out, sample)) in send.iter_mut().zip(source.iter_mut()).take(frames).enumerate() {
                let wet = input[binding.ports.input + i].get(index).copied().unwrap_or_default();
                *out = if sample.is_finite() { *sample } else { 0.0 };
                *sample = if wet.is_finite() { wet } else { 0.0 };
            }
        }
        self.emitted = true;
    }

    pub(super) fn output(&self) -> Option<(usize, &[Vec<f32>])> {
        let binding = self.binding.filter(|_| self.emitted)?;
        Some((binding.ports.send, &self.send))
    }
}

pub(super) fn output_width(bindings: &[(TrackId, Binding)]) -> usize {
    bindings.iter().map(|(_, b)| b.ports.send + b.width).max().unwrap_or(0)
}
