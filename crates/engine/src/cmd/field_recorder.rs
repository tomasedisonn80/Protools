//! Commands for matching guide edits to synchronized field recorder channels.

use super::{CommandSpec, bad};
use crate::{Engine, Result, cmd, io};
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_model::{ClipId, SourceId};
use std::collections::HashMap;

const REPLACE: &str = "clip.replace_field_recorder_channel";
const MATCHES: &str = "clip.field_recorder_matches";
const EXPAND: &str = "clip.expand_field_recorder";
const MATCH_TAKES: &str = "clip.field_recorder_timecode_takes";
const EXPAND_TAKES: &str = "clip.expand_field_recorder_takes";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "clip.field_recorder_matches",
            "Find Field Recorder Channels",
            [],
            None,
            "{clip?: id, criteria?: {scene, take, roll}} — list matching production recordings, their synchronized offsets and available one-based channels",
            super::always,
            matches
        ),
        cmd!(
            "clip.replace_field_recorder_channel",
            "Replace with Field Recorder Channel...",
            ["Clip"],
            None,
            "{clip?: id, source: id, channel: one-based index, criteria?: {scene, take, roll}} — replace the selected guide source without changing its edit",
            ready,
            replace
        ),
        cmd!(
            "clip.expand_field_recorder",
            "Expand Field Recorder Channels...",
            ["Clip"],
            None,
            "{clips?: [id], recordings?: [{clip: id, source: id}]} — expand selected guide edits onto new microphone tracks; specify a recording for ambiguous matches",
            ready,
            expand
        ),
        cmd!(
            query "clip.field_recorder_timecode_takes",
            "Find Timecode-Matched Alternate Takes",
            [],
            None,
            "{clip?: id} — find unlabeled recordings covering the guide at the original time reference",
            super::always,
            |engine, params| {
                let clip = guide_clip(engine, params, MATCH_TAKES)?;
                serde_json::to_value(io::field_recorder_timecode_takes(engine.session(), clip)?)
                    .map_err(|error| bad(MATCH_TAKES, error.to_string()))
            }
        ),
        cmd!(
            "clip.expand_field_recorder_takes",
            "Expand Timecode Matches to Alternate Takes...",
            ["Clip"],
            None,
            "{clip?: id, recordings: [source IDs]} — add aligned alternate playlists without replacing the active guide",
            ready,
            expand_takes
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
    if e.transport.recording || e.transport.playing { Err("Stop transport before editing field recorder channels".into()) } else { Ok(()) }
}

fn criteria(p: &Value, command: &str) -> Result<io::FieldRecorderCriteria> {
    p.get("criteria")
        .map(|criteria| serde_json::from_value(criteria.clone()).map_err(|error| bad(command, error.to_string())))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn matches(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = guide_clip(e, p, MATCHES)?;
    serde_json::to_value(io::field_recorder_matches_with(e.session(), clip, criteria(p, MATCHES)?)?).map_err(|error| bad(MATCHES, error.to_string()))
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
    let (source, offset) = io::replace_field_recorder_channel(e.session_mut(), clip, candidate, channel, criteria(p, REPLACE)?)?;
    Ok(json!({"clip": clip, "source": source, "recording": candidate, "channel": channel, "source_offset": offset}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordingChoice {
    clip: ClipId,
    source: SourceId,
}

fn expand(e: &mut Engine, p: &Value) -> Result<Value> {
    ready(e).map_err(|reason| bad(EXPAND, reason))?;
    let clips = match p.get("clips") {
        Some(ids) => serde_json::from_value::<Vec<ClipId>>(ids.clone()).map_err(|_| bad(EXPAND, "`clips` must be a list of guide clip IDs"))?,
        None => e.session().edit.selected_clips.clone(),
    };
    let mut choices = HashMap::new();
    if let Some(values) = p.get("recordings") {
        let values =
            serde_json::from_value::<Vec<RecordingChoice>>(values.clone()).map_err(|_| bad(EXPAND, "`recordings` must list clip and source IDs"))?;
        for value in values {
            if choices.insert(value.clip, value.source).is_some() {
                return Err(bad(EXPAND, "choose only one production recording per guide clip"));
            }
        }
    }
    io::expand_field_recorder(e.session_mut(), &clips, &choices)
        .and_then(|result| serde_json::to_value(result).map_err(|error| bad(EXPAND, error.to_string())))
}

fn expand_takes(engine: &mut Engine, params: &Value) -> Result<Value> {
    ready(engine).map_err(|reason| bad(EXPAND_TAKES, reason))?;
    let clip = guide_clip(engine, params, EXPAND_TAKES)?;
    let sources: Vec<SourceId> =
        serde_json::from_value(params["recordings"].clone()).map_err(|_| bad(EXPAND_TAKES, "`recordings` must be a list of source IDs"))?;
    let playlists = io::expand_field_recorder_takes(engine.session_mut(), clip, &sources)?;
    Ok(json!({"clip":clip,"playlists":playlists}))
}
