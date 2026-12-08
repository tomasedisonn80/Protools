use crate::cmd::{CommandSpec, always, bad, track_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::tracking_dsp as policy;

pub(super) fn specs() -> [CommandSpec; 2] {
    [
        cmd!("setup.tracking_dsp", "Tracking DSP", [], None, "{enabled?: bool}", always, enable),
        cmd!("mix.tracking_dsp_host", "Keep Track on Host DSP", [], None, "{track, host: bool}", always, host),
    ]
}

fn enable(engine: &mut Engine, params: &Value) -> Result<Value> {
    if let Some(value) = params.get("enabled") {
        let enabled = value.as_bool().ok_or_else(|| bad("setup.tracking_dsp", "enabled must be a boolean"))?;
        if engine.session().edit.flag(policy::ENABLED) != enabled {
            engine.session_mut().edit.set_flag(policy::ENABLED, enabled);
        }
    }
    Ok(json!({"enabled":engine.session().edit.flag(policy::ENABLED)}))
}

fn host(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "mix.tracking_dsp_host";
    let track = track_param(engine, ID, params, "track")?.ok_or_else(|| bad(ID, "Select an audio path."))?;
    if !engine.session().track(track).is_some_and(|track| track.kind.is_audio_path()) {
        return Err(bad(ID, "Select an audio path."));
    }
    let host = params.get("host").and_then(Value::as_bool).ok_or_else(|| bad(ID, "host must be a boolean"))?;
    if policy::pinned(engine.session(), track) != host {
        policy::pin(engine.session_mut(), track, host);
    }
    Ok(json!({"track":track,"host":host}))
}
