use super::{Engine, Result, Value, bad, json, position_param, track_param};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, FileFormat, Session, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range};

const COMMAND: &str = "clip.render_midi";

/// The clip's instrument runs in its own strip format, including stereo rendering for a mono instrument.
pub fn midi_render_format(s: &Session, clip: &Clip, track: TrackId) -> Option<ChannelFormat> {
    let source = s.track(track)?;
    if !matches!(clip.content, ClipContent::Midi { .. })
        || !source.kind.is_midi()
        || source.inactive
        || source.instrument.as_ref().is_none_or(|insert| !insert.active || insert.bypass)
        || source.format.channels() > soundcraft_mix::MAX_CHANNELS
    {
        return None;
    }
    let width = soundcraft_mix::track_processing_width(source.kind, source.format, soundcraft_mix::main_channels(s));
    Some(if width == source.channels() { source.format } else { ChannelFormat::for_channels(width) })
}

pub(super) fn render(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = p.get("clip").and_then(Value::as_u64).map(soundcraft_model::ClipId).ok_or_else(|| bad(COMMAND, "`clip` must be a MIDI clip ID"))?;
    let destination = track_param(e, COMMAND, p, "track")?.ok_or_else(|| bad(COMMAND, "choose a destination audio track"))?;
    let at = position_param(e, COMMAND, p, "at")?.ok_or_else(|| bad(COMMAND, "`at` must give the destination position"))?;
    let s = e.session();
    let (from, clip) = s.find_clip(id).ok_or_else(|| bad(COMMAND, "the source clip does not exist"))?;
    let format = midi_render_format(s, clip, from).ok_or_else(|| bad(COMMAND, "choose a MIDI clip on a track with an active instrument"))?;
    let target = s.track(destination).ok_or_else(|| bad(COMMAND, "the destination track does not exist"))?;
    if target.kind != TrackKind::Audio || target.inactive || target.frozen || target.format != format {
        return Err(bad(COMMAND, format!("choose an active, unfrozen {} audio track for the rendered clip", format.label())));
    }
    let length = clip.length;
    let end = at.checked_add(length).filter(|&end| end <= MAX_POSITION);
    let span = end
        .filter(|&end| at >= 0 && end > at)
        .map(|end| Range::new(at, end))
        .ok_or_else(|| bad(COMMAND, "the clip would land outside the timeline"))?;
    if crate::edit::holds_locked(s, destination, span) {
        return Err(bad(COMMAND, crate::edit::LOCKED_IN_RANGE));
    }

    let mut snapshot = s.clone();
    for track in &mut snapshot.tracks {
        if track.id == from {
            if let Some(playlist) = track.playlist_mut() {
                playlist.clips.retain(|clip| clip.id == id);
            }
        } else {
            track.inactive = true;
        }
    }
    let audio = soundcraft_mix::render_track_insert_prefix(&snapshot, from, clip.range(), soundcraft_model::INSERT_SLOTS - 1)
        .filter(|audio| audio.len() == format.channels() && audio.iter().all(|channel| channel.len() as i64 == length))
        .ok_or_else(|| bad(COMMAND, "the clip could not be rendered; check the offline render limit and active instrument and inserts"))?;
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: audio };
    let label = format!("{} (Audio)", clip.name);
    let s = e.session_mut();
    let file = crate::io::add_source(s, &label, buffer, None, FileFormat::Wav);
    let rendered = s.new_clip_id();
    crate::edit::place_clip(s, destination, Clip::audio(rendered, label, file, 0, at, length));
    Ok(json!({"clip": rendered, "source": file}))
}
