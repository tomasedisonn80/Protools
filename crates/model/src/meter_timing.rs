//! Session options for bus and hardware-input meter presentation timing.
use crate::EditState;

const BUS: &str = "meter.align_busses";
const INPUT: &str = "meter.align_inputs";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeterTiming {
    pub busses: bool,
    pub inputs: bool,
}

impl MeterTiming {
    pub fn of(edit: &EditState) -> Self {
        Self { busses: edit.flag(BUS), inputs: edit.flag(INPUT) }
    }

    pub fn store(self, edit: &mut EditState) {
        edit.set_flag(BUS, self.busses);
        edit.set_flag(INPUT, self.inputs);
    }
}
