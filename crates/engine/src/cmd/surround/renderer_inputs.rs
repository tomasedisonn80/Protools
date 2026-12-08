use super::{CommandSpec, Engine, Result, Value, bad, cmd, has_selection, json, tracks_required};
use crate::cmd::always;
use soundcraft_model::{ChannelFormat, Route, TrackKind, renderer_inputs};
use std::collections::BTreeSet;

pub(super) fn specs() -> [CommandSpec; 9] {
    [
        cmd!("setup.create_renderer_inputs", "Create Renderer Inputs", [], None, "{}", always, create),
        cmd!(query "setup.renderer_inputs", "List Renderer Inputs", [], None, "{}", always, list),
        cmd!("setup.import_renderer_inputs", "Import Renderer Inputs", [], None, "{inputs: [{address, name, format}]}", always, import),
        cmd!(
            "mix.assign_renderer_object",
            "Assign Renderer Object Output",
            [],
            None,
            "{track?, address: positive input address or null for main mix, shared?: bool}",
            has_selection,
            assign_object
        ),
        cmd!("mix.renderer_object_controller", "Choose Renderer Metadata Controller", [], None, "{track?}", has_selection, set_controller),
        cmd!(
            "automation.renderer_switch_point",
            "Edit Bed/Object Switch",
            [],
            None,
            "{track, at?, destination: bed|object|remove|clear}",
            always,
            switch_point
        ),
        cmd!(query "automation.renderer_switch_lane", "Read Bed/Object Switches", [], None, "{track}", always, switch_lane),
        cmd!(query "setup.renderer_input_status", "Renderer Input Status", [], None, "{}", always, status),
        cmd!(
            "setup.import_renderer_metadata",
            "Import Renderer Metadata",
            [],
            None,
            "{assignments: [{track: id|name, address: 0|positive, object?: bool, shared?: bool}]}",
            always,
            import_metadata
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
            let controller = renderer_inputs::object_controller(session, address);
            (
                address,
                json!({"address":address,"bus":bus.id,"name":bus.name,"channels":bus.format.channels(),"tracks":tracks,"controller":controller}),
            )
        })
        .collect();
    inputs.sort_unstable_by_key(|(address, _)| *address);
    Ok(json!({"inputs":inputs.into_iter().map(|(_,input)| input).collect::<Vec<_>>() }))
}

fn status(engine: &mut Engine, _: &Value) -> Result<Value> {
    let session = engine.session();
    let mut inputs: Vec<_> = renderer_inputs::inputs(session)
        .map(|(address, bus)| {
            let tracks: Vec<_> =
                session.tracks.iter().filter(|track| !track.inactive && track.mixer.output == Route::Bus(bus.id)).map(|track| track.id).collect();
            json!({
                "address":address,
                "bus":bus.id,
                "name":bus.name,
                "channels":bus.format.channels(),
                "available":true,
                "connected":!tracks.is_empty(),
                "tracks":tracks,
            })
        })
        .collect();
    inputs.sort_unstable_by_key(|input| input["address"].as_u64());
    Ok(json!({"inputs":inputs}))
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

/// Bring bed and object assignments from a donor metadata packet. Only the named tracks move; all
/// other routing and the destination's existing object IDs are left alone.
fn import_metadata(engine: &mut Engine, args: &Value) -> Result<Value> {
    const ID: &str = "setup.import_renderer_metadata";
    let assignments = args
        .get("assignments")
        .and_then(Value::as_array)
        .filter(|values| !values.is_empty() && values.len() <= 256)
        .ok_or_else(|| bad(ID, "supply between one and 256 renderer assignments"))?;
    let session = engine.session();
    let mut tracks = BTreeSet::new();
    let mut objects = BTreeSet::new();
    let mut validated = Vec::with_capacity(assignments.len());
    for value in assignments {
        let track = match value.get("track") {
            Some(Value::Number(number)) => number.as_u64().map(soundcraft_model::TrackId),
            Some(Value::String(name)) => session.track_by_name(name).map(|track| track.id),
            _ => None,
        }
        .ok_or_else(|| bad(ID, "each assignment needs a known track id or name"))?;
        let address = value
            .get("address")
            .and_then(Value::as_u64)
            .and_then(|address| u16::try_from(address).ok())
            .ok_or_else(|| bad(ID, "each assignment needs a renderer input address"))?;
        let bus = renderer_inputs::inputs(session)
            .find_map(|(current, bus)| (current == address).then_some(bus))
            .ok_or_else(|| bad(ID, format!("no renderer input at address {address}")))?;
        let source = session.track(track).ok_or_else(|| bad(ID, "unknown destination track"))?;
        if !source.kind.is_audio_path() || source.kind == TrackKind::Master {
            return Err(bad(ID, "renderer assignments need audio tracks"));
        }
        let object = value
            .get("object")
            .map(|object| object.as_bool().ok_or_else(|| bad(ID, "`object` must be a boolean")))
            .transpose()?
            .unwrap_or(address > 0);
        if object != (address > 0) {
            return Err(bad(ID, "address 0 is the bed and positive addresses are objects"));
        }
        if object && bus.format.channels() != source.channels() {
            return Err(bad(ID, "an object input must match the track's channel width"));
        }
        let shared = value.get("shared").and_then(Value::as_bool).unwrap_or(false);
        if object && !shared && (!objects.insert(address) || renderer_inputs::object_controller(session, address).is_some_and(|owner| owner != track))
        {
            return Err(bad(ID, "renderer object IDs must be unique unless the assignment is shared"));
        }
        if !tracks.insert(track) {
            return Err(bad(ID, "each destination track may appear only once"));
        }
        validated.push((track, address, bus.id, object, shared));
    }
    let session = engine.session_mut();
    for (track, address, bus, object, _) in &validated {
        let current = renderer_inputs::object_controller(session, *address);
        if let Some(source) = session.track_mut(*track) {
            source.mixer.output = Route::Bus(*bus);
        }
        session.edit.set_flag(&format!("object.{}", track.0), *object);
        if *object {
            if current.is_none() {
                renderer_inputs::set_object_controller(session, *address, Some(*track));
            }
        } else {
            renderer_inputs::set_object_controller(session, *address, None);
        }
    }
    Ok(json!({"imported":validated.len(),"addresses":validated.iter().map(|(_,address,_,_,_)| *address).collect::<Vec<_>>()}))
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
    let previous = match source.mixer.output {
        Route::Bus(bus) => renderer_inputs::object_address(session, bus),
        _ => None,
    };
    let share = params.get("shared").and_then(Value::as_bool).unwrap_or(false);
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
            if !share && session.tracks.iter().any(|other| other.id != *track && other.mixer.output == Route::Bus(bus.id)) {
                return Err(bad(ID, "the renderer object already has a source"));
            }
            (Some(address), Route::Bus(bus.id))
        }
        None => return Err(bad(ID, "specify an object address or null for the main mix")),
    };
    let current_controller = address.and_then(|address| renderer_inputs::object_controller(session, address));
    let session = engine.session_mut();
    session.edit.set_flag(&format!("object.{track}"), address.is_some());
    session.track_mut(*track).ok_or_else(|| bad(ID, "no track"))?.mixer.output = output;
    if let Some(previous) = previous.filter(|previous| Some(*previous) != address) {
        let owner = renderer_inputs::object_controller(session, previous);
        renderer_inputs::set_object_controller(session, previous, owner);
    }
    if let Some(address) = address {
        renderer_inputs::set_object_controller(session, address, current_controller.or(Some(*track)));
    }
    Ok(json!({"track":track,"address":address}))
}

fn set_controller(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "mix.renderer_object_controller";
    let tracks = tracks_required(engine, ID, params)?;
    let [track] = tracks.as_slice() else { return Err(bad(ID, "choose one object source")) };
    let session = engine.session();
    let session_track = session.track(*track).ok_or_else(|| bad(ID, "no track"))?;
    let Route::Bus(bus) = session_track.mixer.output else { return Err(bad(ID, "assign an object input first")) };
    let address = renderer_inputs::object_address(session, bus)
        .filter(|_| soundcraft_model::object_presentation::is_object(&session.edit, *track))
        .ok_or_else(|| bad(ID, "assign an object input first"))?;
    renderer_inputs::set_object_controller(engine.session_mut(), address, Some(*track));
    Ok(json!({"track":track,"address":address}))
}

fn switch_lane(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "automation.renderer_switch_lane";
    let track = crate::cmd::track_param(engine, ID, params, "track")?.ok_or_else(|| bad(ID, "track is required"))?;
    let session = engine.session();
    Ok(json!({"track":track,"bed":renderer_inputs::switch_bed(session, track),"points":renderer_inputs::switch_lane(session, track)}))
}

fn switch_point(engine: &mut Engine, params: &Value) -> Result<Value> {
    use renderer_inputs::{Destination, MAX_SWITCH_POINTS, SwitchPoint};
    const ID: &str = "automation.renderer_switch_point";
    let track = crate::cmd::track_param(engine, ID, params, "track")?.ok_or_else(|| bad(ID, "track is required"))?;
    let op = params.get("destination").and_then(Value::as_str);
    let session = engine.session();
    let mut points = renderer_inputs::switch_lane(session, track);
    if op == Some("clear") {
        points.clear();
    } else {
        let at = crate::cmd::position_param(engine, ID, params, "at")?.unwrap_or(session.edit.selection.start);
        if !(0..=soundcraft_time::MAX_POSITION).contains(&at) {
            return Err(bad(ID, "Choose a valid switch position."));
        }
        let slot = points.binary_search_by_key(&at, |point| point.at);
        if op == Some("remove") {
            if let Ok(index) = slot {
                points.remove(index);
            }
        } else {
            let destination = match op {
                Some("bed") => Destination::Bed,
                Some("object") => Destination::Object,
                _ => return Err(bad(ID, "Choose bed, object, remove, or clear.")),
            };
            if renderer_inputs::switch_bed(session, track).is_none() {
                return Err(bad(ID, "Assign a renderer object output and create a renderer bed first."));
            }
            let point = SwitchPoint { at, destination };
            match slot {
                Ok(index) => points[index] = point,
                Err(index) if points.len() < MAX_SWITCH_POINTS => points.insert(index, point),
                Err(_) => return Err(bad(ID, "This track has reached the bed/object switch limit.")),
            }
        }
    }
    renderer_inputs::replace_switch_lane(engine.session_mut(), track, &points);
    Ok(json!({"track":track,"points":points}))
}

#[cfg(test)]
mod tests;
