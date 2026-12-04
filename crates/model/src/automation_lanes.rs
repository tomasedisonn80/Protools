use super::{AutoParam, EditState, TrackId};
use std::io::Write;
use std::ops::Bound::{Included, Unbounded};

pub const AUTOMATION_LANE_PREFIX: &str = "automation.lane.";

#[derive(Clone, Copy)]
pub enum AutomationLaneAccess {
    Read,
    Write,
}

fn key_prefix(mut output: impl Write, access: AutomationLaneAccess, track: TrackId, param: &AutoParam) -> std::io::Result<Option<&str>> {
    let id = match access {
        AutomationLaneAccess::Read => "read_off",
        AutomationLaneAccess::Write => "write_off",
    };
    write!(output, "{AUTOMATION_LANE_PREFIX}{id}.{}.", track.0)?;
    match param {
        AutoParam::Volume => output.write_all(b"volume")?,
        AutoParam::Mute => output.write_all(b"mute")?,
        AutoParam::Pan(slot) => write!(output, "pan.{slot}")?,
        AutoParam::SendLevel(slot) => write!(output, "send_level.{slot}")?,
        AutoParam::SendPan(slot) => write!(output, "send_pan.{slot}")?,
        AutoParam::SendMute(slot) => write!(output, "send_mute.{slot}")?,
        AutoParam::Plugin { slot, param } => {
            write!(output, "plugin.{slot}.")?;
            return Ok(Some(param));
        }
    }
    Ok(None)
}

pub fn automation_lane_flag(access: AutomationLaneAccess, track: TrackId, param: &AutoParam) -> String {
    let mut bytes = Vec::new();
    if let Ok(Some(tail)) = key_prefix(&mut bytes, access, track, param) {
        bytes.extend_from_slice(tail.as_bytes());
    }
    String::from_utf8(bytes).unwrap_or_default()
}

/// The mix thread can check a lane without allocating, including long plugin parameter names.
pub fn automation_lane_enabled(edit: &EditState, access: AutomationLaneAccess, track: TrackId, param: &AutoParam) -> bool {
    if edit.flags.is_empty() {
        return true;
    }
    let mut bytes = [0; 96];
    let mut output = bytes.as_mut_slice();
    let Ok(tail) = key_prefix(&mut output, access, track, param) else { return true };
    let remaining = output.len();
    let key_len = bytes.len() - remaining;
    let Ok(key) = std::str::from_utf8(&bytes[..key_len]) else { return true };
    match tail {
        Some(tail) => !edit.flags.range::<str, _>((Included(key), Unbounded)).map_while(|flag| flag.strip_prefix(key)).any(|suffix| suffix == tail),
        None => !edit.flag(key),
    }
}
