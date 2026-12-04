use super::{CommandSpec, Engine, Result, cmd, has_selection, json, tracks_required};
use serde_json::Value;
use soundcraft_model::surround_divergence::SurroundDivergence;

const ID: &str = "mix.surround_divergence";

pub(super) fn spec() -> CommandSpec {
    cmd!("mix.surround_divergence", "Set Surround Divergence", [], None, "{tracks?, front?: 0..1, rear?: 0..1, depth?: 0..1}", has_selection, run)
}

fn run(engine: &mut Engine, params: &Value) -> Result<Value> {
    let tracks = tracks_required(engine, ID, params)?;
    let read = |key| {
        params
            .get(key)
            .map(|value| {
                value
                    .as_f64()
                    .filter(|value| (0.0..=1.0).contains(value))
                    .map(|value| value as f32)
                    .ok_or_else(|| super::bad(ID, format!("{key} divergence must be between zero and one")))
            })
            .transpose()
    };
    let (front, rear, depth) = (read("front")?, read("rear")?, read("depth")?);
    let session = engine.session_mut();
    let mut updated = Vec::new();
    for track in tracks {
        if !session.track(track).is_some_and(|track| track.channels() <= 2 && !matches!(track.kind, super::TrackKind::Master | super::TrackKind::Vca))
        {
            continue;
        }
        let previous = SurroundDivergence::read(&session.edit, track);
        let value = SurroundDivergence {
            front: front.unwrap_or(previous.front),
            rear: rear.unwrap_or(previous.rear),
            depth: depth.unwrap_or(previous.depth),
        };
        value.store(&mut session.edit, track);
        updated.push(json!({"track": track, "front": value.front, "rear": value.rear, "depth": value.depth}));
    }
    Ok(json!({"tracks": updated}))
}

#[cfg(test)]
mod tests;
