use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use crate::cmd::always;
use soundcraft_model::{ChannelFormat, Route, TrackKind, renderer_inputs};
use std::collections::BTreeSet;

pub(super) fn specs() -> [CommandSpec; 4] {
    [
        cmd!("setup.create_renderer_inputs", "Create Renderer Inputs", [], None, "{}", always, create),
        cmd!(query "setup.renderer_inputs", "List Renderer Inputs", [], None, "{}", always, list),
        cmd!("setup.import_renderer_inputs", "Import Renderer Inputs", [], None, "{inputs: [{address, name, format}]}", always, import),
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

fn import(engine: &mut Engine, args: &Value) -> Result<Value> {
    const ID: &str = "setup.import_renderer_inputs";
    let declared = args
        .get("inputs")
        .and_then(Value::as_array)
        .filter(|values| !values.is_empty() && values.len() <= 256)
        .ok_or_else(|| bad(ID, "supply between one and 256 renderer input declarations"))?;
    let mut addresses = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut validated = Vec::with_capacity(declared.len());
    for value in declared {
        let input: renderer_inputs::InputDeclaration = serde_json::from_value(value.clone()).map_err(|error| bad(ID, error.to_string()))?;
        let format = ChannelFormat::from_id(&input.format).ok_or_else(|| bad(ID, "unknown renderer input format"))?;
        let name = input.name.trim();
        let width = format.channels();
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || !names.insert(name.to_ascii_lowercase())
            || !addresses.insert(input.address)
            || (input.address == 0 && (width < 3 || format.is_ambisonic()))
            || (input.address != 0 && !(1..=2).contains(&width))
        {
            return Err(bad(ID, "renderer inputs require unique names and addresses with supported bed or object widths"));
        }
        validated.push((input.address, name.to_owned(), format));
    }
    let session = engine.session_mut();
    let mut count = 0;
    let mut reused = 0;
    let mut conflicts = Vec::new();
    for (address, name, format) in validated {
        let existing = renderer_inputs::inputs(session).find_map(|(current, bus)| (current == address).then_some(bus));
        if let Some(bus) = existing {
            if bus.name == name && bus.format == format {
                reused += 1;
            } else {
                conflicts.push(name);
            }
        } else if session.bus_by_name(&name).is_some() {
            conflicts.push(name);
        } else {
            let bus = session.add_bus(&name, format);
            renderer_inputs::set_input(session, address, bus);
            count += 1;
        }
    }
    Ok(json!({"imported":count,"reused":reused,"conflicts":conflicts}))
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
