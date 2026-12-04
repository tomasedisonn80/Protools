use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use soundcraft_model::{
    AUTOMATION_SUSPENDED, AutoParam,
    AutomationLaneAccess::{Read, Write},
    Route, automation_lane_enabled,
    surround_automation::SurroundLane,
    surround_path::{Mode, SurroundPath},
};
use soundcraft_time::MAX_POSITION;

const ID: &str = "mix.surround_glide";

pub(super) fn spec() -> CommandSpec {
    cmd!("mix.surround_glide", "Write Surround Glide", [], None, "{track?, seconds: 0.05..30, x: -1..1, y: -1..1}", has_selection, run)
}

fn run(engine: &mut Engine, params: &Value) -> Result<Value> {
    let tracks = tracks_required(engine, ID, params)?;
    let [id] = tracks.as_slice() else { return Err(bad(ID, "choose one surround track")) };
    if !engine.transport.playing {
        return Err(bad(ID, "start playback before choosing a glide destination"));
    }
    let number = |name, range: std::ops::RangeInclusive<f64>| {
        params.get(name).and_then(Value::as_f64).filter(|v| range.contains(v)).ok_or_else(|| bad(ID, format!("invalid glide {name}")))
    };
    let seconds = number("seconds", 0.05..=30.0)?;
    let destination = [number("x", -1.0..=1.0)? as f32, number("y", -1.0..=1.0)? as f32];
    let start = engine.transport.position.clamp(0, MAX_POSITION);
    let session = engine.session();
    let end = start
        .checked_add(session.sample_rate.samples(seconds))
        .filter(|end| *end > start && *end <= MAX_POSITION)
        .ok_or_else(|| bad(ID, "the glide extends past the end of the supported timeline"))?;
    let track = session.track(*id).ok_or_else(|| bad(ID, "no surround track"))?;
    let output = match track.mixer.output {
        Route::Main => Some(session.main_format()),
        Route::Bus(bus) => session.bus(bus).map(|bus| bus.format),
        _ => None,
    };
    if !track.kind.is_audio_path()
        || !((1..=2).contains(&track.channels()) && output.is_some_and(|format| format.channels() > 2 && !format.is_ambisonic()))
        || SurroundPath::read(&session.edit, *id).mode != Mode::Free
    {
        return Err(bad(ID, "choose a mono or stereo track with a free surround panner"));
    }
    if session.edit.flag(AUTOMATION_SUSPENDED) || !track.mixer.automation_mode.reads() {
        return Err(bad(ID, "enable automation before writing a glide"));
    }
    let mut pan = SurroundLane::static_pan(track);
    let fields = [SurroundLane::LeftRight, SurroundLane::FrontBack];
    let mut points = Vec::with_capacity(fields.len());
    for (field, target) in fields.into_iter().zip(destination) {
        let param = AutoParam::parse(field.id()).ok_or_else(|| bad(ID, "invalid glide dimension"))?;
        let lane = track.lane(&param);
        if lane.is_some_and(|lane| !lane.enabled)
            || [Read, Write].into_iter().any(|access| !automation_lane_enabled(&session.edit, access, *id, &param))
        {
            return Err(bad(ID, "enable read and write for both surround position lanes"));
        }
        let base = *field.field(&mut pan);
        let (min, max) = field.range();
        let value_at = |at| {
            let value = lane.map_or(base, |lane| lane.value_at(at, base));
            if value.is_finite() { value.clamp(min, max) } else { base }
        };
        points.push((param, value_at(start.saturating_sub(1)), value_at(start), target));
    }
    let track = engine.session_mut().track_mut(*id).ok_or_else(|| bad(ID, "no surround track"))?;
    for (param, before, anchor, target) in points {
        let lane = track.lane_mut(&param);
        lane.clear_range(start, end.saturating_add(1));
        if start > 0 {
            lane.set_point(start - 1, before);
        }
        lane.set_point(start, anchor);
        lane.set_point(end, target);
    }
    Ok(json!({"track":id,"start":start,"end":end}))
}

#[cfg(test)]
mod tests;
