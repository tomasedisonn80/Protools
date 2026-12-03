use super::bad;
use crate::Result;
use serde_json::Value;
use soundcraft_model::{Session, Track};
use soundcraft_time::{MAX_POSITION, Samples, TimeFormat};

const COMMAND: &str = "file.import_session_data";

fn offset(donor: &Session, destination: &Session, params: &Value) -> Result<Samples> {
    let specified = params.get("destination_timecode");
    let mode = match params.get("timecode_mapping") {
        Some(value) => value.as_str().ok_or_else(|| bad(COMMAND, "`timecode_mapping` must be relative, absolute or specified"))?,
        None => "relative",
    };
    if mode != "specified" && specified.is_some() {
        return Err(bad(COMMAND, "Choose specified timecode mapping to enter a destination timecode"));
    }
    if mode == "relative" {
        return Ok(0);
    }
    if !matches!(mode, "absolute" | "specified") {
        return Err(bad(COMMAND, "`timecode_mapping` must be relative, absolute or specified"));
    }
    if donor.sample_rate != destination.sample_rate {
        return Err(bad(COMMAND, "Timecode mapping requires the source and destination to use the same sample rate"));
    }
    if mode == "absolute" {
        if donor.frame_rate != destination.frame_rate {
            return Err(bad(COMMAND, "Absolute timecode mapping requires the source and destination to use the same frame rate"));
        }
        return Ok(donor.timecode_start.saturating_sub(destination.timecode_start));
    }
    let timecode = specified.and_then(Value::as_str).ok_or_else(|| bad(COMMAND, "Enter the destination timecode for the donor session start"))?;
    destination.parse_position(timecode, TimeFormat::Timecode).map_err(|error| bad(COMMAND, error.to_string()))
}

/// Translate all playlists and automation by the same number of samples. Source offsets, clip
/// lengths and relative MIDI events stay tied to each clip.
pub(super) fn map_tracks(tracks: &mut [Track], donor: &Session, destination: &Session, params: &Value, automation: bool) -> Result<()> {
    let delta = offset(donor, destination, params)?;
    if delta == 0 {
        return Ok(());
    }
    let mapped = |at: Samples| {
        at.checked_add(delta)
            .filter(|at| (-MAX_POSITION..=MAX_POSITION).contains(at))
            .ok_or_else(|| bad(COMMAND, "The mapped material extends beyond the destination timeline"))
    };
    mapped(0)?;
    for track in tracks {
        for clip in track.playlists.iter_mut().flat_map(|playlist| &mut playlist.clips) {
            mapped(clip.end())?;
            clip.start = mapped(clip.start)?;
        }
        if automation {
            for point in track.automation.iter_mut().flat_map(|lane| &mut lane.points) {
                point.at = mapped(point.at)?;
            }
        }
    }
    Ok(())
}
