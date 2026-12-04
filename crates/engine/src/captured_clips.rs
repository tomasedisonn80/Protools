//! Reusable audio ranges and imported MIDI clips independent of the timeline.

use crate::{Engine, Result, cmd, edit};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, EditMode, Session, SourceId, TrackKind};
use soundcraft_time::MAX_POSITION;

const PREFIX: &str = "session.captured_clip=";
const CAPTURE: &str = "clip.capture";
const PLACE: &str = "clip.place_captured";

fn decode(flag: &str) -> Option<Clip> {
    let encoded = flag.strip_prefix(PREFIX)?;
    serde_json::from_str::<Clip>(encoded).ok().filter(|clip| !clip.is_video() && clip.length > 0)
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

pub(crate) fn store(session: &mut Session, clip: &Clip, command: &str) -> Result<()> {
    let encoded = serde_json::to_string(clip).map_err(|error| cmd::bad(command, error.to_string()))?;
    session.edit.flags.insert(format!("{PREFIX}{encoded}"));
    Ok(())
}

pub(crate) fn convert_copy_rate(session: &mut Session, scale: crate::io::copy_rate::CopyRate) -> Result<()> {
    let records: Vec<_> = session.edit.flags.iter().filter_map(|flag| decode(flag).map(|clip| (flag.clone(), clip))).collect();
    for (original, mut clip) in records {
        scale.clip(&mut clip)?;
        session.edit.flags.remove(&original);
        store(session, &clip, "session.save_copy")?;
    }
    Ok(())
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
        store(session, clip, CAPTURE)?;
    }
    let ids: Vec<_> = clips.into_iter().map(|clip| clip.id).collect();
    Ok(json!({"clips": ids.len(), "ids": ids}))
}

pub(crate) fn place(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = params.get("capture").and_then(Value::as_u64).map(ClipId).ok_or_else(|| cmd::bad(PLACE, "`capture` id is required"))?;
    let session = engine.session();
    let mut clip = list(session).find(|clip| clip.id == id).ok_or_else(|| cmd::bad(PLACE, "no captured clip with that id"))?;
    let (kind, format) = if clip.is_audio() {
        let source = clip.source().and_then(|id| session.source(id)).ok_or_else(|| cmd::bad(PLACE, "the captured clip's audio source is missing"))?;
        (TrackKind::Audio, ChannelFormat::for_channels(usize::from(source.channels)))
    } else {
        (TrackKind::Midi, ChannelFormat::Mono)
    };
    let destination = cmd::track_param(engine, PLACE, params, "track")?;
    if let Some(track) = destination
        && !session.track(track).is_some_and(|track| if kind == TrackKind::Midi { track.kind.is_midi() } else { track.kind == kind })
    {
        let message =
            if kind == TrackKind::Midi { "captured MIDI belongs on a MIDI or Instrument track" } else { "captured audio belongs on an audio track" };
        return Err(cmd::bad(PLACE, message));
    }
    let at = cmd::position_param(engine, PLACE, params, "at")?.unwrap_or(session.edit.selection.start).clamp(0, MAX_POSITION);
    let session = engine.session_mut();
    let track = destination.unwrap_or_else(|| {
        let track = session.add_track(kind, format, Some(&clip.name));
        if kind == TrackKind::Audio { crate::no_input::assign_first_input(session, track) } else { track }
    });
    let shuffle = session.edit.edit_mode == EditMode::Shuffle;
    let at = if shuffle { edit::shuffle_slot(session, track, at, &[]) } else { at };
    if let ClipContent::Midi { sequence } = &clip.content {
        clip.length = crate::io::midi_clip_length(sequence, &session.tempo, session.sample_rate, at);
    }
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
