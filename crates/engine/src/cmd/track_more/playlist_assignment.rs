use crate::cmd::{bad, more_util::activate_playlist, track_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{MAX_NAME_CHARS, Session, Track, TrackId, TrackKind};

const CMD: &str = "track.playlist_assign";

/// Audio playlists currently inherit their track's format and timebase. A whole
/// playlist can move where those settings continue to describe its audio.
pub fn playlist_assignment_compatible(source: &Track, destination: &Track) -> bool {
    source.id != destination.id
        && source.ticks_timebase == destination.ticks_timebase
        && ((source.kind.is_midi() && destination.kind.is_midi())
            || (source.kind == TrackKind::Audio && destination.kind == TrackKind::Audio && source.format == destination.format))
}

pub(super) fn assign(engine: &mut Engine, params: &Value) -> Result<Value> {
    let source_id = track_param(engine, CMD, params, "from_track")?.ok_or_else(|| bad(CMD, "`from_track` required"))?;
    let destination_id = track_param(engine, CMD, params, "track")?.ok_or_else(|| bad(CMD, "`track` required"))?;
    let index = params
        .get("playlist")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| bad(CMD, "give an alternate playlist index"))?;
    let s = engine.session();
    let source = s.track(source_id).ok_or_else(|| bad(CMD, "source track is unavailable"))?;
    let destination = s.track(destination_id).ok_or_else(|| bad(CMD, "receiving track is unavailable"))?;
    if !playlist_assignment_compatible(source, destination) {
        return Err(bad(CMD, "choose a different track with matching media type, audio format and timebase"));
    }
    if index == source.active_playlist || index >= source.playlists.len() {
        return Err(bad(CMD, "choose an inactive playlist on the source track"));
    }

    let lane_height = soundcraft_model::playlist_lane::height(&s.edit, source_id, index);
    let s = engine.session_mut();
    let source = s.track_mut(source_id).ok_or_else(|| bad(CMD, "source track is unavailable"))?;
    let moved = source.playlists.remove(index);
    if source.active_playlist > index {
        source.active_playlist -= 1;
    }
    reindex_designations(s, source_id, |old| match old.cmp(&index) {
        std::cmp::Ordering::Less => Some(old),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(old - 1),
    });
    let destination = s.track_mut(destination_id).ok_or_else(|| bad(CMD, "receiving track is unavailable"))?;
    let new_index = destination.playlists.len();
    destination.playlists.push(moved);
    soundcraft_model::playlist_lane::set_height(&mut s.edit, destination_id, new_index, lane_height);
    activate_playlist(s, destination_id, new_index);
    Ok(json!({"track": destination_id, "playlist": new_index}))
}

pub(super) fn rename(engine: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "track.playlist_rename";
    let (track, index) = selected(engine, params, CMD)?;
    let name = params.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty());
    let Some(name) = name else { return Err(bad(CMD, "enter a playlist name")) };
    let name: String = name.chars().take(MAX_NAME_CHARS).collect();
    let id = track.id;
    if track.playlists[index].name != name
        && let Some(track) = engine.session_mut().track_mut(id)
    {
        track.playlists[index].name.clone_from(&name);
    }
    Ok(json!({"track": id, "index": index, "name": name}))
}

pub(super) fn delete(engine: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "track.playlist_delete";
    let (id, order, deleted, removed_clips) = {
        let track = target_track(engine, params, CMD)?;
        let mut indices = if let Some(values) = params.get("indices") {
            let values = values.as_array().filter(|values| !values.is_empty()).ok_or_else(|| bad(CMD, "select at least one alternate playlist"))?;
            values.iter().map(|value| alternate_index(track, value, CMD)).collect::<Result<Vec<_>>>()?
        } else {
            vec![selected(engine, params, CMD)?.1]
        };
        indices.sort_unstable();
        indices.dedup();
        let order: Vec<_> = (0..track.playlists.len()).filter(|index| indices.binary_search(index).is_err()).collect();
        let removed_clips: std::collections::HashSet<_> = indices.iter().flat_map(|&i| track.playlists[i].clips.iter().map(|clip| clip.id)).collect();
        (track.id, order, indices.len(), removed_clips)
    };
    let s = engine.session_mut();
    apply_order(s, id, &order);
    s.edit.selected_clips.retain(|clip| !removed_clips.contains(clip));
    Ok(json!({"track": id, "deleted": deleted}))
}

pub(super) fn reorder(engine: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "track.playlist_reorder";
    let (track, index) = selected(engine, params, CMD)?;
    let to = alternate_index(track, &params["to"], CMD)?;
    let id = track.id;
    if index != to {
        let mut order: Vec<_> = (0..track.playlists.len()).collect();
        order.remove(index);
        order.insert(to, index);
        apply_order(engine.session_mut(), id, &order);
    }
    Ok(json!({"track": id, "index": to, "moved": index != to}))
}

pub(super) fn resize(engine: &mut Engine, params: &Value) -> Result<Value> {
    use soundcraft_model::playlist_lane;

    const CMD: &str = "track.playlist_lane_height";
    let (track, index) = selected(engine, params, CMD)?;
    let id = track.id;
    let value = match params.get("height") {
        Some(Value::Null) => playlist_lane::DEFAULT_HEIGHT,
        Some(height) => height
            .as_f64()
            .filter(|height| height.is_finite())
            .map(|height| (height as f32).clamp(playlist_lane::MIN_HEIGHT, playlist_lane::MAX_HEIGHT))
            .ok_or_else(|| bad(CMD, "give a finite lane height in points or null to reset"))?,
        None => return Err(bad(CMD, "`height` required")),
    };
    if playlist_lane::height(&engine.session().edit, id, index) != value {
        playlist_lane::set_height(&mut engine.session_mut().edit, id, index, value);
    }
    Ok(json!({"track": id, "index": index, "height": value}))
}

fn target_track<'a>(engine: &'a Engine, params: &Value, command: &str) -> Result<&'a Track> {
    let id = track_param(engine, command, params, "track")?.ok_or_else(|| bad(command, "`track` required"))?;
    engine.session().track(id).ok_or_else(|| bad(command, "track is unavailable"))
}

fn alternate_index(track: &Track, value: &Value, command: &str) -> Result<usize> {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|&index| index != track.active_playlist && index < track.playlists.len())
        .ok_or_else(|| bad(command, "choose an inactive playlist"))
}

fn selected<'a>(engine: &'a Engine, params: &Value, command: &str) -> Result<(&'a Track, usize)> {
    let track = target_track(engine, params, command)?;
    let index = alternate_index(track, &params["index"], command)?;
    if params.get("expected_name").is_some_and(|value| value.as_str() != Some(&track.playlists[index].name)) {
        return Err(bad(command, "the chosen playlist changed before the edit"));
    }
    Ok((track, index))
}

fn apply_order(session: &mut Session, id: TrackId, order: &[usize]) {
    let Some(track) = session.track_mut(id) else { return };
    let remap = |previous| order.iter().position(|&index| index == previous);
    let Some(active) = remap(track.active_playlist) else { return };
    let mut old: Vec<_> = std::mem::take(&mut track.playlists).into_iter().map(Some).collect();
    track.playlists = order.iter().filter_map(|&index| old.get_mut(index).and_then(Option::take)).collect();
    track.active_playlist = active;
    reindex_designations(session, id, remap);
}

fn reindex_designations(session: &mut Session, track: TrackId, remap: impl Fn(usize) -> Option<usize>) {
    for kind in ["target", "recent"] {
        let key = format!("playlist.{kind}.{}", track.0);
        if let Some(index) = session.edit.values.get_mut(&key).filter(|index| index.is_finite() && **index >= 0.0) {
            if let Some(next) = remap(*index as usize) {
                *index = next as f64;
            } else {
                session.edit.values.remove(&key);
            }
        }
    }
    soundcraft_model::playlist_lane::reindex(&mut session.edit, track, remap);
}

#[cfg(test)]
mod tests {
    use super::{Engine, TrackKind, assign, json};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Playlist};
    use std::sync::Arc;

    #[test]
    fn assigning_an_inactive_playlist_preserves_the_take_and_repairs_indices() {
        let mut engine = Engine::default();
        let s = engine.session_mut();
        let from = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source"));
        let to = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Receive"));
        let samples = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Samples"));
        let mono = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono"));
        let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 500], vec![-0.5; 500]] };
        let media = crate::io::add_source(s, "Recorded take", audio, None, FileFormat::Wav);
        let first = Clip::audio(s.new_clip_id(), "First edit", media, 25, 240, 100);
        let second = Clip::audio(s.new_clip_id(), "Second edit", media, 200, 390, 75);
        let take = Playlist { name: "Take A".into(), clips: vec![first.clone(), second.clone()] };
        let source = s.track_mut(from).unwrap();
        source.playlists.insert(0, take.clone());
        source.playlists.push(Playlist::new("Source comp"));
        source.active_playlist = 2;
        for track in [from, to, mono] {
            s.track_mut(track).unwrap().ticks_timebase = true;
        }
        s.edit.values.insert(format!("playlist.target.{}", from.0), 0.0);
        s.edit.values.insert(format!("playlist.recent.{}", from.0), 1.0);
        let original = engine.session_arc();

        let args = |track, playlist| json!({"track": track, "from_track": from, "playlist": playlist});
        assert!(assign(&mut engine, &args(samples, 0)).unwrap_err().to_string().contains("timebase"));
        assert!(assign(&mut engine, &args(mono, 0)).unwrap_err().to_string().contains("format"));
        assert!(assign(&mut engine, &args(to, 2)).unwrap_err().to_string().contains("inactive"));
        assert!(Arc::ptr_eq(&original, &engine.session_arc()));
        assert_eq!(assign(&mut engine, &args(to, 0)).unwrap(), json!({"track": to, "playlist": 1}));

        let s = engine.session();
        let source = s.track(from).unwrap();
        let destination = s.track(to).unwrap();
        assert_eq!(source.playlist(), original.track(from).unwrap().playlist());
        assert_eq!(source.active_playlist, 1);
        assert!(source.playlists.iter().all(|playlist| playlist.name != take.name));
        assert_eq!(destination.playlist(), Some(&take));
        assert_eq!(destination.playlists[0], original.track(to).unwrap().playlists[0]);
        assert_eq!(s.edit.values[&format!("playlist.recent.{}", from.0)], 0.0);
        assert!(!s.edit.values.contains_key(&format!("playlist.target.{}", from.0)));
        assert_eq!(s.edit.values[&format!("playlist.recent.{}", to.0)], 0.0);
        assert!(source.ticks_timebase && destination.ticks_timebase);
        assert_eq!(s.sources, original.sources);
        for id in [first.id, second.id] {
            assert_eq!(s.all_clips().filter(|clip| clip.id == id).count(), 1);
        }
    }
}
