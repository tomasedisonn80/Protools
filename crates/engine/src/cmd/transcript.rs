use super::{CommandSpec, always, bad, clip_id, str_param};
use crate::{Engine, Result, cmd, transcript};
use serde_json::{Value, json};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("transcript.attach", "Attach Timed Transcript", [], None, "{clip, tsv: clip-relative start_ms TAB end_ms TAB text}", always, attach),
        cmd!(query "transcript.search", "Search Transcript", [], None, "{query}", always, search),
        cmd!(noundo "transcript.locate", "Locate Transcript Result", [], None, "{clip, word}", always, locate),
    ]
}

fn attach(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.attach";
    let clip = clip_id(p, cmd)?;
    let input = str_param(p, "tsv").ok_or_else(|| bad(cmd, "tsv is required"))?;
    let count = transcript::attach(e.session_mut(), clip, input).map_err(|error| bad(cmd, error))?;
    Ok(json!({"words": count}))
}

fn search(e: &mut Engine, p: &Value) -> Result<Value> {
    let query = str_param(p, "query").ok_or_else(|| bad("transcript.search", "query is required"))?;
    Ok(json!({"hits": transcript::search(e.session(), query)}))
}

fn locate(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.locate";
    let clip = clip_id(p, cmd)?;
    let index = p.get("word").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, "word is required"))?;
    let (track, at) = transcript::locate(e.session(), clip, index).ok_or_else(|| bad(cmd, "this occurrence is no longer in the active clip"))?;
    super::edit::select(e, &json!({"tracks": [track.0], "start": at, "exact": true}))?;
    Ok(json!({"track": track, "at": at}))
}
