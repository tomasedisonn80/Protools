use super::{CommandSpec, bad, has_selection, sampler::decode_sample, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{
    FileFormat, Insert, SourceId, TrackId,
    drum_samples::{
        DRUM_SYNTH_ID, DrumLayer, DrumSample, MAX_DRUM_SAMPLE_GAIN, MAX_DRUM_SAMPLE_SLOT, drum_samples, set_drum_delay_send, set_drum_round_robin,
        set_drum_sample,
    },
};
use std::path::Path;

const LOAD: &str = "mix.drum_pad_load";
const CLEAR: &str = "mix.drum_pad_clear";
const GAIN: &str = "mix.drum_pad_gain";
const ROUND_ROBIN: &str = "mix.drum_pad_round_robin";
const DELAY_SEND: &str = "mix.drum_pad_delay_send";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "mix.drum_pad_load",
            "Load Drum Pad Sample",
            [],
            None,
            "{track?, note, minimum_velocity?, slot?, gain_percent?, path|source}: load an audio file or use an existing session source for one note in Drum Synth",
            has_selection,
            load
        ),
        cmd!(
            "mix.drum_pad_clear",
            "Clear Drum Pad Sample",
            [],
            None,
            "{track?, note, minimum_velocity?, slot?}: clear one sample from the velocity layer",
            has_selection,
            clear
        ),
        cmd!(
            "mix.drum_pad_gain",
            "Set Drum Pad Sample Gain",
            [],
            None,
            "{track?, note, minimum_velocity?, slot?, gain_percent}: set one sample's gain",
            has_selection,
            set_gain
        ),
        cmd!(
            "mix.drum_pad_round_robin",
            "Set Drum Pad Round Robin",
            [],
            None,
            "{track?, note, enabled}: cycle sample slots by velocity band, restarting on stop, seek, or pad edits",
            has_selection,
            round_robin
        ),
        cmd!(
            "mix.drum_pad_delay_send",
            "Set Drum Pad Delay Send",
            [],
            None,
            "{track?, note, percent}: set this pad’s send to the instrument’s internal delay (0–100)",
            has_selection,
            delay_send
        ),
    ]
}

pub(super) fn drum_track(e: &Engine, command: &str, p: &Value) -> Result<TrackId> {
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if insert(e, track).is_none() {
        return Err(bad(command, "The selected track needs Drum Synth."));
    }
    Ok(track)
}

fn track_note(e: &Engine, command: &str, p: &Value) -> Result<(TrackId, u8)> {
    let track = drum_track(e, command, p)?;
    let note =
        p.get("note").and_then(Value::as_u64).filter(|note| *note <= 127).ok_or_else(|| bad(command, "MIDI note must be between 0 and 127."))?;
    Ok((track, note as u8))
}

fn pad(e: &Engine, command: &str, p: &Value) -> Result<(TrackId, DrumLayer)> {
    let (track, note) = track_note(e, command, p)?;
    let minimum_velocity = p
        .get("minimum_velocity")
        .map_or(Some(1), Value::as_u64)
        .filter(|velocity| (1..=127).contains(velocity))
        .ok_or_else(|| bad(command, "Minimum velocity must be between 1 and 127."))?;
    let slot = p
        .get("slot")
        .map_or(Some(1), Value::as_u64)
        .filter(|slot| *slot > 0 && *slot <= u64::from(MAX_DRUM_SAMPLE_SLOT))
        .ok_or_else(|| bad(command, "Sample slot must be between 1 and 24."))?;
    Ok((track, DrumLayer { note, minimum_velocity: minimum_velocity as u8, slot: slot as u8 }))
}

fn insert(e: &Engine, track: TrackId) -> Option<&Insert> {
    e.session().track(track)?.instrument.as_ref().filter(|i| i.plugin == DRUM_SYNTH_ID)
}

fn assigned(e: &Engine, track: TrackId, layer: DrumLayer) -> Option<DrumSample> {
    insert(e, track).into_iter().flat_map(drum_samples).find_map(|(slot, sample)| (slot == layer).then_some(sample))
}

fn sample_gain(command: &str, value: &Value) -> Result<f32> {
    value
        .as_f64()
        .filter(|gain| (0.0..=100.0 * f64::from(MAX_DRUM_SAMPLE_GAIN)).contains(gain))
        .map(|gain| (gain * 0.01) as f32)
        .ok_or_else(|| bad(command, "Sample gain must be between 0 and 200 percent."))
}

fn load(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, layer) = pad(e, LOAD, p)?;
    let gain =
        p.get("gain_percent").map_or_else(|| Ok(assigned(e, track, layer).map_or(1.0, |sample| sample.gain)), |gain| sample_gain(LOAD, gain))?;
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
    set_drum_sample(instrument, layer, Some(DrumSample { source, gain }));
    Ok(
        json!({"track": track, "note": layer.note, "minimum_velocity": layer.minimum_velocity, "slot": layer.slot, "gain_percent": gain * 100.0, "source": source, "name": name, "frames": frames, "channels": channels}),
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
    let cleared = assigned(e, track, layer).map(|sample| sample.source);
    if cleared.is_some()
        && let Some(instrument) = e.session_mut().track_mut(track).and_then(|t| t.instrument.as_mut())
    {
        set_drum_sample(instrument, layer, None);
    }
    Ok(json!({"track": track, "note": layer.note, "minimum_velocity": layer.minimum_velocity, "slot": layer.slot, "cleared": cleared}))
}

fn set_gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, layer) = pad(e, GAIN, p)?;
    let gain = sample_gain(GAIN, &p["gain_percent"])?;
    let sample = assigned(e, track, layer).ok_or_else(|| bad(GAIN, "This slot has no assigned sample."))?;
    if gain != sample.gain
        && let Some(instrument) = e.session_mut().track_mut(track).and_then(|t| t.instrument.as_mut())
    {
        set_drum_sample(instrument, layer, Some(DrumSample { gain, ..sample }));
    }
    Ok(json!({"track": track, "note": layer.note, "minimum_velocity": layer.minimum_velocity, "slot": layer.slot, "gain_percent": gain * 100.0}))
}

fn round_robin(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, note) = track_note(e, ROUND_ROBIN, p)?;
    let enabled = p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(ROUND_ROBIN, "Round Robin requires an enabled state."))?;
    if let Some(instrument) = e.session_mut().track_mut(track).and_then(|t| t.instrument.as_mut()) {
        set_drum_round_robin(instrument, note, enabled);
    }
    Ok(json!({"track": track, "note": note, "enabled": enabled}))
}

fn delay_send(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, note) = track_note(e, DELAY_SEND, p)?;
    let percent = p
        .get("percent")
        .and_then(Value::as_u64)
        .filter(|&value| value <= 100)
        .ok_or_else(|| bad(DELAY_SEND, "Delay send must be between 0 and 100 percent."))? as u8;
    if let Some(instrument) = e.session_mut().track_mut(track).and_then(|t| t.instrument.as_mut()) {
        set_drum_delay_send(instrument, note, percent);
    }
    Ok(json!({"track":track,"note":note,"percent":percent}))
}
