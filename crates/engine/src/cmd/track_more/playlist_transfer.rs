use crate::cmd::{bad, clip_id, position_param, track_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, Track, TrackKind};

const CMD: &str = "track.playlist_move_clip";

fn index(params: &Value, key: &str) -> Result<usize> {
    params.get(key).and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok()).ok_or_else(|| bad(CMD, format!("invalid `{key}` index")))
}

fn compatible(source: &Track, destination: &Track, clip: &Clip) -> bool {
    match clip.content {
        ClipContent::Audio { .. } => source.kind == TrackKind::Audio && destination.kind == TrackKind::Audio && source.format == destination.format,
        ClipContent::Midi { .. } => source.kind.is_midi() && destination.kind.is_midi(),
        ClipContent::Video { .. } => false,
    }
}

pub(super) fn move_clip(engine: &mut Engine, params: &Value) -> Result<Value> {
    let source_id = track_param(engine, CMD, params, "track")?.ok_or_else(|| bad(CMD, "`track` required"))?;
    let destination_id = track_param(engine, CMD, params, "to_track")?.ok_or_else(|| bad(CMD, "`to_track` required"))?;
    let source_index = index(params, "playlist")?;
    let destination_index = index(params, "to_playlist")?;
    let id = clip_id(params, CMD)?;
    let session = engine.session();
    let source = session.track(source_id).ok_or_else(|| bad(CMD, "source track is unavailable"))?;
    let destination = session.track(destination_id).ok_or_else(|| bad(CMD, "destination track is unavailable"))?;
    let source_playlist = source.playlists.get(source_index).filter(|_| source_index != source.active_playlist);
    let source_playlist = source_playlist.ok_or_else(|| bad(CMD, "choose a source alternate playlist"))?;
    let clip = source_playlist.clip(id).ok_or_else(|| bad(CMD, "clip no longer belongs to the source playlist"))?;
    if destination_index >= destination.playlists.len() || destination_index == destination.active_playlist {
        return Err(bad(CMD, "choose a destination alternate playlist"));
    }
    if crate::edit::locked(clip) {
        return Err(bad(CMD, "unlock the clip before moving it"));
    }
    if !compatible(source, destination, clip) {
        return Err(bad(CMD, "choose a compatible track with the same audio channel format or MIDI content"));
    }
    let start = position_param(engine, CMD, params, "at")?.unwrap_or(clip.start);
    if !(0..=soundcraft_time::MAX_POSITION.saturating_sub(clip.length)).contains(&start) {
        return Err(bad(CMD, "the clip must fit within the timeline"));
    }
    if source_id == destination_id && source_index == destination_index && start == clip.start {
        return Ok(json!({"moved": false, "clip": id, "start": start}));
    }
    let moved = Clip { start, ..clip.clone() };
    let session = engine.session_mut();
    let source = session.track_mut(source_id).ok_or_else(|| bad(CMD, "source track is unavailable"))?;
    source.playlists[source_index].clips.retain(|clip| clip.id != id);
    // Use the same split and overwrite rules as a normal track move. The selected
    // main playlist remains unchanged when the command publishes the edit.
    let destination = session.track_mut(destination_id).ok_or_else(|| bad(CMD, "destination track is unavailable"))?;
    let active = std::mem::replace(&mut destination.active_playlist, destination_index);
    crate::edit::place_clip(session, destination_id, moved);
    if let Some(destination) = session.track_mut(destination_id) {
        destination.active_playlist = active;
    }
    Ok(json!({"moved": true, "clip": id, "start": start}))
}

#[cfg(test)]
mod tests {
    use super::{Engine, TrackKind, json, move_clip};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Playlist};
    use std::sync::Arc;

    #[test]
    fn alternate_transfer_preserves_clip_identity_and_rejects_incompatible_or_active_lanes() {
        let mut engine = Engine::default();
        let s = engine.session_mut();
        let source = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original"));
        let destination = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Edited"));
        let mono = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono"));
        let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.1; 400], vec![0.2; 400]] };
        let media = crate::io::add_source(s, "Stereo media", buffer, None, FileFormat::Wav);
        let mut clip = Clip::audio(s.new_clip_id(), "Trimmed Take", media, 80, 100, 60);
        clip.gain_db = -3.0;
        clip.gain_env = vec![(0, -1.0), (40, 0.25)];
        let under = Clip::audio(s.new_clip_id(), "Destination clip", media, 0, 200, 200);
        for id in [source, destination, mono] {
            s.track_mut(id).unwrap().playlists.push(Playlist::new("Alternate"));
        }
        s.track_mut(source).unwrap().playlists[1].clips.push(clip.clone());
        s.track_mut(destination).unwrap().playlists[1].clips.push(under.clone());
        let before = engine.session_arc();
        let params = |to_track, to_playlist| json!({"track": source, "playlist": 1, "clip": clip.id, "to_track": to_track, "to_playlist": to_playlist, "at": 250});

        assert!(move_clip(&mut engine, &params(mono, 1)).unwrap_err().to_string().contains("compatible"));
        assert!(move_clip(&mut engine, &params(destination, 0)).unwrap_err().to_string().contains("alternate"));
        assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        assert_eq!(move_clip(&mut engine, &params(destination, 1)).unwrap()["moved"], true);
        let after = engine.session();
        assert_eq!(after.sources, before.sources);
        let original = after.track(source).unwrap();
        assert!(original.playlists[1].clips.is_empty());
        let result = after.track(destination).unwrap();
        assert_eq!(result.playlists[1].clips.iter().map(|clip| (clip.start, clip.end())).collect::<Vec<_>>(), [(200, 250), (250, 310), (310, 400)]);
        assert_eq!(result.playlists[1].clip(clip.id), Some(&Clip { start: 250, ..clip }));
        for track in [original, result, after.track(mono).unwrap()] {
            let old = before.track(track.id).unwrap();
            assert_eq!(track.active_playlist, old.active_playlist);
            assert_eq!(track.playlist(), old.playlist());
        }
    }
}
