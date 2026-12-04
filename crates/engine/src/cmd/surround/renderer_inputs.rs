use super::{CommandSpec, Engine, Result, Value, cmd, json};
use crate::cmd::always;
use soundcraft_model::{Route, renderer_inputs};

pub(super) fn specs() -> [CommandSpec; 2] {
    [
        cmd!("setup.create_renderer_inputs", "Create Renderer Inputs", [], None, "{}", always, create),
        cmd!(query "setup.renderer_inputs", "List Renderer Inputs", [], None, "{}", always, list),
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

#[cfg(test)]
mod tests;
