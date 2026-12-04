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
        "{track?, note, step, probability?, semitones?, pan?, velocity?}: edit probability, pitch, stereo balance, or MIDI velocity (1–127)",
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
    let probability = optional_value(p, "probability", 0..=100, "Probability must be between 0 and 100 percent.")?.map(|value| value as u8);
    let pitch_limit = i64::from(drum_pattern::MAX_STEP_PITCH);
    let semitones =
        optional_value(p, "semitones", -pitch_limit..=pitch_limit, "Pitch must be between -24 and 24 semitones.")?.map(|value| value as i8);
    let pan = optional_value(p, "pan", -100..=100, "Pan must be between -100 and 100 percent.")?.map(|value| value as i8);
    let velocity = optional_value(p, "velocity", 1..=127, "Velocity must be between 1 and 127.")?.map(|value| value as u8);
    if probability.is_none() && semitones.is_none() && pan.is_none() && velocity.is_none() {
        return Err(bad(ID, "Choose probability, semitones, pan, or velocity."));
    }
    let instrument = e
        .session()
        .track(track)
        .and_then(|track| track.instrument.as_ref())
        .filter(|instrument| drum_pattern::lanes(instrument).any(|lane| lane.note == note))
        .ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
    let previous = (
        drum_pattern::step_probability(instrument, note, step),
        drum_pattern::step_pitch(instrument, note, step),
        drum_pattern::step_pan(instrument, note, step),
        drum_pattern::step_velocity(instrument, note, step),
    );
    let wanted = (probability.unwrap_or(previous.0), semitones.unwrap_or(previous.1), pan.unwrap_or(previous.2), velocity.unwrap_or(previous.3));
    if wanted != previous
        && let Some(instrument) = e.session_mut().track_mut(track).and_then(|track| track.instrument.as_mut())
    {
        drum_pattern::set_step_probability(instrument, note, step, wanted.0);
        drum_pattern::set_step_pitch(instrument, note, step, wanted.1);
        drum_pattern::set_step_pan(instrument, note, step, wanted.2);
        drum_pattern::set_step_velocity(instrument, note, step, wanted.3);
    }
    Ok(json!({"track":track,"note":note,"step":step,"probability":wanted.0,"semitones":wanted.1,"pan":wanted.2,"velocity":wanted.3}))
}

fn optional_value(p: &Value, field: &str, range: std::ops::RangeInclusive<i64>, error: &str) -> Result<Option<i64>> {
    p.get(field).map(|value| value.as_i64().filter(|value| range.contains(value)).ok_or_else(|| bad(ID, error))).transpose()
}
