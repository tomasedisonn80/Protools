//! Align a compressor's detector and program before the gain is applied.

use super::BusId;
use super::send_automation::SignalAge;
use super::strip::{BusBuf, DelayLine, MAX_LATENCY};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Program,
    Key,
}

#[derive(Default)]
pub(crate) struct KeyAlignment {
    active: Option<(BusId, Input)>,
    delay: DelayLine,
    key: Vec<Vec<f32>>,
}

impl KeyAlignment {
    pub(crate) fn clear(&mut self) {
        if self.active.take().is_some() {
            self.delay.clear();
        }
    }

    /// A program delay spends part of the return's existing alignment pad. An earlier key can
    /// be delayed without adding program latency. Unknown or already mixed ages are unusable.
    pub(crate) fn align<'a>(
        &'a mut self,
        id: BusId,
        bus: Option<&'a BusBuf>,
        program: &mut [Vec<f32>],
        frames: usize,
        budget: Option<usize>,
        program_age: SignalAge,
    ) -> (&'a [Vec<f32>], usize) {
        let Some(bus) = bus else {
            self.clear();
            return (&[], 0);
        };
        let Some((input, delay)) = alignment(budget, program_age, bus.age) else {
            self.clear();
            return (&bus.buf, 0);
        };
        let channels = match input {
            Input::Program => program.len(),
            Input::Key => bus.buf.len(),
        };
        if self.active != Some((id, input)) || self.delay.bufs.len() != channels {
            self.clear();
            self.active = Some((id, input));
        }
        self.delay.set(delay, channels);
        match input {
            Input::Program => {
                self.delay.process(program, frames);
                (&bus.buf, delay)
            }
            Input::Key => {
                self.key.resize_with(channels, Vec::new);
                for (scratch, source) in self.key.iter_mut().zip(&bus.buf) {
                    scratch.resize(source.len(), 0.0);
                    if let (Some(to), Some(from)) = (scratch.get_mut(..frames), source.get(..frames)) {
                        to.copy_from_slice(from);
                    }
                }
                self.delay.process(&mut self.key, frames);
                (&self.key, 0)
            }
        }
    }
}

fn alignment(budget: Option<usize>, program: SignalAge, key: SignalAge) -> Option<(Input, usize)> {
    let (Some(budget), SignalAge::Known(program), SignalAge::Known(key)) = (budget, program, key) else { return None };
    let delay = usize::try_from(program.abs_diff(key)).ok()?;
    if delay == 0 || delay > MAX_LATENCY {
        return None;
    }
    if program > key { Some((Input::Key, delay)) } else { (delay <= budget).then_some((Input::Program, delay)) }
}
