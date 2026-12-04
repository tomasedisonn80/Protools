use super::{CommandSpec, bad, has_selection, sampler::decode_sample, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{
    FileFormat, Insert, SourceId, TrackId,
    drum_samples::{DRUM_SYNTH_ID, DrumLayer, drum_samples, set_drum_sample},
};
use std::path::Path;

const LOAD: &str = "mix.drum_pad_load";
const CLEAR: &str = "mix.drum_pad_clear";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "mix.drum_pad_load",
            "Load Drum Pad Sample",
            [],
            None,
            "{track?, note, minimum_velocity?, path|source}: load an audio file or use an existing session source for one note in Drum Synth",
            has_selection,
            load
        ),
        cmd!(
            "mix.drum_pad_clear",
            "Clear Drum Pad Sample",
            [],
            None,
            "{track?, note, minimum_velocity?}: remove the selected velocity layer",
            has_selection,
            clear
        ),
    ]
}

fn pad(e: &Engine, command: &str, p: &Value) -> Result<(TrackId, DrumLayer)> {
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if insert(e, track).is_none() {
        return Err(bad(command, "The selected track needs Drum Synth."));
    }
    let note =
        p.get("note").and_then(Value::as_u64).filter(|note| *note <= 127).ok_or_else(|| bad(command, "MIDI note must be between 0 and 127."))?;
    let minimum_velocity = p
        .get("minimum_velocity")
        .map_or(Some(1), Value::as_u64)
        .filter(|velocity| (1..=127).contains(velocity))
        .ok_or_else(|| bad(command, "Minimum velocity must be between 1 and 127."))?;
    Ok((track, DrumLayer { note: note as u8, minimum_velocity: minimum_velocity as u8 }))
}

fn insert(e: &Engine, track: TrackId) -> Option<&Insert> {
    e.session().track(track)?.instrument.as_ref().filter(|i| i.plugin == DRUM_SYNTH_ID)
}

fn load(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, layer) = pad(e, LOAD, p)?;
    let (source, name, frames, channels) = if let Some(id) = p.get("source") {
        if p.get("path").is_some() {
            return Err(bad(LOAD, "Choose a file or a session source."));
        }
        let id = id.as_u64().map(SourceId).ok_or_else(|| bad(LOAD, "Invalid sample source."))?;
        let s = e.session();
        let metadata = s.source(id).ok_or_else(|| bad(LOAD, "Sample source unavailable."))?;
        let audio = s.pool.get(id).ok_or_else(|| bad(LOAD, "Sample source unavailable."))?;
        validate_width(audio.buffer.num_channels())?;
        (id, metadata.name.clone(), audio.frames(), audio.buffer.num_channels())
    } else {
        let path = str_param(p, "path").ok_or_else(|| bad(LOAD, "A sample file or session source is required."))?;
        let name = Path::new(path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("Sample");
        let bytes = crate::io::read_file(path)?;
        let (file, audio) = decode_sample(e, name, &bytes)?;
        validate_width(audio.num_channels())?;
        let (frames, channels) = (audio.frames(), audio.num_channels());
        let source = crate::io::add_source(e.session_mut(), name, audio, None, FileFormat::of(&file));
        (source, name.to_string(), frames, channels)
    };
    let s = e.session_mut();
    let instrument = s.track_mut(track).and_then(|t| t.instrument.as_mut()).ok_or_else(|| bad(LOAD, "The selected track needs Drum Synth."))?;
    set_drum_sample(instrument, layer, Some(source));
    Ok(
        json!({"track": track, "note": layer.note, "minimum_velocity": layer.minimum_velocity, "source": source, "name": name, "frames": frames, "channels": channels}),
    )
}

fn validate_width(channels: u16) -> Result<()> {
    if !(1..=2).contains(&channels) {
        return Err(bad(LOAD, "Drum pads require mono or stereo audio."));
    }
    Ok(())
}

fn clear(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, layer) = pad(e, CLEAR, p)?;
    let cleared = insert(e, track).into_iter().flat_map(drum_samples).find_map(|(pad, source)| (pad == layer).then_some(source));
    if cleared.is_some()
        && let Some(instrument) = e.session_mut().track_mut(track).and_then(|t| t.instrument.as_mut())
    {
        set_drum_sample(instrument, layer, None);
    }
    Ok(json!({"track": track, "note": layer.note, "minimum_velocity": layer.minimum_velocity, "cleared": cleared}))
}
