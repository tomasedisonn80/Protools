//! Reusable audio ranges independent of the clips on the timeline.

use crate::{Engine, Result, cmd, edit};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, ClipId, EditMode, Session, SourceId, TrackKind};
use soundcraft_time::MAX_POSITION;

const PREFIX: &str = "session.captured_clip=";
const CAPTURE: &str = "clip.capture";
const PLACE: &str = "clip.place_captured";

fn decode(flag: &str) -> Option<Clip> {
    let encoded = flag.strip_prefix(PREFIX)?;
    serde_json::from_str::<Clip>(encoded).ok().filter(|clip| clip.is_audio() && clip.length > 0)
}

/// Project-owned Clip List entries. The namespaced records travel in older session readers too.
pub fn list(session: &Session) -> impl Iterator<Item = Clip> + '_ {
    session.edit.flags.range(PREFIX.to_string()..).take_while(|flag| flag.starts_with(PREFIX)).filter_map(|flag| decode(flag))
}

pub(crate) fn sources(session: &Session) -> impl Iterator<Item = SourceId> + '_ {
    list(session).filter_map(|clip| clip.source())
}

pub(crate) fn remove(session: &mut Session, ids: &std::collections::BTreeSet<ClipId>) {
    session.edit.flags.retain(|flag| decode(flag).is_none_or(|clip| !ids.contains(&clip.id)));
}

pub(crate) fn capture(engine: &mut Engine, params: &Value) -> Result<Value> {
    let range = cmd::range_param(engine, CAPTURE, params)?;
    let name = cmd::str_param(params, "name").unwrap_or("Captured").trim();
    if name.is_empty() || range.is_empty() {
        return Err(cmd::bad(CAPTURE, "select a nonempty audio range and enter a clip name"));
    }
    let session = engine.session();
    let mut clips: Vec<_> = cmd::clip_ids_param(engine, params)
        .into_iter()
        .filter_map(|id| session.find_clip(id).map(|(_, clip)| clip))
        .filter(|clip| clip.is_audio())
        .filter_map(|clip| edit::clip_intersection(clip, range, edit::TimeCtx::of(session)))
        .collect();
    if clips.is_empty() {
        return Err(cmd::bad(CAPTURE, "the range doesn't contain selected audio"));
    }
    let session = engine.session_mut();
    let many = clips.len() > 1;
    for (index, clip) in clips.iter_mut().enumerate() {
        clip.name = if many { format!("{name} {}", index + 1) } else { name.to_owned() };
        clip.id = session.new_clip_id();
        clip.start = 0;
        clip.edit_locked = false;
        clip.time_locked = false;
        clip.auto_name = None;
        let encoded = serde_json::to_string(clip).map_err(|error| cmd::bad(CAPTURE, error.to_string()))?;
        session.edit.flags.insert(format!("{PREFIX}{encoded}"));
    }
    let ids: Vec<_> = clips.into_iter().map(|clip| clip.id).collect();
    Ok(json!({"clips": ids.len(), "ids": ids}))
}

pub(crate) fn place(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = params.get("capture").and_then(Value::as_u64).map(ClipId).ok_or_else(|| cmd::bad(PLACE, "`capture` id is required"))?;
    let session = engine.session();
    let mut clip = list(session).find(|clip| clip.id == id).ok_or_else(|| cmd::bad(PLACE, "no captured clip with that id"))?;
    let source = clip.source().and_then(|id| session.source(id)).ok_or_else(|| cmd::bad(PLACE, "the captured clip's audio source is missing"))?;
    let format = ChannelFormat::for_channels(usize::from(source.channels));
    let destination = cmd::track_param(engine, PLACE, params, "track")?;
    let at = cmd::position_param(engine, PLACE, params, "at")?.unwrap_or(session.edit.selection.start).clamp(0, MAX_POSITION);
    let session = engine.session_mut();
    let track = match destination {
        Some(track) if session.track(track).is_some_and(|track| track.kind == TrackKind::Audio) => track,
        Some(_) => return Err(cmd::bad(PLACE, "captured audio belongs on an audio track")),
        None => {
            let track = session.add_track(TrackKind::Audio, format, Some(&clip.name));
            crate::no_input::assign_first_input(session, track)
        }
    };
    let shuffle = session.edit.edit_mode == EditMode::Shuffle;
    let at = if shuffle { edit::shuffle_slot(session, track, at, &[]) } else { at };
    if at > MAX_POSITION.saturating_sub(clip.length) {
        return Err(cmd::bad(PLACE, "the captured clip does not fit at that timeline position"));
    }
    if shuffle {
        edit::make_room(session, track, at, clip.length).map_err(|reason| cmd::bad(PLACE, reason))?;
    }
    clip.id = session.new_clip_id();
    clip.start = at;
    let id = clip.id;
    edit::place_clip(session, track, clip);
    Ok(json!({"clip": id, "track": track}))
}
