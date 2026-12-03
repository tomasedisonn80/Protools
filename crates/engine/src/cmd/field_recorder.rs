//! Commands for matching one guide edit to a synchronized field recorder channel.

use super::{CommandSpec, bad};
use crate::{Engine, Result, cmd, io};
use serde_json::{Value, json};
use soundcraft_model::{ClipId, SourceId};

const REPLACE: &str = "clip.replace_field_recorder_channel";
const MATCHES: &str = "clip.field_recorder_matches";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "clip.field_recorder_matches",
            "Find Field Recorder Channels",
            [],
            None,
            "{clip?: id} — list imported scene/take matches, their synchronized offsets and available one-based channels",
            super::always,
            matches
        ),
        cmd!(
            "clip.replace_field_recorder_channel",
            "Replace with Field Recorder Channel...",
            ["Clip"],
            None,
            "{clip?: id, source: id, channel: one-based index} — replace the selected guide source without changing its edit",
            ready,
            replace
        ),
    ]
}

fn guide_clip(e: &Engine, p: &Value, command: &str) -> Result<ClipId> {
    if let Some(clip) = p.get("clip") {
        return clip.as_u64().map(ClipId).ok_or_else(|| bad(command, "`clip` must be a clip ID"));
    }
    match e.session().edit.selected_clips.as_slice() {
        [clip] => Ok(*clip),
        _ => Err(bad(command, "select one guide clip")),
    }
}

fn ready(e: &Engine) -> std::result::Result<(), String> {
    if e.transport.recording || e.transport.playing { Err("Stop transport before replacing the guide clip".into()) } else { Ok(()) }
}

fn matches(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = guide_clip(e, p, MATCHES)?;
    serde_json::to_value(io::field_recorder_matches(e.session(), clip)?).map_err(|error| bad(MATCHES, error.to_string()))
}

fn replace(e: &mut Engine, p: &Value) -> Result<Value> {
    ready(e).map_err(|reason| bad(REPLACE, reason))?;
    let clip = guide_clip(e, p, REPLACE)?;
    let candidate = p.get("source").and_then(Value::as_u64).map(SourceId).ok_or_else(|| bad(REPLACE, "`source` must be a recording source ID"))?;
    let channel = p
        .get("channel")
        .and_then(Value::as_u64)
        .and_then(|index| u16::try_from(index).ok())
        .filter(|index| *index > 0)
        .ok_or_else(|| bad(REPLACE, "`channel` must be a positive one-based channel number"))?;
    let (source, offset) = io::replace_field_recorder_channel(e.session_mut(), clip, candidate, channel)?;
    Ok(json!({"clip": clip, "source": source, "recording": candidate, "channel": channel, "source_offset": offset}))
}
