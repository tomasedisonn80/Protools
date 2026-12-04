//! Fixed-capacity last-note priority and semitone-linear glide for the sampler voice.

pub(super) struct HeldNotes {
    notes: [u8; 128],
    len: usize,
}

impl HeldNotes {
    pub(super) const fn new() -> Self {
        Self { notes: [0; 128], len: 0 }
    }

    pub(super) fn press(&mut self, note: u8) {
        self.release(note);
        if let Some(next) = self.notes.get_mut(self.len) {
            *next = note;
            self.len += 1;
        }
    }

    pub(super) fn release(&mut self, note: u8) {
        if let Some(index) = self.notes[..self.len].iter().position(|&held| held == note) {
            self.notes.copy_within(index + 1..self.len, index);
            self.len -= 1;
        }
    }

    pub(super) fn last(&self) -> Option<u8> {
        self.notes[..self.len].last().copied()
    }

    pub(super) fn clear(&mut self) {
        self.len = 0;
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Glide {
    target: f64,
    ratio: f64,
    remaining: usize,
}

impl Glide {
    pub(super) fn new(step: f64, target: f64, frames: usize) -> Option<Self> {
        if frames == 0 || step == target {
            return None;
        }
        Some(Self { target, ratio: (target / step).powf(1.0 / frames as f64), remaining: frames })
    }

    /// Move a fixed number of semitones per output frame, including a precise endpoint.
    pub(super) fn advance(glide: &mut Option<Self>, step: &mut f64) {
        let Some(active) = glide.as_mut() else { return };
        active.remaining -= 1;
        if active.remaining == 0 {
            *step = active.target;
            *glide = None;
        } else {
            *step *= active.ratio;
        }
    }
}
