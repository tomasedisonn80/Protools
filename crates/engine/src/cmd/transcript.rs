use super::{CommandSpec, always, bad, clip_id, position_param, range_param, str_param, track_param, tracks_required};
use crate::{Engine, Result, cmd, transcript};
use serde_json::{Value, json};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("transcript.attach", "Attach Timed Transcript", [], None, "{clip, tsv: clip-relative start_ms TAB end_ms TAB text}", always, attach),
        cmd!("transcript.auto_track", "Keep Track Transcribed", [], None, "{track, enabled}", always, auto_track),
        cmd!("transcript.attach_automatic", "Attach Automatic Track Transcript", [], None, "{track, clip, tsv}", always, attach_automatic),
        cmd!(
            "transcript.attach_channels",
            "Attach Channel Transcripts",
            [],
            None,
            "{clip, channels: [clip-relative timed transcript TSV per source channel, including empty channels]}",
            always,
            attach_channels
        ),
        cmd!(
            "transcript.correct",
            "Correct Transcript Word",
            [],
            None,
            "{clip, word, expected: previous text, text: corrected text}",
            always,
            correct
        ),
        cmd!(
            "transcript.spot",
            "Spot Transcript Phrase",
            [],
            None,
            "{clip, word: first word index, count: 1..32, expected: phrase text, track, at: timeline position}",
            always,
            spot
        ),
        cmd!(
            "transcript.separate",
            "Separate at Transcript Boundaries",
            [],
            None,
            "{mode: sentence|speaker, tracks?, start?, end?} — uses the Edit selection by default",
            always,
            separate
        ),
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

fn auto_track(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.auto_track";
    let track = track_param(e, cmd, p, "track")?.ok_or_else(|| bad(cmd, "track is required"))?;
    if !e.session().track(track).is_some_and(|track| track.kind == soundcraft_model::TrackKind::Audio) {
        return Err(bad(cmd, "Choose an audio track for automatic transcription."));
    }
    let enabled = p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(cmd, "enabled must be true or false"))?;
    transcript::set_auto_track(e.session_mut(), track, enabled);
    Ok(json!({"track":track,"enabled":enabled}))
}

fn attach_automatic(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.attach_automatic";
    let track = track_param(e, cmd, p, "track")?.ok_or_else(|| bad(cmd, "track is required"))?;
    let clip = clip_id(p, cmd)?;
    let tsv = str_param(p, "tsv").ok_or_else(|| bad(cmd, "tsv is required"))?;
    let count = transcript::attach_automatic(e.session_mut(), track, clip, tsv).map_err(|error| bad(cmd, error))?;
    Ok(json!({"words":count}))
}

fn attach_channels(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.attach_channels";
    let clip = clip_id(p, cmd)?;
    let channels =
        p.get("channels").and_then(Value::as_array).ok_or_else(|| bad(cmd, "channels must contain one timed-text string per source channel"))?;
    let channels: Vec<_> =
        channels.iter().map(|value| value.as_str().ok_or_else(|| bad(cmd, "each channel must be a timed-text string"))).collect::<Result<_>>()?;
    let count = transcript::attach_channels(e.session_mut(), clip, &channels).map_err(|error| bad(cmd, error))?;
    Ok(json!({"words": count, "channels":channels.len()}))
}

fn correct(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.correct";
    let clip = clip_id(p, cmd)?;
    let index = p.get("word").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, "word is required"))?;
    let expected = str_param(p, "expected").ok_or_else(|| bad(cmd, "expected text is required"))?;
    let replacement = str_param(p, "text").ok_or_else(|| bad(cmd, "replacement text is required"))?;
    let text = transcript::correct(e.session_mut(), clip, index, expected, replacement).map_err(|error| bad(cmd, error))?;
    Ok(json!({"text":text}))
}

fn spot(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.spot";
    let clip = clip_id(p, cmd)?;
    let integer =
        |name| p.get(name).and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, format!("{name} is required")));
    let word = integer("word")?;
    let count = integer("count")?;
    let expected = str_param(p, "expected").ok_or_else(|| bad(cmd, "expected phrase text is required"))?;
    let track = track_param(e, cmd, p, "track")?.ok_or_else(|| bad(cmd, "track is required"))?;
    let at = position_param(e, cmd, p, "at")?.ok_or_else(|| bad(cmd, "at is required"))?;
    let placed = transcript::spot_phrase(e.session_mut(), clip, word, count, expected, track, at).map_err(|error| bad(cmd, error))?;
    Ok(json!({"clip":placed,"track":track,"at":at}))
}

fn separate(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "transcript.separate";
    let mode = match str_param(p, "mode") {
        Some("sentence") => transcript::Boundary::Sentence,
        Some("speaker") => transcript::Boundary::Speaker,
        _ => return Err(bad(cmd, "mode must be sentence or speaker")),
    };
    let selection = range_param(e, cmd, p)?;
    if selection.is_empty() {
        return Err(bad(cmd, "select a nonempty edit range"));
    }
    let tracks = tracks_required(e, cmd, p)?;
    Ok(json!({"splits":transcript::separate(e.session_mut(), &tracks, selection, mode)}))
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
