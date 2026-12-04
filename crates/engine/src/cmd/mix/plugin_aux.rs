use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{BusId, TrackKind, drum_samples::DRUM_SYNTH_ID, plugin_aux};

pub(super) fn assign(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "mix.plugin_aux_output";
    let track = cmd::tracks_required(engine, ID, params)?.first().copied().ok_or_else(|| cmd::bad(ID, "choose a source track"))?;
    let slot = if params["slot"].as_str() == Some("instrument") {
        None
    } else {
        Some(cmd::insert_slot(&params["slot"]).ok_or_else(|| cmd::bad(ID, "choose a plug-in slot"))?)
    };
    let s = engine.session();
    let entry = s.track(track).filter(|track| track.kind != TrackKind::Master).ok_or_else(|| cmd::bad(ID, "choose a source track"))?;
    let insert =
        slot.map_or(entry.instrument.as_ref(), |slot| entry.mixer.inserts[slot].as_ref()).ok_or_else(|| cmd::bad(ID, "choose a plug-in slot"))?;
    let plugin = &insert.plugin;
    let port = params["port"]
        .as_u64()
        .and_then(|port| u32::try_from(port).ok())
        .ok_or_else(|| cmd::bad(ID, "choose an auxiliary output on this plug-in"))?;
    let channels = if plugin == DRUM_SYNTH_ID && slot.is_none() {
        (port <= 127).then_some(2)
    } else {
        soundcraft_mix::plugin_auxiliary_outputs(s, track, slot)
            .into_iter()
            .find(|candidate| candidate.id == port)
            .map(|candidate| candidate.channels)
    }
    .ok_or_else(|| cmd::bad(ID, "choose an auxiliary output on this plug-in"))?;
    let old = plugin_aux::routes(&s.edit)
        .find(|route| route.track == track && route.slot == slot && route.port == port && route.plugin == plugin)
        .map(|route| route.bus);
    let Some(bus) = params.get("bus") else {
        return Ok(json!({"port": port, "bus": old}));
    };
    let bus = if bus.is_null() {
        None
    } else {
        let bus = bus
            .as_u64()
            .map(BusId)
            .and_then(|id| s.bus(id))
            .filter(|bus| bus.format.channels() == channels)
            .ok_or_else(|| cmd::bad(ID, "choose a bus with the same channel count as the plug-in output"))?;
        Some(bus.id)
    };
    if bus != old {
        let plugin = plugin.clone();
        plugin_aux::set(&mut engine.session_mut().edit, track, slot, port, &plugin, bus);
    }
    Ok(json!({"port": port, "bus": bus}))
}
