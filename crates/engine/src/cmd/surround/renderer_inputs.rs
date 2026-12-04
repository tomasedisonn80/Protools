use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use crate::cmd::always;
use soundcraft_model::{Route, TrackKind, renderer_inputs};

pub(super) fn specs() -> [CommandSpec; 3] {
    [
        cmd!("setup.create_renderer_inputs", "Create Renderer Inputs", [], None, "{}", always, create),
        cmd!(query "setup.renderer_inputs", "List Renderer Inputs", [], None, "{}", always, list),
        cmd!(
            "mix.assign_renderer_object",
            "Assign Renderer Object Output",
            [],
            None,
            "{track?, address: positive input address or null for main mix}",
            has_selection,
            assign_object
        ),
    ]
}

fn create(engine: &mut Engine, _: &Value) -> Result<Value> {
    let session = engine.session_mut();
    for (address, name, format) in renderer_inputs::DEFAULT_INPUTS {
        if renderer_inputs::inputs(session).any(|(a, bus)| a == address && bus.format == format) {
            continue;
        }
        let name = if session.bus_by_name(name).is_none() {
            name.to_owned()
        } else {
            (2..).map(|suffix| format!("{name} {suffix}")).find(|name| session.bus_by_name(name).is_none()).unwrap_or_else(|| name.to_owned())
        };
        let bus = session.add_bus(&name, format);
        renderer_inputs::set_input(session, address, bus);
    }
    list(engine, &Value::Null)
}

fn list(engine: &mut Engine, _: &Value) -> Result<Value> {
    let session = engine.session();
    let mut inputs: Vec<_> = renderer_inputs::inputs(session)
        .map(|(address, bus)| {
            let tracks: Vec<_> = session.tracks.iter().filter(|track| track.mixer.output == Route::Bus(bus.id)).map(|track| track.id).collect();
            (address, json!({"address":address,"bus":bus.id,"name":bus.name,"channels":bus.format.channels(),"tracks":tracks}))
        })
        .collect();
    inputs.sort_unstable_by_key(|(address, _)| *address);
    Ok(json!({"inputs":inputs.into_iter().map(|(_,input)| input).collect::<Vec<_>>() }))
}

fn assign_object(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "mix.assign_renderer_object";
    let tracks = tracks_required(engine, ID, params)?;
    let [track] = tracks.as_slice() else { return Err(bad(ID, "choose one track for the renderer object")) };
    let session = engine.session();
    let source = session.track(*track).ok_or_else(|| bad(ID, "no track"))?;
    if !source.kind.is_audio_path() || source.kind == TrackKind::Master || !(1..=2).contains(&source.channels()) {
        return Err(bad(ID, "choose a mono or stereo audio path"));
    }
    let (address, output) = match params.get("address") {
        Some(Value::Null) => (None, Route::Main),
        Some(value) => {
            let address = value
                .as_u64()
                .and_then(|value| u16::try_from(value).ok())
                .filter(|address| *address > 0)
                .ok_or_else(|| bad(ID, "choose a positive object address"))?;
            let bus = renderer_inputs::inputs(session)
                .find_map(|(key, bus)| (key == address).then_some(bus))
                .filter(|bus| bus.format.channels() == source.channels())
                .ok_or_else(|| bad(ID, "create a renderer object input with the same width as the track"))?;
            if session.tracks.iter().any(|other| other.id != *track && other.mixer.output == Route::Bus(bus.id)) {
                return Err(bad(ID, "the renderer object already has a source"));
            }
            (Some(address), Route::Bus(bus.id))
        }
        None => return Err(bad(ID, "specify an object address or null for the main mix")),
    };
    let session = engine.session_mut();
    session.edit.set_flag(&format!("object.{track}"), address.is_some());
    session.track_mut(*track).ok_or_else(|| bad(ID, "no track"))?.mixer.output = output;
    Ok(json!({"track":track,"address":address}))
}

#[cfg(test)]
mod tests;
