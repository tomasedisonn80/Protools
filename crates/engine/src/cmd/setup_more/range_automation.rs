use super::{bad, str_param, track_param};
use crate::{Engine, Result, io};
use serde_json::{Value, json};
use soundcraft_model::{AutoParam, Session, Track};

const COMMAND: &str = "file.import_session_data";

pub(super) fn import(engine: &mut Engine, params: &Value, donor: &Session) -> Result<Value> {
    if params.get("tracks").is_some() {
        return Err(bad(COMMAND, "Choose either new tracks or a destination for the automation range"));
    }
    let range = io::exported_range(donor).ok_or_else(|| bad(COMMAND, "Choose a session saved as a timeline range"))?;
    if engine.session().sample_rate != donor.sample_rate {
        return Err(bad(COMMAND, "The automation range and destination must use the same sample rate"));
    }
    let name = str_param(params, "automation_from").ok_or_else(|| bad(COMMAND, "An automation source track name is required"))?;
    let source = donor.track_by_name(name).ok_or_else(|| bad(COMMAND, format!("The source session has no track named `{name}`")))?;
    let id = track_param(engine, COMMAND, params, "automation_to")?.ok_or_else(|| bad(COMMAND, "An automation destination track is required"))?;
    let target = engine.session_mut().track_mut(id).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
    let mut count = 0;
    for lane in source.automation.iter().filter(|lane| lane.enabled && !lane.points.is_empty()) {
        if !compatible(source, target, &lane.param) || target.lane(&lane.param).is_some_and(|lane| !lane.enabled) {
            return Err(bad(COMMAND, format!("Enable a compatible {} lane on `{}`", lane.param.label(), target.name)));
        }
        let base = crate::cmd::mix::current_value(target, &lane.param);
        io::splice_automation(target.lane_mut(&lane.param), lane, range, base);
        count += 1;
    }
    if count == 0 {
        return Err(bad(COMMAND, "No enabled automation with breakpoints was found on the source track"));
    }
    Ok(json!({"track": id, "automation_lanes": count, "range": range}))
}

fn compatible(source: &Track, target: &Track, parameter: &AutoParam) -> bool {
    match parameter {
        AutoParam::Volume | AutoParam::Mute => true,
        AutoParam::Pan(index) => target.mixer.pan.get(usize::from(*index)).is_some(),
        AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) | AutoParam::SendMute(slot) => {
            target.mixer.sends.get(usize::from(*slot)).is_some_and(Option::is_some)
        }
        AutoParam::Plugin { slot, param } => {
            let slot = usize::from(*slot);
            matches!((source.mixer.inserts.get(slot), target.mixer.inserts.get(slot)),
                (Some(Some(from)), Some(Some(to))) if from.plugin == to.plugin
                    && (to.params.contains_key(param) || target.lane(parameter).is_some_and(|lane| !lane.points.is_empty())))
        }
    }
}
