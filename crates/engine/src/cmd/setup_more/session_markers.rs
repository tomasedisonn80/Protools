use super::bad;
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{MarkerId, Session};
use soundcraft_time::{MAX_POSITION, SampleRate, Samples};

const COMMAND: &str = "file.import_session_data";

fn ruler_selection(params: &Value) -> Result<[bool; 5]> {
    let requested = params
        .get("marker_rulers")
        .and_then(Value::as_array)
        .filter(|array| !array.is_empty())
        .ok_or_else(|| bad(COMMAND, "Choose at least one marker ruler"))?;
    let mut selected = [false; 5];
    for ruler in requested {
        let lane = ruler.as_u64().filter(|lane| (1..=5).contains(lane)).ok_or_else(|| bad(COMMAND, "Marker rulers are numbered 1 through 5"))?;
        selected[lane as usize - 1] = true;
    }
    Ok(selected)
}

fn position(at: Samples, donor: SampleRate, destination: SampleRate, offset: Samples) -> Result<Samples> {
    let scaled = i128::from(at) * i128::from(destination.hz());
    let denominator = i128::from(donor.hz());
    let rounded = (scaled + scaled.signum() * (denominator / 2)) / denominator;
    let at = i64::try_from(rounded + i128::from(offset)).ok().filter(|at| (-MAX_POSITION..=MAX_POSITION).contains(at));
    at.ok_or_else(|| bad(COMMAND, "A mapped marker is outside the destination timeline"))
}

pub(super) fn import(engine: &mut Engine, params: &Value, donor: &Session) -> Result<Value> {
    if [
        "tracks",
        "track_map",
        "destination_track",
        "attributes",
        "playlist_mode",
        "media",
        "timecode_mapping",
        "destination_timecode",
        "automation_from",
        "automation_to",
    ]
    .iter()
    .any(|key| params.get(*key).is_some())
    {
        return Err(bad(COMMAND, "Import marker rulers separately from tracks or automation"));
    }
    let selected = ruler_selection(params)?;
    let offset = params
        .get("marker_offset")
        .map(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str()?.trim().parse().ok())
                .ok_or_else(|| bad(COMMAND, "Marker offset must be a signed number of samples"))
        })
        .transpose()?
        .unwrap_or_default();
    let rate = engine.session().sample_rate;
    let mut incoming = Vec::new();
    for marker in donor.markers.iter().filter(|marker| marker.track.is_none()) {
        // Like the Edit window, treat the legacy ruler zero as the first ruler.
        let ruler = marker.ruler.max(1);
        if selected.get(usize::from(ruler - 1)) != Some(&true) {
            continue;
        }
        let mut marker = marker.clone();
        marker.start = position(marker.start, donor.sample_rate, rate, offset)?;
        marker.end = position(marker.end, donor.sample_rate, rate, offset)?;
        marker.ruler = ruler;
        incoming.push(marker);
    }
    if incoming.is_empty() {
        return Err(bad(COMMAND, "The selected donor rulers contain no session markers"));
    }

    let session = engine.session_mut();
    let mut number = session.markers.iter().map(|marker| marker.number).max().unwrap_or(0);
    let mut ids = Vec::with_capacity(incoming.len());
    for mut marker in incoming {
        number = number.checked_add(1).ok_or_else(|| bad(COMMAND, "The next marker number is outside the supported range"))?;
        marker.id = MarkerId(session.alloc());
        marker.number = number;
        ids.push(marker.id);
        let name = if marker.ruler == 1 { "markers".to_owned() } else { format!("markers{}", marker.ruler) };
        if !session.edit.rulers.contains(&name) {
            session.edit.rulers.push(name);
        }
        session.markers.push(marker);
    }
    session.markers.sort_by_key(|marker| marker.start);
    Ok(json!({"tracks": [], "sources": 0, "missing": [], "markers": ids}))
}
