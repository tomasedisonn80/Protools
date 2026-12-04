use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use soundcraft_model::{
    TrackKind,
    surround_path::{Mode, SurroundPath},
};

const ID: &str = "mix.surround_path";

pub(super) fn spec() -> CommandSpec {
    cmd!(
        "mix.surround_path",
        "Set Surround Path",
        [],
        None,
        "{track?, mode?: free|interpolate|discrete, front?: -1..1, rear?: -1..1}",
        has_selection,
        edit
    )
}

fn edit(engine: &mut Engine, params: &Value) -> Result<Value> {
    let track = tracks_required(engine, ID, params)?[0];
    let session = engine.session_mut();
    if !session.track(track).is_some_and(|track| !matches!(track.kind, TrackKind::Master | TrackKind::Vca) && (1..=2).contains(&track.channels())) {
        return Err(bad(ID, "select a mono or stereo track"));
    }
    let mut path = SurroundPath::read(&session.edit, track);
    if let Some(value) = params.get("mode") {
        path.mode = value.as_str().and_then(Mode::parse).ok_or_else(|| bad(ID, "choose free, interpolate, or discrete"))?;
    }
    for (field, coordinate) in [("front", &mut path.front), ("rear", &mut path.rear)] {
        if let Some(value) = params.get(field) {
            *coordinate = value
                .as_f64()
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(-1.0, 1.0) as f32)
                .ok_or_else(|| bad(ID, format!("{field} needs a finite position")))?;
        }
    }
    path.store(&mut session.edit, track);
    Ok(json!({"track":track,"mode":path.mode.id(),"front":path.front,"rear":path.rear}))
}

#[cfg(test)]
mod tests;
