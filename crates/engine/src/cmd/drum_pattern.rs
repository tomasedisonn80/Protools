use super::{CommandSpec, bad, drum_samples::drum_track, has_selection, str_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{TrackId, drum_pattern};

const ID: &str = "mix.drum_pattern";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "mix.drum_pattern",
        "Edit Drum Step Pattern",
        [],
        None,
        "{track?, action, note?, step?, enabled?}: enable the sequencer, add or remove a note lane, or set a 1–16 step",
        has_selection,
        run
    )]
}

fn run(e: &mut Engine, p: &Value) -> Result<Value> {
    let track = drum_track(e, ID, p)?;
    match str_param(p, "action") {
        Some("enable") => {
            let enabled = flag(p)?;
            drum_pattern::set_enabled(instrument(e, track)?, enabled);
            Ok(json!({"track": track, "enabled": enabled}))
        }
        Some("add_lane") => edit_lane(e, track, p, LaneChange::Add),
        Some("remove_lane") => edit_lane(e, track, p, LaneChange::Remove),
        Some("set_step") => {
            let step = p
                .get("step")
                .and_then(Value::as_u64)
                .filter(|step| *step > 0 && *step <= u64::from(drum_pattern::STEPS))
                .ok_or_else(|| bad(ID, "Step must be between 1 and 16."))?;
            edit_lane(e, track, p, LaneChange::Step { mask: 1 << (step - 1), enabled: flag(p)? })
        }
        _ => Err(bad(ID, "Choose enable, add_lane, remove_lane, or set_step.")),
    }
}

fn flag(p: &Value) -> Result<bool> {
    p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(ID, "An enabled state is required."))
}

enum LaneChange {
    Add,
    Remove,
    Step { mask: u16, enabled: bool },
}

fn edit_lane(e: &mut Engine, track: TrackId, p: &Value, change: LaneChange) -> Result<Value> {
    let note =
        p.get("note").and_then(Value::as_u64).filter(|note| *note <= 127).ok_or_else(|| bad(ID, "MIDI note must be between 0 and 127."))? as u8;
    let existing = e
        .session()
        .track(track)
        .and_then(|track| track.instrument.as_ref())
        .into_iter()
        .flat_map(drum_pattern::lanes)
        .find(|lane| lane.note == note)
        .map(|lane| lane.steps);
    let steps = match change {
        LaneChange::Add => Some(existing.unwrap_or(0)),
        LaneChange::Remove => None,
        LaneChange::Step { mask, enabled } => {
            let steps = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            Some(if enabled { steps | mask } else { steps & !mask })
        }
    };
    if steps != existing {
        drum_pattern::set_lane(instrument(e, track)?, note, steps);
    }
    Ok(json!({"track": track, "note": note, "steps": steps}))
}

fn instrument(e: &mut Engine, id: TrackId) -> Result<&mut soundcraft_model::Insert> {
    e.session_mut().track_mut(id).and_then(|track| track.instrument.as_mut()).ok_or_else(|| bad(ID, "The selected track needs Drum Synth."))
}
