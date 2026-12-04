use super::{CommandSpec, Engine, Result, Value, bad, cmd, json};
use crate::cmd::has_tracks;
use soundcraft_model::{
    AUTOMATION_SUSPENDED, AutoParam,
    AutomationLaneAccess::Write,
    Route, automation_lane_enabled, object_presentation,
    renderer_inputs::{self, PositionUpdate},
    surround_automation::SurroundLane,
};
use soundcraft_time::MAX_POSITION;

const ID: &str = "automation.record_renderer_motion";

pub(super) fn spec() -> CommandSpec {
    cmd!(
        "automation.record_renderer_motion",
        "Record Renderer Motion",
        [],
        None,
        "{positions: [{address, sample, position: [x,y,z]}]}",
        has_tracks,
        run
    )
}

fn run(engine: &mut Engine, args: &Value) -> Result<Value> {
    let session = engine.session();
    if !engine.transport.playing || session.edit.flag(AUTOMATION_SUSPENDED) {
        return Err(bad(ID, "start playback with automation enabled before recording renderer motion"));
    }
    let rows = args
        .get("positions")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= 256)
        .ok_or_else(|| bad(ID, "supply one to 256 renderer position updates"))?;
    let updates: Vec<PositionUpdate> =
        rows.iter().cloned().map(serde_json::from_value).collect::<std::result::Result<_, _>>().map_err(|error| bad(ID, error.to_string()))?;
    let fields = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height];
    let params: Vec<_> = fields.iter().filter_map(|field| AutoParam::parse(field.id())).collect();

    let mut pending = Vec::new();
    for update in updates {
        if !(0..=MAX_POSITION).contains(&update.sample)
            || update.position.into_iter().zip(fields).any(|(value, field)| {
                let (min, max) = field.range();
                !(min..=max).contains(&value)
            })
        {
            return Err(bad(ID, "invalid renderer point time or normalized coordinates"));
        }
        let Some((_, bus)) = renderer_inputs::inputs(session).find(|(address, _)| *address > 0 && *address == update.address) else { continue };
        let mut tracks =
            session.tracks.iter().filter(|track| track.mixer.output == Route::Bus(bus.id) && object_presentation::is_object(&session.edit, track.id));
        let Some(track) = tracks.next().filter(|track| !track.inactive) else { continue };
        if tracks.next().is_some() {
            continue;
        }
        for (param, value) in params.iter().zip(update.position) {
            if automation_lane_enabled(&session.edit, Write, track.id, param) {
                pending.push((track.id, param.clone(), update.sample, value));
            }
        }
    }
    let count = pending.len();
    for (track, param, sample, value) in pending {
        if let Some(track) = engine.session_mut().track_mut(track) {
            track.lane_mut(&param).set_point(sample, value);
        }
    }
    Ok(json!({"points":count}))
}

#[cfg(test)]
mod tests;
