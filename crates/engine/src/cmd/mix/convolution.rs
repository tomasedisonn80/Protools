use super::{Engine, INSERT_SLOTS, Insert, Result, TrackId, Value, bad, json, str_param, track_slot};
use soundcraft_dsp::plugins::convolution::ID;
use std::path::Path;

const LOAD: &str = "mix.convolution_load";
const CLEAR: &str = "mix.convolution_clear";

fn response_slot<'e>(e: &'e Engine, p: &Value, command: &str) -> Result<(TrackId, usize, &'e Insert)> {
    let (track, slot) = track_slot(e, p, command, INSERT_SLOTS)?;
    let insert = e
        .session()
        .track(track)
        .and_then(|track| track.mixer.inserts.get(slot))
        .and_then(Option::as_ref)
        .filter(|insert| insert.plugin == ID)
        .ok_or_else(|| bad(command, "The selected slot needs a Convolution Reverb insert."))?;
    Ok((track, slot, insert))
}

pub(super) fn load(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, _) = response_slot(e, p, LOAD)?;
    let path = str_param(p, "path").ok_or_else(|| bad(LOAD, "`path` required"))?;
    let path = Path::new(path);
    let name = path.file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("Impulse Response");
    let rate = e.session().sample_rate.hz();
    let (format, audio) = crate::io::decode_impulse_response(path, rate)?;
    let frames = audio.frames();
    let channels = audio.num_channels();
    let session = e.session_mut();
    let source = crate::io::add_source(session, name, audio, None, format);
    let insert = session.track_mut(track).and_then(|track| track.mixer.inserts.get_mut(slot)).and_then(Option::as_mut);
    let insert = insert.ok_or_else(|| bad(LOAD, "Insert slot unavailable"))?;
    insert.sample = Some(source);
    Ok(json!({"track": track, "slot": slot, "source": source, "name": name, "frames": frames, "channels": channels, "sample_rate": rate}))
}

pub(super) fn clear(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, insert) = response_slot(e, p, CLEAR)?;
    let mut cleared = None;
    if insert.sample.is_some()
        && let Some(insert) = e.session_mut().track_mut(track).and_then(|track| track.mixer.inserts.get_mut(slot)).and_then(Option::as_mut)
    {
        cleared = insert.sample.take();
    }
    Ok(json!({"track": track, "slot": slot, "cleared": cleared}))
}
