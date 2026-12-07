//! Editing gestures that work across more than one clip or track: moving a separated selection,
//! trimming both sides of an overlap, spreading a multichannel clip over mono tracks, and fitting a
//! source file to an edit selection.

use super::{CommandSpec, always, bad, clip_id, position_param, str_param, track_param, tracks_param};
use crate::edit as ops;
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, ClipId, SourceId, TrackKind};
use soundcraft_time::{Range, Samples};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "edit.separate_selection_move",
            "Separate Selection and Move",
            [],
            None,
            "{clip: id, start?: position, end?: position (default: the edit selection), track?: target track, to?: position}",
            always,
            separate_selection_move
        ),
        cmd!(
            "edit.trim_overlap",
            "Trim Overlap",
            [],
            None,
            "{clip: id, edge: start|end, by: samples} — moves the two boundaries of an overlap together",
            always,
            trim_overlap
        ),
        cmd!(
            "edit.spread_channels",
            "Spread Channels",
            [],
            None,
            "{clip: id, tracks: [id, ...] (one mono track per source channel), at?: position}",
            always,
            spread_channels
        ),
        cmd!(
            "edit.fit_source_to_selection",
            "Fit File to Edit Selection",
            [],
            None,
            "{source: id, track?: id, start?: position, end?: position (default: the timeline selection)}",
            always,
            fit_source
        ),
    ]
}

fn separate_selection_move(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "edit.separate_selection_move";
    let id = clip_id(p, ID)?;
    let (source, clip) = e.session().find_clip(id).map(|(track, clip)| (track, clip.clone())).ok_or_else(|| bad(ID, "no such clip"))?;
    let start = position_param(e, ID, p, "start")?.unwrap_or(e.session().edit.selection.start);
    let end = position_param(e, ID, p, "end")?.unwrap_or(e.session().edit.selection.end);
    if start <= clip.start || end >= clip.end() || start >= end {
        return Err(bad(ID, "the selection must sit strictly inside the clip"));
    }
    if ops::locked(&clip) {
        return Err(bad(ID, "the clip is locked"));
    }
    let target = track_param(e, ID, p, "track")?.unwrap_or(source);
    let to = position_param(e, ID, p, "to")?.unwrap_or(start);
    {
        let s = e.session();
        let destination = s.track(target).ok_or_else(|| bad(ID, "no such destination track"))?;
        let origin = s.track(source).ok_or_else(|| bad(ID, "no such source track"))?;
        if destination.kind != origin.kind || destination.inactive || destination.frozen {
            return Err(bad(ID, "the destination must be an active track of the same kind"));
        }
        if clip.is_audio() && destination.channels() < origin.channels() {
            return Err(bad(ID, "the destination track is narrower than the source track"));
        }
        if target == source && to == start {
            return Err(bad(ID, "the selection would not move"));
        }
        if s.track(target)
            .is_some_and(|track| track.clips().iter().any(|other| ops::locked(other) && other.range().overlaps(&Range::new(to, to + end - start))))
        {
            return Err(bad(ID, "a locked clip occupies the destination"));
        }
    }
    let s = e.session_mut();
    ops::separate_at_points(s, source, &[start, end]);
    let Some(playlist) = s.track_mut(source).and_then(|track| track.playlist_mut()) else {
        return Err(bad(ID, "the source track has no playlist"));
    };
    let middle =
        playlist.clips.iter().position(|clip| clip.start == start && clip.end() == end).ok_or_else(|| bad(ID, "the clip could not be separated"))?;
    let mut moved = playlist.clips.remove(middle);
    moved.start = to;
    let moved_id = moved.id;
    let range = Range::new(to, to + end - start);
    let before = playlist.clips.iter().filter(|clip| clip.end() <= start).map(|clip| clip.id).next_back();
    let after = playlist.clips.iter().filter(|clip| clip.start >= end).map(|clip| clip.id).next();
    if target == source {
        playlist.clips.push(moved);
        playlist.sort();
    } else if let Some(destination) = s.track_mut(target).and_then(|track| track.playlist_mut()) {
        destination.clips.push(moved);
        destination.sort();
    } else {
        return Err(bad(ID, "the destination track has no playlist"));
    }
    s.edit.selected_clips = vec![moved_id];
    s.edit.selected_tracks = vec![target];
    s.edit.selection = range;
    Ok(json!({"clip": moved_id, "before": before, "after": after, "track": target, "start": range.start, "end": range.end}))
}

/// The clip sharing the overlap at `clip`'s start or end, if there is one.
pub fn overlapping_neighbor(s: &soundcraft_model::Session, clip: ClipId, start: bool) -> Option<ClipId> {
    let (track, clip) = s.find_clip(clip)?;
    let clips = s.track(track)?.clips();
    if start {
        clips
            .iter()
            .filter(|other| other.id != clip.id && other.end() > clip.start && other.start < clip.start)
            .max_by_key(|other| other.start)
            .map(|other| other.id)
    } else {
        clips
            .iter()
            .filter(|other| other.id != clip.id && other.start < clip.end() && other.start > clip.start)
            .min_by_key(|other| other.start)
            .map(|other| other.id)
    }
}

/// The current edge and the neighbour sharing the overlap, for a Trim gesture.
pub fn overlap_trim_edges(s: &soundcraft_model::Session, clip: ClipId, start: bool) -> Option<(Samples, ClipId)> {
    let (_, current) = s.find_clip(clip)?;
    let neighbor = overlapping_neighbor(s, clip, start)?;
    Some((if start { current.start } else { current.end() }, neighbor))
}

fn trim_overlap(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "edit.trim_overlap";
    let id = clip_id(p, ID)?;
    let start = match str_param(p, "edge") {
        Some("start") => true,
        Some("end") => false,
        _ => return Err(bad(ID, "`edge` must be start or end")),
    };
    let by = p.get("by").and_then(Value::as_i64).ok_or_else(|| bad(ID, "`by` (samples) required"))?;
    let (clip_start, clip_len, clip_offset, other_id, other_start, other_len, other_offset, other_end) = {
        let s = e.session();
        let (_, clip) = s.find_clip(id).ok_or_else(|| bad(ID, "no such clip"))?;
        let neighbor = overlapping_neighbor(s, id, start).ok_or_else(|| bad(ID, "the clip has no overlapping neighbour at that edge"))?;
        let (_, other) = s.find_clip(neighbor).ok_or_else(|| bad(ID, "no overlapping clip"))?;
        if ops::locked(clip) || ops::locked(other) {
            return Err(bad(ID, "an overlapping clip is locked"));
        }
        (clip.start, clip.length, clip.source_offset(), neighbor, other.start, other.length, other.source_offset(), other.end())
    };
    if start {
        if (by >= 0 && by >= clip_len) || (by < 0 && -by >= other_len) {
            return Err(bad(ID, "the overlap would remove a clip"));
        }
        if clip_offset.saturating_add(by) < 0 {
            return Err(bad(ID, "the clip has no handle before its source start"));
        }
        let s = e.session_mut();
        if let Some(neighbor) = s.find_clip_mut(other_id) {
            neighbor.length += by;
        }
        if let Some(clip) = s.find_clip_mut(id) {
            clip.start += by;
            clip.length -= by;
            if let ClipContent::Audio { offset, .. } = &mut clip.content {
                *offset = offset.saturating_add(by);
            }
        }
        Ok(json!({"clip": id, "neighbor": other_id, "overlap": soundcraft_time::Range::new(clip_start + by, other_end + by), "by": by}))
    } else {
        if (by >= 0 && by >= other_len) || (by < 0 && -by >= clip_len) {
            return Err(bad(ID, "the overlap would remove a clip"));
        }
        if other_offset.saturating_add(by) < 0 {
            return Err(bad(ID, "the neighbour has no handle before its source start"));
        }
        let s = e.session_mut();
        if let Some(clip) = s.find_clip_mut(id) {
            clip.length += by;
        }
        if let Some(neighbor) = s.find_clip_mut(other_id) {
            neighbor.start += by;
            neighbor.length -= by;
            if let ClipContent::Audio { offset, .. } = &mut neighbor.content {
                *offset = offset.saturating_add(by);
            }
        }
        let overlap = soundcraft_time::Range::new(other_start + by, other_end + by);
        let _ = other_len;
        Ok(json!({"clip": id, "neighbor": other_id, "overlap": overlap, "by": by}))
    }
}

fn spread_channels(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "edit.spread_channels";
    let id = clip_id(p, ID)?;
    let tracks = tracks_param(e, ID, p)?;
    let (source_track, clip) = e.session().find_clip(id).map(|(track, clip)| (track, clip.clone())).ok_or_else(|| bad(ID, "no such clip"))?;
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(ID, "only audio clips can be spread")) };
    let audio = e.session().pool.get(source).cloned().ok_or_else(|| bad(ID, "the clip's audio is not loaded"))?;
    let channels = audio.buffer.channels.len();
    if tracks.len() != channels {
        return Err(bad(ID, format!("give one mono destination per source channel ({channels})")));
    }
    for track in &tracks {
        let Some(destination) = e.session().track(*track) else { return Err(bad(ID, "no such destination track")) };
        if destination.kind != TrackKind::Audio || destination.format.channels() != 1 || destination.inactive || destination.frozen {
            return Err(bad(ID, "every destination must be an active mono audio track"));
        }
    }
    let at = position_param(e, ID, p, "at")?.unwrap_or(clip.start);
    let s = e.session_mut();
    let hz = s.sample_rate.hz();
    let mut out = Vec::with_capacity(channels);
    for (channel, track) in tracks.iter().enumerate() {
        let samples = audio.buffer.channels.get(channel).cloned().ok_or_else(|| bad(ID, "source channel unavailable"))?;
        let name = format!("{}.{}", clip.name, channel + 1);
        let buf = craft_audio::AudioBuffer { sample_rate: hz, channels: vec![samples] };
        let mono = crate::io::add_source(s, &format!("{name}.wav"), buf, None, soundcraft_model::FileFormat::Wav);
        let mut moved = clip.clone();
        moved.id = s.new_clip_id();
        moved.name = name;
        moved.content = ClipContent::Audio { source: mono, offset };
        moved.start = at;
        if let Some(destination) = s.track_mut(*track).and_then(|track| track.playlist_mut()) {
            destination.clips.push(moved.clone());
            destination.sort();
        }
        out.push(moved.id);
    }
    if let Some(source_playlist) = s.track_mut(source_track).and_then(|track| track.playlist_mut()) {
        source_playlist.clips.retain(|clip| clip.id != id);
    }
    s.edit.selected_tracks = tracks.clone();
    s.edit.selected_clips = out.clone();
    Ok(json!({"clips": out, "from": source_track}))
}

fn fit_source(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "edit.fit_source_to_selection";
    let source = p.get("source").and_then(Value::as_u64).map(SourceId).ok_or_else(|| bad(ID, "`source` id required"))?;
    let (name, frames, channels) = e
        .session()
        .source(source)
        .map(|source| (source.name.clone(), i64::try_from(source.frames).unwrap_or(0), usize::from(source.channels)))
        .ok_or_else(|| bad(ID, "no such audio file"))?;
    if frames <= 0 {
        return Err(bad(ID, "the audio file is empty"));
    }
    let target = track_param(e, ID, p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad(ID, "choose an audio track"))?;
    let start = position_param(e, ID, p, "start")?.unwrap_or(e.session().edit.timeline_selection.start);
    let end = position_param(e, ID, p, "end")?.unwrap_or(e.session().edit.timeline_selection.end);
    let span = Range::new(start.max(0), end.max(0));
    if span.is_empty() {
        return Err(bad(ID, "make a timeline selection first"));
    }
    {
        let track = e.session().track(target).ok_or_else(|| bad(ID, "no such track"))?;
        if track.kind != TrackKind::Audio || track.inactive || track.frozen {
            return Err(bad(ID, "choose an active audio track"));
        }
        if track.format.channels() < channels {
            return Err(bad(ID, "the destination track is narrower than the file"));
        }
    }
    let s = e.session_mut();
    let temp = Clip::audio(s.new_clip_id(), &name, source, 0, span.start, frames);
    let stretched = super::more_util::render_stretched_on_track(s, target, ID, &temp, span.len(), 1.0)?
        .ok_or_else(|| bad(ID, "the file's audio is not loaded"))?;
    let mut clip = temp;
    clip.content = ClipContent::Audio { source: stretched, offset: 0 };
    clip.length = span.len();
    clip.start = span.start;
    let clip_id = clip.id;
    ops::place_clip(s, target, clip);
    s.edit.selected_tracks = vec![target];
    s.edit.selected_clips = vec![clip_id];
    s.edit.selection = span;
    Ok(json!({"clip": clip_id, "track": target, "start": span.start, "end": span.end}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, FileFormat, TrackId, TrackKind};

    fn audio_engine(name: &str, channels: Vec<Vec<f32>>) -> (Engine, TrackId, SourceId) {
        let mut s = soundcraft_model::Session::default();
        let frames = channels.first().map_or(0, Vec::len) as i64;
        let hz = s.sample_rate.hz();
        let source = crate::io::add_source(&mut s, name, craft_audio::AudioBuffer { sample_rate: hz, channels }, None, FileFormat::Wav);
        let track = s.add_track(TrackKind::Audio, ChannelFormat::for_channels(1), Some("Source"));
        let id = s.new_clip_id();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, name, source, 0, 100, frames));
        s.edit.selected_tracks = vec![track];
        s.edit.selection = Range::new(200, 500);
        (Engine::new(s), track, source)
    }

    #[test]
    fn separated_interior_keeps_offsets_and_moves_to_another_track_in_one_undo() {
        let samples: Vec<f32> = (0..1_000).map(|i| i as f32 / 1_000.0).collect();
        let (mut e, track, source) = audio_engine("take.wav", vec![samples]);
        let target = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Target"));
        let clip = e.session().track(track).unwrap().clips()[0].id;
        let clip_before = e.session().find_clip(clip).unwrap().1.clone();
        let result =
            e.execute("edit.separate_selection_move", &json!({"clip": clip, "start": 300, "end": 700, "track": target, "to": 2_000})).unwrap();
        let s = e.session();
        let pieces = s.track(track).unwrap().clips();
        assert_eq!(pieces.len(), 2);
        assert_eq!((pieces[0].start, pieces[0].length), (clip_before.start, 200));
        assert_eq!((pieces[1].start, pieces[1].end()), (700, clip_before.end()));
        assert_eq!(pieces[0].source_offset(), 0);
        assert_eq!(pieces[1].source_offset(), 600);
        let moved = s.track(target).unwrap().clips();
        assert_eq!(moved.len(), 1);
        assert_eq!((moved[0].start, moved[0].length, moved[0].source_offset()), (2_000, 400, 200));
        assert_eq!(moved[0].source(), Some(source));
        assert_eq!(result["clip"], moved[0].id.0);
        assert!(e.undo());
        assert_eq!(e.session().track(track).unwrap().clips(), &[clip_before]);
        assert!(e.session().track(target).unwrap().clips().is_empty());
    }

    #[test]
    fn overlap_trim_moves_both_edges_and_keeps_the_overlap_relation() {
        let (mut e, track, _) = audio_engine("overlap.wav", vec![vec![0.25; 2_000]]);
        let s = e.session_mut();
        let first = s.track(track).unwrap().clips()[0].clone();
        let mut second = Clip::audio(s.new_clip_id(), "second", first.source().unwrap(), 400, 800, 600);
        second.start = 800;
        second.length = 600;
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(second.clone());
        s.track_mut(track).unwrap().playlist_mut().unwrap().sort();
        let first_len = first.length;
        let second_offset = second.source_offset();
        let by = 100;
        e.execute("edit.trim_overlap", &json!({"clip": second.id, "edge": "start", "by": by})).unwrap();
        let s = e.session();
        let clips = s.track(track).unwrap().clips();
        let a = clips.iter().find(|clip| clip.id == first.id).unwrap();
        let b = clips.iter().find(|clip| clip.id == second.id).unwrap();
        assert_eq!(a.end(), first.end() + by);
        assert_eq!(b.start, second.start + by);
        assert_eq!(a.end() - b.start, first.end() - second.start);
        assert_eq!(b.source_offset(), second_offset + by);
        assert_eq!(a.source_offset(), first.source_offset());
        assert!(e.undo());
        let s = e.session();
        assert_eq!(s.track(track).unwrap().clips().len(), 2);
        assert_eq!(s.track(track).unwrap().clips()[0].length, first_len);
        assert_eq!(s.track(track).unwrap().clips()[1].source_offset(), second_offset);
    }

    #[test]
    fn a_stereo_clip_spreads_over_two_mono_tracks_with_its_channel_order() {
        let left = vec![0.1; 500];
        let right = vec![-0.1; 500];
        let (mut e, track, _source) = audio_engine("stereo.wav", vec![left.clone(), right.clone()]);
        let target = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Left"));
        let target2 = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Right"));
        let clip = e.session().track(track).unwrap().clips()[0].id;
        let result = e.execute("edit.spread_channels", &json!({"clip": clip, "tracks": [target, target2], "at": 50})).unwrap();
        assert!(e.session().track(track).unwrap().clips().is_empty());
        for (track, samples, offset) in [(target, left, 0), (target2, right, 0)] {
            let clip = &e.session().track(track).unwrap().clips()[0];
            assert_eq!((clip.start, clip.length), (50, 500));
            assert_eq!(clip.source_offset(), offset);
            let audio = e.session().pool.get(clip.source().unwrap()).unwrap();
            assert_eq!(audio.buffer.channels, [samples]);
        }
        assert_eq!(result["clips"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_source_file_fits_exactly_to_the_selection_with_preserved_pitch_and_one_undo() {
        let hz = 440.0;
        let rate = 48_000.0;
        let seconds = 2.0;
        let samples: Vec<f32> = (0..(rate * seconds) as usize).map(|i| (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin() * 0.4).collect();
        let mut s = soundcraft_model::Session::default();
        let source = crate::io::add_source(
            &mut s,
            "two seconds.wav",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] },
            None,
            FileFormat::Wav,
        );
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Fit"));
        s.edit.selected_tracks = vec![track];
        s.edit.timeline_selection = Range::new(1_000, 145_000);
        let mut e = Engine::new(s);
        let result = e.execute("edit.fit_source_to_selection", &json!({"source": source, "track": track, "start": 1_000, "end": 145_000})).unwrap();
        let clip = &e.session().track(track).unwrap().clips()[0];
        assert_eq!((clip.start, clip.length), (1_000, 144_000));
        assert_eq!(result["clip"], clip.id.0);
        let stretched = e.session().pool.get(clip.source().unwrap()).unwrap();
        assert_eq!(stretched.buffer.channels[0].len(), 144_000);
        assert_eq!(e.session().source(source).unwrap().frames, (rate * seconds) as u64);
        assert!(e.undo());
        assert!(e.session().track(track).unwrap().clips().is_empty());
    }
}

#[cfg(test)]
mod subtype_tests {
    use crate::Engine;
    use serde_json::json;

    #[test]
    fn grabber_subtype_survives_tool_switches_and_reopens_with_the_session() {
        let mut e = Engine::default();
        e.execute("edit.tool_subtype", &json!({"subtype": "object"})).unwrap();
        e.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
        e.execute("edit.tool", &json!({"tool": "grabber"})).unwrap();
        assert_eq!(crate::cmd::grabber_subtype(e.session()), 2);
        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Subtype.scraftz", &bytes).unwrap();
        assert_eq!(crate::cmd::grabber_subtype(reopened.session()), 2);
    }
}
