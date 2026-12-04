use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use soundcraft_model::{
    TrackKind,
    object_presentation::{HeadphoneRender, ObjectPresentation, SpeakerZone, is_object},
};

const ID: &str = "mix.object_presentation";

pub(super) fn spec() -> CommandSpec {
    cmd!(
        "mix.object_presentation",
        "Set Object Presentation",
        [],
        None,
        "{track?, zone?: all|front|rear|overhead, extent?: 0..1, headphone?: {bypass, direct_to_reverberant_db: -130..130}|null}",
        has_selection,
        edit
    )
}

fn edit(engine: &mut Engine, params: &Value) -> Result<Value> {
    let track = tracks_required(engine, ID, params)?[0];
    let session = engine.session_mut();
    if !is_object(&session.edit, track) || session.track(track).is_none_or(|track| matches!(track.kind, TrackKind::Master | TrackKind::Vca)) {
        return Err(bad(ID, "select a track assigned as an object"));
    }
    let mut settings = ObjectPresentation::read(&session.edit, track);
    if let Some(value) = params.get("zone") {
        settings.zone = value.as_str().and_then(SpeakerZone::parse).ok_or_else(|| bad(ID, "choose all, front, rear, or overhead"))?;
    }
    if let Some(value) = params.get("extent") {
        settings.extent =
            value.as_f64().filter(|value| value.is_finite()).ok_or_else(|| bad(ID, "extent must be a finite number"))?.clamp(0.0, 1.0) as f32;
    }
    let mut headphone = HeadphoneRender::read(&session.edit, track);
    if let Some(value) = params.get("headphone") {
        headphone = serde_json::from_value::<Option<HeadphoneRender>>(value.clone())
            .map_err(|_| bad(ID, "choose a headphone bypass and a direct-to-reverberant ratio in dB"))?;
        if headphone.is_some_and(|headphone| !HeadphoneRender::DRR.contains(&headphone.direct_to_reverberant_db)) {
            return Err(bad(ID, "the headphone direct-to-reverberant ratio must be between -130 and 130 dB"));
        }
        HeadphoneRender::store(&mut session.edit, track, headphone);
    }
    settings.store(&mut session.edit, track);
    Ok(json!({"track":track, "zone":settings.zone.id(), "extent":settings.extent, "headphone":headphone}))
}

#[cfg(test)]
mod tests;
