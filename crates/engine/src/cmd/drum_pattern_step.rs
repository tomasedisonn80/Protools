use super::{CommandSpec, bad, drum_samples::drum_track, has_selection};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::drum_pattern;

const ID: &str = "mix.drum_pattern_step";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "mix.drum_pattern_step",
        "Edit Drum Step Settings",
        [],
        None,
        "{track?, note, step, probability}: set an existing lane step's 0–100 percent hit probability",
        has_selection,
        run
    )]
}

fn run(e: &mut Engine, p: &Value) -> Result<Value> {
    let track = drum_track(e, ID, p)?;
    let note =
        p.get("note").and_then(Value::as_u64).filter(|note| *note <= 127).ok_or_else(|| bad(ID, "MIDI note must be between 0 and 127."))? as u8;
    let step = p
        .get("step")
        .and_then(Value::as_u64)
        .filter(|step| *step > 0 && *step <= u64::from(drum_pattern::STEPS))
        .ok_or_else(|| bad(ID, "Step must be between 1 and 16."))? as u8;
    let probability = p
        .get("probability")
        .and_then(Value::as_u64)
        .filter(|percent| *percent <= 100)
        .ok_or_else(|| bad(ID, "Probability must be between 0 and 100 percent."))? as u8;
    let instrument = e
        .session()
        .track(track)
        .and_then(|track| track.instrument.as_ref())
        .filter(|instrument| drum_pattern::lanes(instrument).any(|lane| lane.note == note))
        .ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
    if probability != drum_pattern::step_probability(instrument, note, step)
        && let Some(instrument) = e.session_mut().track_mut(track).and_then(|track| track.instrument.as_mut())
    {
        drum_pattern::set_step_probability(instrument, note, step, probability);
    }
    Ok(json!({"track":track,"note":note,"step":step,"probability":probability}))
}
