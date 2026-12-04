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
        "{track?, action, note?, step?, length?, swing?, offset_ticks?, subdivision?, direction?, seed?, enabled?}: enable the sequencer, edit steps, or set lane length, subdivision, direction, swing, or timing",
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
        Some("set_length") => {
            let length = p
                .get("length")
                .and_then(Value::as_u64)
                .filter(|length| *length > 0 && *length <= u64::from(drum_pattern::STEPS))
                .ok_or_else(|| bad(ID, "Cycle length must be between 1 and 16."))? as u8;
            edit_lane(e, track, p, LaneChange::Length(length))
        }
        Some("set_swing") => {
            let swing = p
                .get("swing")
                .and_then(Value::as_u64)
                .filter(|percent| *percent <= u64::from(drum_pattern::MAX_SWING))
                .ok_or_else(|| bad(ID, "Swing must be between 0 and 100 percent."))? as u8;
            edit_lane(e, track, p, LaneChange::Swing(swing))
        }
        Some("set_offset") => {
            let limit = i64::from(drum_pattern::MAX_OFFSET_TICKS);
            let ticks = p
                .get("offset_ticks")
                .and_then(Value::as_i64)
                .filter(|ticks| (-limit..=limit).contains(ticks))
                .ok_or_else(|| bad(ID, "Timing offset must be between -120 and 120 ticks."))? as i16;
            edit_lane(e, track, p, LaneChange::Offset(ticks))
        }
        Some("set_subdivision") => {
            let id = str_param(p, "subdivision").ok_or_else(|| bad(ID, "A musical subdivision is required."))?;
            let value = drum_pattern::DrumSubdivision::ALL
                .into_iter()
                .find(|subdivision| subdivision.id == id)
                .ok_or_else(|| bad(ID, "Choose 1/4, 1/8, 1/16, or 1/32, optionally with T for triplets."))?;
            edit_lane(e, track, p, LaneChange::Subdivision(value))
        }
        Some("set_direction") => {
            let id = str_param(p, "direction").ok_or_else(|| bad(ID, "A lane direction is required."))?;
            let direction = drum_pattern::DrumDirection::ALL
                .into_iter()
                .find(|direction| direction.id() == id)
                .ok_or_else(|| bad(ID, "Choose forward, reverse, or alternating."))?;
            edit_lane(e, track, p, LaneChange::Direction(direction))
        }
        Some("set_seed") => {
            let seed = p
                .get("seed")
                .and_then(Value::as_u64)
                .filter(|seed| *seed <= u64::from(drum_pattern::MAX_SEED))
                .ok_or_else(|| bad(ID, "Pattern seed must be between 0 and 16777215."))? as u32;
            drum_pattern::set_seed(instrument(e, track)?, seed);
            Ok(json!({"track": track, "seed": seed}))
        }
        _ => Err(bad(
            ID,
            "Choose enable, add_lane, remove_lane, set_step, set_length, set_swing, set_offset, set_subdivision, set_direction, or set_seed.",
        )),
    }
}

fn flag(p: &Value) -> Result<bool> {
    p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(ID, "An enabled state is required."))
}

enum LaneChange {
    Add,
    Remove,
    Length(u8),
    Swing(u8),
    Offset(i16),
    Subdivision(drum_pattern::DrumSubdivision),
    Direction(drum_pattern::DrumDirection),
    Step { mask: u16, enabled: bool },
}

fn edit_lane(e: &mut Engine, track: TrackId, p: &Value, change: LaneChange) -> Result<Value> {
    let note =
        p.get("note").and_then(Value::as_u64).filter(|note| *note <= 127).ok_or_else(|| bad(ID, "MIDI note must be between 0 and 127."))? as u8;
    let existing =
        e.session().track(track).and_then(|track| track.instrument.as_ref()).into_iter().flat_map(drum_pattern::lanes).find(|lane| lane.note == note);
    let lane = match change {
        LaneChange::Add => Some(existing.unwrap_or(drum_pattern::DrumPatternLane {
            note,
            steps: 0,
            length: drum_pattern::STEPS,
            swing: 0,
            offset_ticks: 0,
            subdivision: drum_pattern::DrumSubdivision::SIXTEENTH,
            direction: drum_pattern::DrumDirection::Forward,
        })),
        LaneChange::Remove => None,
        LaneChange::Step { mask, enabled } => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.steps = if enabled { lane.steps | mask } else { lane.steps & !mask };
            Some(lane)
        }
        LaneChange::Swing(swing) => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.swing = swing;
            Some(lane)
        }
        LaneChange::Offset(offset_ticks) => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.offset_ticks = offset_ticks;
            Some(lane)
        }
        LaneChange::Subdivision(subdivision) => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.subdivision = subdivision;
            Some(lane)
        }
        LaneChange::Direction(direction) => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.direction = direction;
            Some(lane)
        }
        LaneChange::Length(length) => {
            let mut lane = existing.ok_or_else(|| bad(ID, "Add this note as a pattern lane first."))?;
            lane.length = length;
            Some(lane)
        }
    };
    if lane != existing {
        drum_pattern::set_lane(instrument(e, track)?, note, lane);
    }
    Ok(
        json!({"track": track, "note": note, "steps": lane.map(|lane| lane.steps), "length": lane.map(|lane| lane.length), "swing": lane.map(|lane| lane.swing), "offset_ticks": lane.map(|lane| lane.offset_ticks), "subdivision": lane.map(|lane| lane.subdivision.id), "direction": lane.map(|lane| lane.direction.id())}),
    )
}

fn instrument(e: &mut Engine, id: TrackId) -> Result<&mut soundcraft_model::Insert> {
    e.session_mut().track_mut(id).and_then(|track| track.instrument.as_mut()).ok_or_else(|| bad(ID, "The selected track needs Drum Synth."))
}
