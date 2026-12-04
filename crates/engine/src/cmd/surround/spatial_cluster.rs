use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use soundcraft_model::TrackKind;
use soundcraft_model::spatial_cluster::{Orbit, SpatialCluster, world_range};

const ID: &str = "mix.spatial_cluster";

pub(super) fn spec() -> CommandSpec {
    cmd!(
        "mix.spatial_cluster",
        "Edit Spatial Cluster",
        [],
        None,
        "{track?, enabled?, anchor?: {x?, y?, z?}, angle?: degrees, orbit?: stationary|quarter|bar, scale?: {x?, y?, z?}, channel?: zero-based, linked?, position?: {x?, y?, z?}}",
        has_selection,
        edit
    )
}

fn edit(engine: &mut Engine, params: &Value) -> Result<Value> {
    let track = tracks_required(engine, ID, params)?[0];
    let session = engine.session_mut();
    let format = session
        .track(track)
        .filter(|track| !matches!(track.kind, TrackKind::Master | TrackKind::Vca) && SpatialCluster::supports(track.format))
        .map(|track| track.format)
        .ok_or_else(|| bad(ID, "select a multichannel track with a speaker layout"))?;
    let mut cluster = SpatialCluster::read(&session.edit, track, format);
    if let Some(enabled) = optional_bool(params, "enabled")? {
        cluster.enabled = enabled;
    }
    if let Some(angle) = params.get("angle") {
        cluster.angle = finite(angle, "angle", -180.0, 180.0)?;
    }
    if let Some(orbit) = params.get("orbit") {
        cluster.orbit = Orbit::CHOICES
            .into_iter()
            .find(|choice| Some(choice.id()) == orbit.as_str())
            .ok_or_else(|| bad(ID, "orbit requires stationary, quarter, or bar"))?;
    }
    update_axes(params.get("anchor"), "anchor", &mut cluster.anchor, world_range)?;
    update_axes(params.get("scale"), "scale", &mut cluster.scale, |_| (0.125, 4.0))?;
    if let Some(channel) = params.get("channel") {
        let channel = channel
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| format.speakers().get(index).is_some_and(|speaker| !speaker.is_lfe()))
            .ok_or_else(|| bad(ID, "channel requires a valid full-range input speaker index"))?;
        if let Some(linked) = optional_bool(params, "linked")? {
            cluster.set_linked(channel, linked);
        }
        let item = &mut cluster.channels[channel];
        let linked = item.linked;
        update_axes(params.get("position"), "position", &mut item.position, |axis| if linked { (-16.0, 16.0) } else { world_range(axis) })?;
    } else if params.get("position").is_some() || params.get("linked").is_some() {
        return Err(bad(ID, "editing an individual speaker requires a channel index"));
    }
    cluster.store(&mut session.edit, track, format);
    let positions: Vec<_> = (0..format.channels()).map(|index| cluster.position(index)).collect();
    Ok(
        json!({"track": track, "enabled": cluster.enabled, "anchor": cluster.anchor, "angle": cluster.angle, "orbit":cluster.orbit.id(), "scale": cluster.scale, "positions":positions}),
    )
}

fn optional_bool(params: &Value, key: &str) -> Result<Option<bool>> {
    params.get(key).map(|value| value.as_bool().ok_or_else(|| bad(ID, format!("{key} must be true or false")))).transpose()
}

fn finite(value: &Value, label: &str, lo: f32, hi: f32) -> Result<f32> {
    value
        .as_f64()
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(f64::from(lo), f64::from(hi)) as f32)
        .ok_or_else(|| bad(ID, format!("{label} must be a finite number")))
}

fn update_axes(input: Option<&Value>, label: &str, position: &mut [f32; 3], range: impl Fn(usize) -> (f32, f32)) -> Result<()> {
    let Some(input) = input else { return Ok(()) };
    let values = input.as_object().ok_or_else(|| bad(ID, format!("{label} must specify x, y or z coordinates")))?;
    for (index, key) in ["x", "y", "z"].into_iter().enumerate() {
        if let Some(value) = values.get(key) {
            let (lo, hi) = range(index);
            position[index] = finite(value, key, lo, hi)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
