//! Copy object position between native lanes and mapped continuous insert parameters.

use super::{CommandSpec, Engine, Result, Value, always, bad, cmd, json, str_param, tracks_required};
use crate::cmd::{clap, insert_slot};
use soundcraft_dsp::{ParamInfo, Unit};
use soundcraft_model::{AutoParam, AutomationPoint, TrackKind, surround_automation::SurroundLane};
use std::collections::HashSet;

const ID: &str = "automation.transfer_object_pan";

pub(super) fn spec() -> CommandSpec {
    cmd!(
        "automation.transfer_object_pan",
        "Copy Object Position Automation",
        [],
        None,
        "{track, slot, direction: to_track|to_plugin, parameters: [left-right id, front-back id, height id], reverse_axes?: [bool;3]} — replaces the destination lanes in one undoable edit",
        always,
        copy
    )
}

pub(crate) fn can_map(parameter: &ParamInfo) -> bool {
    parameter.min.is_finite() && parameter.max.is_finite() && parameter.max > parameter.min && !matches!(parameter.unit, Unit::Toggle | Unit::Choice)
}

fn copy(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, ID, p)?;
    let [id] = tracks.as_slice() else { return Err(bad(ID, "choose one audio path")) };
    let slot = p.get("slot").and_then(insert_slot).ok_or_else(|| bad(ID, "choose a mixer insert slot"))?;
    let to_track = match str_param(p, "direction") {
        Some("to_track") => true,
        Some("to_plugin") => false,
        _ => return Err(bad(ID, "choose the direction for copying position automation")),
    };
    let params = p
        .get("parameters")
        .and_then(Value::as_array)
        .filter(|params| params.len() == 3)
        .ok_or_else(|| bad(ID, "choose a plug-in parameter for each of the three position axes"))?;
    let reverse_axes: [bool; 3] = match p.get("reverse_axes") {
        None => [false; 3],
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| bad(ID, "choose a direction for all three position axes"))?,
    };
    let track = e
        .session()
        .track(*id)
        .filter(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master)
        .ok_or_else(|| bad(ID, "choose an audio path with a native panner"))?;
    let plugin = track.mixer.inserts[slot]
        .as_ref()
        .and_then(|insert| clap::plugin_info(&insert.plugin))
        .ok_or_else(|| bad(ID, "the insert and its parameter information must be available"))?;
    let fields = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height];
    let mut chosen = HashSet::new();
    let mut changes = Vec::with_capacity(3);
    for ((field, param), reverse) in fields.into_iter().zip(params).zip(reverse_axes) {
        let key = param.as_str().ok_or_else(|| bad(ID, "position parameters must be plug-in parameter IDs"))?;
        let info = plugin
            .params
            .iter()
            .find(|info| info.id == key && can_map(info))
            .filter(|info| chosen.insert(info.id))
            .ok_or_else(|| bad(ID, "choose three distinct continuous plug-in parameters"))?;
        let native = AutoParam::parse(field.id()).ok_or_else(|| bad(ID, "unknown native position lane"))?;
        let hosted = AutoParam::Plugin { slot: slot as u8, param: info.id.to_owned() };
        let bounds = field.range();
        let control = (info.min, info.max);
        let ((source, from), (target, to)) = if to_track { ((hosted, control), (native, bounds)) } else { ((native, bounds), (hosted, control)) };
        let lane = track
            .lane(&source)
            .filter(|lane| !lane.points.is_empty())
            .ok_or_else(|| bad(ID, format!("the source lane for {} has no automation", field.label())))?;
        let points = lane
            .points
            .iter()
            .map(|point| {
                let full = f64::from(from.1) - f64::from(from.0);
                let part = (f64::from(point.value.clamp(from.0, from.1)) - f64::from(from.0)) / full;
                let part = if reverse { 1.0 - part } else { part };
                let value = f64::from(to.0) + part * (f64::from(to.1) - f64::from(to.0));
                AutomationPoint { at: point.at, value: value as f32 }
            })
            .collect::<Vec<_>>();
        changes.push((target, points));
    }
    let point_count = changes.iter().map(|(_, points)| points.len()).sum::<usize>();
    let track = e.session_mut().track_mut(*id).ok_or_else(|| bad(ID, "the track is unavailable"))?;
    for (parameter, points) in changes {
        track.lane_mut(&parameter).points = points;
    }
    Ok(json!({"track":id,"axes":3,"points":point_count}))
}
