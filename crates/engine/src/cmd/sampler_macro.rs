//! One authored macro and its destination ranges, persisted with the sampler instrument.

use super::{CommandSpec, bad, has_selection, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_dsp::ParamInfo;
use soundcraft_model::Insert;

const ID: &str = "mix.sampler_macro";
const POSITION: &str = "sampler_macro.position";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "mix.sampler_macro",
        "Edit Sampler Macro",
        [],
        None,
        "{track?, action: bind|remove|position, param?, start?, end?, percent?}: author destination ranges or change the macro value",
        has_selection,
        run
    )]
}

pub fn position(insert: &Insert) -> f32 {
    insert.params.get(POSITION).copied().filter(|value| value.is_finite()).unwrap_or(0.0).clamp(0.0, 100.0)
}

pub fn targets() -> &'static [ParamInfo] {
    soundcraft_dsp::plugin_info("sampler").map_or(&[], |info| info.params)
}

pub fn mapping(insert: &Insert, parameter: &ParamInfo) -> Option<(f32, f32)> {
    let [start, end] = endpoint_keys(parameter.id);
    let start = insert.params.get(&start).copied()?;
    let end = insert.params.get(&end).copied()?;
    (start.is_finite() && end.is_finite()).then(|| (parameter.clamp(start), parameter.clamp(end)))
}

fn endpoint_keys(parameter: &str) -> [String; 2] {
    [format!("sampler_macro.{parameter}.start"), format!("sampler_macro.{parameter}.end")]
}

fn destination(params: &Value) -> Result<&'static ParamInfo> {
    str_param(params, "param")
        .and_then(|id| targets().iter().find(|parameter| parameter.id == id))
        .ok_or_else(|| bad(ID, "Choose a sampler parameter for the macro destination."))
}

fn endpoint(params: &Value, key: &str, parameter: &ParamInfo) -> Result<f32> {
    params
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| (f64::from(parameter.min)..=f64::from(parameter.max)).contains(value))
        .map(|value| parameter.clamp(value as f32))
        .ok_or_else(|| bad(ID, format!("The macro’s {key} value must fit the destination range.")))
}

fn run(e: &mut Engine, params: &Value) -> Result<Value> {
    let track = tracks_required(e, ID, params)?.first().copied().ok_or_else(|| bad(ID, "Choose an instrument track."))?;
    let instrument = e
        .session_mut()
        .track_mut(track)
        .and_then(|track| track.instrument.as_mut())
        .filter(|insert| insert.plugin == "sampler")
        .ok_or_else(|| bad(ID, "The selected track needs Sampler."))?;
    match str_param(params, "action") {
        Some("bind") => {
            let parameter = destination(params)?;
            let start = endpoint(params, "start", parameter)?;
            let end = endpoint(params, "end", parameter)?;
            let [start_key, end_key] = endpoint_keys(parameter.id);
            instrument.params.insert(start_key, start);
            instrument.params.insert(end_key, end);
            Ok(json!({"track":track,"param":parameter.id,"start":start,"end":end}))
        }
        Some("remove") => {
            let parameter = destination(params)?;
            for key in endpoint_keys(parameter.id) {
                instrument.params.remove(&key);
            }
            Ok(json!({"track":track,"param":parameter.id}))
        }
        Some("position") => {
            let percent = params
                .get("percent")
                .and_then(Value::as_f64)
                .filter(|value| (0.0..=100.0).contains(value))
                .ok_or_else(|| bad(ID, "Macro position must be between 0 and 100 percent."))? as f32;
            instrument.params.insert(POSITION.into(), percent);
            let fraction = percent * 0.01;
            let mut values = serde_json::Map::new();
            for parameter in targets() {
                if let Some((start, end)) = mapping(instrument, parameter) {
                    let value = if percent == 0.0 {
                        start
                    } else if percent == 100.0 {
                        end
                    } else {
                        let start = parameter.to_normalized(start);
                        let end = parameter.to_normalized(end);
                        parameter.from_normalized(start + (end - start) * fraction)
                    };
                    instrument.params.insert(parameter.id.into(), value);
                    values.insert(parameter.id.into(), json!(value));
                }
            }
            Ok(json!({"track":track,"percent":percent,"values":values}))
        }
        _ => Err(bad(ID, "Choose bind, remove, or position for the sampler macro.")),
    }
}
