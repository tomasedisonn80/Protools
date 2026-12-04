use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use soundcraft_model::{
    AUTOMATION_SUSPENDED, AutoParam, AutomationLane,
    AutomationLaneAccess::{Read, Write},
    AutomationPoint, Route, SurroundPan, automation_lane_enabled, automation_lane_flag,
    surround_automation::SurroundLane,
    surround_height::HeightMode,
};
use soundcraft_time::{MAX_POSITION, Samples};
use std::collections::BTreeSet;

const COMMAND: &str = "mix.commit_surround_height";

pub(super) fn spec() -> CommandSpec {
    cmd!("mix.commit_surround_height", "Commit Surround Height Automation", [], None, "{track?}", has_selection, run)
}

fn run(engine: &mut Engine, params: &Value) -> Result<Value> {
    let tracks = tracks_required(engine, COMMAND, params)?;
    let [id] = tracks.as_slice() else { return Err(bad(COMMAND, "choose one surround track")) };
    let session = engine.session();
    let track = session.track(*id).ok_or_else(|| bad(COMMAND, "no surround track"))?;
    let format = match track.mixer.output {
        Route::Main => Some(session.main_format()),
        Route::Bus(bus) => session.bus(bus).map(|bus| bus.format),
        _ => None,
    };
    let mode = HeightMode::read(&session.edit, *id);
    if mode == HeightMode::Manual || !(1..=2).contains(&track.channels()) || !format.is_some_and(|format| format.has_height()) {
        return Err(bad(COMMAND, "choose a mono or stereo track using automatic height on a height-capable output"));
    }
    if session.edit.flag(AUTOMATION_SUSPENDED) || !track.mixer.automation_mode.reads() {
        return Err(bad(COMMAND, "enable track automation before committing height"));
    }
    let param = |lane: SurroundLane| AutoParam::parse(lane.id()).ok_or_else(|| bad(COMMAND, "unknown surround automation dimension"));
    let horizontal = |axis| -> Result<Option<&AutomationLane>> {
        let param = param(axis)?;
        Ok(track.lane(&param).filter(|lane| lane.enabled && !lane.points.is_empty() && automation_lane_enabled(&session.edit, Read, *id, &param)))
    };
    let (x, y) = (horizontal(SurroundLane::LeftRight)?, horizontal(SurroundLane::FrontBack)?);
    if x.is_none() && y.is_none() {
        return Err(bad(COMMAND, "draw readable horizontal surround automation first"));
    }
    let height = param(SurroundLane::Height)?;
    if !automation_lane_enabled(&session.edit, Write, *id, &height) {
        return Err(bad(COMMAND, "enable writing for the surround height lane"));
    }
    let points = derive_height(mode, SurroundLane::static_pan(track), x, y);
    let count = points.len();
    let session = engine.session_mut();
    let track = session.track_mut(*id).ok_or_else(|| bad(COMMAND, "no surround track"))?;
    let lane = track.lane_mut(&height);
    lane.enabled = true;
    lane.points = points;
    HeightMode::Manual.store(&mut session.edit, *id);
    session.edit.set_flag(&automation_lane_flag(Read, *id, &height), false);
    Ok(json!({"track":id,"points":count}))
}

fn derive_height(mode: HeightMode, pan: SurroundPan, x: Option<&AutomationLane>, y: Option<&AutomationLane>) -> Vec<AutomationPoint> {
    let mut source_times = BTreeSet::from([0]);
    source_times.extend([x, y].into_iter().flatten().flat_map(|lane| lane.points.iter().map(|point| point.at.clamp(0, MAX_POSITION))));
    let source_times: Vec<_> = source_times.into_iter().collect();
    let coord = |lane: Option<&AutomationLane>, default, at| {
        let v = lane.map_or(default, |lane| lane.value_at(at, default));
        if v.is_finite() { v } else { default }
    };
    let coords = |at| [coord(x, pan.x, at), coord(y, pan.y, at)];
    let changes = |at| {
        let [x, y] = coords(at).map(f64::from);
        // Saturation changes a slope at a room boundary. Edge mode also changes slope
        // whenever the dominant horizontal coordinate switches sign or axis.
        [y - 1.0, y + 1.0, x - 1.0, x + 1.0, x - y, x + y]
    };
    let mut times = BTreeSet::from_iter(source_times.iter().copied());
    let relevant = if mode == HeightMode::FrontRises { 2 } else { 6 };
    for segment in source_times.windows(2) {
        let (a, b) = (segment[0], segment[1]);
        for (start, end) in changes(a).into_iter().zip(changes(b)).take(relevant) {
            if start.is_sign_positive() == end.is_sign_positive() || start == 0.0 || end == 0.0 {
                continue;
            }
            let crossing = (b - a) as f64 * (start / (start - end));
            for sample in [crossing.floor() as Samples, crossing.ceil() as Samples] {
                times.insert(a.saturating_add(sample).clamp(a, b));
            }
        }
    }
    times
        .into_iter()
        .map(|at| {
            let [x, y] = coords(at).map(|value| value.clamp(-1.0, 1.0));
            AutomationPoint { at, value: mode.elevation(SurroundPan { x, y, ..pan }) }
        })
        .collect()
}

#[cfg(test)]
mod tests;
